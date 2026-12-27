use super::{Action, Browser, clean};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};

pub enum CreateRequest {
    Open {
        project: Option<String>,
        board: Option<i64>,
        sprint: Option<i64>,
    },
    Continue(CreatePage),
    Restore(CreatePage),
}

pub enum CreateReply {
    Conflicts(Vec<super::Conflict>),
    Page(CreatePage),
    Created(String),
    Updated,
    Error(String, bool),
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CreateField {
    pub meta: serde_json::Value,
    pub initial: String,
    pub key: String,
    pub name: String,
    pub value: String,
    pub required: bool,
    pub extra: bool,
    pub multiline: bool,
    pub hint: String,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CreatePage {
    pub edit: Option<(String, String, serde_json::Value)>,
    pub project: String,
    pub kind: Option<String>,
    pub sprint: Option<i64>,
    pub fields: Vec<CreateField>,
    pub note: String,
}

pub(super) struct Dialog {
    page: CreatePage,
    index: usize,
    cursor: usize,
    expanded: bool,
    preview: super::markdown::Preview,
    error: String,
    pub(super) blocked: bool,
}

impl Browser {
    pub(super) fn begin_create(&mut self) -> Action {
        if self.read_only {
            self.feedback = Some(" Read-only profile.");
            return Action::Stay;
        }
        let sprint = self.board.as_ref().and_then(|b| {
            if !b.scrum || !b.tab.issues() {
                return None;
            }
            b.request
                .sprint_issues
                .or(b.request.sprint)
                .or(match b.sprints.as_slice() {
                    [id] => Some(*id),
                    _ => None,
                })
        });
        Action::Create(Box::new(CreateRequest::Open {
            project: self.project.clone(),
            board: self.board.as_ref().map(|b| b.request.id),
            sprint,
        }))
    }
}

impl Dialog {
    pub fn new(page: CreatePage) -> Self {
        let cursor = page.fields[0].value.len();
        Self {
            page,
            index: 0,
            cursor,
            expanded: false,
            preview: Default::default(),
            error: String::new(),
            blocked: false,
        }
    }
    pub fn snapshot(&self) -> CreatePage {
        if self.setup() {
            return self.page.clone();
        }
        let p = &self.page;
        let fields = p
            .fields
            .iter()
            .map(|f| CreateField {
                key: f.key.clone(),
                name: f.name.clone(),
                value: f.value.clone(),
                initial: f.initial.clone(),
                required: f.required,
                extra: f.extra,
                multiline: f.multiline,
                meta: serde_json::json!({"schema":f.meta["schema"]}),
                hint: String::new(),
            })
            .collect();
        CreatePage {
            edit: p.edit.clone(),
            project: p.project.clone(),
            kind: p.kind.clone(),
            sprint: p.sprint,
            fields,
            note: p.note.clone(),
        }
    }
    pub fn resolve(&mut self, conflict: super::Conflict, remote: bool) {
        let index = self
            .page
            .fields
            .iter()
            .position(|f| f.key == conflict.key)
            .unwrap();
        self.page.edit.as_mut().unwrap().2[&conflict.key] = conflict.current;
        let f = &mut self.page.fields[index];
        f.initial = conflict.remote;
        if remote {
            f.value = f.initial.clone();
        }
        self.focus(index);
        self.error = "Review choices. Ctrl+S checks Jira again.".into();
    }
    pub fn fail(&mut self, message: String, blocked: bool) {
        self.error = message;
        self.blocked = blocked;
    }

    fn is_markdown(&self) -> bool {
        !self.setup() && self.page.fields[self.index].multiline
    }
    pub fn markdown(&mut self) -> Option<super::markdown::Draft<'_>> {
        if self.blocked || !self.is_markdown() {
            return None;
        }
        Some(super::markdown::Draft {
            text: &mut self.page.fields[self.index].value,
            cursor: &mut self.cursor,
            preview: &mut self.preview,
        })
    }
    pub fn typed_input(&self) -> Option<(super::field_kind::FieldKind, &str)> {
        let f = self.page.fields.get(self.index)?;
        (!self.blocked && !super::selectable(&f.key, &f.meta)).then(|| {
            (
                super::field_kind::FieldKind::schema(&f.meta["schema"]),
                f.value.as_str(),
            )
        })
    }

    pub fn picker(&self, board: Option<i64>, dc: bool) -> Option<super::picker::Picker> {
        if self.blocked {
            return None;
        }
        let f = &self.page.fields[self.index];
        let project = if self.setup() {
            self.page.fields[0].value.trim()
        } else {
            &self.page.project
        };
        super::picker::Picker::new(&f.key, &f.meta, &f.value, project, board, dc)
    }
    pub fn pick(&mut self, value: String) {
        self.cursor = value.len();
        self.page.fields[self.index].value = value;
        self.error.clear();
    }
    fn setup(&self) -> bool {
        self.page.kind.is_none() && self.page.edit.is_none()
    }
    fn count(&self) -> usize {
        self.page
            .fields
            .iter()
            .take_while(|f| self.expanded || !f.extra)
            .count()
    }

    fn focus(&mut self, index: usize) {
        self.preview = Default::default();
        self.index = index;
        self.cursor = self.page.fields[index].value.len();
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        if self.blocked {
            return Action::Stay;
        }
        self.error.clear();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let setup = self.setup();
        if (ctrl && key.code == Char('s'))
            || (setup && key.code == Enter && !self.page.fields[self.index].multiline)
        {
            if let Some(i) = self.page.fields.iter().position(|f| {
                f.required
                    && f.value.trim().is_empty()
                    && (self.page.edit.is_none() || f.initial != f.value)
            }) {
                self.focus(i);
                self.error = format!("Enter {}.", self.page.fields[i].name);
                return Action::Stay;
            }
            return Action::Create(Box::new(CreateRequest::Continue(self.page.clone())));
        }
        let count = self.count();
        match key.code {
            F(2) if !setup && self.page.edit.is_none() => {
                self.expanded = !self.expanded;
                if self.index >= self.count() {
                    self.focus(0);
                }
            }
            Tab | Down => self.focus((self.index + 1) % count),
            BackTab | Up => self.focus((self.index + count - 1) % count),
            Enter if !self.page.fields[self.index].multiline => {
                self.focus((self.index + 1) % count)
            }
            _ => {
                let field = &mut self.page.fields[self.index];
                super::issue_actions::edit_value(
                    &mut field.value,
                    &mut self.cursor,
                    key,
                    field.multiline,
                );
            }
        }
        Action::Stay
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let md = self.is_markdown();
        let w = area.width.min(if md { 154 } else { 86 });
        let h = area.height.min(if md { 32 } else { 23 });
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let title = if let Some((key, _, _)) = &self.page.edit {
            format!(" Edit fields · {} ", clean(key))
        } else if let Some(kind) = &self.page.kind {
            format!(
                " Create issue · {} · type {} ",
                clean(&self.page.project),
                clean(kind)
            )
        } else {
            " Create issue · Setup ".into()
        };
        let block = Block::bordered().title(title);
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [list, input, hint, message, footer] = Layout::vertical([
            if md {
                Constraint::Length(3)
            } else {
                Constraint::Fill(1)
            },
            if md {
                Constraint::Fill(1)
            } else {
                Constraint::Length(4)
            },
            Constraint::Length(if md { 1 } else { 3 }),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .areas(inner);
        let rows = self.page.fields.iter().take(self.count()).map(|f| {
            let mark = if f.required { "*" } else { " " };
            format!("{mark} {:<19} {}", clean(&f.name), clean(&f.value))
        });
        frame.render_stateful_widget(
            List::new(rows).highlight_style(Style::new().reversed()),
            list,
            &mut ListState::default().with_selected(Some(self.index)),
        );
        let field = &self.page.fields[self.index];
        if md {
            self.preview.draw(frame, input, &field.value, self.cursor)
        } else {
            super::markdown::input(frame, input, &field.value, self.cursor)
        }
        frame.render_widget(
            Paragraph::new(
                if super::selectable(&field.key, &field.meta)
                    || matches!(field.key.as_str(), "project" | "kind")
                {
                    format!("Ctrl+Space Find · {}", clean(&field.hint))
                } else if let Some(hint) = self.typed_input().and_then(|(kind, _)| kind.hint()) {
                    format!("{hint} · {}", clean(&field.hint))
                } else {
                    clean(&field.hint)
                },
            )
            .wrap(Wrap { trim: false }),
            hint,
        );
        let status = if self.error.is_empty() {
            clean(&self.page.note).yellow()
        } else {
            clean(&self.error).red()
        };
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: false }), message);
        let help = if self.blocked {
            "Esc Close"
        } else if md {
            self.preview.hint()
        } else if self.page.edit.is_some() {
            "Ctrl+S Save   Tab Next   Ctrl+U Clear   Esc Cancel"
        } else if self.setup() {
            "Ctrl+S Load fields   Tab Next   Ctrl+U Clear   Esc Cancel"
        } else if self.expanded {
            "Ctrl+S Create   F2 Collapse   Tab Next   Esc Cancel"
        } else {
            "Ctrl+S Create   F2 More fields   Tab Next   Esc Cancel"
        };
        frame.render_widget(Paragraph::new(help).bold(), footer);
    }
}
