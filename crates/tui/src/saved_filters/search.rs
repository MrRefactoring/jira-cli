use super::{Action, FilterInfo, FilterRequest, KeyCode, KeyEvent, edit_value, markdown};
use crate::{Lookup, Response};
use ratatui::{
    prelude::*,
    widgets::{List, ListState, Paragraph},
};
use std::time::Duration;

pub(super) struct Search {
    favorites: bool,
    query: String,
    cursor: usize,
    rows: Vec<FilterInfo>,
    visible: Vec<usize>,
    index: usize,
    loading: Option<i64>,
    next: Option<i64>,
    failed: bool,
}

impl Search {
    pub fn new(favorites: bool) -> Self {
        Self {
            favorites,
            query: String::new(),
            cursor: 0,
            rows: vec![],
            visible: vec![],
            index: 0,
            loading: Some(0),
            next: None,
            failed: false,
        }
    }

    pub fn selected(&self) -> Option<&FilterInfo> {
        self.visible.get(self.index).map(|&i| &self.rows[i])
    }

    pub fn favorite_changed(&mut self, id: i64, add: bool) {
        if self.favorites && !add {
            self.rows.retain(|f| f.id != id);
            self.select_rows();
            self.index = self.index.min(self.visible.len().saturating_sub(1));
        } else {
            for f in self.rows.iter_mut().filter(|f| f.id == id) {
                f.favorite = Some(add);
            }
        }
    }

    pub fn request(&self) -> Option<(Lookup, Duration)> {
        let offset = self.loading?;
        let query = if self.favorites {
            String::new()
        } else {
            self.query.trim().to_owned()
        };
        let delay = if offset == 0 && !self.favorites {
            Duration::from_millis(250)
        } else {
            Duration::ZERO
        };
        Some((
            Lookup::Filters {
                favorites: self.favorites,
                query,
                offset,
            },
            delay,
        ))
    }

    fn select_rows(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                (!self.favorites || f.name.to_lowercase().contains(&query)).then_some(i)
            })
            .collect();
    }

    pub fn receive(&mut self, response: Option<Response>) {
        let offset = self.loading.take();
        if let Some(Response::Filters(rows, next)) = response {
            self.rows.extend(rows);
            self.next = next;
            self.select_rows();
            self.index = self.index.min(self.visible.len().saturating_sub(1));
        } else {
            self.failed = true;
            self.next = offset;
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        match key.code {
            Enter => {
                if let Some(f) = self.selected() {
                    return Action::Filter(FilterRequest::Open(f.id));
                }
            }
            Up => self.index = self.index.saturating_sub(1),
            Down if self.index + 1 < self.visible.len() => self.index += 1,
            Down | F(5) if self.loading.is_none() && self.next.is_some() => {
                self.failed = false;
                self.loading = self.next.take();
                self.index = self.visible.len();
            }
            _ => {
                let before = self.query.clone();
                edit_value(&mut self.query, &mut self.cursor, key, false);
                if self.query != before {
                    self.index = 0;
                    if self.favorites {
                        self.select_rows();
                    } else {
                        self.rows.clear();
                        self.visible.clear();
                        self.loading = Some(0);
                        self.next = None;
                        self.failed = false;
                    }
                }
            }
        }
        Action::Stay
    }

    pub fn draw(
        &self,
        frame: &mut Frame,
        area: Rect,
        read_only: bool,
        star: bool,
        message: Option<&str>,
    ) {
        let [header, input, list, details, status, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = if self.favorites {
            "Favorites · filter by name"
        } else {
            "Search Jira filters by name"
        };
        frame.render_widget(Paragraph::new(title).cyan(), header);
        markdown::input(frame, input, &self.query, self.cursor);
        let rows = self.visible.iter().map(|&i| self.rows[i].label());
        let mut state = ListState::default().with_selected(self.selected().map(|_| self.index));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(Style::new().reversed())
                .highlight_symbol("› "),
            list,
            &mut state,
        );
        if let Some(f) = self.selected() {
            frame.render_widget(Paragraph::new(f.details()).cyan(), details);
        }
        let note = if self.failed {
            "Cannot load filters. F5 Retry"
        } else if self.loading.is_some() {
            "Loading filters…"
        } else if self.next.is_some() {
            "Down at end loads more filters"
        } else if self.visible.is_empty() {
            "No matching filters"
        } else if read_only {
            "Read-only profile"
        } else {
            ""
        };
        frame.render_widget(Paragraph::new(message.unwrap_or(note)).yellow(), status);
        frame.render_widget(
            Paragraph::new(if star {
                "↑↓ Select   Enter Replace draft   F8 Toggle favorite   Esc Back"
            } else {
                "↑↓ Select   Enter Replace draft   Esc Back"
            })
            .reversed(),
            footer,
        );
    }
}
