use super::{
    Action, Browser, KeyCode, KeyEvent, filters::Builder, issue_actions::edit_value, markdown,
};
use ratatui::{
    prelude::*,
    widgets::{Block, Paragraph, Wrap},
};

mod search;
use search::Search;

#[derive(Clone)]
pub struct FilterInfo {
    pub id: i64,
    pub name: String,
    pub owner: Option<String>,
    pub favorite: Option<bool>,
    pub writable: Option<bool>,
}

impl FilterInfo {
    fn details(&self) -> String {
        let access = match self.writable {
            Some(true) => "Can edit",
            Some(false) => "View only",
            None => "Edit access unknown",
        };
        let owner = super::clean(self.owner.as_deref().unwrap_or("Unknown"));
        format!("{access}   Owner: {owner}")
    }

    fn label(&self) -> String {
        let star = if self.favorite == Some(true) {
            "★ "
        } else {
            ""
        };
        format!("{star}#{}  {}", self.id, super::clean(&self.name))
    }
}

#[derive(Clone)]
pub struct SavedFilter {
    pub info: FilterInfo,
    pub jql: String,
}

pub enum FilterReply {
    Opened(SavedFilter),
    Saved(SavedFilter),
    Favorite,
}

pub enum FilterRequest {
    Favorite(i64, bool),
    Open(i64),
    Create(String, String),
    Update(SavedFilter, String),
}

enum Step {
    Menu,
    Search(Search),
    Id,
    Name,
    ConfirmNew,
    ConfirmUpdate,
}

#[derive(Default)]
pub(super) struct Session {
    current: Option<SavedFilter>,
    favorite: Option<(i64, bool)>,
    step: Option<Step>,
    text: String,
    cursor: usize,
    scroll: u16,
    message: Option<&'static str>,
}

impl Session {
    pub fn open(&self) -> bool {
        self.step.is_some()
    }

    pub fn show(&mut self) {
        self.scroll = 0;
        self.step = Some(Step::Menu);
        self.message = None;
    }

    fn target(&self) -> Option<&FilterInfo> {
        match &self.step {
            Some(Step::Search(search)) => search.selected(),
            Some(Step::Menu) => self.current.as_ref().map(|f| &f.info),
            _ => None,
        }
    }

    pub fn key(&mut self, key: KeyEvent, draft: &str, read_only: bool, dc: bool) -> Action {
        use KeyCode::*;
        self.message = None;
        if let Some((id, add)) = self.favorite {
            match key.code {
                Char('y') if !read_only && !dc => {
                    return Action::Filter(FilterRequest::Favorite(id, add));
                }
                Esc => self.favorite = None,
                _ => {}
            }
            return Action::Stay;
        }
        if key.code == F(8)
            && !read_only
            && !dc
            && let Some(filter) = self.target()
        {
            if let Some(starred) = filter.favorite {
                self.favorite = Some((filter.id, !starred));
            } else {
                self.message = Some("Favorite status unknown. Check the favorites list.");
            }
            return Action::Stay;
        }
        if let Some(Step::Search(search)) = &mut self.step {
            if key.code == Esc {
                self.show();
                return Action::Stay;
            }
            return search.key(key);
        }
        if key.code == Esc {
            self.step = None;
            return Action::Stay;
        }
        let Some(step) = &self.step else {
            return Action::Stay;
        };
        match (step, key.code) {
            (Step::Menu, Char('/' | 'f')) => {
                self.step = Some(Step::Search(Search::new(dc || key.code == Char('f'))));
            }
            (Step::Menu, Char('o')) => {
                self.step = Some(Step::Id);
                self.text = draft
                    .trim()
                    .trim_start_matches('(')
                    .trim_end_matches(')')
                    .split_once('=')
                    .filter(|(k, _)| k.trim().eq_ignore_ascii_case("filter"))
                    .and_then(|(_, v)| v.trim().parse::<i64>().ok())
                    .or_else(|| self.current.as_ref().map(|f| f.info.id))
                    .map(|id| id.to_string())
                    .unwrap_or_default();
                self.cursor = self.text.len();
            }
            (Step::Id, Enter) => {
                if let Ok(id) = self.text.trim().parse::<i64>()
                    && id > 0
                {
                    return Action::Filter(FilterRequest::Open(id));
                }
                self.message = Some("Enter a positive filter ID.");
            }
            (Step::Id | Step::Name, _) if key.code != Enter => {
                edit_value(&mut self.text, &mut self.cursor, key, false);
            }
            (Step::ConfirmNew | Step::ConfirmUpdate, Up | Down) => {
                self.scroll = if key.code == Up {
                    self.scroll.saturating_sub(1)
                } else {
                    self.scroll.saturating_add(1)
                };
            }
            _ if read_only => self.message = Some("Read-only profile."),
            _ if draft.trim().is_empty() => self.message = Some("Enter JQL before saving."),
            (Step::Menu, Char('n')) if self.current.is_none() => self.new_name(),
            (Step::Menu, Char('c')) if self.current.is_some() => self.new_name(),
            (Step::Name, Enter) if !self.text.trim().is_empty() => {
                self.step = Some(Step::ConfirmNew)
            }
            (Step::Name, Enter) => self.message = Some("Enter a filter name."),
            (Step::Menu, Char('u')) if self.current.is_some() => {
                if self.view_only() {
                    self.message = Some("View only. Save a copy instead.");
                } else if self.current.as_ref().is_some_and(|f| f.jql == draft) {
                    self.message = Some("No JQL changes.");
                } else {
                    self.step = Some(Step::ConfirmUpdate);
                }
            }
            (Step::ConfirmNew, Char('y')) => {
                return Action::Filter(FilterRequest::Create(
                    self.text.trim().to_owned(),
                    draft.into(),
                ));
            }
            (Step::ConfirmUpdate, Char('y')) => {
                if let Some(filter) = &self.current {
                    return Action::Filter(FilterRequest::Update(filter.clone(), draft.into()));
                }
            }
            _ => {}
        }
        Action::Stay
    }

    fn view_only(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|f| f.info.writable == Some(false))
    }

    pub fn request(&self) -> Option<(super::Lookup, std::time::Duration)> {
        if let Some(Step::Search(search)) = &self.step {
            return search.request();
        }
        None
    }

    pub fn receive(&mut self, response: Option<super::Response>) {
        if let Some(Step::Search(search)) = &mut self.step {
            search.receive(response);
        }
    }

    fn new_name(&mut self) {
        self.step = Some(Step::Name);
        self.text.clear();
        self.cursor = 0;
    }

    pub fn draw(&mut self, frame: &mut Frame, draft: &str, read_only: bool, dc: bool) {
        let Some(step) = &self.step else { return };
        let area = frame.area();
        let block = Block::bordered().title(" Saved filters ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let hint_text = if let Some((id, add)) = self.favorite {
            Some(format!(
                "{} #{}?  y Confirm   Esc Cancel",
                if add {
                    "Add to favorites"
                } else {
                    "Remove from favorites"
                },
                id
            ))
        } else {
            self.message.map(str::to_owned)
        };
        let star = !dc && !read_only && self.target().is_some_and(|f| f.favorite.is_some());
        if let Step::Search(search) = step {
            search.draw(frame, inner, read_only, star, hint_text.as_deref());
            return;
        }
        let [title, prompt, input, query, message, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .areas(inner);
        if let Some(f) = &self.current {
            frame.render_widget(
                Paragraph::new(format!("{}   {}", f.info.label(), f.info.details())).cyan(),
                title,
            );
        }
        let hint = match step {
            Step::Search(_) => return,
            Step::Menu if read_only => "o Open by ID   Read-only profile",
            Step::Menu if self.view_only() => "o Open by ID   c Save a copy",
            Step::Menu if self.current.is_some() => "o Open by ID   u Update JQL   c Save a copy",
            Step::Menu => "o Open by ID   n Create filter",
            Step::Id => "Filter ID   Enter replaces the editor contents with the saved JQL",
            Step::Name => "New filter name   Enter to review",
            Step::ConfirmNew => "Create this filter? Jira default sharing applies.",
            Step::ConfirmUpdate => "Replace the saved JQL? This affects everyone using the filter.",
        };
        frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), prompt);
        match step {
            Step::Menu => {
                let shortcuts = if dc {
                    "/ Search favorites   f Favorites"
                } else {
                    "/ Search by name   f Favorites"
                };
                frame.render_widget(Paragraph::new(shortcuts).yellow(), input);
            }
            Step::Id | Step::Name => markdown::input(frame, input, &self.text, self.cursor),
            Step::ConfirmNew => frame.render_widget(
                Paragraph::new(self.text.trim())
                    .cyan()
                    .wrap(Wrap { trim: false }),
                input,
            ),
            _ => {}
        }
        let preview = Paragraph::new(super::clean(draft)).wrap(Wrap { trim: false });
        let max = preview
            .line_count(query.width)
            .saturating_sub(usize::from(query.height));
        self.scroll = self.scroll.min(max.try_into().unwrap_or(u16::MAX));
        frame.render_widget(preview.scroll((self.scroll, 0)), query);
        frame.render_widget(
            Paragraph::new(hint_text.unwrap_or_default())
                .yellow()
                .wrap(Wrap { trim: false }),
            message,
        );
        let keys = match step {
            Step::ConfirmNew | Step::ConfirmUpdate => "y Confirm   Esc Cancel   ↑↓ Scroll JQL",
            _ if star => "Esc Return to JQL   F8 Toggle favorite",
            _ => "Esc Return to JQL",
        };
        frame.render_widget(Paragraph::new(keys).reversed(), footer);
    }
}

impl Browser {
    pub(super) fn filter_result(&mut self, result: std::result::Result<FilterReply, &'static str>) {
        let (mut filter, loading) = match result {
            Err(message) => {
                if self.saved.favorite.take().is_none() {
                    self.saved.show();
                }
                self.saved.message = Some(message);
                return;
            }
            Ok(FilterReply::Favorite) => {
                let Some((id, add)) = self.saved.favorite.take() else {
                    return;
                };
                if let Some(f) = self.saved.target() {
                    self.sidebar.favorite_changed(id, &f.name, add);
                }
                if let Some(f) = &mut self.saved.current
                    && f.info.id == id
                {
                    f.info.favorite = Some(add);
                }
                if let Some(Step::Search(search)) = &mut self.saved.step {
                    search.favorite_changed(id, add);
                }
                self.saved.message = Some(if add {
                    "Added to favorites."
                } else {
                    "Removed from favorites."
                });
                return;
            }
            Ok(FilterReply::Opened(filter)) => (filter, true),
            Ok(FilterReply::Saved(filter)) => (filter, false),
        };
        let selected = match &self.saved.step {
            Some(Step::Search(search)) => search.selected(),
            Some(Step::ConfirmUpdate) => self.saved.current.as_ref().map(|f| &f.info),
            _ => None,
        };
        if let Some(info) = selected.filter(|i| i.id == filter.info.id) {
            filter.info.owner = filter.info.owner.or_else(|| info.owner.clone());
            filter.info.writable = filter.info.writable.or(info.writable);
            filter.info.favorite = filter.info.favorite.or(info.favorite);
        }
        self.saved.show();
        if loading {
            self.draft.clone_from(&filter.jql);
            self.cursor = self.draft.len();
            if self.builder.is_some() {
                self.builder = Builder::parse(&self.draft);
            }
            self.hints.close();
            self.saved.step = None;
            self.feedback = Some(" Filter opened. F7 Saved filters.");
        } else {
            self.saved.message = Some("Filter saved. Esc to continue editing.");
        }
        self.saved.current = Some(filter);
    }
}
