use super::{metadata, valid_identifier};
use crate::{Cli, Profile, Result, resolve};
use clap::{ArgAction, CommandFactory};
use serde_json::{Map, Value, json};

fn command(action: &str) -> Result<Value> {
    let mut root = Cli::command();
    root.build();
    let cmd = root
        .find_subcommand("issue")
        .and_then(|issue| issue.find_subcommand(action))
        .ok_or("Unknown issue command")?;
    let fields = cmd
        .get_arguments()
        .filter(|arg| !arg.is_hide_set() && arg.get_id() != "help")
        .map(|arg| {
            let mut field = json!({
                "name":arg.get_long().unwrap_or(arg.get_id().as_str()),
                "required":arg.is_required_set(),
                "takesValue":arg.get_action().takes_values(),
                "repeatable":matches!(arg.get_action(),ArgAction::Append),
            });
            if let Some(flag) = arg.get_long() {
                field["flag"] = json!(format!("--{flag}"));
            }
            if let Some(help) = arg.get_help() {
                field["help"] = json!(help.to_string());
            }
            let values = arg.get_possible_values();
            if !values.is_empty() {
                field["choices"] = json!(values.iter().map(|v| v.get_name()).collect::<Vec<_>>());
            }
            field
        })
        .collect::<Vec<_>>();
    Ok(json!({"command":format!("issue {action}"),"fields":fields}))
}

pub(super) async fn create(p: &Profile, project: &str, kind: &str) -> Result<(String, Value)> {
    if !valid_identifier(project) || kind.trim().is_empty() {
        return Err("Expected a project key or ID and an issue type".into());
    }
    let id = if kind.bytes().all(|c| c.is_ascii_digit()) {
        kind.to_owned()
    } else {
        let types = metadata::create(p, project, None).await?;
        metadata::by_name(&types, kind)?["id"]
            .as_str()
            .ok_or("Missing Jira issue type ID")?
            .to_owned()
    };
    if !valid_identifier(&id) {
        return Err("Invalid Jira issue type ID".into());
    }
    let mut fields = Map::new();
    for field in metadata::create(p, project, Some(&id)).await? {
        let key = metadata::field_id(&field)?.to_owned();
        if fields.insert(key, field).is_some() {
            return Err("Duplicate field ID in Jira creation metadata".into());
        }
    }
    Ok((id, Value::Object(fields)))
}

pub(super) async fn edit(p: &Profile, key: &str) -> Result<Value> {
    if !valid_identifier(key) {
        return Err("Expected a Jira issue key or ID".into());
    }
    let client = p.client(&p.deployment)?;
    let mut meta = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .issues()
            .get_edit_issue_meta(key)
            .send_raw()
            .await?
    } else {
        jira::cloud::CloudClient::new(client)
            .issues()
            .get_edit_issue_meta(key)
            .send_raw()
            .await?
    };
    if !meta["fields"].is_object() {
        return Err("Missing Jira edit metadata".into());
    }
    Ok(meta["fields"].take())
}

pub(crate) async fn describe(
    cli: &Cli,
    path: &[String],
    live: bool,
    project: Option<&str>,
    kind: Option<&str>,
) -> Result<Value> {
    let action =
        match path {
            [action] if action == "create" => "create",
            [action, ..]
                if action == "edit" && path.len() <= 2 && project.is_none() && kind.is_none() =>
            {
                "edit"
            }
            _ => return Err(
                "Use schema issue create [--project KEY --type TYPE] or schema issue edit [KEY]"
                    .into(),
            ),
        };
    let mut result = command(action)?;
    if !live {
        return Ok(result);
    }
    if cli.offline {
        return Err("--live requires a connection".into());
    }
    let p = resolve(cli)?;
    result["deployment"] = json!(p.deployment);
    if action == "create" {
        let project = project
            .or(p.default_project.as_deref())
            .ok_or("Specify --project for live creation metadata")?;
        let kind = kind
            .or(cli.project.issue.default_type.as_deref())
            .ok_or("Specify --type for live creation metadata")?;
        let (id, fields) = create(&p, project, kind).await?;
        result["project"] = json!(project);
        result["issueTypeId"] = json!(id);
        result["jiraFields"] = fields;
    } else {
        let key = path
            .get(1)
            .ok_or("Specify an issue key or ID for live edit metadata")?;
        result["jiraFields"] = edit(&p, key).await?;
        result["issue"] = json!(key);
    }
    Ok(result)
}
