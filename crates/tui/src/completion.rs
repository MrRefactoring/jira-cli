use jira::jql::parser::{Expected, TokenKind, parse};
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, List, ListState},
};
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub field: String,
    pub predicate: Option<String>,
    pub prefix: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Catalog,
    Values(Values),
}

#[derive(Default)]
pub struct Catalog {
    pub fields: Vec<(String, Vec<String>)>,
    pub functions: Vec<String>,
}

pub enum Response {
    Catalog(Catalog),
    Values(Vec<String>),
}

#[derive(Default)]
pub(super) struct Hints {
    catalog: Option<Catalog>,
    cache: VecDeque<(Values, Vec<String>)>,
    context: Option<Context>,
    options: Vec<String>,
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

fn literal(text: &str) -> String {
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
    pub fn close(&mut self) {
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
            Lookup::Catalog => {
                self.catalog = Some(match response {
                    Some(Response::Catalog(c)) => c,
                    _ => Catalog::default(),
                })
            }
            Lookup::Values(key) => {
                let values = match response {
                    Some(Response::Values(v)) => v,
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
        let mut add = |s: &str| {
            if !s.is_empty()
                && !s.chars().any(char::is_control)
                && unquote(s).to_lowercase().starts_with(&prefix)
                && !self.options.iter().any(|v| v == s)
            {
                self.options.push(s.to_owned());
            }
        };
        let mut keywords: &[&str] = match ctx.expected {
            Expected::Field => &["NOT"],
            Expected::Operator => &[
                "=", "!=", "IN", "NOT IN", "IS", "IS NOT", "~", "!~", ">", ">=", "<", "<=", "WAS",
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
                            .is_some_and(|f| unquote(k).eq_ignore_ascii_case(f))
                    }) && !ops.is_empty()
                    {
                        keywords = &[];
                        for op in ops {
                            add(&op.to_ascii_uppercase());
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
                            if !value.is_empty() {
                                add(&literal(value));
                            }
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
            add(word);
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
        if let Some(ctx) = &self.context
            && let Some(s) = self.options.get(self.selected)
        {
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
        let width = body.width.min(44);
        let height = body.height.min((self.options.len().min(7) + 2) as u16);
        let area = Rect::new(
            body.x + column.min(body.width - width),
            body.y,
            width,
            height,
        );
        let mut list = List::new(self.options.iter().map(String::as_str))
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
