use crate::{Cli, Failure, Profile, Result, emit};
use jira::{
    cloud::{CloudClient, models::BulkFetchIssueRequest},
    server::ServerClient,
};
use jira_rs_cli_core::plans::{Plan, Plans};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Children = BTreeMap<String, BTreeSet<String>>;

fn conflict(message: impl Into<String>) -> Failure {
    Failure(6, "CONFLICT", message.into())
}

async fn inspect(
    cloud: &CloudClient,
    server: Option<&ServerClient>,
    ids: &[String],
) -> Result<Children> {
    let selected = ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let mut children = Children::new();
    let mut outside = BTreeSet::new();
    for batch in ids.chunks(if server.is_some() { 1 } else { 100 }) {
        let rows = if let Some(dc) = server {
            vec![
                dc.issues()
                    .get_issue(&batch[0])
                    .fields(["subtasks"])
                    .send_raw()
                    .await?,
            ]
        } else {
            let mut response = cloud
                .issues()
                .bulk_fetch_issues(BulkFetchIssueRequest {
                    issue_ids_or_keys: batch.to_vec(),
                    fields: Some(vec!["subtasks".into()]),
                    ..Default::default()
                })
                .send_raw()
                .await?;
            let Value::Array(rows) = response["issues"].take() else {
                return Err(conflict("No issues returned for subtask verification").into());
            };
            rows
        };
        for row in rows {
            let id = row["id"]
                .as_str()
                .ok_or_else(|| conflict("Missing issue ID"))?;
            if !batch.iter().any(|v| v == id) || children.contains_key(id) {
                return Err(conflict(
                    "Unexpected or duplicate issue ID during subtask verification",
                )
                .into());
            }
            let mut links = BTreeSet::new();
            for sub in row["fields"]["subtasks"]
                .as_array()
                .ok_or_else(|| conflict(format!("Cannot verify subtasks of {id}")))?
            {
                let child = sub["id"]
                    .as_str()
                    .ok_or_else(|| conflict(format!("Missing subtask ID for {id}")))?;
                if !selected.contains(child) {
                    outside.insert(sub["key"].as_str().unwrap_or(child).to_string());
                }
                links.insert(child.to_string());
            }
            children.insert(id.to_string(), links);
        }
    }
    if !outside.is_empty() {
        return Err(conflict(format!(
            "Subtasks outside the plan: {}. Select them explicitly.",
            outside.into_iter().collect::<Vec<_>>().join(", ")
        ))
        .into());
    }
    if children.len() != ids.len() {
        return Err(
            conflict("Cannot verify all selected issues. Check access and issue IDs.").into(),
        );
    }
    Ok(children)
}

fn order(ids: &[String], children: &Children) -> Result<Vec<String>> {
    let mut parents = BTreeMap::new();
    let mut waiting = BTreeMap::new();
    let mut ready = VecDeque::new();
    for id in ids {
        let links = &children[id];
        if links.is_empty() {
            ready.push_back(id.clone());
        } else {
            waiting.insert(id, links.len());
        }
        for child in links {
            if parents.insert(child, id).is_some() {
                return Err(conflict("Subtask has multiple parents").into());
            }
        }
    }
    let mut ordered = Vec::new();
    while let Some(id) = ready.pop_front() {
        if let Some(parent) = parents.get(&id) {
            let count = waiting.get_mut(*parent).ok_or("Missing parent")?;
            *count -= 1;
            if *count == 0 {
                ready.push_back((*parent).clone())
            }
        }
        ordered.push(id);
    }
    if ordered.len() != ids.len() {
        return Err(conflict("Cyclic subtask relationship").into());
    }
    Ok(ordered)
}

pub async fn prepare(
    cloud: &CloudClient,
    server: Option<&ServerClient>,
    ids: &mut Vec<String>,
    keys: &BTreeMap<String, String>,
) -> Result<Value> {
    let children = inspect(cloud, server, ids).await?;
    *ids = order(ids, &children)?;
    Ok(json!({"strategy":"sequential","deleteSubtasks":false,"subtasks":children,"keys":keys}))
}

pub async fn apply(cli: &Cli, p: &Profile, db: &Plans, id: &str, plan: &Plan) -> Result<()> {
    let _lock = db.submission_lock()?;
    let pending = plan
        .ids
        .get(plan.done..)
        .filter(|v| !v.is_empty())
        .ok_or("No pending IDs")?;
    if plan.status == "submitting" {
        db.stop_delete(id, plan.done)?;
        return Err(uncertain(id, &pending[0]).into());
    }
    let changes = plan.changes.as_ref().ok_or("Missing deletion plan")?;
    let children: Children = serde_json::from_value(changes["subtasks"].clone())?;
    if plan.status != "ready"
        || changes["deleteSubtasks"] != false
        || children.len() != plan.ids.len()
        || plan.ids.iter().any(|key| !children.contains_key(key))
        || order(&plan.ids, &children)? != plan.ids
    {
        return Err(conflict("Invalid deletion plan. Review a new selection.").into());
    }
    let client = p.client(&p.deployment)?;
    let server = (p.deployment == "dc").then(|| ServerClient::new(client.clone()));
    let cloud = CloudClient::new(client);
    let current = inspect(&cloud, server.as_ref(), pending).await?;
    let completed = plan.ids[..plan.done].iter().collect::<BTreeSet<_>>();
    for issue in pending {
        let retained = children[issue]
            .iter()
            .filter(|v| !completed.contains(v))
            .cloned()
            .collect::<BTreeSet<_>>();
        if current[issue] != retained {
            return Err(
                conflict(format!("Subtasks changed for {issue}. Review a new plan.")).into(),
            );
        }
    }
    for (index, issue) in plan.ids.iter().enumerate().skip(plan.done) {
        let req = if let Some(dc) = &server {
            dc.issues().delete_issue(issue).config()?
        } else {
            cloud.issues().delete_issue(issue).config()?
        };
        let request = p.http_request(
            reqwest::Method::DELETE,
            &req.url,
            &[("deleteSubtasks", "false")],
        )?;
        db.claim(id, index)?;
        let result = request.send().await;
        if !matches!(&result,Ok(response) if response.status()==reqwest::StatusCode::NO_CONTENT) {
            db.stop_delete(id, index)?;
            let mut error = uncertain(id, issue);
            if let Ok(response) = result {
                error
                    .2
                    .push_str(&format!(" HTTP {}.", response.status().as_u16()));
            }
            return Err(error.into());
        }
        db.finish_verified(id, index, index + 1)?;
    }
    emit(
        &json!({"planId":id,"status":"complete","done":plan.ids.len()}),
        cli.compact,
    )
}

fn uncertain(id: &str, issue: &str) -> Failure {
    Failure(
        10,
        "PARTIAL_FAILURE",
        format!(
            "Plan {id} stopped at {issue}. Deletion unconfirmed. Verify Jira before preparing a new plan. This plan cannot retry the request."
        ),
    )
}
