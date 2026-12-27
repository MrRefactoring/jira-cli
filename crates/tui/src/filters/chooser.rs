use super::{Builder, Change, Hints, clean};
use jira::jql::parser::Kind;
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph},
};

type Pair = (String, String);

pub(crate) struct Chooser {
    name: String,
    choices: Vec<(String, String)>,
    index: usize,
    advance: Option<KeyCode>,
    pub(crate) context: Option<Pair>,
}

impl Chooser {
    pub(super) fn draw(&self, frame: &mut Frame, hints: &Hints) {
        let area = frame.area();
        let width = area.width.min(78);
        let height = area.height.min((self.choices.len().min(10) + 5) as u16);
        let rect = Rect::new(
            (area.width - width) / 2,
            (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::bordered().title(" Choose a Jira field ");
        let [name, rows, status, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(block.inner(rect));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        frame.render_widget(Paragraph::new(clean(&self.name)).bold(), name);
        let result = self
            .context
            .as_ref()
            .and_then(|pair| hints.contexts.get(pair));
        let items = self.choices.iter().map(|(id, kind)| {
            let matched =
                result.is_some_and(|ids| ids.as_ref().is_some_and(|ids| ids.contains(id)));
            let label = format!(
                "{} cf[{}]   {}",
                if matched { "*" } else { " " },
                id.trim_start_matches("customfield_"),
                clean(kind)
            );
            if matched {
                Line::from(label).green().bold()
            } else {
                Line::from(label)
            }
        });
        frame.render_stateful_widget(
            List::new(items)
                .highlight_symbol("› ")
                .highlight_style(Style::new().reversed()),
            rows,
            &mut ListState::default().with_selected(Some(self.index)),
        );
        let note = match (&self.context, result) {
            (Some((project, kind)), Some(Some(_))) => format!(
                "* On create screen for {} / {}",
                clean(project),
                clean(kind)
            ),
            (Some(_), None) => "Checking the create screen…".into(),
            (Some(_), Some(None)) => "Create screen unavailable. All matches shown.".into(),
            _ => "No unique project and issue type. All matches shown.".into(),
        };
        frame.render_widget(Paragraph::new(note).yellow(), status);
        frame.render_widget(
            Paragraph::new("↑/↓ Select   Enter Use ID   Esc Cancel"),
            help,
        );
    }
}

impl Builder {
    fn field_context(&self, change: Change) -> Option<Pair> {
        let target = self.rows.get(self.index).filter(|r| !r.sort());
        if target.is_none() && matches!(change, Change::Add(true)) {
            return None;
        }
        let mut pending = vec![0];
        let mut project = None;
        let mut issue_type = None;
        while let Some(i) = pending.pop() {
            let row = self.rows.get(i)?;
            if row.negated
                || (i == self.index && matches!(change, Change::Replace | Change::Add(true)))
            {
                continue;
            }
            match row.kind {
                Kind::And => pending.extend(self.children(i).map(|(n, _)| n)),
                Kind::Or => {
                    if let Some(target) = target
                        && !matches!(change, Change::Sort)
                    {
                        pending.extend(
                            self.children(i)
                                .filter(|(_, r)| {
                                    r.span.start <= target.span.start
                                        && target.span.end <= r.span.end
                                })
                                .map(|(n, _)| n),
                        )
                    }
                }
                Kind::Comparison => {
                    let slot = match row.parts[0].to_ascii_lowercase().as_str() {
                        "project" => &mut project,
                        "type" | "issuetype" => &mut issue_type,
                        _ => continue,
                    };
                    let raw = &row.parts[2];
                    if row.parts[1] != "="
                        || raw.contains(['(', ')', '\\'])
                        || raw.eq_ignore_ascii_case("empty")
                        || raw.eq_ignore_ascii_case("null")
                    {
                        return None;
                    }
                    let value = raw.trim_matches(['"', '\'']);
                    if slot.as_ref().is_some_and(|old| old != value) {
                        return None;
                    }
                    *slot = Some(value.to_owned());
                }
                _ => {}
            }
        }
        let project = project?;
        if !project
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return None;
        }
        Some((project, issue_type?))
    }

    pub(super) fn choose_field(&mut self, key: KeyEvent, hints: &mut Hints) -> bool {
        use KeyCode::*;
        let Some(edit) = self.edit.as_mut() else {
            return false;
        };
        if let Some(menu) = &mut hints.chooser {
            match key.code {
                Up => menu.index = menu.index.saturating_sub(1),
                Down => menu.index = (menu.index + 1).min(menu.choices.len() - 1),
                Home => menu.index = 0,
                End => menu.index = menu.choices.len() - 1,
                Esc => hints.close(),
                Enter => {
                    let id = menu.choices[menu.index]
                        .0
                        .trim_start_matches("customfield_");
                    edit.parts[0] = format!("cf[{id}]");
                    let advance = menu.advance;
                    hints.close();
                    if edit.focus == 0 {
                        edit.cursor = edit.parts[0].len();
                        if let Some(code) = advance {
                            edit.key(code.into(), hints);
                        }
                    }
                }
                _ => {}
            }
            return true;
        }
        if hints.open() || self.calendar.is_some() {
            return false;
        }
        let suggest = key.code == Null
            || (key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, Char(' ' | '@')));
        if !(key.code == Enter
            || (edit.focus == 0 && (suggest || matches!(key.code, Tab | BackTab)))
            || (edit.focus == 2 && matches!(key.code, F(3) | F(4))))
        {
            return false;
        }
        let choices = hints.fields.duplicates(&edit.field());
        if choices.len() < 2 {
            return false;
        }
        let name = edit.parts[0].trim().trim_matches(['"', '\'']).to_owned();
        let change = edit.change;
        hints.close();
        hints.chooser = Some(Chooser {
            name,
            choices,
            index: 0,
            advance: matches!(key.code, Tab | BackTab).then_some(key.code),
            context: self.field_context(change),
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Browser, Lookup, Response};
    use serde_json::json;

    #[test]
    fn only_uses_positive_constraints_in_the_selected_branch() {
        let q = "(project = DEV AND type = Task AND Cost = 1) OR (project = QA AND issuetype = 22 AND Cost = 2)";
        let mut b = Builder::parse(q).unwrap();
        b.index = 4;
        assert_eq!(
            b.field_context(Change::Replace),
            Some(("DEV".into(), "Task".into()))
        );
        b.index = 8;
        assert_eq!(
            b.field_context(Change::Replace),
            Some(("QA".into(), "22".into()))
        );
        b.index = 0;
        assert_eq!(b.field_context(Change::Add(false)), None);
        for query in [
            "project = DEV AND NOT (type = Bug)",
            "project = DEV AND project = QA AND type = Task",
            "project IN (DEV, QA) AND type = Task",
            "project = DEV AND (type = Task OR type = Bug)",
        ] {
            let b = Builder::parse(query).unwrap();
            assert_eq!(b.field_context(Change::Add(false)), None, "{query}");
        }
        let mut b = Builder::parse("project = DEV AND type = Task").unwrap();
        b.index = 2;
        assert_eq!(b.field_context(Change::Add(true)), None);
        assert_eq!(b.field_context(Change::Replace), None);
    }

    #[test]
    fn ambiguous_names_require_explicit_selection_even_without_context_access() {
        use KeyCode::*;
        let raw = "project = DEV AND type = Task";
        let mut b = Browser::new(raw.into(), vec![]);
        let fields = serde_json::from_value(json!([
            {"id":"customfield_2","name":"Cost","schema":{"type":"number"}},
            {"id":"customfield_1","name":"COST","schema":{"type":"array","items":"user"}}
        ]))
        .unwrap();
        b.hints
            .receive(Lookup::Fields, Some(Response::Fields(fields)));
        b.key(KeyEvent::new(Char('f'), KeyModifiers::CONTROL));
        for code in [
            F(2),
            Char('a'),
            Char('C'),
            Char('o'),
            Char('s'),
            Char('t'),
            Tab,
        ] {
            b.key(code.into());
        }
        let (lookup, _) = b.hints.request().unwrap();
        assert_eq!(lookup, Lookup::FieldContext("DEV".into(), "Task".into()));
        b.hints.receive(lookup, None);
        assert_eq!(b.hints.chooser.as_ref().unwrap().choices[0].1, "user[]");
        b.key(Esc.into());
        assert_eq!(
            b.builder.as_ref().unwrap().edit.as_ref().unwrap().parts[0],
            "Cost"
        );
        b.key(Tab.into());
        assert!(b.hints.request().is_none());
        for code in [Down, Enter, Tab, PageUp] {
            b.key(code.into());
        }
        assert_eq!(b.draft, raw);
        b.key(Enter.into());
        assert_eq!(b.draft, "(project = DEV AND type = Task AND cf[2] = 1)");
    }
}
