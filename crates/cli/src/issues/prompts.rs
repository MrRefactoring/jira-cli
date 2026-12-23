use super::text::Format;
use crate::{Profile, Result};
use serde_json::{Value, json};
use std::io::Write;

fn ask(label: &str) -> Result<String> {
    eprint!(
        "{}: ",
        label
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
    );
    std::io::stderr().flush()?;
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 || line.trim().is_empty() {
        return Err("Input cancelled".into());
    }
    Ok(line.trim().to_owned())
}

fn display(value: &Value) -> &str {
    ["displayName", "name", "value", "key", "id"]
        .iter()
        .find_map(|k| value[k].as_str())
        .or_else(|| value.as_str())
        .unwrap_or("Unnamed value")
}

pub(super) fn choose<'a>(
    label: &str,
    values: &'a [Value],
    multiple: bool,
) -> Result<Vec<&'a Value>> {
    if values.is_empty() {
        return Err("No available choices in Jira".into());
    }
    for (i, v) in values.iter().enumerate() {
        let name = display(v)
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>();
        eprintln!("{}. {name}", i + 1);
    }
    let hint = if multiple {
        "comma-separated numbers"
    } else {
        "number"
    };
    let input = ask(&format!("{label} ({hint})"))?;
    if !multiple && input.contains(',') {
        return Err("Choose one value".into());
    }
    input
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| values.get(i))
                .ok_or_else(|| "Invalid selection".into())
        })
        .collect()
}

async fn metadata(p: &Profile, project: &str, kind: Option<&str>) -> Result<Vec<Value>> {
    let client = p.client(&p.deployment)?;
    let mut req = if p.deployment == "dc" {
        let sdk = jira::server::ServerClient::new(client.clone());
        let issues = sdk.issues();
        match kind {
            Some(id) => issues
                .get_create_issue_meta_issue_type_id(project, id)
                .config()?,
            None => issues.get_create_issue_meta_issue_types(project).config()?,
        }
    } else {
        let sdk = jira::cloud::CloudClient::new(client.clone());
        let issues = sdk.issues();
        match kind {
            Some(id) => issues
                .get_create_issue_meta_issue_type_id(project, id)
                .config()?,
            None => issues.get_create_issue_meta_issue_types(project).config()?,
        }
    };
    let keys = if kind.is_some() {
        ["fields", "results", "values"]
    } else {
        ["issueTypes", "createMetaIssueType", "values"]
    };
    let mut all = vec![];
    loop {
        let page = client.send_raw(&req).await?;
        let rows = keys
            .iter()
            .find_map(|key| page[key].as_array())
            .ok_or("Missing Jira creation metadata")?;
        if page["startAt"]
            .as_u64()
            .is_some_and(|offset| offset != all.len() as u64)
        {
            return Err("Unexpected creation metadata offset".into());
        }
        all.extend(rows.iter().cloned());
        if page["total"]
            .as_u64()
            .map_or(page["isLast"] != false, |total| all.len() as u64 >= total)
        {
            return Ok(all);
        }
        if rows.is_empty() || page["isLast"] == true || page["startAt"].is_null() {
            return Err("Incomplete Jira creation metadata".into());
        }
        req.query.retain(|(k, _)| k != "startAt");
        req.query.push((
            "startAt".into(),
            jira::core::QueryValue::Scalar(all.len().to_string()),
        ));
    }
}

fn reference(v: &Value) -> Result<Value> {
    if v.is_object() {
        for key in ["accountId", "id", "value", "name", "key"] {
            if !v[key].is_null() {
                return Ok(json!({(key):v[key]}));
            }
        }
        return Err("Unsupported choice. Use --field-json".into());
    }
    Ok(v.clone())
}

fn prompt(id: &str, field: &Value, dc: bool) -> Result<Value> {
    let label = format!("{} ({id})", field["name"].as_str().unwrap_or(id));
    let schema = &field["schema"];
    let kind = schema["type"].as_str().unwrap_or_default();
    if let Some(values) = field["allowedValues"].as_array().filter(|v| !v.is_empty()) {
        let multiple = kind == "array";
        let choices = choose(&label, values, multiple)?;
        return if multiple {
            Ok(Value::Array(
                choices.into_iter().map(reference).collect::<Result<_>>()?,
            ))
        } else {
            reference(choices[0])
        };
    }
    if matches!(id, "description" | "environment")
        || schema["custom"]
            .as_str()
            .is_some_and(|s| s.ends_with(":textarea"))
    {
        return Format::Markdown.convert(&ask(&format!("{label} (Markdown)"))?, dc);
    }
    Ok(match (id, kind) {
        ("parent", _) => json!({"key":ask("Parent issue key")?}),
        (_, "string" | "date" | "datetime") | ("summary", _) => json!(ask(&label)?),
        (_, "number") => Value::Number(ask(&label)?.parse()?),
        (_, "integer") => json!(ask(&label)?.parse::<i64>()?),
        (_, "boolean") => json!(ask(&format!("{label} (true/false)"))?.parse::<bool>()?),
        (_, "user") if dc => json!({"name":ask(&format!("{label} (username)"))?}),
        (_, "user") => json!({"accountId":ask(&format!("{label} (account ID)"))?}),
        (_, "option") => json!({"value":ask(&label)?}),
        _ => {
            let value: Value = serde_json::from_str(&ask(&format!("{label} (JSON)"))?)
                .map_err(|_| "Invalid JSON field value")?;
            if value.is_null() || (kind == "array" && !value.is_array()) {
                return Err("Invalid required field value".into());
            }
            value
        }
    })
}

pub async fn complete(p: &Profile, offline: bool, payload: &mut Value) -> Result<()> {
    let fields = &mut payload["fields"];
    if fields["project"].is_null() {
        fields["project"] = json!({"key":ask("Project key")?});
    }
    let project = fields["project"]["key"]
        .as_str()
        .or_else(|| fields["project"]["id"].as_str())
        .ok_or("Specify a project key or ID")?
        .to_owned();
    if offline {
        if fields["issuetype"].is_null() {
            fields["issuetype"] = json!({"name":ask("Issue type")?});
        }
    } else {
        let id = if let Some(id) = fields["issuetype"]["id"].as_str() {
            id.to_owned()
        } else {
            let types = metadata(p, &project, None).await?;
            let selected = if let Some(name) = fields["issuetype"]["name"].as_str() {
                let matches = types
                    .iter()
                    .filter(|t| {
                        t["name"]
                            .as_str()
                            .is_some_and(|v| v.eq_ignore_ascii_case(name))
                    })
                    .collect::<Vec<_>>();
                let [only] = matches.as_slice() else {
                    return Err(
                        "Issue type not found or ambiguous. Supply issuetype.id in --input".into(),
                    );
                };
                *only
            } else if fields["issuetype"].is_null() {
                choose("Issue type", &types, false)?[0]
            } else {
                return Err("Specify an issue type name or ID".into());
            };
            let id = selected["id"]
                .as_str()
                .ok_or("Missing Jira issue type ID")?;
            if fields["issuetype"].is_null() {
                fields["issuetype"] = json!({"id":id});
            }
            id.to_owned()
        };
        for field in metadata(p, &project, Some(&id)).await? {
            if field["required"] != true
                || field["hasDefaultValue"] == true
                || !field["defaultValue"].is_null()
            {
                continue;
            }
            let key = field["fieldId"]
                .as_str()
                .or_else(|| field["key"].as_str())
                .ok_or("Missing required field ID")?;
            if payload["fields"][key].is_null() && payload["update"].get(key).is_none() {
                if field["operations"]
                    .as_array()
                    .is_some_and(|ops| !ops.iter().any(|op| op == "set"))
                {
                    return Err(format!(
                        "Required field {key} cannot be set directly. Use --input"
                    )
                    .into());
                }
                payload["fields"][key] = prompt(key, &field, p.deployment == "dc")?;
            }
        }
    }
    if payload["fields"]["summary"].is_null() {
        payload["fields"]["summary"] = json!(ask("Summary")?);
    }
    Ok(())
}
