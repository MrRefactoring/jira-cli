use super::{Action, Browser, clean, label};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, List, ListItem, ListState},
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BoardTab {
    Board,
    List,
    Backlog,
    Sprints,
}

impl BoardTab {
    const ALL: [Self; 4] = [Self::Board, Self::List, Self::Backlog, Self::Sprints];

    pub fn issues(self) -> bool {
        matches!(self, Self::Board | Self::List)
    }
}

pub const SPRINT_GROUPS: [&str; 3] = ["Active", "Future", "Closed"];

#[derive(Clone, Copy)]
pub struct BoardRequest {
    pub id: i64,
    pub tab: Option<BoardTab>,
    pub sprint: Option<i64>,
    pub sprint_issues: Option<i64>,
    pub expanded: [bool; 3],
}

impl BoardRequest {
    pub fn new(id: i64) -> Self {
        Self {
            id,
            tab: None,
            sprint: None,
            sprint_issues: None,
            expanded: [true, true, false],
        }
    }
}

pub struct Board {
    pub request: BoardRequest,
    pub tab: BoardTab,
    pub scrum: bool,
    pub title: String,
    pub sprints: Vec<i64>,
    pub columns: Vec<String>,
    pub status_columns: HashMap<String, usize>,
    pub card_statuses: HashMap<String, String>,
    pub rank_field: Option<i64>,
    pub positions: HashMap<String, usize>,
}

impl Board {
    fn enabled(&self, tab: BoardTab) -> bool {
        tab != BoardTab::Sprints || self.scrum
    }

    pub(super) fn draw_tabs(&self, frame: &mut Frame, area: Rect) -> [Rect; 4] {
        let width = (area.width / 4).min(14);
        let mut tabs = [Rect::default(); 4];
        for (i, tab) in BoardTab::ALL.into_iter().enumerate() {
            let rect = Rect::new(area.x + width * i as u16, area.y, width, area.height);
            tabs[i] = rect;
            let label = match width {
                10.. => ["1 Board", "2 List", "3 Backlog", "4 Sprints"],
                8.. => ["1 Board", "2 List", "3 Back…", "4 Spr…"],
                5.. => ["1 Bd", "2 Li", "3 Bl", "4 Sp"],
                _ => ["1", "2", "3", "4"],
            }[i];
            let style = if !self.enabled(tab) {
                Style::new().dim()
            } else if self.tab == tab {
                Style::new().cyan().bold().reversed()
            } else {
                Style::new()
            };
            frame.render_widget(
                ratatui::widgets::Paragraph::new(label)
                    .centered()
                    .style(style),
                rect,
            );
        }
        tabs
    }

    pub(super) fn cycle(&self, reverse: bool) -> Option<i64> {
        let index = self
            .sprints
            .iter()
            .position(|&id| Some(id) == self.request.sprint);
        let next = match (index, reverse) {
            (None, false) => 0,
            (None, true) => self.sprints.len().checked_sub(1)?,
            (Some(i), true) => i.checked_sub(1)?,
            (Some(i), false) => i + 1,
        };
        self.sprints.get(next).copied()
    }
}

impl Browser {
    pub(super) fn switch_tab(&mut self, index: usize) -> Action {
        let Some(board) = &mut self.board else {
            return Action::Stay;
        };
        let tab = BoardTab::ALL[index];
        if !board.enabled(tab) {
            return Action::Stay;
        }
        self.detail = false;
        if tab == board.tab {
            return Action::Stay;
        }
        if tab.issues() && board.tab.issues() {
            board.tab = tab;
            board.request.tab = Some(tab);
            if self.selection.selected().is_none() && !self.visible.is_empty() {
                self.selection.select(Some(0));
            }
            return Action::Stay;
        }
        Action::ReloadBoard(BoardRequest {
            tab: Some(tab),
            sprint_issues: None,
            ..board.request
        })
    }

    pub(super) fn column(&self, index: usize) -> usize {
        self.board
            .as_ref()
            .and_then(|b| {
                b.positions
                    .get(self.rows[self.visible[index]]["key"].as_str()?)
            })
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn board_key(&mut self, code: KeyCode) -> bool {
        use KeyCode::*;
        let Some(board) = &self.board else {
            return false;
        };
        if board.tab != BoardTab::Board || board.columns.is_empty() || self.detail {
            return false;
        }
        let selected = self.selection.selected();
        let col = selected.map_or(self.empty_column, |i| self.column(i));
        let target = match code {
            Left | Char('h') => col.saturating_sub(1),
            Right | Char('l') => (col + 1).min(board.columns.len() - 1),
            Up | Down | Char('j' | 'k') | Home | End | Char('g' | 'G') => col,
            _ => return false,
        };
        let mut cards = (0..self.visible.len()).filter(|&i| self.column(i) == target);
        let next = match code {
            Up | Char('k') => cards.rfind(|&i| Some(i) < selected).or(selected),
            Down | Char('j') => cards.find(|&i| Some(i) > selected).or(selected),
            End | Char('G') => cards.next_back(),
            _ => cards.next(),
        };
        self.empty_column = target;
        self.selection.select(next);
        true
    }

    pub(super) fn draw_board(
        &self,
        frame: &mut Frame,
        area: Rect,
        board: &Board,
    ) -> Vec<super::drag::Panel> {
        let active = self
            .selection
            .selected()
            .map_or(self.empty_column, |i| self.column(i));
        let count = board.columns.len().min(usize::from(area.width / 28).max(1));
        let first = self
            .drag
            .as_ref()
            .map_or_else(|| active.saturating_sub(count / 2), |drag| drag.first)
            .min(board.columns.len() - count);
        let panels = Layout::horizontal(vec![Constraint::Fill(1); count]).split(area);
        let mut rendered = Vec::with_capacity(count);
        let mut cards = vec![Vec::new(); count];
        let mut selected = None;
        for (i, &row) in self.visible.iter().enumerate() {
            let col = self.column(i);
            if !(first..first + count).contains(&col) {
                continue;
            }
            let items = &mut cards[col - first];
            if self.selection.selected() == Some(i) {
                selected = Some(items.len());
            }
            let issue = &self.rows[row];
            items.push(ListItem::new(vec![
                Line::from(vec![
                    label(issue, "key").cyan().bold(),
                    "  ".into(),
                    label(issue, "status").dim(),
                ]),
                Line::from(label(issue, "summary")),
                Line::default(),
            ]));
        }
        for (i, items) in cards.into_iter().enumerate() {
            let col = first + i;
            let mut style = Style::default();
            let mut marker = "";
            if col == active {
                style = style.cyan();
            } else if let Some(drag) = &self.drag
                && let Some(rows) = &drag.rows
            {
                if board.available(rows, col) {
                    marker = "→ ";
                    style = style.green().bold();
                    if panels[i].contains(drag.pos) {
                        style = style.reversed();
                    }
                } else {
                    marker = "× ";
                    style = style.dim();
                }
            }
            let block = Block::bordered()
                .title(format!(
                    " {marker}{} ({}) ",
                    clean(&board.columns[col]),
                    items.len()
                ))
                .border_style(style);
            let mut state =
                ListState::default().with_selected(if col == active { selected } else { None });
            frame.render_stateful_widget(
                List::new(items)
                    .block(block)
                    .highlight_style(Style::new().reversed()),
                panels[i],
                &mut state,
            );
            rendered.push(super::drag::Panel {
                area: panels[i],
                column: col,
                offset: state.offset(),
            });
        }
        rendered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn narrow_tabs_have_distinct_click_targets_and_keep_the_selection() {
        let mut browser = Browser::new(
            "filter = 42".into(),
            vec![json!({"key":"A-1"}), json!({"key":"A-2"})],
        );
        browser.board = Some(Board {
            request: BoardRequest::new(1),
            tab: BoardTab::Board,
            scrum: true,
            sprints: vec![],
            title: "Test".into(),
            columns: vec!["Ready".into()],
            status_columns: Default::default(),
            card_statuses: Default::default(),
            rank_field: None,
            positions: HashMap::new(),
        });
        browser.selection.select(Some(1));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(32, 12)).unwrap();
        terminal.draw(|frame| browser.draw(frame)).unwrap();
        for (i, rect) in browser.tabs.iter().enumerate() {
            assert_eq!(*rect, Rect::new(i as u16 * 8, 2, 8, 1));
            let text: String = (rect.x..rect.right())
                .map(|x| terminal.backend().buffer()[(x, rect.y)].symbol())
                .collect();
            assert_eq!(text.trim(), ["1 Board", "2 List", "3 Back…", "4 Spr…"][i]);
        }
        assert!(matches!(browser.switch_tab(1), Action::Stay));
        assert_eq!(browser.selected().unwrap()["key"], "A-2");
        assert_eq!(browser.board.as_ref().unwrap().tab, BoardTab::List);
        assert!(matches!(
            browser.switch_tab(3),
            Action::ReloadBoard(BoardRequest {
                tab: Some(BoardTab::Sprints),
                ..
            })
        ));
    }

    #[test]
    fn moves_within_status_groups_and_through_empty_columns() {
        let mut browser = Browser::new(
            "filter = 42".into(),
            vec![
                json!({"key":"A-1"}),
                json!({"key":"A-2"}),
                json!({"key":"A-3"}),
            ],
        );
        browser.board = Some(Board {
            request: BoardRequest::new(1),
            tab: BoardTab::Board,
            scrum: false,
            sprints: vec![],

            title: "Delivery".into(),
            columns: vec!["Ready".into(), "Doing".into(), "Done".into()],
            status_columns: Default::default(),
            card_statuses: Default::default(),
            rank_field: None,
            positions: HashMap::from([("A-1".into(), 0), ("A-2".into(), 2), ("A-3".into(), 0)]),
        });
        browser.board_key(KeyCode::Down);
        assert_eq!(browser.selected().unwrap()["key"], "A-3");
        browser.board_key(KeyCode::Right);
        assert!(browser.selected().is_none());
        browser.board_key(KeyCode::Right);
        assert_eq!(browser.selected().unwrap()["key"], "A-2");
        browser.board_key(KeyCode::Left);
        browser.board_key(KeyCode::Left);
        assert_eq!(browser.selected().unwrap()["key"], "A-1");
    }
}
