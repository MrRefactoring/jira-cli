use super::{Action, Screen, clean};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    crossterm::{
        ExecutableCommand,
        event::{
            KeyCode, KeyEvent, KeyModifiers, KeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        },
        terminal::{EnterAlternateScreen, enable_raw_mode},
    },
    prelude::*,
    widgets::{Block, Paragraph, Wrap},
};
use std::{env, fs, process::Command};

pub(super) const HELP: &str = "F4 Preview   Ctrl+E Editor   Ctrl+S Save   Esc Cancel";

#[derive(Default)]
pub(super) struct Preview {
    full: bool,
    offset: u16,
    error: Option<&'static str>,
}

pub(super) struct Draft<'a> {
    pub text: &'a mut String,
    pub cursor: &'a mut usize,
    pub preview: &'a mut Preview,
}

impl Draft<'_> {
    pub fn key(&mut self, key: KeyEvent) -> Option<Action> {
        use KeyCode::*;
        let p = &mut self.preview;
        p.error = None;
        match key.code {
            F(4) => {
                p.full = !p.full;
                p.offset = 0;
            }
            Esc if p.full => p.full = false,
            Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Some(Action::Editor);
            }
            Down if p.full => p.offset = p.offset.saturating_add(1),
            Up if p.full => p.offset = p.offset.saturating_sub(1),
            PageDown if p.full => p.offset = p.offset.saturating_add(5),
            PageUp if p.full => p.offset = p.offset.saturating_sub(5),
            Home if p.full => p.offset = 0,
            _ if !p.full => return None,
            _ => {}
        }
        Some(Action::Stay)
    }

    pub fn external(
        &mut self,
        terminal: &mut ratatui::DefaultTerminal,
        screen: &mut Screen,
    ) -> super::Result<()> {
        let Some(command) = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|k| env::var(k).ok())
            .find(|v| !v.trim().is_empty())
            .and_then(|v| shlex::split(&v))
            .filter(|v| !v.is_empty())
        else {
            self.preview.error = Some("Set VISUAL or EDITOR to an editor command.");
            return Ok(());
        };
        let Ok(file) = tempfile::Builder::new()
            .prefix("jira-")
            .suffix(".md")
            .tempfile()
        else {
            self.preview.error = Some("Cannot create editor file.");
            return Ok(());
        };
        let path = file.into_temp_path();
        if fs::write(&path, self.text.as_bytes()).is_err() {
            self.preview.error = Some("Cannot write editor file.");
            return Ok(());
        }
        terminal.show_cursor()?;
        screen.leave();
        let status = Command::new(&command[0])
            .args(&command[1..])
            .arg(&path)
            .status();
        enable_raw_mode()?;
        std::io::stdout().execute(EnterAlternateScreen)?;
        screen.enhanced = std::io::stdout()
            .execute(PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
            ))
            .is_ok();
        let size = terminal.size()?;
        terminal.resize(Rect::new(0, 0, size.width, size.height))?;
        if status.is_ok_and(|s| s.success())
            && let Ok(value) = fs::read_to_string(&path)
        {
            *self.text = value.replace("\r\n", "\n");
            *self.cursor = self.text.len();
            *self.preview = Preview::default()
        } else {
            self.preview.error = Some("Editor failed. Draft unchanged.");
        }
        Ok(())
    }
}

pub(super) fn input(frame: &mut Frame, area: Rect, text: &str, cursor: usize) {
    let mut value = text.to_owned();
    value.insert(cursor, '▏');
    let prefix = value[..cursor + '▏'.len_utf8()]
        .split('\n')
        .map(|s| Line::from(clean(s)))
        .collect::<Vec<_>>();
    let end = Paragraph::new(prefix)
        .wrap(Wrap { trim: false })
        .line_count(area.width);
    let lines = value
        .split('\n')
        .map(|s| Line::from(clean(s)))
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((end.saturating_sub(area.height.into()) as u16, 0)),
        area,
    );
}

impl Preview {
    pub fn hint(&self) -> &'static str {
        self.error.unwrap_or(if self.full {
            "F4/Esc Edit   ↑↓ Scroll   Ctrl+E Editor"
        } else {
            HELP
        })
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, text: &str, cursor: usize) {
        let pane = if self.full {
            area
        } else if frame.area().width >= 104 {
            let [left, right] = Layout::horizontal([Constraint::Percentage(50); 2]).areas(area);
            input(frame, left, text, cursor);
            right
        } else {
            return input(frame, area, text, cursor);
        };
        let block = Block::bordered().title(" Preview ").cyan();
        let inner = block.inner(pane);
        frame.render_widget(block, pane);
        let content = Paragraph::new(render(text)).wrap(Wrap { trim: false });
        let count = content.line_count(inner.width);
        let end = count
            .saturating_sub(usize::from(inner.height))
            .min(u16::MAX as usize) as u16;
        let offset = if self.full {
            self.offset = self.offset.min(end);
            self.offset
        } else {
            (end as usize * cursor / text.len().max(1)) as u16
        };
        frame.render_widget(content.scroll((offset, 0)), inner);
    }
}

fn render(text: &str) -> Vec<Line<'static>> {
    let mut lines = vec![];
    let mut line = Line::default();
    let mut styles = vec![];
    let mut style = Style::new();
    let mut lists = Vec::new();
    let flush = |line: &mut Line<'static>, lines: &mut Vec<Line<'static>>| {
        if !line.spans.is_empty() {
            lines.push(std::mem::take(line));
        }
    };
    for event in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES) {
        match event {
            Event::Start(tag) => {
                styles.push(style);
                match tag {
                    Tag::Heading { .. } | Tag::TableHead => style = style.bold().cyan(),
                    Tag::Strong => style = style.bold(),
                    Tag::Emphasis => style = style.italic(),
                    Tag::Strikethrough => style = style.crossed_out(),
                    Tag::CodeBlock(_) => style = style.yellow(),
                    Tag::Link { .. } | Tag::Image { .. } => style = style.blue().underlined(),
                    Tag::BlockQuote(_) => {
                        line.push_span("│ ".dark_gray());
                        style = style.italic();
                    }
                    Tag::List(n) => {
                        flush(&mut line, &mut lines);
                        lists.push(n);
                    }
                    Tag::Item => {
                        let prefix = match lists.last_mut() {
                            Some(Some(n)) => {
                                let label = format!("{n}. ");
                                *n = n.saturating_add(1);
                                label
                            }
                            _ => "• ".into(),
                        };
                        line.push_span(
                            format!("{}{prefix}", "  ".repeat(lists.len().saturating_sub(1)))
                                .cyan(),
                        );
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                style = styles.pop().unwrap_or_default();
                match tag {
                    TagEnd::List(_) => {
                        lists.pop();
                    }
                    TagEnd::TableCell => line.push_span(" │ ".dark_gray()),
                    TagEnd::Paragraph
                    | TagEnd::Heading(_)
                    | TagEnd::Item
                    | TagEnd::CodeBlock
                    | TagEnd::TableHead
                    | TagEnd::TableRow
                    | TagEnd::HtmlBlock => flush(&mut line, &mut lines),
                    _ => {}
                }
            }
            Event::Code(v) => line.push_span(clean(&v).yellow()),
            Event::Text(v) | Event::Html(v) | Event::InlineHtml(v) => {
                for (i, part) in v.split('\n').enumerate() {
                    if i > 0 {
                        lines.push(std::mem::take(&mut line));
                    }
                    if !part.is_empty() {
                        line.push_span(Span::styled(clean(part), style));
                    }
                }
            }
            Event::SoftBreak | Event::HardBreak => lines.push(std::mem::take(&mut line)),
            Event::Rule => lines.push(Line::from("────────")),
            _ => {}
        }
    }
    flush(&mut line, &mut lines);
    lines
}
