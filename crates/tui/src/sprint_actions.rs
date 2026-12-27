use super::{Action, BoardTab, Browser, KeyCode, KeyEvent, KeyModifiers, clean, label, sprints};
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, Paragraph, Wrap},
};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq)]
pub enum SprintAction {
    Open,
    Create,
    Edit,
    Start,
    Complete,
    Refresh,
}
use SprintAction::*;

impl SprintAction {
    fn title(self) -> &'static str {
        match self {
            Open => "Open issues",
            Create => "Create sprint",
            Edit => "Edit sprint",
            Start => "Start sprint",
            Complete => "Complete sprint",
            Refresh => "Refresh sprints",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct SprintTotals {
    pub completed: usize,
    pub incomplete: usize,
}

pub struct SprintChange {
    pub totals: Option<SprintTotals>,
    pub board: i64,
    pub action: SprintAction,
    pub original: Value,
    pub patch: Value,
}

pub enum SprintError {
    Rejected(&'static str),
    Conflict(String, Value),
    Uncertain,
}

const FIELDS: [(&str, &str); 4] = [
    ("name", "Name"),
    ("goal", "Goal"),
    ("startDate", "Start"),
    ("endDate", "End"),
];

pub(super) struct Dialog {
    board: i64,
    commands: Vec<SprintAction>,
    palette: bool,
    query: String,
    index: usize,
    original: Value,
    edit: Value,
    action: Option<SprintAction>,
    confirm: bool,
    pub(super) totals: Option<SprintTotals>,
    error: Option<SprintError>,
    rect: Rect,
}

impl Dialog {
    fn choices(&self) -> Vec<SprintAction> {
        let term = self.query.to_lowercase();
        self.commands
            .iter()
            .copied()
            .filter(|a| a.title().to_lowercase().contains(&term))
            .collect()
    }

    fn fields(&self) -> &'static [(&'static str, &'static str)] {
        match self.action {
            Some(Start) => &FIELDS[2..],
            Some(Edit) if self.original["state"] == "closed" => &FIELDS[..2],
            Some(Complete) => &[],
            _ => &FIELDS,
        }
    }

    fn change(&self) -> Action {
        let mut patch = json!({});
        for &(key, _) in self.fields() {
            if label(&self.edit, key) != label(&self.original, key) {
                patch[key] = self.edit[key].clone();
            }
        }
        Action::SaveSprint(Box::new(SprintChange {
            board: self.board,
            action: self.action.unwrap(),
            original: self.original.clone(),
            totals: self.totals,
            patch,
        }))
    }

    fn form_key(&mut self, key: KeyEvent) -> Option<Action> {
        use KeyCode::*;
        if key.code == Esc {
            return None;
        }
        if matches!(self.error, Some(SprintError::Uncertain)) {
            return Some(Action::Stay);
        }
        if let Some(SprintError::Conflict(field, current)) = &self.error {
            match key.code {
                Char('j') => self.edit[field] = current.clone(),
                Char('l') => {}
                _ => return Some(Action::Stay),
            }
            self.original[field] = current.clone();
            self.error = None;
            return Some(Action::Stay);
        }
        if self.confirm {
            return match key.code {
                Char('y') if self.action != Some(Complete) || self.totals.is_some() => {
                    Some(self.change())
                }
                Char('n') => None,
                _ => Some(Action::Stay),
            };
        }
        self.error = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let fields = self.fields();
        let field = fields[self.index].0;
        match key.code {
            Char('s') if ctrl => {
                if self.action != Some(Start) && label(&self.edit, "name").trim().is_empty() {
                    self.error = Some(SprintError::Rejected("Enter a sprint name."));
                } else if self.action == Some(Start) {
                    if fields
                        .iter()
                        .any(|(k, _)| label(&self.edit, k).trim().is_empty())
                    {
                        self.error =
                            Some(SprintError::Rejected("Start and end dates are required."));
                    } else {
                        self.confirm = true;
                    }
                } else if fields
                    .iter()
                    .all(|(k, _)| label(&self.edit, k) == label(&self.original, k))
                {
                    self.error = Some(SprintError::Rejected("No changes to save."));
                } else {
                    return Some(self.change());
                }
            }
            Tab | Down | Enter => self.index = (self.index + 1) % fields.len(),
            BackTab | Up => self.index = (self.index + fields.len() - 1) % fields.len(),
            Char('u') if ctrl => self.edit[field] = "".into(),
            Backspace | Char(_) if !ctrl => {
                let mut value = self.edit[field].as_str().unwrap_or_default().to_owned();
                match key.code {
                    Backspace => {
                        value.pop();
                    }
                    Char(c) if !c.is_control() => value.push(c),
                    _ => {}
                }
                self.edit[field] = value.into();
            }
            _ => {}
        }
        Some(Action::Stay)
    }

    fn key(&mut self, key: KeyEvent) -> Option<Action> {
        use KeyCode::*;
        if self.action.is_some() {
            return self.form_key(key);
        }
        match key.code {
            Esc => return None,
            Up => self.index = self.index.saturating_sub(1),
            Down => self.index = (self.index + 1).min(self.choices().len().saturating_sub(1)),
            Char(c) if self.palette && !c.is_control() => {
                self.query.push(c);
                self.index = 0;
            }
            Backspace if self.palette => {
                self.query.pop();
                self.index = 0;
            }
            Enter => {
                let Some(&command) = self.choices().get(self.index) else {
                    return Some(Action::Stay);
                };
                match command {
                    Open | Refresh => {
                        self.action = Some(command);
                        return None;
                    }
                    Create => self.original = json!({}),
                    Complete => self.confirm = true,
                    Start => self.confirm = self.fields_dates_present(),
                    Edit => {}
                }
                self.action = Some(command);
                self.edit = self.original.clone();
                self.index = 0;
                if command == Complete {
                    if let Some(id) = self.original["id"].as_i64() {
                        return Some(Action::PreviewSprint(self.board, id));
                    }
                    self.error = Some(SprintError::Rejected("Missing sprint ID."));
                }
            }
            _ => {}
        }
        Some(Action::Stay)
    }

    fn fields_dates_present(&self) -> bool {
        ["startDate", "endDate"]
            .iter()
            .all(|k| !label(&self.original, k).is_empty())
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let mut lines = Vec::new();
        let title = if let Some(action) = self.action {
            if action != Create {
                lines.push(
                    Line::from(format!(
                        "{}  {}",
                        label(&self.original, "key"),
                        label(&self.original, "name")
                    ))
                    .bold(),
                );
            }
            if self.confirm {
                if action == Start {
                    lines.push(
                        format!(
                            "{} → {}",
                            label(&self.edit, "startDate"),
                            label(&self.edit, "endDate")
                        )
                        .into(),
                    );
                }
                if let Some(totals) = self.totals {
                    lines.push(
                        format!(
                            "Visible issues   Completed: {}   Incomplete: {}",
                            totals.completed, totals.incomplete
                        )
                        .into(),
                    );
                    lines.push(
                        Line::from("This closes the sprint. Jira handles unfinished issues.")
                            .yellow(),
                    );
                }
                if action == Complete && self.totals.is_none() {
                    lines.push("Esc Back".into());
                } else {
                    lines.push(
                        Line::from(format!("{}?  y Confirm  n Cancel", action.title()))
                            .yellow()
                            .bold(),
                    );
                }
            } else {
                for (i, &(field, name)) in self.fields().iter().enumerate() {
                    let text = format!("{name:6} {}", label(&self.edit, field));
                    lines.push(if i == self.index {
                        Line::from(format!("{text}▏")).reversed()
                    } else {
                        Line::from(text)
                    });
                }
                if self.fields().iter().any(|(f, _)| *f == "startDate") {
                    lines.push("Dates: 2026-12-24T09:00:00Z".into());
                }
                lines.push("Tab Next  Ctrl+U Clear  Ctrl+S Save  Esc Cancel".into());
            }
            match &self.error {
                Some(SprintError::Rejected(msg)) => lines.push(Line::from(*msg).red()),
                Some(SprintError::Uncertain) => lines
                    .push(Line::from("Result unknown. Esc then refresh before retrying.").red()),
                Some(SprintError::Conflict(k, v)) => {
                    lines.push(
                        Line::from(format!(
                            "{k} changed. Original: {}",
                            label(&self.original, k)
                        ))
                        .yellow(),
                    );
                    lines.push(format!("j Jira: {}", clean(v.as_str().unwrap_or_default())).into());
                    lines.push(format!("l Local: {}", label(&self.edit, k)).into());
                }
                None => {}
            }
            action.title()
        } else {
            if self.palette {
                lines.push(format!("> {}▏", clean(&self.query)).into());
            }
            for (i, c) in self.choices().into_iter().enumerate() {
                let line = Line::from(c.title());
                lines.push(if i == self.index {
                    line.reversed()
                } else {
                    line
                });
            }
            lines.push("↑↓ Select  Enter Apply  Esc Back".into());
            if self.palette {
                "Commands"
            } else {
                "Sprint actions"
            }
        };
        let area = frame.area();
        let width = area.width.min(72);
        let height = area
            .height
            .min(lines.len() as u16 + if self.action.is_some() { 6 } else { 2 });
        self.rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, self.rect);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().title(format!(" {title} "))),
            self.rect,
        );
    }
}

impl Browser {
    pub(super) fn actions(&mut self, palette: bool) {
        let Some(board) = &self.board else {
            return;
        };
        if board.tab != BoardTab::Sprints {
            return;
        }
        let mut original = json!({});
        let mut commands = Vec::new();
        if let Some(row) = self.selected().filter(|row| sprints::header(row).is_none()) {
            commands.push(Open);
            original = row.clone();
            original["name"] = row["summary"].clone();
            original["state"] = row["status"].clone();
            if !self.read_only {
                match row["status"].as_str() {
                    Some("future") => commands.extend([Edit, Start]),
                    Some("active") => commands.extend([Edit, Complete]),
                    Some("closed") if !self.dc => commands.push(Edit),
                    _ => {}
                }
            }
        }
        if !self.read_only {
            commands.push(Create);
        }
        commands.push(Refresh);
        self.dialog = Some(Dialog {
            board: board.request.id,
            commands,
            palette,
            original,
            edit: Value::Null,
            query: String::new(),
            index: 0,
            action: None,
            confirm: false,
            totals: None,
            error: None,
            rect: Rect::default(),
        });
    }

    pub(super) fn dialog_key(&mut self, key: KeyEvent) -> Action {
        let Some(dialog) = self.dialog.as_mut() else {
            return Action::Stay;
        };
        if let Some(action) = dialog.key(key) {
            return action;
        }
        let command = dialog.action;
        self.dialog = None;
        match command {
            Some(Open) => self.sprint_key(KeyCode::Enter).unwrap_or(Action::Stay),
            Some(Refresh) => self.reload(),
            _ => Action::Stay,
        }
    }

    pub(super) fn menu_click(&mut self, pos: Position) -> Action {
        let Some(dialog) = self.dialog.as_mut() else {
            return Action::Stay;
        };
        if dialog.action.is_none()
            && dialog.rect.contains(pos)
            && let Some(i) = pos
                .y
                .checked_sub(dialog.rect.y + 1 + u16::from(dialog.palette))
            && (i as usize) < dialog.choices().len()
        {
            dialog.index = i as usize;
            return self.dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        Action::Stay
    }

    pub(super) fn save_error(&mut self, error: SprintError) {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.totals = None;
            dialog.error = Some(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Board, BoardRequest};

    #[test]
    fn closed_sprint_commands_respect_profile_and_deployment() {
        let mut b = Browser::new(
            String::new(),
            vec![json!({"key":"#5","id":5,"summary":"Done","status":"closed"})],
        );
        b.board = Some(Board {
            request: BoardRequest::new(1),
            tab: BoardTab::Sprints,
            scrum: true,
            title: String::new(),
            sprints: vec![],
            columns: vec![],
            status_columns: Default::default(),
            card_statuses: Default::default(),
            rank_field: None,
            positions: Default::default(),
        });
        for palette in [false, true] {
            b.read_only = true;
            b.actions(palette);
            assert!(b.dialog.as_ref().unwrap().commands == [Open, Refresh]);
            b.read_only = false;
            b.dc = true;
            b.actions(palette);
            assert!(b.dialog.as_ref().unwrap().commands == [Open, Create, Refresh]);
            b.dc = false;
            b.actions(palette);
            let d = b.dialog.as_mut().unwrap();
            assert!(d.commands == [Open, Edit, Create, Refresh]);
            d.action = Some(Edit);
            assert_eq!(d.fields(), &FIELDS[..2]);
        }
    }
}
