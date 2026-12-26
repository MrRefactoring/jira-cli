use super::{
    Action, Browser, CreatePage, CreateReply, CreateRequest, IssueAction, IssueForm, Result, clean,
    create, issue_actions,
};
use jira_rs_cli_core::drafts::{Entry, Revision, Store};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize)]
enum Snapshot {
    Page(CreatePage),
    Issue {
        key: String,
        id: String,
        comment: bool,
        form: IssueForm,
    },
}

impl Snapshot {
    fn title(&self) -> String {
        match self {
            Self::Page(p) => match &p.edit {
                Some((key, _, _)) => format!("Edit fields · {key}"),
                None => {
                    let label = p
                        .fields
                        .iter()
                        .find(|f| matches!(f.key.as_str(), "project" | "summary"))
                        .map_or("", |f| f.value.as_str());
                    format!(
                        "Create · {} {}",
                        p.project,
                        label.chars().take(50).collect::<String>()
                    )
                }
            },
            Self::Issue { key, comment, .. } => {
                format!("{} · {key}", if *comment { "Comment" } else { "Edit" })
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Drafts {
    store: Option<Store>,
    entries: Vec<Entry>,
    selected: Option<usize>,
    confirm: bool,
    last: Option<String>,
    revision: Option<Revision>,
    pending: Option<Instant>,
    uncertain: bool,
    pub failed: bool,
}

impl Drafts {
    pub fn init(&mut self, store: Option<Result<Store>>) {
        match store {
            Some(Ok(db)) => {
                self.store = Some(db);
                self.failed = self.refresh().is_err();
            }
            Some(Err(_)) => self.failed = true,
            None => {}
        }
    }

    fn refresh(&mut self) -> Result<()> {
        if let Some(db) = &self.store {
            self.entries = db.entries()?;
        }
        Ok(())
    }

    pub fn available(&self) -> bool {
        !self.entries.is_empty() && self.last.is_none()
    }
    pub fn open(&self) -> bool {
        self.selected.is_some()
    }

    pub fn show(&mut self) {
        if self.store.is_none() {
            return;
        }
        self.failed = self.refresh().is_err();
        self.selected = Some(0);
        self.confirm = false;
    }

    pub fn key(&mut self, key: KeyCode) -> Action {
        use KeyCode::*;
        let i = self.selected.unwrap_or_default();
        let confirm = std::mem::take(&mut self.confirm);
        match key {
            Esc => self.selected = None,
            Up => self.selected = Some(i.saturating_sub(1)),
            Down => self.selected = Some((i + 1).min(self.entries.len().saturating_sub(1))),
            Enter if i < self.entries.len() => return Action::Resume,
            Delete if i < self.entries.len() => {
                if confirm {
                    let db = self.store.as_ref().unwrap();
                    self.failed =
                        db.remove(self.entries[i].revision).is_err() || self.refresh().is_err();
                    self.selected = Some(i.min(self.entries.len().saturating_sub(1)));
                } else {
                    self.confirm = true
                }
            }
            _ => {}
        }
        Action::Stay
    }

    pub fn draw(&self, frame: &mut Frame) {
        let Some(i) = self.selected else { return };
        let area = frame.area();
        let w = area.width.min(78);
        let h = area.height.min(16);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let block = Block::bordered().title(" Local drafts ");
        let [list, help] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(block.inner(rect));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let rows = self.entries.iter().map(|e| {
            format!(
                "{}{}",
                if e.uncertain { "Check Jira · " } else { "" },
                clean(&e.title)
            )
        });
        frame.render_stateful_widget(
            List::new(rows).highlight_style(Style::new().reversed()),
            list,
            &mut ListState::default().with_selected(Some(i)),
        );
        let hint = if self.failed {
            "Draft unavailable. Esc to close."
        } else if self.entries.is_empty() {
            "No drafts. Esc to close."
        } else if self.confirm {
            "Press Delete again to discard this draft."
        } else {
            "Enter Restore   Delete Discard   Esc Close"
        };
        frame.render_widget(Paragraph::new(hint).yellow(), help);
    }

    pub fn wait(&self) -> Option<Duration> {
        self.pending
            .map(|t| t.saturating_duration_since(Instant::now()))
    }

    fn flush(&mut self, uncertain: bool) -> Result<()> {
        let (Some(db), Some(data)) = (&self.store, &self.last) else {
            return Ok(());
        };
        if self.pending.take().is_none() && !uncertain {
            return Ok(());
        }
        let title = serde_json::from_str::<Snapshot>(data)?.title();
        self.revision = Some(db.save(self.revision, &title, data, uncertain)?);
        self.uncertain = uncertain;
        self.refresh()
    }

    pub fn active(&self) -> bool {
        self.revision.is_some()
    }
    pub fn save(&mut self, uncertain: bool) {
        if self.pending.is_some() || uncertain {
            self.failed = self.flush(uncertain).is_err();
        }
    }

    fn finish(&mut self) {
        self.last = None;
        self.pending = None;
        if let Some(r) = self.revision.take()
            && !self.uncertain
        {
            self.failed =
                self.store.as_ref().unwrap().remove(r).is_err() || self.refresh().is_err();
        }
        self.uncertain = false;
    }
}

impl Browser {
    fn snapshot(&self) -> Option<Snapshot> {
        if let Some(dialog) = &self.create {
            return Some(Snapshot::Page(dialog.snapshot()));
        }
        let req = &self.issue_menu.as_ref()?.request;
        if !matches!(req.action, IssueAction::Edit | IssueAction::Comment) {
            return None;
        }
        Some(Snapshot::Issue {
            key: req.key.clone(),
            id: req.id.clone(),
            comment: req.action == IssueAction::Comment,
            form: req.form.clone()?,
        })
    }

    pub(super) fn track(&mut self, saved: bool) {
        if self.drafts.store.is_none() {
            return;
        }
        let Some(snapshot) = self.snapshot() else {
            if saved {
                self.drafts.uncertain = false;
            }
            self.drafts.finish();
            return;
        };
        let Ok(data) = serde_json::to_string(&snapshot) else {
            self.drafts.failed = true;
            return;
        };
        let d = &mut self.drafts;
        let blocked = self.create.as_ref().is_some_and(|f| f.blocked)
            || self.issue_menu.as_ref().is_some_and(|f| f.blocked);
        if d.uncertain && !blocked {
            d.pending = Some(Instant::now());
            d.save(false);
        }
        if d.last.as_ref().is_some_and(|old| *old != data) && !blocked {
            d.pending = Some(Instant::now() + Duration::from_millis(350));
        }
        d.last = Some(data);
    }

    pub(super) async fn resume(
        &mut self,
        create: &impl AsyncFn(CreateRequest) -> CreateReply,
    ) -> Result<()> {
        let d = &mut self.drafts;
        let entry = &d.entries[d.selected.ok_or("Missing selection")?];
        let payload = d
            .store
            .as_ref()
            .ok_or("Missing store")?
            .read(entry.revision)?;
        let warning = "Outcome unknown. Check Jira before retrying.";
        match serde_json::from_str(&payload)? {
            Snapshot::Page(page) => {
                if page.fields.is_empty() {
                    return Err("Empty draft".into());
                }
                let CreateReply::Page(page) = create(CreateRequest::Restore(page)).await else {
                    return Err("Cannot load fields".into());
                };
                let mut dialog = create::Dialog::new(page);
                if entry.uncertain {
                    dialog.fail(warning.into(), true)
                }
                self.create = Some(dialog)
            }
            Snapshot::Issue {
                key,
                id,
                comment,
                form,
            } => {
                let mut menu = issue_actions::Menu::restored(key, id, comment, form);
                if entry.uncertain {
                    menu.fail(warning, true)
                }
                self.issue_menu = Some(menu)
            }
        }
        d.revision = Some(entry.revision);
        d.uncertain = entry.uncertain;
        d.selected = None;
        d.failed = false;
        Ok(())
    }
}
