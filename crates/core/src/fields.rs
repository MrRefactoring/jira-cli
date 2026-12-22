use crate::{Failure, Profile, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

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
        .join("-")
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

pub struct Cache(Connection);

impl Cache {
    pub fn open() -> Result<Self> {
        let dir = std::env::var_os("JIRA_CACHE_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                directories::ProjectDirs::from("org", "MrRefactoring", "jira")
                    .map(|d| d.cache_dir().to_owned())
            })
            .ok_or_else(|| Failure::config("Set JIRA_CACHE_DIR"))?;
        std::fs::create_dir_all(&dir)?;
        let c = Connection::open(dir.join("cache.db"))?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS fields(scope TEXT PRIMARY KEY, expires INTEGER NOT NULL, payload TEXT NOT NULL); DELETE FROM fields WHERE expires <= unixepoch();")?;
        Ok(Self(c))
    }
    pub fn clear(&self) -> Result<usize> {
        Ok(self.0.execute("DELETE FROM fields", [])?)
    }
    pub fn count(&self) -> Result<i64> {
        Ok(self
            .0
            .query_row("SELECT COUNT(*) FROM fields", [], |r| r.get(0))?)
    }
    fn load(&self, key: &str) -> Result<Option<Vec<Field>>> {
        let text: Option<String> = self
            .0
            .query_row(
                "SELECT payload FROM fields WHERE scope=?1 AND expires>unixepoch()",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(text.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    fn save(&self, key: &str, fields: &[Field]) -> Result<()> {
        self.0.execute(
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
