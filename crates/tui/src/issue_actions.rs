use super::{Action, BoardTab, Browser, clean, label};
use super::{Lookup, Response, Suggestion};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub enum IssueAction {
    View,
    Edit,
    Fields,
    Move,
    Before,
    After,
    ToSprint(i64),
    ToBacklog,
    Assign,
    Comment,
    CopyKey,
    CopyLink,
    Open,
}
use IssueAction::*;

impl IssueAction {
    fn title(self) -> &'static str {
        match self {
            View => "View issue",
            Edit => "Edit issue",
            Fields => "Edit fields",
            Move => "Move / transition",
            Before => "Move before",
            After => "Move after",
            ToSprint(_) => "Move to sprint",
            ToBacklog => "Move to backlog",
            Assign => "Assign issue",
            Comment => "Add comment",
            CopyKey => "Copy key",
            CopyLink => "Copy link",
            Open => "Open in browser",
        }
    }

    pub fn writes(self) -> bool {
        matches!(
            self,
            Edit | Fields | Move | Before | After | ToSprint(_) | ToBacklog | Assign | Comment
        )
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct IssueForm {
    pub original: Value,
    pub fields: Vec<super::CreateField>,
    pub text: String,
    pub description: String,
    pub unassign: bool,
}

#[derive(Clone)]
pub struct IssueRequest {
    pub action: IssueAction,
    pub key: String,
    pub id: String,
    pub form: Option<IssueForm>,
    pub transfer: Option<super::SprintTransfer>,
}

pub enum IssueReply {
    Conflicts(Vec<super::Conflict>),
    Fields(super::CreatePage),
    Destinations(Vec<super::SprintRef>, Vec<super::SprintRef>),
    Message(&'static str),
    Form(IssueForm),
    Transitions(String, Vec<Value>),
    Saved,
    Blocked(&'static str),
}

#[derive(Default)]
struct Assignees {
    pending: bool,
    users: Vec<Suggestion>,
    selected: usize,
    notice: Option<&'static str>,
}

pub(super) struct Menu {
    assignees: Assignees,
    commands: Vec<IssueAction>,
    query: Option<String>,
    index: usize,
    offset: usize,
    rect: Rect,
    pub(super) request: IssueRequest,
    description: bool,
    preview: super::markdown::Preview,
    cursor: usize,
    error: Option<&'static str>,
    pub(super) blocked: bool,
}

impl Browser {
    pub(super) fn actions_for_row(&mut self, palette: bool) {
        self.drag = None;
        if self
            .board
            .as_ref()
            .is_some_and(|b| b.tab == BoardTab::Sprints)
        {
            self.actions(palette);
            return;
        }
        let Some(row) = self.selected() else {
            return;
        };
        let key = label(row, "key");
        if key.is_empty() {
            return;
        }
        let id = label(row, "id");
        let mut commands = vec![View, Edit, Move];
        if self.rank_view() {
            commands.extend([Before, After]);
        }
        if let Some(board) = &self.board
            && board.scrum
        {
            commands.extend([ToSprint(board.request.id), ToBacklog]);
        }
        commands.extend([Assign, Comment, CopyKey, CopyLink, Open, Fields]);
        commands.retain(|a| !self.read_only || !a.writes());
        self.issue_menu = Some(Menu::new(key, id, commands, palette));
    }
}
impl Menu {
    fn new(key: String, id: String, commands: Vec<IssueAction>, palette: bool) -> Self {
        Self {
            assignees: Assignees::default(),
            commands,
            query: palette.then(String::new),
            index: 0,
            offset: 0,
            rect: Rect::default(),
            request: IssueRequest {
                key,
                id,
                action: View,
                form: None,
                transfer: None,
            },
            description: false,
            preview: Default::default(),
            cursor: 0,
            error: None,
            blocked: false,
        }
    }
    pub fn restored(key: String, id: String, comment: bool, form: IssueForm) -> Self {
        let mut menu = Self::new(key, id, vec![], false);
        menu.request.action = if comment { Comment } else { Edit };
        menu.start(form);
        menu
    }
}
impl Browser {
    pub(super) fn issue_key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        if key.code == Esc {
            self.issue_menu = None;
            return Action::Stay;
        }
        let menu = self.issue_menu.as_mut().unwrap();
        if menu.request.form.is_some() {
            return menu.edit(key);
        }
        match key.code {
            Enter => {
                let Some(command) = menu.choices().get(menu.index).copied() else {
                    return Action::Stay;
                };
                menu.request.action = command;
                if matches!(command, Before | After) {
                    self.issue_menu = None;
                    self.start_rank(command == Before, None);
                } else if command == View {
                    self.issue_menu = None;
                    self.detail = true;
                } else if command == Move
                    && self.board.as_ref().is_some_and(|b| {
                        !b.columns.is_empty() && b.card_statuses.contains_key(&menu.request.key)
                    })
                {
                    self.issue_menu = None;
                    return self.begin_move(Char('m'));
                } else {
                    return Action::Issue(Box::new(menu.request.clone()));
                }
            }
            Up => menu.index = menu.index.saturating_sub(1),
            Down => menu.index = (menu.index + 1).min(menu.choices().len().saturating_sub(1)),
            Char(c) if menu.query.is_some() && !c.is_control() => {
                menu.query.as_mut().unwrap().push(c);
                menu.index = 0;
            }
            Backspace => {
                if let Some(q) = &mut menu.query {
                    q.pop();
                    menu.index = 0;
                }
            }
            _ => {}
        }
        Action::Stay
    }

    pub(super) fn issue_click(&mut self, pos: Position) -> Action {
        let menu = self.issue_menu.as_mut().unwrap();
        if menu.request.form.is_some() && menu.request.action == Assign && menu.rect.contains(pos) {
            let i = menu.offset + usize::from(pos.y - menu.rect.y);
            if i < menu.assignees.users.len() {
                menu.assignees.selected = i;
                return menu.edit(KeyCode::Enter.into());
            }
        }
        if menu.request.form.is_none() && menu.rect.contains(pos) {
            let i = menu.offset + usize::from(pos.y - menu.rect.y);
            if i < menu.choices().len() {
                menu.index = i;
                return self.issue_key(KeyCode::Enter.into());
            }
        }
        Action::Stay
    }
}

impl Menu {
    pub(super) fn lookup(&self) -> Option<(Lookup, Duration)> {
        if self.blocked || !self.assignees.pending {
            return None;
        }
        let query = self.request.form.as_ref()?.text.trim().to_owned();
        Some((
            Lookup::Assignees {
                key: self.request.key.clone(),
                query,
            },
            Duration::from_millis(300),
        ))
    }

    pub(super) fn receive(&mut self, lookup: &Lookup, response: Option<Response>) {
        if !self.lookup().is_some_and(|(key, _)| &key == lookup) {
            return;
        }
        self.assignees.pending = false;
        self.assignees.notice = match response {
            Some(Response::Values(users)) if !users.is_empty() => {
                self.assignees.users = users;
                None
            }
            Some(Response::Values(_)) => {
                Some("No matching assignees. You can enter an identifier.")
            }
            _ => Some("Lookup failed. Enter an identifier or retry."),
        };
    }

    fn choices(&self) -> Vec<IssueAction> {
        let q = self.query.as_deref().unwrap_or("").to_lowercase();
        self.commands
            .iter()
            .copied()
            .filter(|c| c.title().to_lowercase().contains(&q))
            .collect()
    }

    pub(super) fn start(&mut self, form: IssueForm) {
        self.cursor = form.text.len();
        self.request.form = Some(form);
    }

    pub fn resolve(&mut self, conflict: super::Conflict, remote: bool) {
        let form = self.request.form.as_mut().unwrap();
        form.original[&conflict.key] = conflict.current;
        self.description = conflict.key == "description";
        let target = if self.description {
            &mut form.description
        } else {
            &mut form.text
        };
        if remote {
            *target = conflict.remote;
        }
        self.cursor = target.len();
        self.preview = Default::default();
        self.error = Some("Review choices. Ctrl+S checks Jira again.");
    }
    pub(super) fn fail(&mut self, message: &'static str, blocked: bool) {
        self.error = Some(message);
        self.blocked = blocked;
    }

    pub fn markdown(&mut self) -> Option<super::markdown::Draft<'_>> {
        if self.blocked || !(self.description || self.request.action == Comment) {
            return None;
        }
        let form = self.request.form.as_mut()?;
        Some(super::markdown::Draft {
            text: if self.description {
                &mut form.description
            } else {
                &mut form.text
            },
            cursor: &mut self.cursor,
            preview: &mut self.preview,
        })
    }
    fn edit(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        if self.blocked {
            return Action::Stay;
        }
        self.error = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == Char('s') {
            return Action::Issue(Box::new(self.request.clone()));
        }
        let form = self.request.form.as_mut().unwrap();
        if self.request.action == Assign {
            let picker = &mut self.assignees;
            match key.code {
                Up => {
                    picker.selected = picker.selected.saturating_sub(1);
                    return Action::Stay;
                }
                Down => {
                    picker.selected =
                        (picker.selected + 1).min(picker.users.len().saturating_sub(1));
                    return Action::Stay;
                }
                F(2) | F(3) | Enter | Tab => {
                    form.text = match key.code {
                        F(2) => "@me".into(),
                        F(3) => String::new(),
                        _ => match picker.users.get(picker.selected) {
                            Some(user) => user.value.clone(),
                            None => return Action::Stay,
                        },
                    };
                    form.unassign = key.code == F(3);
                    self.cursor = form.text.len();
                    *picker = Assignees::default();
                    return Action::Stay;
                }
                _ => {}
            }
        }
        if matches!(key.code, Tab | BackTab) && self.request.action == Edit {
            self.preview = Default::default();
            self.description = !self.description;
            self.cursor = if self.description {
                form.description.len()
            } else {
                form.text.len()
            };
            return Action::Stay;
        }
        let text = if self.description {
            &mut form.description
        } else {
            &mut form.text
        };
        edit_value(
            text,
            &mut self.cursor,
            key,
            self.description || self.request.action == Comment,
        );
        if self.request.action == Assign && matches!(key.code, Char(_) | Delete | Backspace) {
            form.unassign = false;
            let query = text.trim();
            self.assignees = Assignees {
                pending: query.chars().count() >= 2 && !"@me".starts_with(query),
                ..Default::default()
            };
        }
        Action::Stay
    }

    pub(super) fn draw(&mut self, frame: &mut Frame, dc: bool) {
        let area = frame.area();
        let form = self.request.form.as_ref();
        let md = form.is_some() && (self.description || self.request.action == Comment);
        let w = area.width.min(if md {
            154
        } else if form.is_some() {
            80
        } else {
            48
        });
        let h = area.height.min(if md {
            32
        } else if form.is_some() {
            18
        } else {
            self.commands.len() as u16 + 4 + u16::from(self.query.is_some())
        });
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let title = if form.is_some() {
            self.request.action.title()
        } else if self.query.is_some() {
            "Commands"
        } else {
            "Issue actions"
        };
        let block = Block::bordered().title(format!(" {title} · {} ", self.request.key));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [body, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        let hint = if let Some(form) = form
            && self.request.action == Assign
        {
            let picker = &self.assignees;
            let [header, input, quick, list, message] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(2),
            ])
            .areas(body);
            let current = &form.original["assignee"];
            let id = if dc { "name" } else { "accountId" };
            let name = current["displayName"]
                .as_str()
                .or_else(|| current[id].as_str())
                .unwrap_or("Unassigned");
            let field = if dc { "username" } else { "account ID" };
            frame.render_widget(
                Paragraph::new(format!(
                    "Current: {} · Search or enter {field}",
                    clean(name)
                ))
                .cyan(),
                header,
            );
            let mut text = form.text.clone();
            text.insert(self.cursor, '▏');
            frame.render_widget(
                Paragraph::new(if form.unassign {
                    "Unassign on save".into()
                } else {
                    text
                })
                .bold(),
                input,
            );
            frame.render_widget(
                Paragraph::new("F2 Assign to me   F3 Unassign   Ctrl+U Clear").yellow(),
                quick,
            );
            let mut state = ListState::default().with_selected(Some(picker.selected));
            frame.render_stateful_widget(
                List::new(
                    picker
                        .users
                        .iter()
                        .map(|user| user.line(usize::from(list.width))),
                )
                .highlight_style(Style::new().reversed()),
                list,
                &mut state,
            );
            self.rect = list;
            self.offset = state.offset();
            let status = if picker.pending {
                Some("Searching…")
            } else {
                picker.notice
            };
            frame.render_widget(
                Paragraph::new(self.error.or(status).unwrap_or("")).wrap(Wrap { trim: false }),
                message,
            );
            if self.blocked {
                "Esc Close"
            } else {
                "↑↓ Select   Enter/Tab Choose   Ctrl+S Save   Esc Cancel"
            }
        } else if let Some(form) = form {
            let heading = match self.request.action {
                Edit if !self.description => "Summary · Tab for description",
                Edit => "Description (Markdown) · Tab for summary",
                _ => "Comment (Markdown)",
            };
            let text = if self.description {
                &form.description
            } else {
                &form.text
            };
            let [header, content, error] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(2),
            ])
            .areas(body);
            frame.render_widget(Paragraph::new(heading).cyan(), header);
            if md {
                self.preview.draw(frame, content, text, self.cursor)
            } else {
                super::markdown::input(frame, content, text, self.cursor)
            }
            frame.render_widget(
                Paragraph::new(self.error.unwrap_or(""))
                    .red()
                    .wrap(Wrap { trim: false }),
                error,
            );
            if self.blocked {
                "Esc Close"
            } else if md {
                self.preview.hint()
            } else {
                "Ctrl+S Save   Ctrl+U Clear   Esc Cancel"
            }
        } else {
            let [search, list] = Layout::vertical([
                Constraint::Length(u16::from(self.query.is_some())),
                Constraint::Fill(1),
            ])
            .areas(body);
            if let Some(q) = &self.query {
                frame.render_widget(Paragraph::new(format!("Search: {q}▏")), search);
            }
            self.rect = list;
            let choices = self.choices();
            let mut state = ListState::default().with_selected(Some(self.index));
            if choices.is_empty() {
                frame.render_widget(Paragraph::new("No matching commands"), list);
            } else {
                frame.render_stateful_widget(
                    List::new(choices.into_iter().map(IssueAction::title))
                        .highlight_style(Style::new().reversed()),
                    list,
                    &mut state,
                );
            }
            self.offset = state.offset();
            self.error.unwrap_or("↑↓ Select   Enter Apply   Esc Back")
        };
        frame.render_widget(Paragraph::new(hint).yellow(), footer);
    }
}

pub(super) fn edit_value(text: &mut String, cursor: &mut usize, key: KeyEvent, multiline: bool) {
    use KeyCode::*;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let at = *cursor;
    let previous = || text[..at].char_indices().next_back().map_or(0, |(i, _)| i);
    match key.code {
        Char('u') if ctrl => {
            text.clear();
            *cursor = 0;
        }
        Char(c) if !ctrl && !c.is_control() => {
            text.insert(at, c);
            *cursor += c.len_utf8();
        }
        Enter if multiline => {
            text.insert(at, '\n');
            *cursor += 1;
        }
        Left => *cursor = previous(),
        Right => *cursor += text[at..].chars().next().map_or(0, char::len_utf8),
        Home => *cursor = 0,
        End => *cursor = text.len(),
        Backspace if at > 0 => {
            *cursor = previous();
            text.remove(*cursor);
        }
        Delete if at < text.len() => {
            text.remove(at);
        }
        _ => {}
    }
}
