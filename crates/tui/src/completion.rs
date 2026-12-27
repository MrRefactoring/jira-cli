use jira::jql::parser::{Expected, TokenKind, parse};
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, List, ListState},
};
use std::{
    collections::{HashSet, VecDeque},
    ops::Range,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub field: String,
    pub predicate: Option<String>,
    pub prefix: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Filters {
        favorites: bool,
        query: String,
        offset: i64,
    },
    Label(Entity),
    Choices(super::Source, String),
    Assignees {
        key: String,
        query: String,
    },
    FieldContext(String, String),
    Fields,
    Catalog,
    Values(Values),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub(super) value: String,
    pub(super) label: Option<String>,
}

impl Suggestion {
    pub fn new(value: String, display: impl Into<Option<String>>) -> Self {
        let label = display
            .into()
            .map(|name| {
                let plain = super::clean(&name)
                    .replace("<b>", "")
                    .replace("</b>", "")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&amp;", "&");
                let trimmed = plain.trim();
                trimmed
                    .strip_suffix(&format!(" - {value}"))
                    .unwrap_or(trimmed)
                    .to_owned()
            })
            .filter(|name| !name.is_empty() && *name != unquote(&value));
        Self { value, label }
    }

    pub(super) fn line(&self, width: usize) -> Line<'_> {
        let Some(label) = self.label.as_deref() else {
            return Line::raw(self.value.as_str());
        };
        let available = width.saturating_sub(2);
        let limit =
            available.saturating_sub(Span::raw(self.value.as_str()).width().min(available / 2));
        let mut end = label.len();
        if Span::raw(label).width() > limit {
            let mut used = 0;
            for (index, c) in label.char_indices() {
                used += c.width().unwrap_or(0);
                if used >= limit {
                    end = index;
                    break;
                }
            }
        }
        let mut line = Line::from(Span::raw(&label[..end]));
        if end < label.len() {
            line.push_span("…");
        }
        line.push_span("  ");
        line.push_span(self.value.as_str().dark_gray());
        line
    }
}

impl From<&str> for Suggestion {
    fn from(value: &str) -> Self {
        Self {
            value: value.to_owned(),
            label: None,
        }
    }
}

#[derive(Default)]
pub struct Catalog {
    pub fields: Vec<(Suggestion, Vec<String>)>,
    pub functions: Vec<Suggestion>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum Entity {
    User(String),
    Sprint(i64),
    Version(i64),
}

pub enum Response {
    Filters(Vec<super::FilterInfo>, Option<i64>),
    Label(String),
    FieldContext(HashSet<String>),
    Fields(Vec<jira_rs_cli_core::fields::Field>),
    Catalog(Catalog),
    Values(Vec<Suggestion>),
}

#[derive(Default)]
pub(super) struct Hints {
    pub(super) fields: super::field_kind::Fields,
    pub(super) fields_loaded: bool,
    pub(super) chooser: Option<super::filters::chooser::Chooser>,
    pub(super) contexts: std::collections::HashMap<(String, String), Option<HashSet<String>>>,
    resolved: std::collections::HashMap<Entity, Option<String>>,
    labels: std::collections::HashMap<(String, String, String), String>,
    catalog: Option<Catalog>,
    cache: VecDeque<(Values, Vec<Suggestion>)>,
    context: Option<Context>,
    options: Vec<Suggestion>,
    selected: usize,
}

struct Context {
    expected: Expected,
    field: Option<String>,
    prefix: String,
    replace: Range<usize>,
    values: Option<Values>,
    changed: Instant,
}

fn unquote(text: &str) -> &str {
    text.trim_matches(['"', '\''])
}

pub(super) fn literal(text: &str) -> String {
    if text.starts_with(['"', '\'']) {
        let q = parse(text);
        if matches!(q.tokens(),[token] if token.kind==TokenKind::Quoted) {
            return text.to_owned();
        }
    }
    if text
        .chars()
        .all(|c| c.is_alphanumeric() || "_-.".contains(c))
        && !matches!(
            text.to_ascii_uppercase().as_str(),
            "AND" | "OR" | "NOT" | "ORDER" | "NULL" | "EMPTY" | "IN" | "IS" | "WAS" | "CHANGED"
        )
    {
        return text.to_owned();
    }
    serde_json::Value::from(text).to_string()
}

impl Hints {
    fn value_key(
        &self,
        field: &str,
        predicate: Option<&str>,
        raw: &str,
    ) -> Option<(String, String, String)> {
        let field = unquote(field.trim()).to_lowercase();
        let id = if let Some(number) = field.strip_prefix("cf[").and_then(|v| v.strip_suffix(']')) {
            format!("customfield_{number}")
        } else {
            self.fields.id(&field).unwrap_or(&field).to_owned()
        };
        Some((
            id,
            predicate.unwrap_or_default().to_ascii_uppercase(),
            super::picker::Picker::literal_key(raw)?,
        ))
    }

    fn entity(&self, field: &str, predicate: Option<&str>, raw: &str) -> Option<Entity> {
        use super::field_kind::FieldKind;
        let field = unquote(field.trim()).to_lowercase();
        let kind = if predicate.is_some_and(|p| p.eq_ignore_ascii_case("BY")) {
            FieldKind::User
        } else {
            match field.as_str() {
                "assignee" | "reporter" | "creator" | "watcher" | "voter" => FieldKind::User,
                "fixversion" | "fixversions" | "affectedversion" | "affectedversions"
                | "versions" => FieldKind::Version,
                _ => self.fields.resolve(&field),
            }
        };
        let id = super::picker::Picker::literal_key(raw)?;
        match kind {
            FieldKind::User
                if id.len() <= 256
                    && !id
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | ',')) =>
            {
                Some(Entity::User(id))
            }
            FieldKind::Sprint | FieldKind::Version => {
                let n = id.parse::<i64>().ok()?;
                if n <= 0 || n.to_string() != id {
                    return None;
                }
                Some(if kind == FieldKind::Sprint {
                    Entity::Sprint(n)
                } else {
                    Entity::Version(n)
                })
            }
            _ => None,
        }
    }

    pub fn missing(&self, field: &str, predicate: Option<&str>, raw: &str) -> Option<Entity> {
        let entity = self.entity(field, predicate, raw)?;
        (!self.resolved.contains_key(&entity)
            && !self
                .labels
                .contains_key(&self.value_key(field, predicate, raw)?))
        .then_some(entity)
    }

    pub fn remember(&mut self, field: &str, predicate: Option<&str>, item: &Suggestion) {
        if let Some(label) = &item.label
            && let Some(key) = self.value_key(field, predicate, &item.value)
        {
            self.labels.insert(key, label.clone());
        }
    }

    pub fn value_label(&self, field: &str, predicate: Option<&str>, raw: &str) -> Option<&str> {
        let key = self.value_key(field, predicate, raw)?;
        self.labels.get(&key).map(String::as_str).or_else(|| {
            self.resolved
                .get(&self.entity(field, predicate, raw)?)?
                .as_deref()
        })
    }

    pub fn field_label(&self, raw: &str) -> Option<&str> {
        let key = unquote(raw.trim()).to_lowercase();
        self.fields.display_name(&key).or_else(|| {
            if !key.starts_with("cf[") {
                return None;
            }
            self.catalog
                .as_ref()?
                .fields
                .iter()
                .find(|(s, _)| s.value.eq_ignore_ascii_case(&key))?
                .0
                .label
                .as_deref()
        })
    }

    pub fn close(&mut self) {
        self.chooser = None;
        self.context = None;
        self.options.clear();
        self.selected = 0;
    }

    pub fn update(&mut self, text: &str, cursor: usize, forced: bool) {
        self.close();
        let parsed = parse(text);
        let Some(ctx) = parsed.completion_context(cursor) else {
            return;
        };
        let raw = &text[ctx.replace.start..cursor];
        if !forced && raw.starts_with(['"', '\'']) && raw.len() > 1 && raw.ends_with(&raw[..1]) {
            return;
        }
        let prefix = unquote(raw).to_string();
        let field = ctx.field.map(|s| unquote(s).to_owned());
        let values = if ctx.expected == Expected::Value
            && (forced || !prefix.is_empty())
            && !prefix.contains(['\n', '\r'])
        {
            field.clone().map(|field| Values {
                field,
                predicate: ctx.predicate.map(str::to_owned),
                prefix: prefix.clone(),
            })
        } else {
            None
        };
        self.context = Some(Context {
            expected: ctx.expected,
            field,
            prefix,
            replace: ctx.replace,
            values,
            changed: Instant::now(),
        });
        self.rebuild();
    }

    pub fn request(&self) -> Option<(Lookup, Duration)> {
        if let Some(chooser) = &self.chooser {
            let pair = chooser.context.as_ref()?;
            return (!self.contexts.contains_key(pair)).then(|| {
                (
                    Lookup::FieldContext(pair.0.clone(), pair.1.clone()),
                    Duration::ZERO,
                )
            });
        }
        let ctx = self.context.as_ref()?;
        if self.catalog.is_none() {
            return Some((Lookup::Catalog, Duration::ZERO));
        }
        let key = ctx.values.as_ref()?;
        if self.cache.iter().any(|(k, _)| k == key) {
            return None;
        }
        Some((
            Lookup::Values(key.clone()),
            Duration::from_millis(300).saturating_sub(ctx.changed.elapsed()),
        ))
    }

    pub fn receive(&mut self, request: Lookup, response: Option<Response>) {
        match request {
            Lookup::Filters { .. } | Lookup::Assignees { .. } | Lookup::Choices(..) => return,
            Lookup::Label(entity) => {
                let name = match response {
                    Some(Response::Label(name)) => Some(name),
                    _ => None,
                };
                self.resolved.insert(entity, name);
            }
            Lookup::FieldContext(project, kind) => {
                let ids = match response {
                    Some(Response::FieldContext(ids)) => Some(ids),
                    _ => None,
                };
                self.contexts.insert((project, kind), ids);
            }
            Lookup::Fields => {
                self.fields_loaded = true;
                if let Some(Response::Fields(fields)) = response {
                    self.fields = super::field_kind::Fields::new(fields)
                }
            }
            Lookup::Catalog => {
                self.catalog = Some(match response {
                    Some(Response::Catalog(c)) => c,
                    _ => Catalog::default(),
                })
            }
            Lookup::Values(key) => {
                let values = match response {
                    Some(Response::Values(mut values)) => {
                        for value in &mut values {
                            if !value.value.is_empty() {
                                value.value = literal(&value.value);
                            }
                        }
                        values
                    }
                    _ => Vec::new(),
                };
                if self.cache.len() == 64 {
                    self.cache.pop_front();
                }
                self.cache.push_back((key, values));
            }
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let previous = self.options.get(self.selected).cloned();
        self.options.clear();
        let Some(ctx) = &self.context else {
            return;
        };
        let prefix = ctx.prefix.to_lowercase();
        let mut seen = HashSet::new();
        let mut add = |s: &Suggestion| {
            if !s.value.is_empty()
                && !s.value.chars().any(char::is_control)
                && (unquote(&s.value).to_lowercase().starts_with(&prefix)
                    || s.label
                        .as_ref()
                        .is_some_and(|label| label.to_lowercase().contains(&prefix)))
                && seen.insert(s.value.clone())
            {
                self.options.push(s.clone());
            }
        };
        let mut keywords: &[&str] = match ctx.expected {
            Expected::Field => &["NOT"],
            Expected::Operator => &[
                "=",
                "!=",
                "IN",
                "NOT IN",
                "IS",
                "IS NOT",
                "~",
                "!~",
                ">",
                ">=",
                "<",
                "<=",
                "WAS",
                "WAS NOT",
                "WAS IN",
                "WAS NOT IN",
                "CHANGED",
            ],
            Expected::Predicate => &[
                "BY", "FROM", "TO", "ON", "DURING", "BEFORE", "AFTER", "AND", "OR", "ORDER BY",
            ],
            Expected::Connector => &["AND", "OR", "ORDER BY"],
            Expected::Direction => &["ASC", "DESC"],
            Expected::Empty => &["EMPTY", "NULL"],
            Expected::In => &["IN"],
            Expected::By => &["BY"],
            _ => &[],
        };
        if let Some(catalog) = &self.catalog {
            match ctx.expected {
                Expected::Field => {
                    for (name, _) in &catalog.fields {
                        add(name);
                    }
                }
                Expected::Operator => {
                    if let Some((_, ops)) = catalog.fields.iter().find(|(k, _)| {
                        ctx.field
                            .as_ref()
                            .is_some_and(|f| unquote(&k.value).eq_ignore_ascii_case(f))
                    }) && !ops.is_empty()
                    {
                        keywords = &[];
                        for op in ops {
                            add(&op.to_ascii_uppercase().as_str().into());
                        }
                    }
                }
                Expected::Value => {
                    if let Some((_, values)) = self
                        .cache
                        .iter()
                        .find(|(k, _)| Some(k) == ctx.values.as_ref())
                    {
                        for value in values {
                            add(value);
                        }
                    }
                    for name in &catalog.functions {
                        add(name);
                    }
                }
                _ => {}
            }
        }
        for word in keywords {
            add(&(*word).into());
        }
        self.selected = previous
            .and_then(|s| self.options.iter().position(|v| *v == s))
            .unwrap_or_default();
    }

    pub fn open(&self) -> bool {
        !self.options.is_empty()
    }
    pub fn step(&mut self, down: bool) {
        let n = self.options.len();
        self.selected = (self.selected + if down { 1 } else { n - 1 }) % n;
    }
    pub fn accept(&mut self, text: &mut String, cursor: &mut usize) {
        if let Some(ctx) = self.context.take()
            && let Some(s) = self.options.get(self.selected).cloned()
        {
            if let Some(values) = ctx.values {
                self.remember(&values.field, values.predicate.as_deref(), &s);
            }
            let s = s.value.as_str();
            let insert = if s.ends_with("()") && text[ctx.replace.end..].starts_with('(') {
                &s[..s.len() - 2]
            } else {
                s
            };
            *cursor = ctx.replace.start + insert.len();
            text.replace_range(ctx.replace.clone(), insert);
        }
        self.close();
    }

    pub fn draw(&self, frame: &mut Frame, body: Rect, column: u16) {
        if !self.open() || body.is_empty() {
            return;
        }
        let width = body
            .width
            .min(if self.options.iter().any(|o| o.label.is_some()) {
                76
            } else {
                44
            });
        let height = body.height.min((self.options.len().min(7) + 2) as u16);
        let area = Rect::new(
            body.x + column.min(body.width - width),
            body.y,
            width,
            height,
        );
        let mut list = List::new(
            self.options
                .iter()
                .map(|s| s.line(width.saturating_sub(4) as usize)),
        )
        .highlight_style(Style::new().black().on_cyan().bold())
        .highlight_symbol("› ");
        if height > 2 {
            list = list.block(Block::bordered().title(" JQL "));
        }
        frame.render_widget(Clear, area);
        frame.render_stateful_widget(
            list,
            area,
            &mut ListState::default().with_selected(Some(self.selected)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_and_technical_name_find_the_same_field() {
        let field = Suggestion::new("cf[10234]".into(), "Team lead - cf[10234]".to_string());
        assert_eq!(field.line(50).to_string(), "Team lead  cf[10234]");
        let mut hints = Hints::default();
        hints.receive(
            Lookup::Catalog,
            Some(Response::Catalog(Catalog {
                fields: vec![(field, vec![])],
                functions: vec![],
            })),
        );
        for draft in ["team", "Lead", "cf[10"] {
            let mut query = draft.to_owned();
            let mut cursor = query.len();
            hints.update(&query, cursor, false);
            assert!(hints.open());
            hints.accept(&mut query, &mut cursor);
            assert_eq!(query, "cf[10234]");
        }
    }

    #[test]
    fn same_display_name_keeps_distinct_accounts() {
        let mut hints = Hints::default();
        hints.receive(Lookup::Catalog, Some(Response::Catalog(Catalog::default())));
        let mut query = "assignee = Al".to_string();
        let mut cursor = query.len();
        hints.update(&query, cursor, false);
        let (key, _) = hints.request().unwrap();
        let values = ["acct:1", "acct:2", "acct:1"]
            .map(|v| Suggestion::new(v.into(), Some("<b>Al</b>ice &amp; Co".into())));
        hints.receive(key, Some(Response::Values(values.to_vec())));
        assert_eq!(hints.options.len(), 2);
        assert_eq!(
            hints.options[0].line(50).to_string(),
            "Alice & Co  \"acct:1\""
        );
        hints.step(true);
        hints.accept(&mut query, &mut cursor);
        assert_eq!(query, "assignee = \"acct:2\"");
    }

    #[test]
    fn labels_are_optional_and_shortened_only_for_display() {
        for name in [None, Some("".into()), Some("status".into())] {
            assert_eq!(
                Suggestion::new("status".into(), name).line(20).to_string(),
                "status"
            );
        }
        let s = Suggestion::new("cf[42]".into(), Some("Команда 🌱 разработки".into()));
        let row = s.line(18);
        assert!(row.width() <= 18);
        assert!(row.to_string().ends_with("…  cf[42]"));
    }
}
