use super::{Action, BoardTab, Browser, View, label};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};

pub struct RankChange {
    pub issue: String,
    pub anchor: String,
    pub before: bool,
    pub field: Option<i64>,
}

pub(super) struct Dialog {
    source: usize,
    targets: Vec<usize>,
    before: bool,
    index: usize,
    query: String,
    review: bool,
    pub error: Option<&'static str>,
}

impl Browser {
    pub(super) fn rank_view(&self) -> bool {
        !self.detail
            && self
                .board
                .as_ref()
                .is_some_and(|b| matches!(b.tab, BoardTab::Board | BoardTab::Backlog))
    }

    fn rank_targets(&self, source: usize) -> Vec<usize> {
        let column = self.column(source);
        (0..self.visible.len())
            .filter(|&i| i != source && self.column(i) == column)
            .collect()
    }

    pub(super) fn rank_neighbor(&mut self, before: bool) {
        let Some(source) = self.selection.selected() else {
            return;
        };
        let targets = self.rank_targets(source);
        let target = if before {
            targets.into_iter().rfind(|&i| i < source)
        } else {
            targets.into_iter().find(|&i| i > source)
        };
        if let Some(target) = target {
            self.start_rank(before, Some(target));
        } else {
            self.feedback = Some(" No visible neighbor in that direction.");
        }
    }

    pub(super) fn start_rank(&mut self, before: bool, target: Option<usize>) {
        if !self.rank_view() || self.read_only {
            return;
        }
        let Some(source) = self.selection.selected() else {
            return;
        };
        let targets = self.rank_targets(source);
        if targets.is_empty() {
            self.feedback = Some(" No other visible issue to rank against.");
            return;
        }
        let index = match target {
            None => 0,
            Some(i) => match targets.iter().position(|&t| t == i) {
                Some(index) => index,
                None => return,
            },
        };
        self.rank = Some(Dialog {
            source,
            targets,
            before,
            index,
            query: String::new(),
            review: target.is_some(),
            error: None,
        });
    }

    fn rank_label(&self, i: usize) -> String {
        let row = &self.rows[self.visible[i]];
        format!("{}  {}", label(row, "key"), label(row, "summary"))
    }

    fn matching(&self, dialog: &Dialog) -> Vec<usize> {
        let query = dialog.query.to_lowercase();
        dialog
            .targets
            .iter()
            .copied()
            .filter(|&i| query.is_empty() || self.rank_label(i).to_lowercase().contains(&query))
            .collect()
    }

    pub(super) fn rank_key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        if key.code == Esc {
            self.rank = None;
            return Action::Stay;
        }
        let matches = self.matching(self.rank.as_ref().unwrap());
        let d = self.rank.as_mut().unwrap();
        if d.error.is_some() {
            return Action::Stay;
        }
        if d.review {
            if key.code == Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
                let issue = label(&self.rows[self.visible[d.source]], "key");
                let anchor = label(&self.rows[self.visible[matches[d.index]]], "key");
                return Action::Rank(RankChange {
                    issue,
                    anchor,
                    before: d.before,
                    field: self.board.as_ref().unwrap().rank_field,
                });
            }
            return Action::Stay;
        }
        match key.code {
            Up => d.index = d.index.saturating_sub(1),
            Down => d.index = (d.index + 1).min(matches.len().saturating_sub(1)),
            Enter if !matches.is_empty() => d.review = true,
            Backspace => {
                d.query.pop();
                d.index = 0;
            }
            Char(c) if !c.is_control() && !key.modifiers.contains(KeyModifiers::CONTROL) => {
                d.query.push(c);
                d.index = 0;
            }
            _ => {}
        }
        Action::Stay
    }

    pub(super) fn rank_unchanged(&self, view: &View) -> bool {
        let (Some(board), Some(current)) = (&self.board, &view.board) else {
            return false;
        };
        board.request.id == current.request.id
            && board.tab == current.tab
            && board.rank_field == current.rank_field
            && board.positions == current.positions
            && board.sprints == current.sprints
            && self.rows.len() == view.rows.len()
            && self
                .rows
                .iter()
                .zip(&view.rows)
                .all(|(a, b)| a["key"] == b["key"] && a["id"] == b["id"])
    }

    pub(super) fn draw_rank(&self, frame: &mut Frame, d: &Dialog) {
        let area = frame.area();
        let w = area.width.min(76);
        let h = area.height.min(if d.review { 9 } else { 16 });
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let relation = if d.before { "before" } else { "after" };
        let key = label(&self.rows[self.visible[d.source]], "key");
        let block = Block::bordered().title(format!(" Move {key} {relation} "));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [body, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        let matches = self.matching(d);
        let hint = if d.review {
            let target = matches[d.index];
            let anchor = label(&self.rows[self.visible[target]], "key");
            let lines = vec![
                Line::from(format!("Move {key} {relation} {anchor}?")).bold(),
                self.rank_label(target).into(),
                Line::from("Rank can affect other boards. Status stays unchanged.").yellow(),
                Line::from(d.error.unwrap_or("")).red(),
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            if d.error.is_some() {
                "Esc Close"
            } else {
                "Ctrl+S Confirm rank   Esc Cancel"
            }
        } else {
            let [search, list] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
            frame.render_widget(Paragraph::new(format!("Find issue: {}▏", d.query)), search);
            if matches.is_empty() {
                frame.render_widget(Paragraph::new("No matching issues"), list);
            } else {
                let items = matches.iter().map(|&i| self.rank_label(i));
                frame.render_stateful_widget(
                    List::new(items).highlight_style(Style::new().reversed()),
                    list,
                    &mut ListState::default().with_selected(Some(d.index)),
                );
            }
            "↑↓ Select   Enter Review   Esc Cancel"
        };
        frame.render_widget(Paragraph::new(hint).yellow(), footer);
    }
}
