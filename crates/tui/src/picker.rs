use super::{Browser, Lookup, Response, Suggestion, clean};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph},
};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Projects,
    ProjectIds,
    Types(String),
    Users,
    Assignees(String),
    Priorities,
    Components(String),
    Versions(String),
    Sprints(Option<i64>),
}

fn user(meta: &Value) -> bool {
    super::field_kind::FieldKind::schema(&meta["schema"]) == super::field_kind::FieldKind::User
}

fn sprint(meta: &Value) -> bool {
    super::field_kind::FieldKind::schema(&meta["schema"]) == super::field_kind::FieldKind::Sprint
}

fn allowed(meta: &Value) -> Option<&Vec<Value>> {
    meta["allowedValues"].as_array().filter(|v| !v.is_empty())
}

fn display(item: &Value) -> Option<&str> {
    ["displayName", "name", "value", "key"]
        .iter()
        .find_map(|k| item[k].as_str())
        .or_else(|| item.as_str())
}

pub fn choice_id(item: &Value, meta: &Value, dc: bool) -> Option<String> {
    if user(meta) {
        return item[if dc { "name" } else { "accountId" }]
            .as_str()
            .map(String::from);
    }
    let id = if item.is_object() { &item["id"] } else { item };
    id.as_str()
        .or_else(|| if id.is_null() { display(item) } else { None })
        .map(String::from)
        .or_else(|| id.as_i64().map(|n| n.to_string()))
}

pub fn selectable(id: &str, m: &Value) -> bool {
    allowed(m).is_some() || source(id, m, "", None).is_some()
}

fn source(id: &str, m: &Value, project: &str, board: Option<i64>) -> Option<Source> {
    use super::field_kind::FieldKind;
    Some(match id {
        "assignee" => Source::Assignees(project.into()),
        "priority" => Source::Priorities,
        "components" => Source::Components(project.into()),
        "versions" | "fixVersions" => Source::Versions(project.into()),
        _ => match FieldKind::schema(&m["schema"]) {
            FieldKind::Sprint => Source::Sprints(board),
            FieldKind::User => Source::Users,
            FieldKind::Project => Source::ProjectIds,
            FieldKind::Component => Source::Components(project.into()),
            FieldKind::Version => Source::Versions(project.into()),
            _ => return None,
        },
    })
}

pub fn multiple(m: &Value) -> bool {
    m["schema"]["type"] == "array" && !sprint(m)
}

pub fn choice_value(id: &str, m: &Value, raw: &str, dc: bool) -> Option<Value> {
    let resolve = |s: &str| {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let mut token = s.to_owned();
        if let Some(items) = allowed(m) {
            let item = if let Some(item) = items
                .iter()
                .find(|i| choice_id(i, m, dc).as_deref() == Some(s))
            {
                item
            } else {
                let mut hits = items
                    .iter()
                    .filter(|v| display(v).is_some_and(|n| n.eq_ignore_ascii_case(s)));
                let first = hits.next()?;
                if hits.next().is_some() {
                    return None;
                }
                first
            };
            token = choice_id(item, m, dc)?;
            if !user(m) && !sprint(m) {
                if !item.is_object() {
                    return Some(item.clone());
                }
                let key = ["accountId", "id", "value", "name", "key"]
                    .into_iter()
                    .find(|k| !item[*k].is_null())?;
                return Some(json!({(key):item[key]}));
            }
        }
        Some(if sprint(m) {
            json!(token.parse::<i64>().ok().filter(|n| *n > 0)?)
        } else if user(m) || id == "assignee" {
            json!({(if dc {"name"} else {"accountId"}):token})
        } else if id == "priority" && token.parse::<u64>().is_err() {
            json!({"name":token})
        } else {
            json!({"id":token})
        })
    };
    if multiple(m) {
        Some(Value::Array(
            raw.split(',').map(resolve).collect::<Option<_>>()?,
        ))
    } else {
        resolve(raw)
    }
}

#[derive(Default)]
pub(super) struct Picker {
    pub(super) title: Option<&'static str>,
    jql: Option<String>,
    remote: Option<Source>,
    items: Vec<Suggestion>,
    query: String,
    selected: Vec<String>,
    multi: bool,
    index: usize,
    pending: bool,
    failed: bool,
}

impl Picker {
    pub(super) fn literal_key(raw: &str) -> Option<String> {
        let value = if raw.starts_with('"') {
            serde_json::from_str::<String>(raw).ok()?
        } else if raw.starts_with('\'') {
            raw.strip_prefix('\'')?
                .strip_suffix('\'')?
                .replace("\\'", "'")
                .replace("\\\\", "\\")
        } else {
            raw.to_owned()
        };
        (!value.is_empty() && !value.chars().any(char::is_control)).then_some(value)
    }

    pub fn jql(field: String, values: Vec<String>) -> Option<Self> {
        let mut selected = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for value in values {
            if seen.insert(Self::literal_key(&value)?) {
                selected.push(value);
            }
        }
        let mut picker = Self {
            jql: Some(field),
            selected,
            multi: true,
            pending: true,
            ..Default::default()
        };
        picker.include_selected();
        Some(picker)
    }

    fn include_selected(&mut self) {
        if self.jql.is_some() && self.query.is_empty() {
            for value in &self.selected {
                if !self.items.iter().any(|item| &item.value == value) {
                    self.items.push(Suggestion::new(value.clone(), None));
                }
            }
        }
    }

    pub fn new(
        id: &str,
        m: &Value,
        input: &str,
        project: &str,
        board: Option<i64>,
        dc: bool,
    ) -> Option<Self> {
        let (remote, items): (_, Vec<Suggestion>) = if let Some(values) = allowed(m) {
            (
                None,
                values
                    .iter()
                    .filter_map(|v| {
                        Some(Suggestion::new(
                            choice_id(v, m, dc)?,
                            display(v).map(String::from),
                        ))
                    })
                    .collect(),
            )
        } else {
            (
                Some(match id {
                    "project" => Source::Projects,
                    "kind" if !project.is_empty() => Source::Types(project.into()),
                    _ => source(id, m, project, board)?,
                }),
                vec![],
            )
        };
        let multi = multiple(m);
        let selected = if multi {
            input
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    let mut matches = items
                        .iter()
                        .filter(|v| v.label.as_ref().is_some_and(|l| l.eq_ignore_ascii_case(s)));
                    if let Some(item) = matches.next()
                        && matches.next().is_none()
                        && !items.iter().any(|v| v.value == s)
                    {
                        item.value.clone()
                    } else {
                        s.into()
                    }
                })
                .collect()
        } else {
            vec![]
        };
        Some(Self {
            pending: remote.is_some(),
            remote,
            items,
            selected,
            multi,
            ..Default::default()
        })
    }

    fn live(&self) -> bool {
        self.jql.is_some()
            || matches!(
                self.remote,
                Some(
                    Source::Projects
                        | Source::ProjectIds
                        | Source::Users
                        | Source::Assignees(_)
                        | Source::Sprints(None)
                )
            )
    }
    pub fn request(&self) -> Option<(Lookup, Duration)> {
        if !self.pending {
            return None;
        }
        if let Some(field) = &self.jql {
            return Some((
                Lookup::Values(super::Values {
                    field: field.clone(),
                    predicate: None,
                    prefix: self.query.clone(),
                }),
                Duration::from_millis(300),
            ));
        }
        let live = self.live();
        Some((
            Lookup::Choices(
                self.remote.clone()?,
                if live {
                    self.query.clone()
                } else {
                    String::new()
                },
            ),
            Duration::from_millis(if live { 300 } else { 0 }),
        ))
    }
    pub fn receive(&mut self, result: Option<Response>) {
        self.pending = false;
        if let Some(Response::Values(items)) = result {
            self.items = items
                .into_iter()
                .filter(|s| {
                    !s.value.trim().is_empty()
                        && !s.value.chars().any(char::is_control)
                        && (!matches!(self.remote, Some(Source::Sprints(None)))
                            || s.value.parse::<i64>().is_ok_and(|id| id > 0))
                })
                .collect();
            if self.jql.is_some() {
                let originals: std::collections::HashMap<_, _> = self
                    .selected
                    .iter()
                    .filter_map(|raw| Some((Self::literal_key(raw)?, raw)))
                    .collect();
                let mut seen = std::collections::HashSet::new();
                self.items.retain_mut(|item| {
                    item.value = super::completion::literal(&item.value);
                    let Some(key) = Self::literal_key(&item.value) else {
                        return false;
                    };
                    if let Some(raw) = originals.get(&key) {
                        item.value.clone_from(raw);
                    }
                    seen.insert(key)
                });
                self.include_selected();
                self.index = 0;
            }
        } else {
            self.failed = true;
        }
    }
    fn matches(&self) -> impl Iterator<Item = &Suggestion> {
        let q = self.query.to_lowercase();
        let live = self.live();
        self.items.iter().filter(move |s| {
            live || s.value.to_lowercase().contains(&q)
                || s.label
                    .as_ref()
                    .is_some_and(|l| l.to_lowercase().contains(&q))
        })
    }
    fn key(&mut self, key: KeyEvent) -> Option<String> {
        use KeyCode::*;
        match key.code {
            Up => self.index = self.index.saturating_sub(1),
            Down => self.index = (self.index + 1).min(self.matches().count().saturating_sub(1)),
            Enter if self.jql.is_some() && self.selected.is_empty() => return None,
            Enter if self.multi => return Some(self.selected.join(", ")),
            Tab | Enter => {
                let value = self.matches().nth(self.index)?.value.clone();
                if !self.multi {
                    return Some(value);
                }
                if let Some(i) = self.selected.iter().position(|v| v == &value) {
                    self.selected.remove(i);
                } else {
                    self.selected.push(value)
                }
            }
            _ => {
                match key.code {
                    Backspace => {
                        self.query.pop();
                    }
                    Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.query.clear()
                    }
                    Char(c) if !c.is_control() => self.query.push(c),
                    _ => return None,
                }
                self.index = 0;
                if self.live() {
                    self.pending = true;
                    self.failed = false;
                    self.items.clear();
                    self.include_selected()
                }
            }
        }
        None
    }
    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let w = area.width.min(72);
        let h = area.height.min(15);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let block = Block::bordered().title(if let Some(title) = self.title {
            title
        } else if self.jql.is_some() {
            " Filter values "
        } else {
            " Find value "
        });
        let [query, list, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(block.inner(rect));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        frame.render_widget(
            Paragraph::new(format!("{}▏", clean(&self.query))).cyan(),
            query,
        );
        if self.matches().next().is_none() {
            frame.render_widget(
                Paragraph::new(if self.pending {
                    "Searching…"
                } else if self.failed {
                    "Search failed. Esc to enter an ID."
                } else {
                    "No results. Type to search or Esc for manual input."
                }),
                list,
            );
        } else {
            let rows = self.matches().map(|s| {
                let mut line = s.line(list.width.saturating_sub(4).into());
                if self.multi {
                    line.spans.insert(
                        0,
                        Span::raw(if self.selected.contains(&s.value) {
                            "[x] "
                        } else {
                            "[ ] "
                        }),
                    )
                }
                line
            });
            frame.render_stateful_widget(
                List::new(rows).highlight_style(Style::new().reversed()),
                list,
                &mut ListState::default().with_selected(Some(self.index)),
            );
        }
        let hint = if self.jql.is_some() && self.selected.is_empty() {
            "Tab Select at least one value · Esc Cancel".into()
        } else if self.multi {
            format!(
                "Tab Toggle · Enter Apply ({}) · Esc Cancel",
                self.selected.len()
            )
        } else {
            "↑↓ Select · Enter Choose · Esc Cancel".into()
        };
        frame.render_widget(Paragraph::new(hint).yellow(), help);
    }
}

impl Browser {
    pub(super) fn typed_key(&mut self, code: KeyCode) -> bool {
        use super::{
            field_kind::{FieldKind, step},
            filters::calendar::{Calendar, Choice},
        };
        use KeyCode::*;
        if self.picker.is_some() {
            return false;
        }
        let value = if let Some(calendar) = &mut self.form_calendar {
            if code == Esc {
                self.form_calendar = None;
                return true;
            }
            let Some(Choice::Value(v)) = calendar.key(code) else {
                return true;
            };
            self.form_calendar = None;
            v
        } else {
            if !matches!(code, F(4) | PageUp | PageDown) {
                return false;
            }
            let Some((kind, input)) = self
                .create
                .as_ref()
                .and_then(|f| f.typed_input())
                .or_else(|| self.moves.as_ref().and_then(|f| f.typed_input()))
            else {
                return false;
            };
            match (kind, code) {
                (FieldKind::Date | FieldKind::DateTime, F(4)) => {
                    self.form_calendar = Some(Calendar::form(input, kind == FieldKind::DateTime));
                    return true;
                }
                (FieldKind::Number, PageUp | PageDown) => {
                    let Some(v) = step(input, code == PageUp) else {
                        return true;
                    };
                    v
                }
                _ => return false,
            }
        };
        if let Some(form) = &mut self.create {
            form.pick(value)
        } else if let Some(form) = &mut self.moves {
            form.pick(value)
        }
        true
    }

    pub(super) fn pick_key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::*;
        if let Some(picker) = &mut self.picker {
            if key.code == Tab
                && let Some(field) = &picker.jql
                && let Some(item) = picker.matches().nth(picker.index)
            {
                self.hints.remember(field, None, item);
            }
            if key.code == Esc {
                self.picker = None
            } else if let Some(value) = picker.key(key) {
                if let Some(builder) = &mut self.builder {
                    builder.pick(value, picker.selected.len())
                } else if let Some(form) = &mut self.create {
                    form.pick(value)
                } else if let Some(form) = &mut self.moves {
                    form.pick(value)
                }
                self.picker = None
            }
            return true;
        }
        if key.code == Null
            || (key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, Char(' ' | '@')))
        {
            let board = self.board.as_ref().map(|b| b.request.id);
            self.picker = self
                .create
                .as_ref()
                .and_then(|d| d.picker(board, self.dc))
                .or_else(|| self.moves.as_ref().and_then(|d| d.picker(board, self.dc)));
        }
        self.picker.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_original_literals_across_searches() {
        let mut picker =
            Picker::jql("labels".into(), vec!["'A, B'".into(), "\"001\"".into()]).unwrap();
        let results = |values: &[&str]| {
            Some(Response::Values(
                values
                    .iter()
                    .map(|v| Suggestion::new((*v).into(), None))
                    .collect(),
            ))
        };
        picker.receive(results(&["A, B", "001", "001"]));
        assert_eq!(picker.items.len(), 2);
        picker.key(KeyCode::Char('T').into());
        picker.receive(results(&["Team \"red\""]));
        picker.key(KeyCode::Tab.into());
        assert_eq!(
            picker.key(KeyCode::Enter.into()).as_deref(),
            Some(r#"'A, B', "001", "Team \"red\"""#)
        );
    }
}
