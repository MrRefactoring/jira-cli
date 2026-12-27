use super::{Action, clean};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, List, ListState},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Mine,
    Favorites,
    Queries,
    Filters,
    Projects,
    Boards,
}

#[derive(Clone)]
pub enum Target {
    Mine(bool),
    Query(String),
    Filter(String),
    Project(String),
    Board(super::BoardRequest),
    EnterId,
}

pub struct Entry(pub String, pub Target);

#[derive(Clone)]
pub struct NavRequest {
    pub section: Section,
    pub offset: i64,
    pub query: String,
}

pub struct NavPage {
    pub items: Vec<Entry>,
    pub next: Option<i64>,
}

struct Group {
    query: String,
    next: Option<i64>,
    section: Section,
    title: &'static str,
    entries: Option<Vec<Entry>>,
    expanded: bool,
}

impl Group {
    fn request(&self, offset: i64) -> Action {
        Action::Load(NavRequest {
            section: self.section,
            offset,
            query: self.query.clone(),
        })
    }

    fn len(&self) -> usize {
        1 + if self.expanded {
            self.entries.as_ref().map_or(0, Vec::len)
        } else {
            0
        }
    }
}

pub(super) struct Sidebar {
    groups: Vec<Group>,
    state: ListState,
    pub focused: bool,
    pub hidden: bool,
    input: Option<String>,
    search: Option<String>,
    pub loading: bool,
    error: Option<&'static str>,
}

impl Default for Sidebar {
    fn default() -> Self {
        use Section::*;
        let groups = [
            (Mine, "My issues"),
            (Favorites, "Favorites"),
            (Queries, "Saved queries"),
            (Filters, "Jira filters"),
            (Projects, "Projects"),
            (Boards, "Boards"),
        ]
        .into_iter()
        .map(|(section, title)| Group {
            section,
            title,
            query: String::new(),
            next: None,
            entries: None,
            expanded: false,
        })
        .collect();
        Self {
            groups,
            state: ListState::default().with_selected(Some(0)),
            focused: false,
            hidden: false,
            input: None,
            search: None,
            loading: false,
            error: None,
        }
    }
}

impl Sidebar {
    pub fn draw(&mut self, frame: &mut Frame, body: Rect, detail: bool) -> Rect {
        if !self.focused && (self.hidden || detail || body.width < 104) {
            return body;
        }
        let [panel, content] = if body.width < 75 {
            [body, Rect::default()]
        } else {
            Layout::horizontal([Constraint::Length(26), Constraint::Min(1)]).areas(body)
        };
        let mut lines = Vec::new();
        for group in &self.groups {
            let arrow = if group.expanded { "▾" } else { "▸" };
            let empty = if group.expanded && group.len() == 1 {
                " (empty)"
            } else {
                ""
            };
            let suffix = if group.query.is_empty() {
                String::new()
            } else {
                format!(" /{}", clean(&group.query))
            };
            lines.push(Line::from(
                format!("{arrow} {}{suffix}{empty}", group.title).bold(),
            ));
            if group.expanded
                && let Some(entries) = &group.entries
            {
                for Entry(name, _) in entries {
                    lines.push(Line::from(format!("  {}", clean(name))));
                }
            }
        }
        let style = if self.focused {
            Style::new().cyan().reversed()
        } else {
            Style::new().dim()
        };
        frame.render_stateful_widget(
            List::new(lines)
                .block(Block::bordered().title(" Navigate "))
                .highlight_style(style),
            panel,
            &mut self.state,
        );
        content
    }

    pub fn hint(&self) -> String {
        if let Some(query) = &self.search {
            return format!(" Search: {}▏  Enter Apply  Esc Cancel", clean(query));
        }
        if self.loading {
            return " Loading…  Esc Cancel  / Search".into();
        }
        if let Some(id) = &self.input {
            return format!(" Filter ID: {id}▏  Enter Open  Esc Cancel");
        }
        self.error
            .unwrap_or(" ↑↓ Move  Enter Open  / Search  ← Collapse  r Reload  Tab Issues  q Quit")
            .into()
    }

    pub fn loaded(&mut self, request: NavRequest, page: Option<NavPage>) {
        self.loading = false;
        let Some(page) = page else {
            self.error = Some(" Could not load section. Press r to retry.");
            return;
        };
        if let Some(group) = self
            .groups
            .iter_mut()
            .find(|g| g.section == request.section)
        {
            if request.offset == 0 {
                group.entries = Some(page.items);
                group.query = request.query;
            } else if let Some(entries) = &mut group.entries {
                entries.extend(page.items);
            }
            group.next = page.next;
            group.expanded = true;
        }
    }

    pub fn favorite_changed(&mut self, id: i64, name: &str, add: bool) {
        let mut start = 0;
        for group in &mut self.groups {
            if group.section != Section::Favorites {
                start += group.len();
                continue;
            }
            let Some(entries) = &mut group.entries else {
                return;
            };
            let id = id.to_string();
            let found = entries
                .iter()
                .position(|Entry(_, target)| matches!(target, Target::Filter(key) if *key == id));
            let label = format!("{id} {name}");
            let pos = self.state.selected().unwrap_or_default();
            if let Some(index) = found {
                if !add {
                    entries.remove(index);
                    if group.expanded && pos > start + index {
                        self.state.select(Some(pos - 1));
                    }
                }
            } else if add && label.to_lowercase().contains(&group.query.to_lowercase()) {
                if group.expanded && pos > start + entries.len() {
                    self.state.select(Some(pos + 1));
                }
                entries.push(Entry(label, Target::Filter(id)));
            }
            return;
        }
    }

    pub fn failed(&mut self) {
        self.error = Some(" Could not open selection. Previous results retained.");
    }

    pub fn key(&mut self, code: KeyCode) -> Action {
        use KeyCode::*;
        self.error = None;
        if self.loading {
            if matches!(code, Down | Char('j') | Char('r')) {
                return Action::Stay;
            }
            self.loading = false;
            if code == Esc {
                return Action::Stay;
            }
        }
        if let Some(id) = &mut self.input {
            match code {
                Char(c) if c.is_ascii_digit() && id.len() < 19 => id.push(c),
                Backspace => {
                    id.pop();
                }
                Enter if id.parse::<i64>().is_ok_and(|n| n > 0) => {
                    let target = Target::Filter(std::mem::take(id));
                    self.input = None;
                    return Action::Open(target);
                }
                Esc => self.input = None,
                _ => {}
            }
            return Action::Stay;
        }
        let pos = self.state.selected().unwrap_or_default();
        let last = self.groups.iter().map(Group::len).sum::<usize>() - 1;
        let mut start = 0;
        for g in &mut self.groups {
            if pos >= start + g.len() {
                start += g.len();
                continue;
            }
            if let Some(query) = &mut self.search {
                match code {
                    Char(c) if !c.is_control() => query.push(c),
                    Backspace => {
                        query.pop();
                    }
                    Esc => self.search = None,
                    Enter => {
                        let query = query.trim().to_owned();
                        self.search = None;
                        self.state.select(Some(start));
                        return Action::Load(NavRequest {
                            section: g.section,
                            offset: 0,
                            query,
                        });
                    }
                    _ => {}
                }
                return Action::Stay;
            }
            match code {
                Char('/') => self.search = Some(String::new()),
                Char('q') => return Action::Quit,
                Esc | Tab | BackTab => self.focused = false,
                Char('[') => {
                    self.hidden = true;
                    self.focused = false;
                }
                Up | Char('k') => self.state.select(Some(pos.saturating_sub(1))),
                Down | Char('j') => {
                    let end = start + g.len() - 1;
                    if g.expanded
                        && pos + 1 >= end
                        && let Some(offset) = g.next
                    {
                        self.state.select(Some(end));
                        return g.request(offset);
                    }
                    self.state.select(Some((pos + 1).min(last)));
                }
                Home | Char('g') => self.state.select(Some(0)),
                End | Char('G') => self.state.select(Some(last)),
                Left | Char('h') => {
                    if pos == start {
                        g.expanded = false;
                    }
                    self.state.select(Some(start));
                }
                Char('r') => {
                    self.state.select(Some(start));
                    return g.request(0);
                }
                Enter | Right | Char('l') if pos == start => {
                    if g.entries.is_none() {
                        return g.request(0);
                    }
                    g.expanded = code != Enter || !g.expanded;
                }
                Enter | Right | Char('l') => {
                    if let Some(Entry(_, target)) =
                        g.entries.as_ref().and_then(|v| v.get(pos - start - 1))
                    {
                        if matches!(target, Target::EnterId) {
                            self.input = Some(String::new());
                        } else {
                            return Action::Open(target.clone());
                        }
                    }
                }
                _ => {}
            }
            break;
        }
        Action::Stay
    }
}
