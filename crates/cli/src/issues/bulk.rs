use crate::{Failure, Result};
use jira::{
    cloud::CloudClient,
    futures_util::{StreamExt, TryStreamExt},
    server::ServerClient,
};
use jira_rs_cli_core::plans::{Plan, Plans};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn targets(
    cloud: &CloudClient,
    dc: Option<&ServerClient>,
    jql: &str,
    limit: usize,
) -> Result<(Vec<String>, std::collections::BTreeMap<String, String>)> {
    if jql.trim().is_empty() {
        return Err("Specify a nonempty JQL query".into());
    }
    let mut rows = if let Some(server) = dc {
        server
            .issue_search()
            .search_issues()
            .jql(jql.to_string())
            .fields(["id"])
            .max_results(100)
            .stream()
            .map_ok(|row| (row.id, row.key))
            .boxed()
    } else {
        cloud
            .issue_search()
            .search_issues()
            .jql(jql.to_string())
            .fields(["id"])
            .max_results(100)
            .stream()
            .map_ok(|row| (row.id, row.key))
            .boxed()
    };
    let mut ids = Vec::new();
    let mut keys = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    while ids.len() < limit {
        let Some(row) = rows.try_next().await? else {
            break;
        };
        let (row, key) = row;
        let id = row.ok_or("Missing issue ID")?;
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
            return Err("Invalid issue ID".into());
        }
        if seen.insert(id.clone()) {
            if let Some(key) = key {
                keys.insert(id.clone(), key);
            }
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("No issues matched the query".into());
    }
    Ok((ids, keys))
}
pub(super) fn task_id(response: &Value) -> Result<&str> {
    response["taskId"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            Failure(
                15,
                "SERVER",
                "Missing task ID. Check Jira before resubmitting.".into(),
            )
            .into()
        })
}

pub(super) async fn wait(cloud: &CloudClient, id: &str, failure: &'static str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(120), track(cloud, id, failure))
        .await
        .map_err(|_| {
            Failure(
                9,
                "TIMEOUT",
                format!("Stopped waiting for task {id}. Check its status before resubmitting."),
            )
        })?
}

async fn track(cloud: &CloudClient, id: &str, failure: &'static str) -> Result<Value> {
    loop {
        let mut progress = cloud
            .issue_bulk_operations()
            .get_bulk_operation_progress(id)
            .send_raw()
            .await
            .map_err(|e| {
                let mut failure = Failure::classify(&e);
                failure
                    .2
                    .push_str(&format!(". Check task {id} before resubmitting."));
                failure
            })?;
        if progress["taskId"].as_str().is_some_and(|v| v != id) {
            return Err(Failure(
                15,
                "SERVER",
                format!("Progress response does not match task {id}"),
            )
            .into());
        }
        match progress["status"].as_str() {
            Some("ENQUEUED" | "RUNNING" | "CANCEL_REQUESTED") => {
                tokio::time::sleep(Duration::from_secs(1)).await
            }
            Some("COMPLETE") => {
                if progress["failedAccessibleIssues"]
                    .as_object()
                    .is_some_and(|m| !m.is_empty())
                    || progress["invalidOrInaccessibleIssueCount"]
                        .as_u64()
                        .unwrap_or_default()
                        > 0
                {
                    return Err(Failure(
                        10,
                        "PARTIAL_FAILURE",
                        format!(
                            "Task {id} completed with issue errors. Check the task before retrying."
                        ),
                    )
                    .into());
                }
                progress["taskId"] = json!(id);
                return Ok(progress);
            }
            Some(status @ ("FAILED" | "CANCELLED" | "DEAD")) => {
                return Err(
                    Failure(15, failure, format!("Task {id} ended with status {status}")).into(),
                );
            }
            _ => {
                return Err(Failure(
                    15,
                    "SERVER",
                    format!("Unknown status for task {id}. Check Jira before resubmitting."),
                )
                .into());
            }
        }
    }
}

pub(super) async fn submit_batch<F, Fut>(
    db: &Plans,
    cloud: &CloudClient,
    id: &str,
    plan: &Plan,
    end: usize,
    failure: &'static str,
    submit: F,
) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = jira::core::Result<Value>>,
{
    let task = if let Some(task) = &plan.task {
        task.clone()
    } else {
        let _lock = db.submission_lock()?;
        db.claim(id, plan.done)?;
        let stopped = |reason: &str| {
            Failure(
                6,
                "CONFLICT",
                format!(
                    "Plan {id} stopped ({reason}). Run --apply-plan {id} --yes again to reconcile without resubmitting."
                ),
            )
        };
        let response = submit()
            .await
            .map_err(|e| stopped(Failure::classify(&e).1))?;
        let task = task_id(&response)
            .map_err(|_| stopped("missing task ID"))?
            .to_owned();
        db.submitted(id, &task)?;
        task
    };
    let result = wait(cloud, &task, failure).await?;
    let processed = result["processedAccessibleIssues"]
        .as_array()
        .ok_or_else(|| {
            Failure(
                6,
                "CONFLICT",
                format!("Task {task} did not confirm the planned IDs. Check Jira."),
            )
        })?;
    let actual = processed
        .iter()
        .map(|n| {
            n.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| n.to_string())
        })
        .collect::<std::collections::BTreeSet<_>>();
    if actual != plan.ids[plan.done..end].iter().cloned().collect() {
        return Err(Failure(
            6,
            "CONFLICT",
            format!("Task {task} did not confirm all planned IDs. Check Jira."),
        )
        .into());
    }
    db.finish_batch(id, &task, end, end == plan.ids.len())?;
    Ok(())
}
