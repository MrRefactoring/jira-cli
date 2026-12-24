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
}

pub enum CreateReply {
    Page(CreatePage),
    Created(String),
    Error(String, bool),
}

#[derive(Clone, Default)]
pub struct CreateField {
    pub key: String,
    pub name: String,
    pub value: String,
    pub required: bool,
    pub extra: bool,
    pub multiline: bool,
    pub hint: String,
}

#[derive(Clone, Default)]
pub struct CreatePage {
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
    error: String,
    blocked: bool,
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
            error: String::new(),
            blocked: false,
        }
    }
    pub fn fail(&mut self, message: String, blocked: bool) {
        self.error = message;
        self.blocked = blocked;
    }

    fn count(&self) -> usize {
        self.page
            .fields
            .iter()
            .take_while(|f| self.expanded || !f.extra)
            .count()
    }

    fn focus(&mut self, index: usize) {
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
        let setup = self.page.kind.is_none();
        if (ctrl && key.code == Char('s'))
            || (setup && key.code == Enter && !self.page.fields[self.index].multiline)
        {
            if let Some(i) = self
                .page
                .fields
                .iter()
                .position(|f| f.required && f.value.trim().is_empty())
            {
                self.focus(i);
                self.error = format!("Enter {}.", self.page.fields[i].name);
                return Action::Stay;
            }
            return Action::Create(Box::new(CreateRequest::Continue(self.page.clone())));
        }
        let count = self.count();
        match key.code {
            F(2) if !setup => {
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

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let w = area.width.min(86);
        let h = area.height.min(23);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let title = if let Some(kind) = &self.page.kind {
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
            Constraint::Fill(1),
            Constraint::Length(4),
            Constraint::Length(3),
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
        let mut text = field.value.clone();
        text.insert(self.cursor, '▏');
        let width = usize::from(input.width.max(1));
        let cursor_line = text[..self.cursor]
            .split('\n')
            .map(|s| Line::from(s).width() / width + 1)
            .sum::<usize>();
        let lines = text
            .split('\n')
            .map(|s| Line::from(clean(s)))
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(lines)
                .cyan()
                .wrap(Wrap { trim: false })
                .scroll((cursor_line.saturating_sub(input.height.into()) as u16, 0)),
            input,
        );
        frame.render_widget(
            Paragraph::new(clean(&field.hint)).wrap(Wrap { trim: false }),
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
        } else if self.page.kind.is_none() {
            "Ctrl+S Load fields   Tab Next   Ctrl+U Clear   Esc Cancel"
        } else if self.expanded {
            "Ctrl+S Create   F2 Collapse   Tab Next   Esc Cancel"
        } else {
            "Ctrl+S Create   F2 More fields   Tab Next   Esc Cancel"
        };
        frame.render_widget(Paragraph::new(help).bold(), footer);
    }
}
