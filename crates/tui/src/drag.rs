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
    next: Instant,
}

impl Drag {
    pub fn reset_timer(&mut self) {
        self.next = Instant::now() + Duration::from_millis(350);
    }
}

impl Browser {
    pub(super) fn press_card(&mut self, pos: Position) {
        if self.read_only || self.mode != Mode::Browse || !self.kanban() {
            return;
        }
        let Some(index) = self.card_at(pos) else {
            return;
        };
        self.drag = Some(Drag {
            first: self.panels[0].column,
            pos,
            rows: None,
            index,
            next: Instant::now(),
        });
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
        drag.rows.as_ref()?;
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
                if let Some(rows) = drag.rows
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
