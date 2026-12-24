use crate::{Profile, Result, config_path, plans::open_state};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;

fn scope(profile: &Profile) -> String {
    json!([
        profile.host,
        profile.deployment,
        profile.profile,
        profile.email
    ])
    .to_string()
}

pub fn load<T: DeserializeOwned>(profile: &Profile) -> Option<T> {
    let path = config_path().ok()?.with_file_name("state.db");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let data: String = db
        .query_row(
            "SELECT filters FROM tui_screen WHERE scope=?1",
            [scope(profile)],
            |row| row.get(0),
        )
        .ok()?;
    serde_json::from_str(&data).ok()
}

pub fn save(profile: &Profile, filters: &impl Serialize) -> Result<()> {
    let db = open_state()?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS tui_screen(scope TEXT PRIMARY KEY, filters TEXT NOT NULL)",
    )?;
    db.execute(
        "INSERT OR REPLACE INTO tui_screen(scope,filters) VALUES(?1,?2)",
        params![scope(profile), serde_json::to_string(filters)?],
    )?;
    Ok(())
}

pub fn forget(profile: &Profile, filters: &impl Serialize) -> Result<()> {
    open_state()?.execute(
        "DELETE FROM tui_screen WHERE scope=?1 AND filters=?2",
        params![scope(profile), serde_json::to_string(filters)?],
    )?;
    Ok(())
}
