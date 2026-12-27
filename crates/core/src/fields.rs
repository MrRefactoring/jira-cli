use crate::{Failure, Profile, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Field {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub schema: Value,
}

fn slug(name: &str) -> String {
    name.split(|ch: char| !ch.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("")
        .to_lowercase()
}

pub fn find<'a>(fields: &'a [Field], name: &str) -> Result<&'a Field> {
    if let Some(f) = fields.iter().find(|f| f.id == name) {
        return Ok(f);
    }
    let key = slug(name);
    let mut matches = fields.iter().filter(|f| slug(&f.name) == key);
    let first = matches.next().ok_or_else(|| {
        Failure(
            5,
            "UNKNOWN_FIELD",
            "Unknown field. Run jira field list.".into(),
        )
    })?;
    if matches.next().is_some() {
        return Err(Failure(
            7,
            "AMBIGUOUS_FIELD",
            "Multiple fields share that name. Specify the field ID.".into(),
        )
        .into());
    }
    Ok(first)
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS fields(scope TEXT PRIMARY KEY, expires INTEGER NOT NULL, payload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS jql_labels(
    scope TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
    expires INTEGER NOT NULL, PRIMARY KEY(scope,kind,id)
);";

pub struct Cache {
    db: Connection,
    _lock: fs::File,
}

pub enum CacheStatus {
    Missing,
    Healthy,
    Corrupt,
    Rebuilt(PathBuf),
}

fn cache_dir() -> Result<PathBuf> {
    std::env::var_os("JIRA_CACHE_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("org", "MrRefactoring", "jira")
                .map(|d| d.cache_dir().to_owned())
        })
        .ok_or_else(|| Failure::config("Set JIRA_CACHE_DIR").into())
}

fn cache_lock(dir: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("cache.db.lock"))?)
}

fn valid_cache(path: &Path) -> rusqlite::Result<bool> {
    use rusqlite::OpenFlags;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let result: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if result != "ok" {
        return Ok(false);
    }
    let mut statement = db.prepare("SELECT payload FROM fields WHERE expires > unixepoch()")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(0)?;
        if serde_json::from_str::<Vec<Field>>(&payload).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inspect(path: &Path) -> Result<CacheStatus> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CacheStatus::Missing),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() {
        return Err("Expected a regular cache file".into());
    }
    for ext in ["db-wal", "db-shm", "db-journal"] {
        if path.with_extension(ext).try_exists()? {
            return Err("SQLite journal present".into());
        }
    }
    if meta.len() == 0 {
        return Ok(CacheStatus::Corrupt);
    }
    match valid_cache(path) {
        Ok(true) => Ok(CacheStatus::Healthy),
        Ok(false) => Ok(CacheStatus::Corrupt),
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ) =>
        {
            Ok(CacheStatus::Corrupt)
        }
        Err(e) => Err(e.into()),
    }
}

impl Cache {
    pub fn diagnose(repair: bool) -> Result<CacheStatus> {
        let dir = cache_dir()?;
        #[cfg(unix)]
        let dir = match dir.canonicalize() {
            Ok(dir) => dir,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CacheStatus::Missing),
            Err(e) => return Err(e.into()),
        };
        let path = dir.join("cache.db");
        let status = inspect(&path)?;
        if !repair || !matches!(status, CacheStatus::Corrupt) {
            return Ok(status);
        }
        let lock = cache_lock(&dir)?;
        lock.try_lock()?;
        let status = inspect(&path)?;
        if !matches!(status, CacheStatus::Corrupt) {
            return Ok(status);
        }
        let fresh = tempfile::NamedTempFile::new_in(&dir)?;
        Connection::open(fresh.path())?.execute_batch(SCHEMA)?;
        fresh.as_file().sync_all()?;
        if !valid_cache(fresh.path())? {
            return Err("Invalid replacement cache".into());
        }
        let mut backup = tempfile::Builder::new()
            .prefix("cache.db.")
            .suffix(".bak")
            .tempfile_in(&dir)?;
        std::io::copy(&mut fs::File::open(&path)?, &mut backup)?;
        backup.as_file().sync_all()?;
        let (_, saved) = backup.keep()?;
        fresh.persist(&path)?;
        Ok(CacheStatus::Rebuilt(saved))
    }

    pub fn open() -> Result<Self> {
        let cache = Self::connect()?;
        cache
            .db
            .execute("DELETE FROM fields WHERE expires <= unixepoch()", [])?;
        cache
            .db
            .execute("DELETE FROM jql_labels WHERE expires <= unixepoch()", [])?;
        Ok(cache)
    }
    fn connect() -> Result<Self> {
        let dir = cache_dir()?;
        fs::create_dir_all(&dir)?;
        let lock = cache_lock(&dir)?;
        lock.try_lock_shared()?;
        #[cfg(unix)]
        let dir = dir.canonicalize()?;
        let path = dir.join("cache.db");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
                return Err("Expected a regular cache file".into());
            }
            let file = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(&path)?;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        let db = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA secure_delete=ON;")?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db, _lock: lock })
    }
    pub fn manage(profile: Option<&str>, kind: Option<&str>, clear: bool) -> Result<(i64, i64)> {
        let cache = Self::connect()?;
        let tx = cache.db.unchecked_transaction()?;
        let apply = |table: &str| -> Result<i64> {
            let filter = "?1 IS NULL OR json_extract(scope, '$[2]') = ?1";
            let count = tx.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE ({filter}) AND expires > unixepoch()"),
                [profile],
                |row| row.get(0),
            )?;
            if clear {
                tx.execute(&format!("DELETE FROM {table} WHERE {filter}"), [profile])?;
            }
            Ok(count)
        };
        let counts = match kind {
            Some("fields") => (apply("fields")?, 0),
            Some("labels") => (0, apply("jql_labels")?),
            None => (apply("fields")?, apply("jql_labels")?),
            Some(_) => return Err("Unknown cache kind".into()),
        };
        tx.commit()?;
        Ok(counts)
    }
    pub fn label(&self, scope: &str, kind: &str, id: &str) -> Result<Option<String>> {
        Ok(self.db.query_row(
            "SELECT name FROM jql_labels WHERE scope=?1 AND kind=?2 AND id=?3 AND expires>unixepoch()",
            params![scope,kind,id],
            |r|r.get(0),
        ).optional()?)
    }
    pub fn save_label(&self, scope: &str, kind: &str, id: &str, name: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO jql_labels(scope,kind,id,name,expires) VALUES (?1,?2,?3,?4,unixepoch()+3600)",
            params![scope,kind,id,name],
        )?;
        Ok(())
    }
    fn load(&self, key: &str) -> Result<Option<Vec<Field>>> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM fields WHERE scope=?1 AND expires>unixepoch()",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(text.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    fn save(&self, key: &str, fields: &[Field]) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO fields VALUES (?1,unixepoch()+3600,?2)",
            params![key, serde_json::to_string(fields)?],
        )?;
        Ok(())
    }
}

pub async fn list(
    p: &Profile,
    refresh: bool,
    no_cache: bool,
    lookup: Option<&str>,
) -> Result<Vec<Field>> {
    let client = p.client(&p.deployment)?;
    let cache = if no_cache {
        None
    } else {
        let path = if p.deployment == "dc" {
            "/rest/api/2/myself"
        } else {
            "/rest/api/3/myself"
        };
        let identity = client.get(path).send_raw().await?;
        let user = identity
            .get("accountId")
            .or_else(|| identity.get("key"))
            .or_else(|| identity.get("name"))
            .and_then(Value::as_str);
        if let Some(account) = user {
            let key =
                json!([p.host, p.deployment, p.profile, account, p.default_project]).to_string();
            let cache = Cache::open()?;
            if !refresh
                && let Some(data) = cache.load(&key)?
                && lookup.is_none_or(|name| find(&data, name).is_ok())
            {
                return Ok(data);
            }
            Some((cache, key))
        } else {
            None
        }
    };
    let raw = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .issue_fields()
            .get_fields()
            .send_raw()
            .await?
    } else {
        jira::cloud::CloudClient::new(client)
            .issue_fields()
            .get_fields()
            .send_raw()
            .await?
    };
    let fields: Vec<Field> = serde_json::from_value(raw)?;
    if let Some((cache, key)) = cache {
        cache.save(&key, &fields)?
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_fields_require_ids() {
        let fields: Vec<Field> = serde_json::from_value(
            json!([{"id":"a","name":"Story Points"},{"id":"b","name":"Story points"}]),
        )
        .unwrap();
        assert_eq!(find(&fields[..1], "story-points").unwrap().id, "a");
        assert!(find(&fields, "Story Points").is_err());
        assert_eq!(find(&fields, "b").unwrap().id, "b");
    }
}
