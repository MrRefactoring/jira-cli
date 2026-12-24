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
    Board(i64),
    EnterId,
}

pub struct Entry(pub String, pub Target);

struct Group {
    section: Section,
    title: &'static str,
    entries: Option<Vec<Entry>>,
    expanded: bool,
}

impl Group {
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
            lines.push(Line::from(format!("{arrow} {}{empty}", group.title).bold()));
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
        if let Some(id) = &self.input {
            return format!(" Filter ID: {id}▏  Enter Open  Esc Cancel");
        }
        self.error
            .unwrap_or(
                " ↑↓ Move  Enter Open/toggle  ← Collapse  r Reload  Tab Issues  [ Hide  q Quit",
            )
            .into()
    }

    pub fn loaded(&mut self, section: Section, entries: Option<Vec<Entry>>) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.section == section) {
            if let Some(items) = entries {
                group.entries = Some(items);
                group.expanded = true;
            } else {
                self.error = Some(" Could not load section. Press r to retry.");
            }
        }
    }

    pub fn failed(&mut self) {
        self.error = Some(" Could not open selection. Previous results retained.");
    }

    pub fn key(&mut self, code: KeyCode) -> Action {
        use KeyCode::*;
        self.error = None;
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
            match code {
                Char('q') => return Action::Quit,
                Esc | Tab | BackTab => self.focused = false,
                Char('[') => {
                    self.hidden = true;
                    self.focused = false;
                }
                Up | Char('k') => self.state.select(Some(pos.saturating_sub(1))),
                Down | Char('j') => self.state.select(Some((pos + 1).min(last))),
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
                    return Action::Load(g.section);
                }
                Enter | Right | Char('l') if pos == start => {
                    if g.entries.is_none() {
                        return Action::Load(g.section);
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
