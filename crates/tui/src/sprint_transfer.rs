use super::{Action, IssueAction, IssueRequest, clean};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};

#[derive(Clone, PartialEq)]
pub struct SprintRef {
    pub id: i64,
    pub name: String,
    pub state: String,
}

impl SprintRef {
    fn title(&self) -> String {
        format!("#{} · {} · {}", self.id, self.state, clean(&self.name))
    }
}

#[derive(Clone)]
pub struct SprintTransfer {
    pub source: Vec<SprintRef>,
    pub target: Option<SprintRef>,
}

pub(super) struct Dialog {
    request: IssueRequest,
    source: Vec<SprintRef>,
    targets: Vec<Option<SprintRef>>,
    query: String,
    index: usize,
    offset: usize,
    list: Rect,
    pub error: Option<&'static str>,
}

fn title(sprint: Option<&SprintRef>) -> String {
    sprint.map_or_else(|| "Backlog".into(), SprintRef::title)
}

impl Dialog {
    pub fn new(request: IssueRequest, source: Vec<SprintRef>, targets: Vec<SprintRef>) -> Self {
        let direct = request.action == IssueAction::ToBacklog;
        let mut targets = targets.into_iter().map(Some).collect::<Vec<_>>();
        if !source.is_empty() {
            targets.push(None);
        }
        let mut dialog = Self {
            request,
            source,
            targets,
            query: String::new(),
            index: 0,
            offset: 0,
            list: Rect::default(),
            error: None,
        };
        if direct {
            dialog.choose();
        }
        dialog
    }

    fn matches(&self) -> Vec<&Option<SprintRef>> {
        let query = self.query.to_lowercase();
        self.targets
            .iter()
            .filter(|s| title(s.as_ref()).to_lowercase().contains(&query))
            .collect()
    }

    fn choose(&mut self) {
        if let Some(target) = self.matches().get(self.index) {
            self.request.transfer = Some(SprintTransfer {
                source: self.source.clone(),
                target: (**target).clone(),
            });
        }
    }

    pub fn click(&mut self, pos: Position) {
        if self.request.transfer.is_none() && self.list.contains(pos) {
            let i = self.offset + usize::from(pos.y - self.list.y);
            if i < self.matches().len() {
                self.index = i;
                self.choose();
            }
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        if self.request.transfer.is_some() {
            if self.error.is_none()
                && key.code == Char('s')
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                return Action::Issue(Box::new(self.request.clone()));
            }
            return Action::Stay;
        }
        match key.code {
            Up => self.index = self.index.saturating_sub(1),
            Down => self.index = (self.index + 1).min(self.matches().len().saturating_sub(1)),
            Enter => self.choose(),
            Backspace => {
                self.query.pop();
                self.index = 0;
            }
            Char(c) if !c.is_control() && !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.query.push(c);
                self.index = 0;
            }
            _ => {}
        }
        Action::Stay
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let w = area.width.min(78);
        let h = area.height.min(16);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let block = Block::bordered().title(format!(
            " {} · {} ",
            if self.request.action == IssueAction::ToBacklog {
                "Move to backlog"
            } else {
                "Move to sprint"
            },
            self.request.key
        ));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [body, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        let source = if self.source.is_empty() {
            "Backlog".into()
        } else {
            self.source
                .iter()
                .map(SprintRef::title)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let hint = if let Some(change) = &self.request.transfer {
            let mut lines = vec![
                Line::from(format!("From: {source}")),
                Line::from(format!("To: {}", title(change.target.as_ref()))).bold(),
            ];
            if change.target.is_none() {
                lines.push(
                    Line::from("This removes the issue from all active and future sprints.")
                        .yellow(),
                );
            }
            if let Some(error) = self.error {
                lines.insert(0, Line::from(error).red());
            }
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            if self.error.is_some() {
                "Esc Close"
            } else {
                "Ctrl+S Confirm move   Esc Cancel"
            }
        } else {
            let [from, find, list] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .areas(body);
            frame.render_widget(Paragraph::new(format!("From: {source}")).cyan(), from);
            frame.render_widget(
                Paragraph::new(format!("Find sprint: {}▏", self.query)),
                find,
            );
            self.list = list;
            let matches = self.matches();
            let mut state = ListState::default().with_selected(Some(self.index));
            if matches.is_empty() {
                frame.render_widget(Paragraph::new("No matching sprints"), list);
            } else {
                frame.render_stateful_widget(
                    List::new(matches.iter().map(|s| title(s.as_ref())))
                        .highlight_style(Style::new().reversed()),
                    list,
                    &mut state,
                );
            }
            self.offset = state.offset();
            "↑↓ Select   Enter Review   Esc Cancel"
        };
        frame.render_widget(Paragraph::new(hint).yellow(), footer);
    }
}
