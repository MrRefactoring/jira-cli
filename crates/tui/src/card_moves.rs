use super::{Action, BoardTab, Browser, clean, label};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};
use serde_json::{Map, Value};

pub struct CardMove {
    pub key: String,
    pub issue_id: String,
    pub source: String,
    pub transition: Value,
    pub fields: Map<String, Value>,
}

struct Choice {
    title: String,
    transition: Option<Value>,
}

struct Field {
    id: String,
    schema: Value,
    input: String,
}

impl Field {
    fn value(&self, dc: bool) -> Option<Value> {
        let input = self.input.trim();
        if input.is_empty() {
            return None;
        }
        if super::selectable(&self.id, &self.schema) {
            return super::choice_value(&self.id, &self.schema, input, dc);
        }
        match self.schema["schema"]["type"].as_str()? {
            "string" | "date" | "datetime" => Some(Value::String(self.input.clone())),
            "integer" => input.parse::<i64>().ok().map(Value::from),
            "number" => input.parse::<serde_json::Number>().ok().map(Value::Number),
            _ => None,
        }
    }

    fn hint(&self) -> String {
        if !super::selectable(&self.id, &self.schema)
            && let Some(hint) = super::field_kind::FieldKind::schema(&self.schema["schema"]).hint()
        {
            return hint.into();
        }
        if super::selectable(&self.id, &self.schema)
            && self.schema["allowedValues"]
                .as_array()
                .is_none_or(Vec::is_empty)
        {
            return "Ctrl+Space Find or enter ID".into();
        }
        if let Some(options) = self.schema["allowedValues"].as_array() {
            let options = options
                .iter()
                .filter_map(|item| {
                    let name = item["name"].as_str().or_else(|| item["value"].as_str())?;
                    Some(format!("{} {}", item["id"].as_str()?, clean(name)))
                })
                .collect::<Vec<_>>();
            if !options.is_empty() {
                return format!("Enter ID: {} · Ctrl+Space Find", options.join(", "));
            }
        } else {
            match self.schema["schema"]["type"].as_str() {
                Some("string") => return "Enter text".into(),
                Some("number") => return "Enter a number".into(),
                _ => {}
            }
        }
        "Unsupported required field. Complete this transition in Jira.".into()
    }
}

pub(super) struct Dialog {
    key: String,
    issue_id: String,
    source: String,
    choices: Vec<Choice>,
    index: usize,
    review: bool,
    fields: Vec<Field>,
    focus: usize,
    blocked: Option<&'static str>,
    invalid: bool,
}

impl super::Board {
    pub(super) fn destination(&self, row: &Value) -> Option<usize> {
        self.status_columns.get(row["to"]["id"].as_str()?).copied()
    }

    pub(super) fn available(&self, rows: &[Value], column: usize) -> bool {
        rows.iter().any(|row| self.destination(row) == Some(column))
    }
}

impl Browser {
    pub(super) fn kanban(&self) -> bool {
        !self.detail
            && self
                .board
                .as_ref()
                .is_some_and(|b| !b.scrum && b.tab == BoardTab::Board && !b.columns.is_empty())
    }

    pub(super) fn begin_move(&mut self, code: KeyCode) -> Action {
        if self.read_only {
            self.feedback = Some(" Read-only profile.");
            return Action::Stay;
        }
        let Some(row) = self.selected() else {
            return Action::Stay;
        };
        let key = label(row, "key");
        let board = self.board.as_ref().unwrap();
        let Some(&column) = board.positions.get(&key) else {
            return Action::Stay;
        };
        if !board.card_statuses.contains_key(&key) || !row["id"].is_string() {
            self.feedback = Some(" Missing issue ID or status.");
            return Action::Stay;
        }
        let target = match code {
            KeyCode::Left if column > 0 => Some(column - 1),
            KeyCode::Right if column + 1 < board.columns.len() => Some(column + 1),
            KeyCode::Char('m') => None,
            _ => {
                self.feedback = Some(" No adjacent column.");
                return Action::Stay;
            }
        };
        Action::Transitions(key, target)
    }

    pub(super) fn show_moves(&mut self, rows: Vec<Value>, target: Option<usize>) {
        let board = self.board.as_ref().unwrap();
        let issue = self.selected().unwrap();
        let key = label(issue, "key");
        let mut choices = Vec::new();
        for (i, column) in board.columns.iter().enumerate() {
            if target.is_some_and(|t| t != i) {
                continue;
            }
            let name = clean(column);
            let current = board.positions[&key] == i;
            let before = choices.len();
            if !current {
                for row in &rows {
                    if board.destination(row) == Some(i) {
                        choices.push(Choice {
                            title: format!(
                                "{} · {} #{} → {}",
                                name,
                                label(row, "name"),
                                label(row, "id"),
                                label(&row["to"], "name")
                            ),
                            transition: Some(row.clone()),
                        });
                    }
                }
            }
            if choices.len() == before {
                let reason = if current { "current" } else { "unavailable" };
                choices.push(Choice {
                    title: format!("{name} · {reason}"),
                    transition: None,
                });
            }
        }
        self.open_choices(board.card_statuses[&key].clone(), choices, target.is_some());
    }

    pub(super) fn show_statuses(&mut self, source: String, rows: Vec<Value>) {
        let choices = rows
            .into_iter()
            .map(|row| Choice {
                title: format!(
                    "{} #{} → {}",
                    label(&row, "name"),
                    label(&row, "id"),
                    label(&row["to"], "name")
                ),
                transition: Some(row),
            })
            .collect();
        self.open_choices(source, choices, false);
    }

    fn open_choices(&mut self, source: String, choices: Vec<Choice>, direct: bool) {
        if choices.is_empty() {
            self.feedback = Some(" No transitions available.");
            return;
        }
        let issue = self.selected().unwrap();
        let key = label(issue, "key");
        let index = choices
            .iter()
            .position(|c| c.transition.is_some())
            .unwrap_or_default();
        let mut dialog = Dialog {
            source,
            key,
            issue_id: label(issue, "id"),
            choices,
            index,
            review: false,
            fields: vec![],
            focus: 0,
            blocked: None,
            invalid: false,
        };
        if direct && dialog.choices.len() == 1 {
            dialog.select();
        }
        self.moves = Some(dialog);
    }
}

impl Dialog {
    pub(super) fn block(&mut self, message: &'static str) {
        self.blocked = Some(message);
    }

    fn select(&mut self) {
        let Some(row) = &self.choices[self.index].transition else {
            return;
        };
        if let Some(fields) = row["fields"].as_object() {
            for (id, schema) in fields {
                if schema["required"] == true
                    && schema["hasDefaultValue"] != true
                    && schema["defaultValue"].is_null()
                {
                    self.fields.push(Field {
                        id: id.clone(),
                        schema: schema.clone(),
                        input: String::new(),
                    });
                }
            }
        }
        self.review = true;
    }

    pub fn typed_input(&self) -> Option<(super::field_kind::FieldKind, &str)> {
        let f = self.fields.get(self.focus)?;
        (self.review && self.blocked.is_none() && !super::selectable(&f.id, &f.schema)).then(|| {
            (
                super::field_kind::FieldKind::schema(&f.schema["schema"]),
                f.input.as_str(),
            )
        })
    }

    pub fn picker(&self, board: Option<i64>, dc: bool) -> Option<super::picker::Picker> {
        if self.blocked.is_some() {
            return None;
        }
        let f = self.fields.get(self.focus)?;
        super::picker::Picker::new(
            &f.id,
            &f.schema,
            &f.input,
            self.key.rsplit_once('-')?.0,
            board,
            dc,
        )
    }
    pub fn pick(&mut self, value: String) {
        self.fields[self.focus].input = value;
        self.invalid = false;
    }
    pub(super) fn key(&mut self, key: KeyEvent, dc: bool) -> Action {
        use KeyCode::*;
        if self.blocked.is_some() {
            return Action::Stay;
        }
        if !self.review {
            match key.code {
                Up | Char('k') => self.index = self.index.saturating_sub(1),
                Down | Char('j') => self.index = (self.index + 1).min(self.choices.len() - 1),
                Enter => self.select(),
                _ => {}
            }
        } else if key.code == Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            let mut fields = Map::new();
            for (i, field) in self.fields.iter().enumerate() {
                let Some(value) = field.value(dc) else {
                    self.invalid = true;
                    self.focus = i;
                    return Action::Stay;
                };
                fields.insert(field.id.clone(), value);
            }
            return Action::MoveCard(Box::new(CardMove {
                key: self.key.clone(),
                issue_id: self.issue_id.clone(),
                source: self.source.clone(),
                transition: self.choices[self.index].transition.clone().unwrap(),
                fields,
            }));
        } else if let Some(field) = self.fields.get_mut(self.focus) {
            self.invalid = false;
            match key.code {
                Tab | Enter => self.focus = (self.focus + 1) % self.fields.len(),
                Backspace => {
                    field.input.pop();
                }
                Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
                    field.input.push(c)
                }
                _ => {}
            }
        }
        Action::Stay
    }

    pub(super) fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let w = area.width.min(78);
        let h = area.height.min(if self.review {
            12
        } else {
            self.choices.len() as u16 + 4
        });
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let block = Block::bordered().title(format!(" Move {} ", self.key));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [body, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        let hint = if self.review {
            let mut lines = vec![Line::from(self.choices[self.index].title.clone()).bold()];
            if let Some(field) = self.fields.get(self.focus) {
                lines.push(
                    format!(
                        "Required {}/{} · {} ({})",
                        self.focus + 1,
                        self.fields.len(),
                        label(&field.schema, "name"),
                        clean(&field.id)
                    )
                    .into(),
                );
                lines.push(format!("{}▏", field.input).into());
                if self.invalid {
                    lines.push(Line::from("Enter a valid value.").red());
                }
                lines.push(field.hint().into());
            }
            if let Some(message) = self.blocked {
                lines.insert(0, Line::from(message).red());
            }
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            if self.blocked.is_some() {
                "Esc Close"
            } else if self.fields.is_empty() {
                "Ctrl+S Confirm move   Esc Cancel"
            } else {
                "Tab Next field   Ctrl+S Confirm move   Esc Cancel"
            }
        } else {
            let items = self.choices.iter().map(|choice| {
                let line = Line::from(choice.title.as_str());
                if choice.transition.is_some() {
                    line
                } else {
                    line.dim()
                }
            });
            frame.render_stateful_widget(
                List::new(items).highlight_style(Style::new().reversed()),
                body,
                &mut ListState::default().with_selected(Some(self.index)),
            );
            "↑↓ Select   Enter Review   Esc Cancel"
        };
        frame.render_widget(Paragraph::new(hint).yellow(), footer);
    }
}
