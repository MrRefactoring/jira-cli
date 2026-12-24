use super::{Browser, clean, label};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, List, ListItem, ListState},
};
use std::collections::HashMap;

pub struct Board {
    pub id: i64,
    pub title: String,
    pub sprints: Vec<i64>,
    pub selected_sprint: Option<i64>,
    pub columns: Vec<String>,
    pub positions: HashMap<String, usize>,
}

impl Board {
    pub(super) fn cycle(&self, reverse: bool) -> Option<i64> {
        let index = self
            .sprints
            .iter()
            .position(|&id| Some(id) == self.selected_sprint);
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
    fn column(&self, index: usize) -> usize {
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
        if board.columns.is_empty() || self.detail {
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

    pub(super) fn draw_board(&self, frame: &mut Frame, area: Rect, board: &Board) {
        let active = self
            .selection
            .selected()
            .map_or(self.empty_column, |i| self.column(i));
        let count = board.columns.len().min(usize::from(area.width / 28).max(1));
        let first = active
            .saturating_sub(count / 2)
            .min(board.columns.len() - count);
        let panels = Layout::horizontal(vec![Constraint::Fill(1); count]).split(area);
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
            let block = Block::bordered()
                .title(format!(
                    " {} ({}) ",
                    clean(&board.columns[col]),
                    items.len()
                ))
                .border_style(if col == active {
                    Style::new().cyan()
                } else {
                    Style::default()
                });
            let mut state =
                ListState::default().with_selected(if col == active { selected } else { None });
            frame.render_stateful_widget(
                List::new(items)
                    .block(block)
                    .highlight_style(Style::new().reversed()),
                panels[i],
                &mut state,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            id: 1,
            sprints: vec![],
            selected_sprint: None,
            title: "Delivery".into(),
            columns: vec!["Ready".into(), "Doing".into(), "Done".into()],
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
