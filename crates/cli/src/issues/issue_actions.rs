use super::{Cli, Profile, card_moves, text, valid_identifier, web};
use jira_rs_cli_tui::{IssueAction::*, IssueForm, IssueReply, IssueRequest};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, &'static str>;

fn copy(text: &str) -> Result<IssueReply> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("pbcopy");
    #[cfg(windows)]
    let mut command = Command::new("clip.exe");
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wl-copy")
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard"]);
        cmd
    };
    let failed = "Clipboard unavailable.";
    let mut process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed)?;
    let written = process
        .stdin
        .take()
        .ok_or(failed)?
        .write_all(text.as_bytes());
    if !process.wait().map_err(|_| failed)?.success() || written.is_err() {
        return Err(failed);
    }
    Ok(IssueReply::Message(" Copied to clipboard."))
}

fn description(raw: &Value, dc: bool, edited: Option<&str>) -> Result<(String, Value)> {
    let invalid = "Cannot convert description without losing formatting.";
    if dc {
        let draft = atlassian_text::WikiDraft::new(if raw.is_null() {
            ""
        } else {
            raw.as_str().ok_or(invalid)?
        })
        .map_err(|_| invalid)?;
        let value = match edited {
            Some(s) if s != draft.markdown() => {
                Value::String(draft.restore(s, false).map_err(|_| invalid)?)
            }
            _ => raw.clone(),
        };
        Ok((draft.markdown().into(), value))
    } else {
        let empty = json!({"type":"doc","version":1,"content":[]});
        let draft = atlassian_text::Draft::new(if raw.is_null() { &empty } else { raw })
            .map_err(|_| invalid)?;
        let value = match edited {
            Some(s) if s != draft.markdown() => draft.restore(s, false).map_err(|_| invalid)?,
            _ => raw.clone(),
        };
        Ok((draft.markdown().into(), value))
    }
}

pub(super) async fn run(cli: &Cli, p: &Profile, request: IssueRequest) -> Result<IssueReply> {
    let key = &request.key;
    if !valid_identifier(key) {
        return Err("Invalid issue key.");
    }
    if !request.action.writes() {
        if request.action == CopyKey {
            return copy(key);
        }
        let url = jira_rs_cli_core::relative_url(&p.host, &format!("/browse/{key}"))
            .map_err(|_| "Invalid Jira URL.")?;
        if request.action == CopyLink {
            return copy(url.as_str());
        }
        if request.action != Open {
            return Err("Invalid action.");
        }
        web::launch(url.as_str()).map_err(|_| "Browser launcher failed.")?;
        return Ok(IssueReply::Message(" Link sent to browser."));
    }
    jira_rs_cli_core::guard(p.read_only, "POST", true, false).map_err(|_| "Read-only profile.")?;
    if request.id.is_empty() {
        return Err("Missing issue ID.");
    }
    if matches!(request.action, ToSprint(_) | ToBacklog) {
        return super::sprint_transfer::run(p, request).await;
    }
    if request.action == Comment && request.form.is_none() {
        return Ok(IssueReply::Form(IssueForm::default()));
    }
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let dc = p.deployment == "dc";
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::cloud::CloudClient::new(client.clone());
    let selection = match request.action {
        Edit => vec!["summary", "description"],
        Assign => vec!["assignee"],
        _ => vec!["status"],
    };
    let issue = if dc {
        server
            .issues()
            .get_issue(key)
            .fields(selection)
            .send_raw()
            .await
    } else {
        cloud
            .issues()
            .get_issue(key)
            .fields(selection)
            .send_raw()
            .await
    }
    .map_err(|_| "Cannot read issue. Check access and retry.")?;
    if issue["id"] != request.id || issue["key"] != *key {
        return Err("Issue changed. Refresh first.");
    }
    let current = &issue["fields"];
    let account = if dc { "name" } else { "accountId" };
    let Some(form) = request.form else {
        let mut form = IssueForm {
            original: current.clone(),
            ..Default::default()
        };
        match request.action {
            Edit => {
                form.text = current["summary"]
                    .as_str()
                    .ok_or("Missing summary.")?
                    .into();
                form.description = description(
                    current
                        .get("description")
                        .ok_or("Description unavailable.")?,
                    dc,
                    None,
                )?
                .0;
            }
            Assign => {
                let assignee = current.get("assignee").ok_or("Assignee unavailable.")?;
                if !assignee.is_null() && !assignee[account].is_string() {
                    return Err("Unknown assignee.");
                }
            }
            Move => {
                let source = current["status"]["id"].as_str().ok_or("Missing status.")?;
                let rows = card_moves::load(p, key.clone()).await?;
                return Ok(IssueReply::Transitions(source.into(), rows));
            }
            _ => return Err("Invalid issue action."),
        }
        return Ok(IssueReply::Form(form));
    };
    let invalid = "Cannot prepare issue change.";
    let req = match request.action {
        Edit => {
            if form.text.trim().is_empty() {
                return Err("Summary cannot be empty.");
            }
            let raw = &form.original["description"];
            let (_, mut desc) = description(raw, dc, Some(&form.description))?;
            if desc != *raw && (desc == "" || desc["content"] == json!([])) {
                desc = Value::Null;
            }
            let mut fields = json!({});
            for (field, next) in [("summary", json!(form.text)), ("description", desc)] {
                if next == form.original[field] || current.get(field) == Some(&next) {
                    continue;
                }
                if current.get(field) != form.original.get(field) {
                    return Err("Field changed in Jira. Reopen to review before saving.");
                }
                fields[field] = next;
            }
            if fields == json!({}) {
                return Err("No changes to save.");
            }
            let mut req = if dc {
                server.issues().edit_issue(key, Default::default()).config()
            } else {
                cloud.issues().edit_issue(key, Default::default()).config()
            }
            .map_err(|_| invalid)?;
            req.body = Some(jira::core::Body::Json(json!({"fields":fields})));
            req
        }
        Assign => {
            if current.get("assignee").is_none()
                || current["assignee"][account] != form.original["assignee"][account]
            {
                return Err("Assignee changed. Reopen to review.");
            }
            let value = match (form.unassign, form.text.trim()) {
                (true, "") => None,
                (true, _) | (_, "") => {
                    return Err("Enter a user, choose F2 for yourself or F3 to unassign.");
                }
                (_, "@me") => Some(
                    crate::auth::user_id(cli, p)
                        .await
                        .map_err(|_| "Cannot identify current user.")?,
                ),
                (_, user) => Some(user.to_string()),
            };
            if current["assignee"][account].as_str() == value.as_deref() {
                return Err(if value.is_some() {
                    "Already assigned to this user."
                } else {
                    "Already unassigned."
                });
            }
            if dc {
                let mut req = server
                    .issues()
                    .assign_issue(key, Default::default())
                    .config()
                    .map_err(|_| invalid)?;
                req.body = Some(jira::core::Body::Json(json!({"name":value})));
                req
            } else {
                cloud
                    .issues()
                    .assign_issue(key, value)
                    .config()
                    .map_err(|_| invalid)?
            }
        }
        Comment => {
            let body = text::Format::Markdown
                .convert(&form.text, dc)
                .map_err(|_| "Enter a valid Markdown comment.")?;
            let mut req = if dc {
                server
                    .issue_comments()
                    .add_comment(key, Default::default())
                    .config()
            } else {
                cloud
                    .issue_comments()
                    .add_comment(key, Default::default())
                    .config()
            }
            .map_err(|_| invalid)?;
            req.body = Some(jira::core::Body::Json(json!({"body":body})));
            req
        }
        _ => return Err(invalid),
    };
    match client.send_raw(&req).await {
        Ok(_) => Ok(IssueReply::Saved),
        Err(e) if matches!(e.status(), Some(400 | 403 | 404 | 409 | 422)) => {
            Err("Jira rejected the change. Check values and permissions.")
        }
        _ => Ok(IssueReply::Blocked(
            "Outcome unknown. Check Jira before retrying.",
        )),
    }
}
