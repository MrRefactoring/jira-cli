use super::{Cli, Profile, card_moves, text, valid_identifier, web};
use jira_rs_cli_tui::{
    Conflict, CreateField, CreatePage, CreateReply, choice_id, multiple, selectable,
};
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
    let metadata = if request.action == Fields {
        super::schema::edit(p, key)
            .await
            .map_err(|_| "Cannot read editable fields.")?
    } else {
        Value::Null
    };
    let selection = match request.action {
        Fields => {
            let keys = metadata
                .as_object()
                .unwrap()
                .iter()
                .filter(|(k, m)| editable(k, m))
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>();
            if keys.is_empty() {
                return Err("No editable fields.");
            }
            keys
        }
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
            Fields => {
                let mut fields = Vec::new();
                for (id, m) in metadata.as_object().unwrap() {
                    if !editable(id, m) {
                        continue;
                    }
                    let Some(raw) = current.get(id) else { continue };
                    let Some(initial) = initial(raw, m, dc) else {
                        continue;
                    };
                    fields.push(CreateField {
                        key: id.clone(),
                        name: m["name"].as_str().unwrap_or(id).into(),
                        meta: m.clone(),
                        required: m["required"] == true,
                        hint: super::create_form::hint(id, m),
                        value: initial.clone(),
                        initial,
                        ..Default::default()
                    });
                }
                if fields.is_empty() {
                    return Err("No readable fields.");
                }
                let original = Value::Object(
                    fields
                        .iter()
                        .map(|f| (f.key.clone(), current[&f.key].clone()))
                        .collect(),
                );
                return Ok(IssueReply::Fields(CreatePage {
                    project: key.rsplit_once('-').ok_or("Missing project.")?.0.into(),
                    fields,
                    note: "Only changed fields are saved.".into(),
                    edit: Some((key.clone(), request.id, original)),
                    ..Default::default()
                }));
            }
            Edit => {
                form.original =
                    json!({"summary":current["summary"],"description":current["description"]});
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
        Edit | Fields => {
            let mut fields = json!({});
            let mut conflicts = vec![];
            if request.action == Fields {
                for f in form.fields.iter().filter(|f| f.initial != f.value) {
                    let m = &metadata[&f.key];
                    if !editable(&f.key, m)
                        || m["schema"] != f.meta["schema"]
                        || current.get(&f.key).is_none()
                    {
                        return Err("Field changed in Jira. Reopen to review before saving.");
                    }
                    if current[&f.key] != form.original[&f.key] {
                        let remote =
                            initial(&current[&f.key], m, dc).ok_or("Cannot read changed field.")?;
                        if remote == f.value {
                            continue;
                        }
                        if remote != f.initial {
                            conflicts.push(Conflict {
                                key: f.key.clone(),
                                name: f.name.clone(),
                                base: f.initial.clone(),
                                local: f.value.clone(),
                                remote,
                                current: current[&f.key].clone(),
                            });
                            continue;
                        }
                    }
                    let next = if f.value.trim().is_empty() {
                        if f.key == "assignee" {
                            return Err("Use Assign issue and F3 to unassign.");
                        }
                        if m["required"] == true {
                            return Err("Required field cannot be cleared.");
                        }
                        if multiple(m) { json!([]) } else { Value::Null }
                    } else {
                        super::create_form::value(f, m, dc)
                            .ok_or("Invalid field value. Check the format and available choices.")?
                    };
                    if super::create_form::sprint_field(m)
                        && !next.is_null()
                        && !super::create_form::sprint_open(
                            p,
                            next.as_i64().ok_or("Invalid sprint ID.")?,
                        )
                        .await
                    {
                        return Err("Sprint unavailable. Check the sprint ID.");
                    }
                    fields[&f.key] = next;
                }
            } else {
                if form.text.trim().is_empty() {
                    return Err("Summary cannot be empty.");
                }
                let base = form.original["summary"]
                    .as_str()
                    .ok_or("Missing original summary.")?;
                let remote = current["summary"]
                    .as_str()
                    .ok_or("Missing current summary.")?;
                if form.text != base && form.text != remote {
                    if remote == base {
                        fields["summary"] = json!(form.text)
                    } else {
                        conflicts.push(Conflict {
                            key: "summary".into(),
                            name: "Summary".into(),
                            base: base.into(),
                            local: form.text.clone(),
                            remote: remote.into(),
                            current: current["summary"].clone(),
                        });
                    }
                }
                let raw = &form.original["description"];
                let (base, local) = description(raw, dc, Some(&form.description))?;
                if local != *raw {
                    let server = current
                        .get("description")
                        .ok_or("Description unavailable.")?;
                    let next = if raw == server {
                        Some(local)
                    } else if local == *server {
                        None
                    } else {
                        let remote = description(server, dc, None)?.0;
                        let merged = super::merge::markdown(&base, &form.description, &remote)
                            .and_then(|text| {
                                description(server, dc, Some(&text))
                                    .ok()
                                    .map(|(_, value)| value)
                            });
                        if merged.is_none() {
                            conflicts.push(Conflict {
                                key: "description".into(),
                                name: "Description".into(),
                                base,
                                local: form.description.clone(),
                                remote,
                                current: server.clone(),
                            });
                        }
                        merged
                    };
                    if let Some(mut value) = next {
                        if value == "" || value["content"] == json!([]) {
                            value = Value::Null;
                        }
                        if value != *server {
                            fields["description"] = value;
                        }
                    }
                }
            }
            if !conflicts.is_empty() {
                return Ok(IssueReply::Conflicts(conflicts));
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

fn editable(id: &str, m: &Value) -> bool {
    m.is_object()
        && !matches!(
            id,
            "project" | "issuetype" | "status" | "resolution" | "parent"
        )
        && (selectable(id, m)
            || matches!(
                m["schema"]["type"].as_str(),
                Some("number" | "integer" | "date" | "datetime")
            ))
        && m["operations"]
            .as_array()
            .is_none_or(|ops| ops.iter().any(|op| op == "set"))
}

fn initial(raw: &Value, m: &Value, dc: bool) -> Option<String> {
    if raw.is_null() {
        return Some(String::new());
    }
    if raw.is_number() && matches!(m["schema"]["type"].as_str(), Some("number" | "integer")) {
        return Some(raw.to_string());
    }
    if let Some(items) = raw.as_array() {
        if !multiple(m) {
            let mut open = items
                .iter()
                .filter(|i| matches!(i["state"].as_str(), Some("active" | "future")));
            let Some(item) = open.next() else {
                return items
                    .iter()
                    .all(|i| i["state"] == "closed")
                    .then(String::new);
            };
            return if open.next().is_none() {
                choice_id(item, m, dc)
            } else {
                None
            };
        }
        return Some(
            items
                .iter()
                .map(|i| choice_id(i, m, dc))
                .collect::<Option<Vec<_>>>()?
                .join(", "),
        );
    }
    choice_id(raw, m, dc)
}

pub(super) async fn save_fields(
    cli: &Cli,
    p: &Profile,
    page: CreatePage,
) -> std::result::Result<CreateReply, String> {
    let (key, id, original) = page.edit.ok_or("Missing issue.")?;
    let form = IssueForm {
        original,
        fields: page.fields,
        ..Default::default()
    };
    match run(
        cli,
        p,
        IssueRequest {
            key,
            id,
            action: Fields,
            form: Some(form),
            transfer: None,
        },
    )
    .await?
    {
        IssueReply::Conflicts(fields) => Ok(CreateReply::Conflicts(fields)),
        IssueReply::Saved => Ok(CreateReply::Updated),
        IssueReply::Blocked(message) => Ok(CreateReply::Error(message.into(), true)),
        _ => Err("Unexpected issue response.".into()),
    }
}
