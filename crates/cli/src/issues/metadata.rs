use crate::{Profile, Result};
use serde_json::Value;

pub(super) fn by_name<'a>(types: &'a [Value], name: &str) -> Result<&'a Value> {
    let mut matches = types.iter().filter(|t| {
        t["name"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case(name))
    });
    let first = matches
        .next()
        .ok_or("Issue type not found in this project")?;
    if matches.next().is_some() {
        return Err("Ambiguous issue type name. Specify the issue type ID".into());
    }
    Ok(first)
}

pub(super) fn field_id(field: &Value) -> Result<&str> {
    field["fieldId"]
        .as_str()
        .or_else(|| field["key"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing Jira field ID".into())
}

pub(super) async fn create(p: &Profile, project: &str, kind: Option<&str>) -> Result<Vec<Value>> {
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
