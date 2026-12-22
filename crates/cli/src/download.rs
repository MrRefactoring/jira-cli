use crate::{Failure, Result};
use std::io::Write;
use std::path::Path;

pub async fn save(
    mut response: jira::reqwest::Response,
    path: &Path,
    overwrite: bool,
) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Failure(9, "NETWORK", "Download interrupted".into()))?
    {
        tmp.write_all(&chunk)?;
    }
    tmp.as_file().sync_all()?;
    if overwrite {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}
