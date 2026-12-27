use super::{Browser, clean};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, Clear, Paragraph, Wrap},
};
use serde_json::Value;

pub struct Conflict {
    pub key: String,
    pub name: String,
    pub base: String,
    pub local: String,
    pub remote: String,
    pub current: Value,
}

pub(super) struct Dialog {
    fields: Vec<Conflict>,
    choices: Vec<bool>,
    scroll: u16,
}

impl Dialog {
    pub fn new(fields: Vec<Conflict>) -> Self {
        Self {
            fields,
            choices: vec![],
            scroll: 0,
        }
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let width = area.width.min(118);
        let height = area.height.min(36);
        let rect = Rect::new(
            (area.width - width) / 2,
            (area.height - height) / 2,
            width,
            height,
        );
        let i = self.choices.len();
        let field = &self.fields[i];
        let block = Block::bordered().title(format!(
            " Jira changed · {}/{} · {} ",
            i + 1,
            self.fields.len(),
            clean(&field.name)
        ));
        let [content, help] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(block.inner(rect));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let mut lines = vec![];
        for (heading, value) in [
            ("Original", &field.base),
            ("Local", &field.local),
            ("Jira", &field.remote),
        ] {
            lines.push(Line::from(heading).bold().cyan());
            if value.is_empty() {
                lines.push(Line::from("(empty)").dim())
            } else {
                lines.extend(value.split('\n').map(|s| Line::from(clean(s))))
            }
            lines.push(Line::default());
        }
        let text = Paragraph::new(lines).wrap(Wrap { trim: false });
        self.scroll = self.scroll.min(
            text.line_count(content.width)
                .saturating_sub(content.height.into())
                .min(u16::MAX as usize) as u16,
        );
        frame.render_widget(text.scroll((self.scroll, 0)), content);
        frame.render_widget(
            Paragraph::new("L Local   J Jira   ↑↓ Scroll   Esc Cancel choices").yellow(),
            help,
        );
    }
}
impl Browser {
    pub(super) fn conflict_key(&mut self, key: KeyCode) {
        use KeyCode::*;
        let dialog = self.conflicts.as_mut().unwrap();
        match key {
            Esc => {
                self.conflicts = None;
                return;
            }
            Down => dialog.scroll = dialog.scroll.saturating_add(1),
            Up => dialog.scroll = dialog.scroll.saturating_sub(1),
            PageDown => dialog.scroll = dialog.scroll.saturating_add(6),
            PageUp => dialog.scroll = dialog.scroll.saturating_sub(6),
            Home => dialog.scroll = 0,
            End => dialog.scroll = u16::MAX,
            Char(c @ ('l' | 'L' | 'j' | 'J')) => {
                dialog.choices.push(matches!(c, 'j' | 'J'));
                dialog.scroll = 0;
            }
            _ => return,
        }
        if dialog.choices.len() == dialog.fields.len() {
            let dialog = self.conflicts.take().unwrap();
            for (field, remote) in dialog.fields.into_iter().zip(dialog.choices) {
                if let Some(page) = &mut self.create {
                    page.resolve(field, remote)
                } else if let Some(menu) = &mut self.issue_menu {
                    menu.resolve(field, remote)
                }
            }
        }
    }
}
