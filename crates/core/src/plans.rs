use crate::{Failure, Result, config_path};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub struct Plans(Connection);
pub struct Plan {
    pub ids: Vec<String>,
    pub changes: Option<Value>,
    pub done: usize,
    pub status: String,
    pub task: Option<String>,
}

pub(crate) fn open_state() -> Result<Connection> {
    let path = config_path()?.with_file_name("state.db");
    let dir = path.parent().ok_or("Missing state directory")?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA secure_delete=ON;")?;
    Ok(db)
}

impl Plans {
    pub fn open() -> Result<Self> {
        let db = Self(open_state()?);
        db.0.execute_batch("
            CREATE TABLE IF NOT EXISTS plans(
                id TEXT PRIMARY KEY, scope TEXT NOT NULL, operation TEXT NOT NULL,
                ids TEXT NOT NULL, changes TEXT, done INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'ready', task TEXT, expires INTEGER NOT NULL
            );
            UPDATE plans SET changes=NULL,status='expired' WHERE expires<=unixepoch() AND changes IS NOT NULL;")?;
        Ok(db)
    }
    pub fn save(&self, scope: &str, op: &str, ids: &[String], changes: &Value) -> Result<String> {
        if ids.is_empty() {
            return Err("No issues matched the query".into());
        }
        Ok(self.0.query_row("INSERT INTO plans(id,scope,operation,ids,changes,expires) VALUES(lower(hex(randomblob(12))),?1,?2,?3,?4,unixepoch()+86400) RETURNING id",
            params![scope,op,serde_json::to_string(ids)?,changes.to_string()],|r|r.get(0))?)
    }
    pub fn get(&self, scope: &str, op: &str, id: &str) -> Result<Plan> {
        let (ids,changes,done,status,task)=self.0.query_row("SELECT ids,changes,done,status,task FROM plans WHERE id=?1 AND scope=?2 AND operation=?3",
            params![id,scope,op],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,i64>(2)?,r.get(3)?,r.get(4)?))).optional()?
            .ok_or_else(||Failure(5,"NOT_FOUND","Unknown plan for this site, profile, account and command".into()))?;
        Ok(Plan {
            ids: serde_json::from_str(&ids)?,
            changes: changes.map(|s| serde_json::from_str(&s)).transpose()?,
            done: done.try_into()?,
            status,
            task,
        })
    }
    pub fn submission_lock(&self) -> Result<std::fs::File> {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(config_path()?.with_file_name("submission.lock"))?;
        lock.try_lock().map_err(|_| {
            Failure(
                6,
                "CONFLICT",
                "A submission is in progress. Try again after it finishes.".into(),
            )
        })?;
        Ok(lock)
    }

    pub fn reconcile(&self, id: &str, plan: &Plan, remaining: &[String]) -> Result<Option<String>> {
        let tx = self.0.unchecked_transaction()?;
        let next = if remaining.is_empty() {
            None
        } else {
            Some(tx.query_row(
                "INSERT INTO plans(id,scope,operation,ids,changes,expires)
                 SELECT lower(hex(randomblob(12))),scope,operation,?2,json_set(changes,'$.recheck',json('true')),unixepoch()+86400
                 FROM plans WHERE id=?1 RETURNING id",
                params![id,serde_json::to_string(remaining)?],|r|r.get::<_,String>(0))?)
        };
        let status = if next.is_some() {
            "replaced"
        } else {
            "complete"
        };
        self.changed(tx.execute(
            "UPDATE plans SET status=?2,changes=NULL,done=?3
             WHERE id=?1 AND status=?4 AND done=?5 AND expires>unixepoch()",
            params![
                id,
                status,
                i64::try_from(plan.ids.len() - remaining.len())?,
                plan.status,
                i64::try_from(plan.done)?
            ],
        )?)?;
        tx.commit()?;
        Ok(next)
    }

    pub fn claim(&self, id: &str, done: usize) -> Result<()> {
        self.changed(self.0.execute("UPDATE plans SET status='submitting' WHERE id=?1 AND done=?2 AND status='ready' AND expires>unixepoch()",params![id,i64::try_from(done)?])?)
    }
    pub fn stop_delete(&self, id: &str, done: usize) -> Result<()> {
        self.changed(self.0.execute("UPDATE plans SET status='unconfirmed',changes=NULL WHERE operation='delete' AND id=?1 AND done=?2 AND status='submitting'",params![id,i64::try_from(done)?])?)
    }
    pub fn finish_verified(&self, id: &str, done: usize, end: usize) -> Result<()> {
        self.changed(self.0.execute(
            "UPDATE plans SET status=CASE WHEN ?3=json_array_length(ids) THEN 'complete' ELSE 'ready' END,
             changes=CASE WHEN ?3=json_array_length(ids) THEN NULL ELSE changes END,done=?3
             WHERE id=?1 AND status='submitting' AND done=?2 AND expires>unixepoch()
             AND ?3>done AND ?3<=json_array_length(ids)",
             params![id,i64::try_from(done)?,i64::try_from(end)?])?)
    }
    pub fn submitted(&self, id: &str, task: &str) -> Result<()> {
        self.changed(self.0.execute(
            "UPDATE plans SET status='tracking',task=?2 WHERE id=?1 AND status='submitting'",
            params![id, task],
        )?)
    }
    pub fn finish_batch(&self, id: &str, task: &str, done: usize, complete: bool) -> Result<()> {
        self.changed(self.0.execute("UPDATE plans SET status=CASE WHEN ?4 THEN 'complete' ELSE 'ready' END,done=?3,changes=CASE WHEN ?4 THEN NULL ELSE changes END,task=CASE WHEN ?4 THEN task ELSE NULL END WHERE id=?1 AND status='tracking' AND task=?2",params![id,task,i64::try_from(done)?,complete])?)
    }
    fn changed(&self, count: usize) -> Result<()> {
        if count != 1 {
            return Err(Failure(
                6,
                "CONFLICT",
                "Plan expired or changed. Inspect the plan before continuing.".into(),
            )
            .into());
        }
        Ok(())
    }
    pub fn list(&self) -> Result<Value> {
        let mut stmt=self.0.prepare("SELECT id,operation,json_array_length(ids),done,status,task,expires FROM plans ORDER BY expires DESC")?;
        let items=stmt.query_map([],|r|Ok(json!({"planId":r.get::<_,String>(0)?,"operation":r.get::<_,String>(1)?,"count":r.get::<_,i64>(2)?,"done":r.get::<_,i64>(3)?,"status":r.get::<_,String>(4)?,"taskId":r.get::<_,Option<String>>(5)?,"expiresAt":r.get::<_,i64>(6)?})))?;
        Ok(Value::Array(items.collect::<rusqlite::Result<_>>()?))
    }
    pub fn clear(&self, id: &str) -> Result<usize> {
        Ok(self.0.execute(
            "DELETE FROM plans WHERE id=?1 AND status!='submitting'",
            [id],
        )?)
    }
}
