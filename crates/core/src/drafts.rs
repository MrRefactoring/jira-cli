use crate::{Profile, Result, plans::open_state};
use rusqlite::{Connection, params};
use serde_json::json;

pub struct Store {
    db: Connection,
    scope: String,
}

#[derive(Clone, Copy)]
pub struct Revision {
    id: i64,
    version: i64,
}

pub struct Entry {
    pub revision: Revision,
    pub title: String,
    pub uncertain: bool,
}

impl Store {
    pub fn open(profile: &Profile, user: &str) -> Result<Self> {
        if user.trim().is_empty() {
            return Err("Missing Jira identity".into());
        }
        let db = open_state()?;
        db.busy_timeout(std::time::Duration::from_millis(200))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS tui_drafts(
            id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, version INTEGER NOT NULL,
            title TEXT NOT NULL, payload TEXT NOT NULL, uncertain INTEGER NOT NULL, expires INTEGER NOT NULL
        ); DELETE FROM tui_drafts WHERE expires<=unixepoch();")?;
        Ok(Self {
            db,
            scope: json!([profile.host, profile.deployment, profile.profile, user]).to_string(),
        })
    }
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(
            "SELECT id,version,title,uncertain FROM tui_drafts
             WHERE scope=?1 AND expires>unixepoch() ORDER BY expires DESC,id DESC",
        )?;
        Ok(stmt
            .query_map([&self.scope], |r| {
                Ok(Entry {
                    revision: Revision {
                        id: r.get(0)?,
                        version: r.get(1)?,
                    },
                    title: r.get(2)?,
                    uncertain: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn read(&self, r: Revision) -> Result<String> {
        Ok(self.db.query_row(
            "SELECT payload FROM tui_drafts
             WHERE scope=?1 AND id=?2 AND version=?3 AND expires>unixepoch()",
            params![self.scope, r.id, r.version],
            |row| row.get(0),
        )?)
    }
    pub fn save(
        &self,
        revision: Option<Revision>,
        title: &str,
        payload: &str,
        uncertain: bool,
    ) -> Result<Revision> {
        if let Some(r) = revision {
            let count = self.db.execute(
                "UPDATE tui_drafts SET title=?1,payload=?2,uncertain=?3,
              expires=unixepoch('now','+7 days'),version=version+1
              WHERE scope=?4 AND id=?5 AND version=?6",
                params![title, payload, uncertain, self.scope, r.id, r.version],
            )?;
            if count != 1 {
                return Err("Draft changed".into());
            }
            return Ok(Revision {
                id: r.id,
                version: r.version + 1,
            });
        }
        self.db.execute(
            "INSERT INTO tui_drafts(scope,version,title,payload,uncertain,expires)
          VALUES(?1,1,?2,?3,?4,unixepoch('now','+7 days'))",
            params![self.scope, title, payload, uncertain],
        )?;
        Ok(Revision {
            id: self.db.last_insert_rowid(),
            version: 1,
        })
    }
    pub fn remove(&self, r: Revision) -> Result<()> {
        if self.db.execute(
            "DELETE FROM tui_drafts WHERE scope=?1 AND id=?2 AND version=?3",
            params![self.scope, r.id, r.version],
        )? != 1
        {
            return Err("Draft changed".into());
        }
        Ok(())
    }
}
