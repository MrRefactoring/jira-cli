use crate::{Cli, Failure, Profile, Result, emit};
use jira_rs_cli_core::relative_url;
use serde_json::{Value, json};
use std::process::{Command, Stdio};

pub(super) fn launch(url: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(windows)]
    let mut command = {
        let mut cmd = Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut command = Command::new("xdg-open");
    let status = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err("Browser launcher failed".into());
    }
    Ok(())
}

pub fn browse(cli: &Cli, p: &Profile, key: &str) -> Result<()> {
    if !super::valid_identifier(key) {
        return Err("Expected a Jira key or ID".into());
    }
    let url = relative_url(&p.host, &format!("/browse/{key}"))?;
    show(cli, url.as_str())
}

pub fn search(cli: &Cli, p: &Profile, jql: &str) -> Result<()> {
    let mut url = relative_url(&p.host, "/issues/")?;
    url.query_pairs_mut().append_pair("jql", jql);
    show(cli, url.as_str())
}

fn show(cli: &Cli, url: &str) -> Result<()> {
    if !cli.dry_run {
        launch(url)?;
    }
    emit(&json!({"url":url}), cli.compact)
}

pub fn created(p: &Profile, result: &Value) -> Result<()> {
    let key = result["key"]
        .as_str()
        .filter(|v| super::valid_identifier(v))
        .ok_or_else(|| {
            Failure(
                10,
                "PARTIAL_FAILURE",
                "Jira accepted creation without a usable issue key. Check Jira before retrying."
                    .into(),
            )
        })?;
    let url = relative_url(&p.host, &format!("/browse/{key}"))?;
    launch(url.as_str()).map_err(|_| {
        Failure(
            10,
            "PARTIAL_FAILURE",
            format!("Created {key}. Open {url} manually. Do not repeat creation."),
        )
        .into()
    })
}
