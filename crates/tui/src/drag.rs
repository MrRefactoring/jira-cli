use super::{Action, Browser, Mode};
use ratatui::{
    crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind},
    prelude::*,
    widgets::Block,
};
use serde_json::Value;
use std::time::{Duration, Instant};

pub(super) struct Panel {
    pub area: Rect,
    pub column: usize,
    pub offset: usize,
}

pub(super) struct Drag {
    pub first: usize,
    pub pos: Position,
    pub rows: Option<Vec<Value>>,
    index: usize,
    pub moved: bool,
    next: Instant,
}

impl Drag {
    pub fn reset_timer(&mut self) {
        self.next = Instant::now() + Duration::from_millis(350);
    }
}

impl Browser {
    pub(super) fn press_card(&mut self, pos: Position) {
        if self.read_only || self.mode != Mode::Browse || !self.rank_view() {
            return;
        }
        let Some(index) = self.rank_hit(pos) else {
            return;
        };
        self.drag = Some(Drag {
            first: self.panels.first().map_or(0, |p| p.column),
            pos,
            rows: None,
            index,
            moved: false,
            next: Instant::now(),
        });
    }

    fn rank_hit(&self, pos: Position) -> Option<usize> {
        if self.list_area.contains(pos) {
            let i = self.selection.offset() + usize::from(pos.y - self.list_area.y);
            return (i < self.visible.len()).then_some(i);
        }
        self.card_at(pos)
    }

    pub(super) fn card_at(&self, pos: Position) -> Option<usize> {
        let panel = self.panels.iter().find(|p| p.area.contains(pos))?;
        let inner = Block::bordered().inner(panel.area);
        if !inner.contains(pos) {
            return None;
        }
        let y = usize::from(pos.y - inner.y);
        if y % 3 == 2 || y / 3 * 3 + 3 > usize::from(inner.height) {
            return None;
        }
        (0..self.visible.len())
            .filter(|&i| self.column(i) == panel.column)
            .nth(panel.offset + y / 3)
    }

    fn edge_target(&self) -> Option<usize> {
        let drag = self.drag.as_ref()?;
        let left = self.panels.first()?.area;
        let right = self.panels.last()?.area;
        if left.contains(drag.pos) && drag.pos.x - left.x < 2 {
            drag.first.checked_sub(1)
        } else if right.contains(drag.pos)
            && right.right() - drag.pos.x <= 2
            && drag.first + self.panels.len() < self.board.as_ref()?.columns.len()
        {
            Some(drag.first + 1)
        } else {
            None
        }
    }

    pub(super) fn scroll_wait(&self) -> Option<Duration> {
        self.drag.as_ref()?.rows.as_ref()?;
        self.edge_target()?;
        Some(
            self.drag
                .as_ref()?
                .next
                .saturating_duration_since(Instant::now()),
        )
    }

    pub(super) fn scroll_drag(&mut self) {
        if let Some(first) = self.edge_target()
            && let Some(drag) = &mut self.drag
        {
            drag.first = first;
            drag.reset_timer();
        }
    }

    pub(super) fn drag_mouse(&mut self, mouse: MouseEvent) -> Action {
        let pos = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                let previous = self.edge_target();
                let drag = self.drag.as_mut().unwrap();
                drag.pos = pos;
                drag.moved = true;
                let source = drag.index;
                if !self.kanban()
                    || self.edge_target().is_none()
                        && self
                            .panels
                            .iter()
                            .any(|p| p.column == self.column(source) && p.area.contains(pos))
                {
                    return Action::Stay;
                }
                let drag = self.drag.as_mut().unwrap();
                if drag.rows.is_none() {
                    self.selection.select(Some(drag.index));
                    self.feedback = None;
                    let action = self.begin_move(KeyCode::Char('m'));
                    if matches!(action, Action::Stay) {
                        self.drag = None;
                    }
                    return action;
                }
                if previous != self.edge_target() {
                    self.drag.as_mut().unwrap().reset_timer();
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let drag = self.drag.take().unwrap();
                if drag.moved
                    && let Some(target) = self.rank_hit(pos)
                    && target != drag.index
                    && self.column(target) == self.column(drag.index)
                {
                    self.selection.select(Some(drag.index));
                    self.start_rank(target < drag.index, Some(target));
                } else if let Some(rows) = drag.rows
                    && let Some(panel) = self.panels.iter().find(|p| p.area.contains(pos))
                    && self.column(drag.index) != panel.column
                    && self
                        .board
                        .as_ref()
                        .is_some_and(|b| b.available(&rows, panel.column))
                {
                    self.show_moves(rows, Some(panel.column));
                }
            }
            MouseEventKind::Moved => self.drag = None,
            _ => {}
        }
        Action::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Board, BoardRequest, BoardTab};
    use serde_json::json;

    #[test]
    fn single_panel_distinguishes_vertical_rank_from_edge_scroll() {
        let mut browser = Browser::new(
            String::new(),
            vec![json!({"key":"A-1","id":"1"}), json!({"key":"A-2","id":"2"})],
        );
        browser.read_only = false;
        browser.board = Some(Board {
            request: BoardRequest::new(1),
            tab: BoardTab::Board,
            scrum: false,
            title: "Test".into(),
            sprints: vec![],
            columns: vec!["Ready".into(), "Doing".into()],
            status_columns: Default::default(),
            card_statuses: [("A-1".into(), "1".into())].into(),
            positions: [("A-1".into(), 0), ("A-2".into(), 0)].into(),
            rank_field: None,
        });
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(40, 18)).unwrap();
        terminal.draw(|frame| browser.draw(frame)).unwrap();
        browser.press_card(Position::new(4, 4));
        let dragging = |column| MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column,
            row: 7,
            modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
        };
        assert!(matches!(browser.drag_mouse(dragging(4)), Action::Stay));
        assert!(matches!(
            browser.drag_mouse(dragging(39)),
            Action::Transitions(..)
        ));
        browser.drag.as_mut().unwrap().rows = Some(vec![]);
        assert!(browser.scroll_wait().is_some());
        browser.scroll_drag();
        assert_eq!(browser.drag.as_ref().unwrap().first, 1);
    }
}
