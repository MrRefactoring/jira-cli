pub(super) mod calendar;
pub(super) mod chooser;
use super::field_kind::{self, FieldKind};
use super::{
    Action, Browser, Mode, clean,
    completion::{Hints, literal},
    issue_actions::edit_value,
    picker::Picker,
};
use calendar::{Calendar, Choice};
use jira::jql::parser::{Kind, Node, parse};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
};
use std::ops::Range;

const LABELS: [&str; 11] = [
    "Field",
    "Operator",
    "Value",
    "FROM",
    "TO",
    "BY",
    "AFTER",
    "BEFORE",
    "ON",
    "DURING from",
    "DURING to",
];

fn operator(op: &str) -> String {
    op.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase()
}

fn comparison(source: &str, node: &Node) -> Option<Vec<String>> {
    let mut parts = vec![String::new(); LABELS.len()];
    for (i, child) in node.children.iter().enumerate() {
        if child.kind != Kind::Predicate {
            *parts.get_mut(i)? = source[child.span.clone()].into();
            continue;
        }
        let [value] = child.children.as_slice() else {
            return None;
        };
        let name = source[child.span.start..value.span.start].trim();
        if name.eq_ignore_ascii_case("DURING") {
            let [from, to] = value.children.as_slice() else {
                return None;
            };
            if !parts[9].is_empty() {
                return None;
            }
            parts[9] = source[from.span.clone()].into();
            parts[10] = source[to.span.clone()].into();
        } else {
            let slot = (3..9).find(|&j| LABELS[j].eq_ignore_ascii_case(name))?;
            if !parts[slot].is_empty() {
                return None;
            }
            parts[slot] = source[value.span.clone()].into();
        }
    }
    Some(parts)
}

fn prefix(index: usize) -> &'static str {
    match index {
        0 => "",
        3 => " FROM ",
        4 => " TO ",
        5 => " BY ",
        6 => " AFTER ",
        7 => " BEFORE ",
        8 => " ON ",
        9 => " DURING (",
        10 => ", ",
        _ => " ",
    }
}

fn expression(parts: &[String], end: usize) -> String {
    let mut text = String::new();
    for (i, part) in parts.iter().enumerate().take(end + 1) {
        if part.is_empty() && i != end {
            continue;
        }
        text.push_str(prefix(i));
        if i != end {
            text.push_str(part)
        }
    }
    if end == parts.len() && parts.get(10).is_some_and(|s| !s.is_empty()) {
        text.push(')')
    }
    text
}

struct Row {
    span: Range<usize>,
    core: Range<usize>,
    parent: Option<usize>,
    depth: usize,
    negated: bool,
    kind: Kind,
    parts: Vec<String>,
    references: Vec<(usize, String)>,
}

impl Row {
    fn group(&self) -> bool {
        matches!(self.kind, Kind::And | Kind::Or)
    }
    fn sort(&self) -> bool {
        self.kind == Kind::SortKey
    }
    fn label(&self, hints: &Hints) -> Line<'static> {
        let indent = "  ".repeat(self.depth);
        let tag = if self.negated {
            "NOT "
        } else if self.sort() {
            "Sort  "
        } else {
            ""
        };
        let mut line = Line::from(format!("{indent}{tag}"));
        if self.group() {
            line.push_span(if self.kind == Kind::And { "AND" } else { "OR" });
        } else {
            for (i, _) in self
                .parts
                .iter()
                .enumerate()
                .filter(|(_, part)| !part.is_empty())
            {
                line.push_span(prefix(i));
                append_part(&mut line, hints, &self.parts, i);
            }
            if self.parts.get(10).is_some_and(|s| !s.is_empty()) {
                line.push_span(")")
            }
        }
        line
    }
}

fn append_label(line: &mut Line<'static>, raw: &str, label: Option<&str>) {
    if let Some(label) = label {
        line.push_span(clean(label));
        line.push_span(format!(" ({})", clean(raw)).dark_gray());
    } else {
        line.push_span(clean(raw));
    }
}

fn append_part(line: &mut Line<'static>, hints: &Hints, parts: &[String], index: usize) {
    let raw = &parts[index];
    if index == 0 {
        return append_label(line, raw, hints.field_label(raw));
    }
    if !(2..=5).contains(&index) {
        return append_label(line, raw, None);
    }
    let predicate = (index >= 3).then_some(LABELS[index]);
    let label = |v: &str| hints.value_label(&parts[0], predicate, v);
    if index == 2 && raw.starts_with('(') {
        let input = format!("v IN {raw}");
        let parsed = parse(&input);
        if parsed.diagnostics().is_empty()
            && let [condition] = parsed.root().children.as_slice()
            && let [_, _, list] = condition.children.as_slice()
            && list.kind == Kind::List
            && &input[list.span.clone()] == raw
        {
            let mut start = list.span.start;
            for item in list.children.iter().filter(|n| n.kind == Kind::Literal) {
                let value = &input[item.span.clone()];
                if let Some(name) = label(value) {
                    line.push_span(clean(&input[start..item.span.start]));
                    append_label(line, value, Some(name));
                    start = item.span.end;
                }
            }
            line.push_span(clean(&input[start..list.span.end]));
            return;
        }
    }
    let name = if raw.ends_with(')') { None } else { label(raw) };
    append_label(line, raw, name)
}

fn collect(
    rows: &mut Vec<Row>,
    source: &str,
    node: &Node,
    parent: Option<usize>,
    depth: usize,
) -> Option<()> {
    let span = node.span.clone();
    let mut node = node;
    let mut negated = false;
    while matches!(node.kind, Kind::Not | Kind::Group) {
        if node.kind == Kind::Not {
            if negated {
                return None;
            }
            negated = true
        }
        node = node.children.first()?;
    }
    let parts = match node.kind {
        Kind::Comparison => comparison(source, node)?,
        Kind::And | Kind::Or => vec![],
        Kind::SortKey => node
            .children
            .iter()
            .map(|n| source[n.span.clone()].to_owned())
            .collect(),
        _ => return None,
    };
    let mut references = vec![];
    if node.kind == Kind::Comparison {
        for child in node.children.iter().skip(2) {
            let mut add = |index, item: &Node| {
                let raw = &source[item.span.clone()];
                if item.kind == Kind::Literal
                    && !raw.eq_ignore_ascii_case("empty")
                    && !raw.eq_ignore_ascii_case("null")
                {
                    references.push((index, raw.to_owned()));
                }
            };
            match child.kind {
                Kind::List => {
                    for item in &child.children {
                        add(2, item)
                    }
                }
                Kind::Predicate => {
                    let value = child.children.first()?;
                    let name = source[child.span.start..value.span.start].trim();
                    if let Some(i) = (3..=5).find(|&i| LABELS[i].eq_ignore_ascii_case(name)) {
                        add(i, value)
                    }
                }
                _ => add(2, child),
            }
        }
    }
    let index = rows.len();
    rows.push(Row {
        span,
        core: node.span.clone(),
        kind: node.kind,
        parent,
        references,
        depth,
        negated,
        parts,
    });
    if rows[index].group() {
        for child in &node.children {
            collect(rows, source, child, Some(index), depth + 1)?
        }
    }
    Some(())
}

#[derive(Default)]
pub(super) struct Builder {
    pub changed: bool,
    rows: Vec<Row>,
    order: Option<Range<usize>>,
    index: usize,
    edit: Option<Edit>,
    calendar: Option<Calendar>,
    error: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Change {
    Replace,
    Add(bool),
    Sort,
}

struct Edit {
    change: Change,
    parts: Vec<String>,
    focus: usize,
    cursor: usize,
}

impl Edit {
    fn new(change: Change, mut parts: Vec<String>) -> Self {
        if parts.len() == 1 {
            parts.push(String::new())
        }
        if parts.len() == 3 {
            parts.resize(LABELS.len(), String::new())
        }
        let cursor = parts[0].len();
        Self {
            change,
            parts,
            focus: 0,
            cursor,
        }
    }

    fn inputs(&self) -> Vec<usize> {
        if self.parts.len() == 2 {
            return vec![0, 1];
        }
        let op = operator(&self.parts[1]);
        let changed = op == "CHANGED";
        let history = changed || matches!(op.as_str(), "WAS" | "WAS IN" | "WAS NOT" | "WAS NOT IN");
        (0..LABELS.len())
            .filter(|&i| {
                i == self.focus
                    || !self.parts[i].is_empty()
                    || match i {
                        0 | 1 => true,
                        2 => !changed,
                        3 | 4 => changed,
                        _ => history,
                    }
            })
            .collect()
    }

    fn field(&self) -> String {
        self.parts[0]
            .trim()
            .trim_matches(['"', '\''])
            .to_lowercase()
    }

    fn kind(&self, hints: &Hints) -> FieldKind {
        if self.focus >= 6 {
            return FieldKind::DateTime;
        }
        if self.focus != 2 {
            return FieldKind::Manual;
        }
        let kind = hints.fields.resolve(&self.field());
        match kind {
            FieldKind::Date | FieldKind::DateTime | FieldKind::Number
                if matches!(self.parts[1].trim(), "=" | "!=" | "<" | ">" | "<=" | ">=") =>
            {
                kind
            }
            _ if kind.choices().is_some() && self.selection_operators().is_some() => kind,
            _ => FieldKind::Manual,
        }
    }

    fn set_value(&mut self, value: String) {
        self.cursor = value.len();
        self.parts[self.focus] = value;
    }

    fn selection_operators(&self) -> Option<(&'static str, &'static str)> {
        if self.focus != 2 {
            return None;
        }
        match operator(&self.parts[1]).as_str() {
            "=" | "IN" => Some(("=", "IN")),
            "!=" | "NOT IN" => Some(("!=", "NOT IN")),
            "WAS" | "WAS IN" => Some(("WAS", "WAS IN")),
            "WAS NOT" | "WAS NOT IN" => Some(("WAS NOT", "WAS NOT IN")),
            _ => None,
        }
    }

    fn picker(&self, hints: &Hints) -> Option<Picker> {
        self.selection_operators()?;
        let name = self.parts[0].trim();
        let value = self.parts[2].trim();
        let input = format!(
            "{name} IN {}",
            if value.is_empty() {
                "(0)".to_owned()
            } else if value.starts_with('(') {
                value.to_owned()
            } else {
                format!("({value})")
            }
        );
        let tree = parse(&input);
        if !tree.diagnostics().is_empty() {
            return None;
        }
        let [condition] = tree.root().children.as_slice() else {
            return None;
        };
        let [field, _, list] = condition.children.as_slice() else {
            return None;
        };
        if condition.kind != Kind::Comparison
            || list.kind != Kind::List
            || &input[field.span.clone()] != name
        {
            return None;
        }
        let mut selected = vec![];
        if !value.is_empty() {
            for item in &list.children {
                if item.kind != Kind::Literal {
                    return None;
                }
                let raw = &input[item.span.clone()];
                if raw.eq_ignore_ascii_case("empty") || raw.eq_ignore_ascii_case("null") {
                    return None;
                }
                selected.push(raw.to_owned());
            }
        }
        let id = hints
            .fields
            .id(&self.field())
            .and_then(|id| id.strip_prefix("customfield_"))
            .map(|n| format!("cf[{n}]"))
            .unwrap_or_else(|| name.trim_matches(['"', '\'']).into());
        let mut picker = Picker::jql(id, selected)?;
        picker.title = self.kind(hints).choices();
        Some(picker)
    }

    fn context(&self) -> (String, usize) {
        let mut prefix = if self.parts.len() == 2 {
            "ORDER BY ".into()
        } else {
            String::new()
        };
        prefix.push_str(&expression(&self.parts, self.focus));
        let offset = prefix.len();
        prefix.push_str(&self.parts[self.focus]);
        (prefix, offset)
    }
    fn text(&self) -> Option<String> {
        let mut parts = self
            .parts
            .iter()
            .map(|s| s.trim().to_owned())
            .collect::<Vec<_>>();
        let sort = parts.len() == 2;
        if parts[0].is_empty() {
            return None;
        }
        if sort && parts[1].is_empty() {
            parts.pop();
        }
        if !sort {
            let op = operator(&parts[1]);
            if op.is_empty()
                || (op == "CHANGED") != parts[2].is_empty()
                || parts[9].is_empty() != parts[10].is_empty()
            {
                return None;
            }
            for (i, value) in parts.iter_mut().enumerate().skip(2) {
                if value.is_empty() || value.starts_with(['\'', '"']) || value.contains(['(', ')'])
                {
                    continue;
                }
                if i == 2
                    && !matches!(
                        op.as_str(),
                        "=" | "!=" | "~" | "!~" | ">" | "<" | ">=" | "<=" | "WAS" | "WAS NOT"
                    )
                {
                    continue;
                }
                if (i >= 3 || op.starts_with("WAS"))
                    && (value.eq_ignore_ascii_case("EMPTY") || value.eq_ignore_ascii_case("NULL"))
                {
                    continue;
                }
                *value = literal(value);
            }
        }
        let text = expression(&parts, parts.len());
        let input = if sort {
            format!("ORDER BY {text}")
        } else {
            text.clone()
        };
        let parsed = Builder::parse(&input)?;
        let [row] = parsed.rows.as_slice() else {
            return None;
        };
        (row.sort() == sort && !row.negated && row.parts == parts).then_some(text)
    }
    fn key(&mut self, key: KeyEvent, hints: &mut Hints) -> bool {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == Null || (ctrl && matches!(key.code, Char(' ' | '@'))) {
            let (text, start) = self.context();
            if self.focus == 1 {
                hints.update(&text[..start], start, true);
            } else {
                hints.update(&text, start + self.cursor, true);
            }
            return true;
        }
        if hints.open() {
            match key.code {
                Up | Down => hints.step(key.code == Down),
                Enter | Tab => {
                    let (mut text, start) = self.context();
                    let mut pos = start + self.cursor;
                    if self.focus == 1 {
                        text.truncate(start);
                        pos = start;
                    }
                    hints.accept(&mut text, &mut pos);
                    if let Some(value) = text.get(start..)
                        && pos >= start
                    {
                        self.parts[self.focus] = value.to_owned();
                        self.cursor = pos - start;
                    }
                }
                Esc => hints.close(),
                _ => {
                    hints.close();
                    return self.key(key, hints);
                }
            }
            return true;
        }
        hints.close();
        match key.code {
            Tab | BackTab => {
                let inputs = self.inputs();
                let n = inputs.len();
                let pos = inputs.iter().position(|&i| i == self.focus).unwrap();
                self.focus = inputs[(pos + if key.code == Tab { 1 } else { n - 1 }) % n];
                self.cursor = self.parts[self.focus].len();
            }
            Enter | Esc => return false,
            _ => edit_value(&mut self.parts[self.focus], &mut self.cursor, key, false),
        }
        true
    }
}

impl Builder {
    pub fn missing_label(&self, hints: &Hints) -> Option<super::Entity> {
        if self.edit.is_some() {
            return None;
        }
        self.rows.iter().find_map(|row| {
            row.references.iter().find_map(|(i, raw)| {
                hints.missing(&row.parts[0], (*i >= 3).then_some(LABELS[*i]), raw)
            })
        })
    }

    pub fn pick(&mut self, value: String, count: usize) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let Some((single, list)) = edit.selection_operators() else {
            return;
        };
        let many = count > 1;
        edit.parts[1] = if many { list } else { single }.into();
        edit.parts[2] = if many { format!("({value})") } else { value };
        edit.cursor = edit.parts[2].len();
        self.error = None;
    }

    pub(super) fn parse(source: &str) -> Option<Self> {
        let parsed = parse(source);
        if !parsed.diagnostics().is_empty() {
            return None;
        }
        let mut b = Self::default();
        for n in &parsed.root().children {
            if n.kind == Kind::OrderBy {
                b.order = Some(n.span.clone());
                for sort in &n.children {
                    collect(&mut b.rows, source, sort, None, 0)?
                }
            } else {
                collect(&mut b.rows, source, n, None, 0)?
            }
        }
        Some(b)
    }

    fn children(&self, parent: usize) -> impl Iterator<Item = (usize, &Row)> {
        self.rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| row.parent == Some(parent))
    }

    fn update(&mut self, query: &mut String, span: Range<usize>, replacement: &str, index: usize) {
        let mut next = query.clone();
        next.replace_range(span, replacement);
        if let Some(mut updated) = Self::parse(&next) {
            updated.changed = self.changed || *query != next;
            updated.index = index.min(updated.rows.len().saturating_sub(1));
            *query = next;
            *self = updated;
        } else {
            self.error = Some("Cannot represent this change. Check the expression in JQL.")
        }
    }

    fn apply(&mut self, query: &mut String) {
        let edit = self.edit.as_ref().unwrap();
        if matches!(edit.change, Change::Replace) && self.rows[self.index].parts == edit.parts {
            self.edit = None;
            return;
        }
        let Some(text) = edit.text() else {
            self.error = Some(
                if edit.parts.len() > 2 && edit.parts[9].is_empty() != edit.parts[10].is_empty() {
                    "DURING requires both dates."
                } else if edit.parts.len() > 2
                    && operator(&edit.parts[1]) == "CHANGED"
                    && !edit.parts[2].is_empty()
                {
                    "Clear Value for CHANGED. Use FROM or TO instead."
                } else if edit.parts.len() > 2
                    && operator(&edit.parts[1]) != "CHANGED"
                    && (!edit.parts[3].is_empty() || !edit.parts[4].is_empty())
                {
                    "FROM and TO require CHANGED. Clear them or change the operator."
                } else {
                    "Check the field, operator and values. Use (A, B) for IN."
                },
            );
            return;
        };
        self.apply_condition(query, text);
    }

    fn apply_condition(&mut self, query: &mut String, text: String) {
        let edit = self.edit.as_ref().unwrap();
        let row = self.rows.get(self.index);
        match edit.change {
            Change::Replace => self.update(query, row.unwrap().core.clone(), &text, self.index),
            Change::Sort => {
                let at = query.trim_end().len();
                let prefix = if self.order.is_some() {
                    ", "
                } else if at == 0 {
                    "ORDER BY "
                } else {
                    " ORDER BY "
                };
                self.update(query, at..at, &format!("{prefix}{text}"), self.rows.len())
            }
            Change::Add(or) => {
                let join = if or { "OR" } else { "AND" };
                let Some(row) = row
                    .filter(|r| !r.sort())
                    .or_else(|| self.rows.first().filter(|r| !r.sort()))
                else {
                    let separator = if self.order.is_some() { " " } else { "" };
                    self.update(query, 0..0, &format!("{text}{separator}"), 0);
                    return;
                };
                let original = &query[row.span.clone()];
                let replacement = if row.group() && !row.negated && (row.kind == Kind::Or) == or {
                    format!("({} {join} {text})", &query[row.core.clone()])
                } else if row.group() {
                    format!("(({original}) {join} {text})")
                } else {
                    format!("({original} {join} {text})")
                };
                let index = self
                    .rows
                    .iter()
                    .take_while(|r| r.span.start < row.span.end)
                    .count();
                let added =
                    usize::from(!row.group() || row.negated || (row.kind == Kind::Or) != or);
                self.update(query, row.span.clone(), &replacement, index + added);
            }
        }
    }

    fn calendar_key(&mut self, code: KeyCode, query: &mut String) {
        if code == KeyCode::Esc {
            self.calendar = None;
            return;
        }
        let Some(choice) = self.calendar.as_mut().unwrap().key(code) else {
            return;
        };
        self.calendar = None;
        let edit = self.edit.as_mut().unwrap();
        match choice {
            Choice::Value(v) => edit.set_value(v),
            Choice::Period(lo, hi) if edit.focus >= 9 => {
                edit.parts[9] = lo.into();
                edit.parts[10] = hi.into();
                edit.cursor = edit.parts[edit.focus].len();
            }
            Choice::Period(lo, hi) => {
                let mut parts = edit.parts.clone();
                parts[1] = ">=".into();
                parts[2] = lo.into();
                let mut condition = Edit::new(edit.change, parts);
                let lower = condition.text();
                condition.parts[1] = "<=".into();
                condition.parts[2] = hi.into();
                if let (Some(a), Some(b)) = (lower, condition.text()) {
                    self.apply_condition(query, format!("({a} AND {b})"));
                } else {
                    self.error = Some("Check the date field and clear incompatible inputs.")
                }
            }
        }
    }

    fn delete(&mut self, query: &mut String) {
        let Some(row) = self.rows.get(self.index) else {
            return;
        };
        if row.sort() {
            let keys = self
                .rows
                .iter()
                .enumerate()
                .filter(|(i, r)| r.sort() && *i != self.index)
                .map(|(_, r)| &query[r.span.clone()])
                .collect::<Vec<_>>();
            let text = if keys.is_empty() {
                String::new()
            } else {
                format!("ORDER BY {}", keys.join(", "))
            };
            self.update(query, self.order.clone().unwrap(), &text, self.index)
        } else if let Some(parent) = row.parent {
            let group = &self.rows[parent];
            let children = self
                .children(parent)
                .filter(|(i, _)| *i != self.index)
                .map(|(_, r)| &query[r.span.clone()])
                .collect::<Vec<_>>();
            let text = children.join(if group.kind == Kind::Or {
                " OR "
            } else {
                " AND "
            });
            self.update(query, group.core.clone(), &text, parent)
        } else {
            self.update(query, row.span.clone(), "", 0)
        }
    }

    fn change(&mut self, query: &mut String, key: KeyCode) {
        use KeyCode::*;
        let Some(row) = self.rows.get(self.index) else {
            return;
        };
        match key {
            Enter | Char('e') if !row.group() => {
                self.edit = Some(Edit::new(Change::Replace, row.parts.clone()))
            }
            Char('n') if !row.sort() => {
                let raw = &query[row.core.clone()];
                let text = if row.negated {
                    format!("({raw})")
                } else {
                    format!("NOT ({raw})")
                };
                self.update(query, row.span.clone(), &text, self.index);
            }
            Char(' ') | Enter if row.group() => {
                let join = if row.kind == Kind::And {
                    " OR "
                } else {
                    " AND "
                };
                let body = self
                    .children(self.index)
                    .map(|(_, r)| format!("({})", &query[r.span.clone()]))
                    .collect::<Vec<_>>()
                    .join(join);
                self.update(query, row.core.clone(), &format!("({body})"), self.index);
            }
            Char(' ') if row.sort() => {
                let desc = row
                    .parts
                    .get(1)
                    .is_some_and(|s| s.eq_ignore_ascii_case("DESC"));
                let text = format!("{} {}", row.parts[0], if desc { "ASC" } else { "DESC" });
                self.update(query, row.core.clone(), &text, self.index);
            }
            Delete | Char('d') => self.delete(query),
            _ => {}
        }
    }

    pub fn draw(&self, frame: &mut Frame, body: Rect, footer: Rect, hints: &Hints) {
        frame.render_widget(Clear, body);
        let block = Block::bordered().title(" Visual filters ");
        let [rows, form, help] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(if self.edit.is_some() { 9 } else { 0 }),
            Constraint::Length(2),
        ])
        .areas(block.inner(body));
        frame.render_widget(block, body);
        let labels = self.rows.iter().map(|row| row.label(hints));
        if self.rows.is_empty() {
            frame.render_widget(Paragraph::new("Press a to add a condition."), rows)
        } else {
            frame.render_stateful_widget(
                List::new(labels)
                    .highlight_style(Style::new().reversed())
                    .highlight_symbol("› "),
                rows,
                &mut ListState::default().with_selected(Some(self.index)),
            )
        }
        let (info, keys) = if let Some(edit) = &self.edit {
            let labels = if edit.parts.len() == 2 {
                &["Sort field", "Direction"][..]
            } else {
                &LABELS[..]
            };
            let inputs = edit.inputs();
            let visible = usize::from(if hints.open() {
                form.height.saturating_sub(6).max(1)
            } else {
                form.height
            });
            let active = inputs.iter().position(|&i| i == edit.focus).unwrap();
            let start = (active + 1).saturating_sub(visible);
            for (line_index, &i) in inputs.iter().skip(start).take(visible).enumerate() {
                let label = labels[i];
                let mut display = Line::from(format!("{label:<11} "));
                let scroll = if i == edit.focus {
                    let mut value = edit.parts[i].clone();
                    let cursor = display.width() + Line::from(clean(&value[..edit.cursor])).width();
                    value.insert(edit.cursor, '▏');
                    display.push_span(clean(&value));
                    cursor.saturating_sub(usize::from(form.width.saturating_sub(1)))
                } else {
                    append_part(&mut display, hints, &edit.parts, i);
                    0
                };
                let line =
                    Paragraph::new(display).scroll((0, scroll.min(u16::MAX as usize) as u16));
                frame.render_widget(
                    if i == edit.focus {
                        line.cyan().bold()
                    } else {
                        line
                    },
                    Rect::new(form.x, form.y + line_index as u16, form.width, 1).intersection(form),
                );
            }
            hints.draw(
                frame,
                Rect::new(
                    form.x,
                    form.y + visible as u16,
                    form.width,
                    form.height.saturating_sub(visible as u16),
                ),
                0,
            );
            let kind = edit.kind(hints);
            (
                if matches!(kind, FieldKind::Date | FieldKind::DateTime) {
                    "F4 Date & time · Ctrl+Space Suggest · Ctrl+U Clear · Tab Next"
                } else if kind == FieldKind::Sprint && !operator(&edit.parts[1]).starts_with("WAS")
                {
                    "F4 Open sprints · F3 Select values · Ctrl+Space Suggest · Tab Next"
                } else if kind == FieldKind::Number {
                    "PgUp/PgDn ±1 · Ctrl+U Clear · Tab Next"
                } else if kind.choices().is_some() {
                    "F4 Find values · F3 Select values · Ctrl+Space Suggest · Tab Next"
                } else if edit.selection_operators().is_some() {
                    "F3 Select values · Ctrl+Space Suggest · Ctrl+U Clear · Tab Next"
                } else if inputs.len() > 3 {
                    "Tab Next · Ctrl+Space Suggest · Ctrl+U Clear · Leave unused inputs blank"
                } else {
                    "Ctrl+Space Suggestions · Ctrl+U Clear · Tab Next input"
                },
                " Enter Apply   Esc Cancel",
            )
        } else {
            (
                if self.rows.get(self.index).is_some_and(Row::sort) {
                    "s Sort   Space Direction   Shift+↑↓ Reorder   d Delete"
                } else {
                    "a AND   o OR   n NOT   Space Switch group   s Sort   d Delete"
                },
                " Enter Edit   F2 JQL   F7 Saved filters   F5 Validate   Ctrl+S Search   Esc Cancel",
            )
        };
        frame.render_widget(
            Paragraph::new(self.error.unwrap_or(info))
                .yellow()
                .wrap(Wrap { trim: false }),
            help,
        );
        frame.render_widget(Paragraph::new(keys).reversed(), footer);
        if let Some(chooser) = &hints.chooser {
            chooser.draw(frame, hints)
        }
        if let Some(calendar) = &self.calendar {
            calendar.draw(frame)
        }
    }
}
impl Browser {
    pub(super) fn visual_key(&mut self, key: KeyEvent) -> Option<Action> {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(mut builder) = self.builder.take() else {
            if key.code != F(2) {
                return None;
            }
            self.hints.close();
            self.builder = Builder::parse(&self.draft);
            if self.builder.is_none() {
                self.feedback = Some(" Cannot open visual filters. Keep this query in JQL.");
            }
            return Some(Action::Stay);
        };
        builder.error = None;
        let mut action = Action::Stay;
        if builder.choose_field(key, &mut self.hints) {
            self.builder = Some(builder);
            return Some(Action::Stay);
        }
        if builder.calendar.is_some() {
            builder.calendar_key(key.code, &mut self.draft);
        } else if let Some(edit) = &mut builder.edit {
            let kind = edit.kind(&self.hints);
            if kind == FieldKind::Number && matches!(key.code, PageUp | PageDown) {
                self.hints.close();
                if let Some(value) = field_kind::step(&edit.parts[2], key.code == PageUp) {
                    edit.set_value(value)
                } else {
                    builder.error = Some("Enter a decimal number to step by one.")
                }
            } else if key.code == F(4) && matches!(kind, FieldKind::Date | FieldKind::DateTime) {
                self.hints.close();
                let periods = edit.focus >= 9 || (edit.focus == 2 && edit.parts[1].trim() == "=");
                builder.calendar = Some(Calendar::new(&edit.parts[edit.focus], periods));
            } else if key.code == F(4)
                && kind == FieldKind::Sprint
                && !operator(&edit.parts[1]).starts_with("WAS")
            {
                self.hints.close();
                edit.parts[1] = edit.selection_operators().unwrap().1.into();
                edit.set_value("openSprints()".into());
            } else if (key.code == F(3) && edit.selection_operators().is_some())
                || (key.code == F(4) && kind.choices().is_some())
            {
                self.hints.close();
                self.picker = edit.picker(&self.hints);
                if self.picker.is_none() {
                    builder.error =
                        Some("Enter a field and literal values. Edit functions directly in JQL.");
                }
            } else if !edit.key(key, &mut self.hints) {
                if key.code == Esc {
                    builder.edit = None
                } else {
                    builder.apply(&mut self.draft)
                }
            }
        } else {
            let last = builder.rows.len().saturating_sub(1);
            match key.code {
                F(2) => return Some(Action::Stay),
                F(7) => self.saved.show(),
                Esc => {
                    self.mode = Mode::Browse;
                    return Some(Action::Stay);
                }
                Char('s') if ctrl && !self.draft.trim().is_empty() => {
                    action = Action::Search(self.draft.clone())
                }
                F(5) if !self.draft.trim().is_empty() => action = Action::Validate,
                Up | Down if key.modifiers.contains(KeyModifiers::SHIFT) => {
                    let i = builder.index;
                    let j = if key.code == Up {
                        i.saturating_sub(1)
                    } else {
                        (i + 1).min(last)
                    };
                    if i != j && builder.rows[i].sort() && builder.rows[j].sort() {
                        let a = builder.rows[i.min(j)].span.clone();
                        let b = builder.rows[i.max(j)].span.clone();
                        let text =
                            format!("{}, {}", &self.draft[b.clone()], &self.draft[a.clone()]);
                        builder.update(&mut self.draft, a.start..b.end, &text, j);
                    }
                }
                Up | Char('k') => builder.index = builder.index.saturating_sub(1),
                Down | Char('j') => builder.index = (builder.index + 1).min(last),
                Home => builder.index = 0,
                End => builder.index = last,
                Char('a' | 'o') if !ctrl => {
                    builder.edit = Some(Edit::new(
                        Change::Add(key.code == Char('o')),
                        vec![String::new(), "=".into(), String::new()],
                    ))
                }
                Char('s') if !ctrl => {
                    builder.edit = Some(Edit::new(Change::Sort, vec![String::new(), "ASC".into()]))
                }
                code if !ctrl => builder.change(&mut self.draft, code),
                _ => {}
            }
        }
        self.cursor = self.draft.len();
        self.builder = Some(builder);
        Some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_labels_with_muted_ids_without_editing_jql() {
        use crate::{Lookup, Response, Suggestion};
        let raw = r#"cf[31] IN ("acct:1", "acct:2", currentUser()) ORDER BY cf[31] DESC"#;
        let mut b = Browser::new(raw.into(), vec![]);
        b.hints.remember(
            "cf[31]",
            None,
            &Suggestion::new(r#""acct:1""#.into(), String::from("Alice")),
        );
        let fields = serde_json::from_value(serde_json::json!([
            {"id":"customfield_31","name":"Team lead","schema":{"type":"user"}},
            {"id":"customfield_32","name":"Team lead","schema":{"type":"user"}}
        ]))
        .unwrap();
        b.hints
            .receive(Lookup::Fields, Some(Response::Fields(fields)));
        b.hints.remember(
            "cf[32]",
            None,
            &Suggestion::new(r#""acct:2""#.into(), String::from("Bob")),
        );
        b.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        b.key(KeyCode::F(2).into());
        let builder = b.builder.as_ref().unwrap();
        let line = builder.rows[0].label(&b.hints);
        assert_eq!(
            line.to_string(),
            r#"Team lead (cf[31]) IN (Alice ("acct:1"), "acct:2", currentUser())"#
        );
        let muted = line
            .spans
            .iter()
            .filter(|s| s.style.fg == Some(Color::DarkGray))
            .map(|s| s.content.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(muted, [" (cf[31])", r#" ("acct:1")"#]);
        assert_eq!(
            builder.rows[1].label(&b.hints).to_string(),
            "Sort  Team lead (cf[31]) DESC"
        );
        b.key(KeyCode::F(2).into());
        assert_eq!(b.draft, raw);
    }

    #[test]
    fn keeps_equal_ids_separate_across_fields_and_predicates() {
        let mut hints = Hints::default();
        for (field, predicate, name) in [
            ("sprint", None, "Planning"),
            ("fixVersion", None, "Release"),
            ("status", Some("BY"), "Alice"),
        ] {
            hints.remember(
                field,
                predicate,
                &crate::Suggestion::new("42".into(), name.to_owned()),
            );
        }
        for (query, expected) in [
            ("sprint = 42", "sprint = Planning (42)"),
            ("fixVersion IN (42, 43)", "fixVersion IN (Release (42), 43)"),
            (
                "status CHANGED FROM 42 BY 42",
                "status CHANGED FROM 42 BY Alice (42)",
            ),
            ("sprint IN openSprints()", "sprint IN openSprints()"),
            ("cf[99] = 42", "cf[99] = 42"),
        ] {
            let b = Builder::parse(query).unwrap();
            assert_eq!(b.rows[0].label(&hints).to_string(), expected);
        }
    }

    #[test]
    fn leaves_unmodified_jql_intact() {
        let raw = "  NOT (status in ('To Do', 'В работе') OR assignee = currentUser())\n  ORDER BY updated DESC, key ";
        let mut b = Browser::new(raw.into(), vec![]);
        b.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        b.key(KeyCode::F(2).into());
        assert_eq!(b.builder.as_ref().unwrap().rows.len(), 5);
        b.key(KeyCode::F(2).into());
        assert_eq!(b.draft, raw);
        assert!(Builder::parse("status WAS Open BEFORE now()").is_some());
        assert!(Builder::parse("status =").is_none());
    }

    #[test]
    fn changes_only_selected_tokens() {
        let mut source = String::from(
            "project = OPS AND (status = Open OR labels = ui) ORDER BY created, key DESC",
        );
        let mut b = Builder::parse(&source).unwrap();
        b.index = 3;
        b.change(&mut source, KeyCode::Enter);
        b.edit.as_mut().unwrap().parts[2] = "In Progress".into();
        b.apply(&mut source);
        assert_eq!(
            source,
            "project = OPS AND (status = \"In Progress\" OR labels = ui) ORDER BY created, key DESC"
        );
        b.delete(&mut source);
        assert_eq!(
            source,
            "project = OPS AND (labels = ui) ORDER BY created, key DESC"
        );
        b.index = 3;
        b.delete(&mut source);
        assert_eq!(source, "project = OPS AND (labels = ui) ORDER BY key DESC");
    }

    #[test]
    fn selects_literals_only() {
        let mut edit = Edit::new(
            Change::Add(false),
            vec![
                "labels".into(),
                "IN".into(),
                r#"('A, B', "Team \"red\"")"#.into(),
            ],
        );
        edit.focus = 2;
        assert!(edit.picker(&Hints::default()).is_some());
        for value in [
            "membersOf('jira')",
            "(Open, currentUser())",
            "(EMPTY)",
            "(Open) OR project = DEV",
        ] {
            edit.parts[2] = value.into();
            assert!(edit.picker(&Hints::default()).is_none(), "{value}");
        }
    }

    #[test]
    fn history_operators_keep_predicates_when_selecting_values() {
        for (single, list) in [("WAS", "WAS IN"), ("WAS NOT", "WAS NOT IN")] {
            let suffix = "BY currentUser() AFTER startOfWeek() BEFORE endOfWeek()";
            let mut query = format!("NOT (status {single} Open {suffix}) ORDER BY created");
            let mut b = Builder::parse(&query).unwrap();
            b.change(&mut query, KeyCode::Enter);
            b.edit.as_mut().unwrap().focus = 2;
            b.pick("Open, Closed".into(), 2);
            b.apply(&mut query);
            assert_eq!(
                query,
                format!("NOT (status {list} (Open, Closed) {suffix}) ORDER BY created")
            );
            b.change(&mut query, KeyCode::Enter);
            b.edit.as_mut().unwrap().focus = 2;
            b.pick("Closed".into(), 1);
            b.apply(&mut query);
            assert_eq!(
                query,
                format!("NOT (status {single} Closed {suffix}) ORDER BY created")
            );
        }
    }

    #[test]
    fn history_dates_and_predicates_are_separate_inputs() {
        let raw = r#"status changed by currentUser() FROM "In Review" TO Done DURING (startOfMonth(), "2026/12/25")"#;
        let mut query = raw.to_owned();
        let mut b = Builder::parse(raw).unwrap();
        b.change(&mut query, KeyCode::Enter);
        b.apply(&mut query);
        assert_eq!(query, raw);
        b.change(&mut query, KeyCode::Enter);
        let edit = b.edit.as_mut().unwrap();
        edit.parts[10].clear();
        assert!(edit.text().is_none());
        edit.parts[10] = "2026/12/26".into();
        edit.focus = 5;
        assert_eq!(
            edit.context().0,
            r#"status changed FROM "In Review" TO Done BY currentUser()"#
        );
        b.apply(&mut query);
        assert_eq!(
            query,
            r#"status changed FROM "In Review" TO Done BY currentUser() DURING (startOfMonth(), "2026/12/26")"#
        );
        assert!(Builder::parse("status CHANGED BY Alice BY Bob").is_none());
    }

    #[test]
    fn switching_operators_does_not_discard_predicates() {
        let mut q = r#"status CHANGED FROM Open ON "2026/01/01""#.to_owned();
        let mut b = Builder::parse(&q).unwrap();
        b.change(&mut q, KeyCode::Enter);
        let edit = b.edit.as_mut().unwrap();
        edit.parts[1] = "WAS".into();
        edit.parts[2] = "In Progress".into();
        assert!(edit.inputs().contains(&3));
        assert!(edit.text().is_none());
        edit.parts[3].clear();
        assert_eq!(
            edit.text().unwrap(),
            r#"status WAS "In Progress" ON "2026/01/01""#
        );
        edit.parts[1] = "=".into();
        assert!(edit.text().is_none());
    }

    #[test]
    fn applies_periods_inside_a_group_or_during() {
        use KeyCode::*;
        for (raw, keys, expected) in [
            (
                "project = DEV OR created = now() ORDER BY key",
                vec![
                    End,
                    Up,
                    Enter,
                    Tab,
                    Tab,
                    F(4),
                    Char('p'),
                    Home,
                    Down,
                    Down,
                    Enter,
                ],
                r#"project = DEV OR (created >= "-7d" AND created <= now()) ORDER BY key"#,
            ),
            (
                "status CHANGED",
                vec![Enter, BackTab, F(4), Char('p'), Down, Enter, Enter],
                r#"status CHANGED DURING (startOfDay("-1d"), endOfDay("-1d"))"#,
            ),
            (
                "sprint != 37",
                vec![Enter, Tab, Tab, F(4), Enter],
                "sprint NOT IN openSprints()",
            ),
            (
                "updated >= startOfWeek()",
                vec![Enter, Tab, Tab, F(4), Char('d'), Right, Esc, Enter],
                "updated >= startOfWeek()",
            ),
        ] {
            let mut browser = Browser::new(raw.into(), vec![]);
            browser.key(KeyEvent::new(Char('f'), KeyModifiers::CONTROL));
            browser.key(F(2).into());
            for key in keys {
                browser.key(key.into());
            }
            assert_eq!(browser.draft, expected);
        }
    }

    #[test]
    fn prevents_extra_clauses_in_a_single_input() {
        let mut edit = Edit::new(
            Change::Add(false),
            vec!["status".into(), "IN".into(), "(Open, Closed)".into()],
        );
        assert_eq!(edit.text().as_deref(), Some("status IN (Open, Closed)"));
        edit.parts[2] = "(Open) OR project = DEV".into();
        assert_eq!(edit.text(), None);
    }

    #[test]
    fn resolves_each_entity_once_and_skips_functions_and_free_text() {
        use crate::{Entity, Lookup};
        let mut hints = Hints::default();
        let builder = Builder::parse("assignee IN (alice, currentUser(), alice) AND status CHANGED BY bob AND sprint IN (71,71) AND fixVersion = 71 AND summary ~ secret").unwrap();
        for entity in [
            Entity::User("alice".into()),
            Entity::User("bob".into()),
            Entity::Sprint(71),
            Entity::Version(71),
        ] {
            assert_eq!(builder.missing_label(&hints), Some(entity.clone()));
            hints.receive(Lookup::Label(entity), None);
        }
        assert_eq!(builder.missing_label(&hints), None);
    }
}
