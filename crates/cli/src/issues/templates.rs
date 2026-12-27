use super::text::Format;
use crate::Result;
use jira_rs_cli_core::project::{Issue, IssueTemplate};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn builtin(name: &str) -> Result<IssueTemplate> {
    let (kind, description) = match name {
        "bug" => (
            "Bug",
            "## Steps to reproduce\n\n## Expected result\n\n## Actual result",
        ),
        "task" => ("Task", "## Objective\n\n## Acceptance criteria"),
        "story" => ("Story", "## User story\n\n## Acceptance criteria"),
        _ => return Err(format!("Unknown issue template: {name}").into()),
    };
    Ok(IssueTemplate {
        kind: Some(kind.into()),
        description: Some(description.into()),
        ..Default::default()
    })
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn expand(mut text: &str, vars: &BTreeMap<&str, &str>) -> Result<String> {
    let mut result = String::new();
    while let Some((before, rest)) = text.split_once("{{") {
        result.push_str(before);
        let (key, after) = rest.split_once("}}").ok_or("Unclosed template variable")?;
        let key = key.trim();
        if !valid(key) {
            return Err("Invalid template variable name".into());
        }
        result.push_str(
            vars.get(key)
                .ok_or_else(|| format!("Missing --var {key}=VALUE"))?,
        );
        text = after;
    }
    result.push_str(text);
    Ok(result)
}

pub fn apply(
    issue: &Issue,
    name: &str,
    variables: &[String],
    dc: bool,
    payload: &mut Value,
) -> Result<()> {
    fill(issue, name, variables, payload, |text| {
        Format::Markdown.convert(text, dc)
    })
}

pub(super) fn fill(
    issue: &Issue,
    name: &str,
    variables: &[String],
    payload: &mut Value,
    description: impl Fn(&str) -> Result<Value>,
) -> Result<()> {
    let template = match issue.templates.get(name) {
        Some(t) => t.clone(),
        None => builtin(name)?,
    };
    let mut vars = BTreeMap::new();
    for pair in variables {
        let (key, value) = pair.split_once('=').ok_or("Use --var NAME=VALUE")?;
        if !valid(key) {
            return Err("Invalid --var name".into());
        }
        if vars.insert(key, value).is_some() {
            return Err(format!("Duplicate --var {key}").into());
        }
    }
    for (field, source) in [
        ("summary", template.summary),
        ("description", template.description),
        ("issuetype", template.kind),
        ("priority", template.priority),
    ] {
        if let Some(source) = source
            && payload["fields"].get(field).is_none()
            && payload["update"].get(field).is_none()
        {
            let text = expand(&source, &vars)?;
            payload["fields"][field] = match field {
                "description" => description(&text)?,
                "summary" => json!(text),
                _ => json!({"name":text}),
            };
        }
    }
    if let Some(labels) = template.labels
        && payload["fields"].get("labels").is_none()
        && payload["update"].get("labels").is_none()
    {
        let labels = labels
            .iter()
            .map(|label| expand(label, &vars))
            .collect::<Result<Vec<_>>>()?;
        payload["fields"]["labels"] = json!(labels);
    }
    Ok(())
}
