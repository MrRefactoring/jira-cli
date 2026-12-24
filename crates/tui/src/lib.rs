use jira::jql::parser::{TokenKind, parse};
use ratatui::{
    crossterm::{
        ExecutableCommand,
        event::{
            self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
            PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        },
    },
    prelude::*,
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use serde_json::Value;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Browse,
    Find,
    Query,
}

pub enum Validation {
    Valid,
    Warning(String),
    Invalid(String),
    Failed,
}

struct Browser {
    query: String,
    filter: String,
    draft: String,
    cursor: usize,
    notice: Option<Validation>,
    search_failed: bool,
    mode: Mode,
    rows: Vec<Value>,
    visible: Vec<usize>,
    selection: ListState,
    detail: bool,
    help: bool,
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn label(row: &Value, key: &str) -> String {
    clean(row[key].as_str().unwrap_or(""))
}

impl Browser {
    fn new(query: String, rows: Vec<Value>) -> Self {
        let mut state = Self {
            query,
            filter: String::new(),
            draft: String::new(),
            cursor: 0,
            notice: None,
            search_failed: false,
            mode: Mode::Browse,
            rows,
            visible: vec![],
            selection: ListState::default(),
            detail: false,
            help: false,
        };
        state.filter_rows();
        state
    }

    fn selected(&self) -> Option<&Value> {
        self.selection
            .selected()
            .and_then(|i| self.visible.get(i))
            .map(|&i| &self.rows[i])
    }

    fn filter_rows(&mut self) {
        let needle = if self.mode == Mode::Find {
            &self.draft
        } else {
            &self.filter
        }
        .to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                needle.is_empty()
                    || ["key", "summary", "status", "assignee"]
                        .iter()
                        .any(|k| label(r, k).to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        self.selection
            .select((!self.visible.is_empty()).then_some(0));
    }

    fn refresh(&mut self, query: String, rows: Vec<Value>) {
        let key = self.selected().map(|r| label(r, "key"));
        if self.query != query {
            self.filter.clear();
        }
        self.query = query;
        self.rows = rows;
        self.filter_rows();
        if let Some(key) = key
            && let Some(i) = self
                .visible
                .iter()
                .position(|&i| self.rows[i]["key"] == key)
        {
            self.selection.select(Some(i));
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let text = if self.mode == Mode::Query {
            &self.draft
        } else {
            &self.query
        };
        let parsed = parse(text);
        let mut spans = vec![Span::styled(" JQL  ", Style::new().cyan().bold())];
        let mut last = 0;
        for token in parsed.tokens() {
            let color = match token.kind {
                TokenKind::Field => Color::Cyan,
                TokenKind::Keyword | TokenKind::Operator => Color::Yellow,
                TokenKind::Function => Color::Magenta,
                TokenKind::Invalid => Color::Red,
                _ => Color::Green,
            };
            spans.push(Span::raw(clean(&text[last..token.span.start])));
            spans.push(Span::styled(clean(&text[token.span.clone()]), color));
            last = token.span.end;
        }
        spans.push(Span::raw(clean(&text[last..])));

        let line = Line::from(spans);
        let cursor = if self.mode == Mode::Query {
            6 + Span::raw(clean(&text[..self.cursor])).width()
        } else {
            0
        };
        let scroll = cursor.saturating_sub(header.width.saturating_sub(1) as usize);
        if self.mode == Mode::Query && !header.is_empty() {
            frame.set_cursor_position((header.x + (cursor - scroll) as u16, header.y));
        }
        let info = match self.mode {
            Mode::Query => parsed.diagnostics().first().map_or_else(
                || " Enter to search Jira".to_owned(),
                |d| format!(" {} at byte {}", d.message, d.span.start),
            ),
            Mode::Find => format!(
                " /{}▏{}",
                clean(&self.draft[..self.cursor]),
                clean(&self.draft[self.cursor..])
            ),
            Mode::Browse => {
                if self.filter.is_empty() {
                    String::new()
                } else {
                    format!(" /{}", clean(&self.filter))
                }
            }
        };
        let [first, second] = Layout::vertical([Constraint::Length(1); 2]).areas(header);
        frame.render_widget(Paragraph::new(line).scroll((0, scroll as u16)), first);
        let message = match &self.notice {
            Some(Validation::Valid) => " JQL valid".green(),
            Some(Validation::Warning(text)) => format!(" Jira warning: {}", clean(text)).yellow(),
            Some(Validation::Invalid(text)) => format!(" Invalid JQL: {}", clean(text)).red(),
            Some(Validation::Failed) => " Could not validate JQL with Jira".red(),
            None if self.search_failed => " Search failed. Previous results retained.".red(),
            None => info.yellow(),
        };
        frame.render_widget(Paragraph::new(message), second);
        let [left, right] = if self.detail {
            [Rect::default(), body]
        } else if body.width >= 92 {
            Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(body)
        } else {
            [body, Rect::default()]
        };
        if !left.is_empty() {
            let items = self.visible.iter().map(|&i| {
                let r = &self.rows[i];
                ListItem::new(Line::from(vec![
                    format!(" {:<12}", label(r, "key")).cyan(),
                    format!(" {:<14} ", label(r, "status")).yellow(),
                    label(r, "summary").into(),
                ]))
            });
            let block = Block::bordered().title(format!(
                " Issues  {} / {} ",
                self.visible.len(),
                self.rows.len()
            ));
            if self.visible.is_empty() {
                frame.render_widget(Paragraph::new(" No matching issues").block(block), left);
            } else {
                frame.render_stateful_widget(
                    List::new(items)
                        .block(block)
                        .highlight_style(Style::new().reversed())
                        .highlight_symbol("›"),
                    left,
                    &mut self.selection,
                );
            }
        }
        if !right.is_empty()
            && let Some(row) = self.selected()
        {
            let mut lines = vec![Line::from(label(row, "summary").bold()), Line::default()];
            if let Some(fields) = row.as_object() {
                for (key, value) in fields {
                    if !matches!(key.as_str(), "summary" | "key") && !value.is_null() {
                        let text = value
                            .as_str()
                            .map(clean)
                            .unwrap_or_else(|| clean(&value.to_string()));
                        lines.push(Line::from(vec![
                            format!("{}  ", clean(key)).cyan(),
                            text.into(),
                        ]));
                    }
                }
            }
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(Block::bordered().title(format!(" {} ", label(row, "key")))),
                right,
            );
        }
        let hint = match self.mode {
            Mode::Browse if self.help => {
                " ↑/k ↓/j Move   Home/End First/last   Enter Details   Esc Back   r Refresh   q Quit"
            }
            Mode::Browse => {
                " ↑↓ Move  Enter Details  / Find  Ctrl+F JQL  r Refresh  ? Help  q Quit"
            }
            Mode::Query => " F5 / Ctrl+Enter Validate  Enter Search  Ctrl+U Clear  Esc Cancel",
            Mode::Find => " Enter Apply  Ctrl+U Clear  Esc Cancel",
        };
        frame.render_widget(Paragraph::new(hint).reversed(), footer);
    }

    fn key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == Char('c') {
            return Action::Quit;
        }
        self.search_failed = false;
        self.notice = None;
        if self.mode != Mode::Browse {
            match key.code {
                Esc => self.mode = Mode::Browse,
                F(5) | Enter if self.mode == Mode::Query && (key.code == F(5) || ctrl) => {
                    return if self.draft.trim().is_empty() {
                        Action::Stay
                    } else {
                        Action::Validate
                    };
                }
                Enter if self.mode == Mode::Query => {
                    if !self.draft.trim().is_empty() {
                        return Action::Search(self.draft.clone());
                    }
                    return Action::Stay;
                }
                Enter => {
                    self.filter = self.draft.clone();
                    self.mode = Mode::Browse;
                }
                Char('u') if ctrl => {
                    self.draft.clear();
                    self.cursor = 0;
                }
                Home => self.cursor = 0,
                End => self.cursor = self.draft.len(),
                Left | Backspace if self.cursor > 0 => {
                    self.cursor = self.draft[..self.cursor]
                        .char_indices()
                        .next_back()
                        .unwrap()
                        .0;
                    if key.code == Backspace {
                        self.draft.remove(self.cursor);
                    }
                }
                Right if self.cursor < self.draft.len() => {
                    self.cursor += self.draft[self.cursor..].chars().next().unwrap().len_utf8()
                }
                Delete if self.cursor < self.draft.len() => {
                    self.draft.remove(self.cursor);
                }
                Char(c) if !ctrl && !c.is_control() => {
                    self.draft.insert(self.cursor, c);
                    self.cursor += c.len_utf8();
                }
                _ => return Action::Stay,
            }
            if self.mode != Mode::Query {
                self.filter_rows();
            }
            return Action::Stay;
        }
        let last = self.visible.len().saturating_sub(1);
        let i = self.selection.selected().unwrap_or_default();
        match key.code {
            Char('q') => return Action::Quit,
            Char('?') => self.help = !self.help,
            Esc if self.help => self.help = false,
            Esc if self.detail => self.detail = false,
            Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.filter_rows();
            }
            Esc => return Action::Quit,
            Char('r') => return Action::Search(self.query.clone()),
            Char('f') if ctrl => {
                self.mode = Mode::Query;
                self.draft = self.query.clone();
                self.cursor = self.draft.len();
            }
            Char('/') => {
                self.mode = Mode::Find;
                self.draft = self.filter.clone();
                self.cursor = self.draft.len();
                self.detail = false;
            }
            _ if self.visible.is_empty() => {}
            Enter => self.detail = !self.detail,
            Up | Char('k') => self.selection.select(Some(i.saturating_sub(1))),
            Down | Char('j') => self.selection.select(Some((i + 1).min(last))),
            Home | Char('g') => self.selection.select(Some(0)),
            End | Char('G') => self.selection.select(Some(last)),
            _ => {}
        }
        Action::Stay
    }
}

enum Action {
    Stay,
    Quit,
    Search(String),
    Validate,
}

struct Screen {
    enhanced: bool,
}
impl Drop for Screen {
    fn drop(&mut self) {
        if self.enhanced {
            let _ = std::io::stdout().execute(PopKeyboardEnhancementFlags);
        }
        ratatui::restore();
    }
}

pub async fn browse(
    query: String,
    refresh_seconds: u32,
    mut search: impl AsyncFnMut(String) -> Result<Vec<Value>>,
    mut validate: impl AsyncFnMut(String) -> Result<Validation>,
) -> Result<()> {
    let rows = search(query.clone()).await?;
    let mut browser = Browser::new(query, rows);
    let mut terminal = ratatui::try_init()?;
    let _screen = Screen {
        enhanced: std::io::stdout()
            .execute(PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
            ))
            .is_ok(),
    };
    let interval = Duration::from_secs(u64::from(refresh_seconds));
    let mut last = Instant::now();
    loop {
        terminal.draw(|frame| browser.draw(frame))?;
        let action = if !interval.is_zero()
            && browser.mode == Mode::Browse
            && !event::poll(interval.saturating_sub(last.elapsed()))?
        {
            Action::Search(browser.query.clone())
        } else {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => browser.key(key),
                _ => Action::Stay,
            }
        };
        match action {
            Action::Stay => {}
            Action::Quit => return Ok(()),
            Action::Validate => {
                browser.notice = Some(
                    validate(browser.draft.clone())
                        .await
                        .unwrap_or(Validation::Failed),
                );
            }
            Action::Search(query) => {
                match search(query.clone()).await {
                    Ok(rows) => {
                        browser.mode = Mode::Browse;
                        browser.search_failed = false;
                        browser.refresh(query, rows);
                    }
                    Err(_) => browser.search_failed = true,
                }
                last = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn refresh_tracks_key_and_does_not_discard_the_local_filter() {
        let a = json!({"key":"OPS-1","summary":"One"});
        let b = json!({"key":"OPS-2","summary":"Two"});
        let mut state = Browser::new("x".into(), vec![a.clone(), b.clone()]);
        state.key(key(KeyCode::Down));
        state.refresh("x".into(), vec![b.clone(), a.clone()]);
        assert_eq!(state.selection.selected(), Some(0));
        state.key(key(KeyCode::Char('/')));
        state.key(key(KeyCode::Char('t')));
        state.key(key(KeyCode::Enter));
        state.refresh("x".into(), vec![a, b]);
        assert_eq!(state.visible, vec![1]);
        assert_eq!(state.selected().unwrap()["key"], "OPS-2");
    }

    #[test]
    fn edit_unicode_without_running_a_search_before_enter() {
        let mut state = Browser::new("x = '🌳'".into(), vec![]);
        state.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for code in [KeyCode::Left, KeyCode::Backspace, KeyCode::Char('Я')] {
            assert!(matches!(state.key(key(code)), Action::Stay));
        }
        assert!(matches!(state.key(key(KeyCode::Enter)),Action::Search(q) if q=="x = 'Я'"));
        assert_eq!(state.query, "x = '🌳'");
    }
}
