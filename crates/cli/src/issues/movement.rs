use jira::cloud::models::BulkFetchIssueRequest;
use jira::futures_util::TryStreamExt;
use jira_rs_cli_core::plans::Plans;
use std::collections::BTreeMap;

use crate::{Cli, Failure, Profile, Result, api, emit};
use clap::Args;
use jira::cloud::{
    CloudClient,
    models::{IssueBulkMovePayload, TargetToSourcesMapping},
};
use jira_rs_cli_core::guard;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Args)]
pub struct Move {
    #[command(flatten)]
    target: crate::git::Target,
    #[arg(long, value_name = "KEY_OR_ID")]
    project: Option<String>,
    #[arg(long = "type", value_name = "ISSUE_TYPE_ID")]
    kind: Option<std::num::NonZeroU64>,
    #[arg(long, value_name = "KEY_OR_ID")]
    parent: Option<String>,
    #[arg(
        long,
        help = "Let Jira move subtasks and choose their new type. Otherwise Jira may require manual mapping"
    )]
    include_subtasks: bool,
    #[arg(
        long,
        help = "Return the submitted task ID without waiting for completion"
    )]
    no_wait: bool,
    #[arg(long,conflicts_with_all=["key","from_branch","include_subtasks","no_wait"],help="Save an exact Cloud move plan. Requires --limit or --all")]
    jql: Option<String>,
    #[arg(long, requires = "jql", conflicts_with = "all")]
    limit: Option<std::num::NonZeroUsize>,
    #[arg(long, requires = "jql")]
    all: bool,
    #[arg(long,conflicts_with_all=["key","from_branch","project","kind","parent","include_subtasks","jql","no_wait"],help="Apply or resume a saved move plan")]
    apply_plan: Option<String>,
}

fn payload(target: String, ids: Vec<String>, include: bool) -> IssueBulkMovePayload {
    let mapping = TargetToSourcesMapping {
        infer_classification_defaults: true,
        infer_field_defaults: true,
        infer_status_defaults: true,
        infer_subtask_type_default: include,
        issue_ids_or_keys: Some(ids),
        ..Default::default()
    };
    IssueBulkMovePayload {
        target_to_sources_mapping: Some([(target, mapping)].into()),
        ..Default::default()
    }
}

fn task_id(response: &Value) -> Result<&str> {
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

async fn wait(cloud: &CloudClient, id: &str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(120), track(cloud, id))
        .await
        .map_err(|_| {
            Failure(
                9,
                "TIMEOUT",
                format!("Stopped waiting for task {id}. Check its status before resubmitting."),
            )
        })?
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl Move {
    fn destination(&self) -> Result<String> {
        let project = self.project.as_deref().ok_or("Pass --project")?;
        let kind = self.kind.ok_or("Pass --type ISSUE_TYPE_ID")?;
        if !valid(project) || self.parent.as_deref().is_some_and(|s| !valid(s)) {
            return Err("Expected a Jira key or ID".into());
        }
        let mut target = format!("{project},{kind}");
        if let Some(parent) = &self.parent {
            target.push(',');
            target.push_str(parent);
        }
        Ok(target)
    }
    pub async fn run(&self, cli: &Cli, p: &Profile) -> Result<()> {
        let planned = self.apply_plan.is_some() || self.jql.is_some();
        let key = if planned {
            None
        } else {
            Some(self.target.resolve(cli, true)?)
        };
        if key.as_deref().is_some_and(|s| !valid(s)) {
            return Err("Expected a Jira key or ID".into());
        }
        if p.deployment == "dc" {
            let url = p.host.trim_end_matches('/');
            let link =
                key.map_or_else(|| format!("{url}/issues/"), |k| format!("{url}/browse/{k}"));
            return Err(Failure(
                14,
                "UNSUPPORTED",
                format!("Move issues manually in Jira: {link}"),
            )
            .into());
        }
        if self.jql.is_none() {
            guard(p.read_only, "POST", cli.yes, cli.dry_run)?;
        }
        if planned {
            if cli.offline || (cli.dry_run && p.host == "https://example.invalid") {
                return Err("Move plans require a configured online Jira Cloud profile".into());
            }
            if self.jql.is_some() && self.limit.is_none() && !self.all {
                return Err("Specify --limit N or --all to freeze the target set".into());
            }
            return self.plan(cli, p).await;
        }
        let target = self.destination()?;
        let client = if cli.dry_run {
            api::offline_client()?
        } else {
            p.client("cloud")?
        };
        let cloud = CloudClient::new(client.clone());
        let request = cloud
            .issue_bulk_operations()
            .submit_bulk_move(payload(
                target,
                vec![key.ok_or("Missing issue")?],
                self.include_subtasks,
            ))
            .config()?;
        if cli.dry_run {
            return emit(&api::preview(&request), cli.compact);
        }
        let response = client.send_raw(&request).await?;
        let id = task_id(&response)?;
        if self.no_wait {
            return emit(&response, cli.compact);
        }
        emit(&wait(&cloud, id).await?, cli.compact)
    }

    async fn plan(&self, cli: &Cli, p: &Profile) -> Result<()> {
        let client = p.client("cloud")?;
        let me = client.get("/rest/api/3/myself").send_raw().await?;
        let account = me["accountId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Cannot verify Cloud account")?;
        let scope = json!([p.host, p.profile, p.deployment, account]).to_string();
        let cloud = CloudClient::new(client);
        let db = Plans::open()?;
        if let Some(jql) = &self.jql {
            let target = self.destination()?;
            let limit = self.limit.map_or(usize::MAX, |n| n.get());
            if jql.trim().is_empty() {
                return Err("Specify a nonempty JQL query".into());
            }
            let search = cloud.issue_search();
            let query = search
                .search_issues()
                .jql(jql.clone())
                .fields(["id"])
                .max_results(100);
            let mut rows = std::pin::pin!(query.stream());
            let mut ids = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            while ids.len() < limit {
                let Some(row) = rows.try_next().await? else {
                    break;
                };
                let id = row.id.ok_or("Missing issue ID")?;
                if !id.bytes().all(|c| c.is_ascii_digit()) || id.is_empty() {
                    return Err("Invalid issue ID".into());
                }
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return Err("No issues matched the query".into());
            }
            let changes = json!({"target":target});
            let id = if cli.dry_run {
                None
            } else {
                Some(db.save(&scope, "move", &ids, &changes)?)
            };
            return emit(
                &json!({"planId":id,"issueIds":ids,"count":ids.len(),"changes":changes,"inferSubtaskTypeDefault":false}),
                cli.compact,
            );
        }
        let id = self.apply_plan.as_deref().ok_or("Missing plan ID")?;
        loop {
            let plan = db.get(&scope, "move", id)?;
            match plan.status.as_str() {
                "complete" => {
                    return emit(
                        &json!({"planId":id,"status":plan.status,"done":plan.done,"taskId":plan.task}),
                        cli.compact,
                    );
                }
                "ready" | "tracking" | "submitting" => {}
                "replaced" => {
                    return Err(Failure(
                        6,
                        "CONFLICT",
                        "Plan replaced. Inspect jira plan for the new plan ID.".into(),
                    )
                    .into());
                }
                _ => return Err("Plan expired. Review a new plan.".into()),
            }
            let changes = plan.changes.as_ref().ok_or("Missing move destination")?;
            let target = changes["target"].as_str().ok_or("Missing destination")?;
            let end = (plan.done + 1000).min(plan.ids.len());
            let uncertain = plan.status == "submitting";
            if uncertain || (plan.status == "ready" && changes["recheck"] == true) {
                let _lock = db.submission_lock()?;
                let batch = &plan.ids[plan.done..end];
                let mut remaining = remaining_ids(&cloud, target, batch).await?;
                let matched = batch.len() - remaining.len();
                if uncertain || matched > 0 {
                    remaining.extend_from_slice(&plan.ids[end..]);
                    let next = if cli.dry_run {
                        None
                    } else {
                        db.reconcile(id, &plan, &remaining)?
                    };
                    let status = if remaining.is_empty() {
                        "complete"
                    } else {
                        "confirmation_required"
                    };
                    return emit(
                        &json!({"previousPlanId":id,"planId":next,"issueIds":remaining,"count":remaining.len(),
                        "status":status,"done":plan.done+matched,"changes":{"target":target},"dryRun":cli.dry_run,
                        "inferSubtaskTypeDefault":false}),
                        cli.compact,
                    );
                }
            }
            if cli.dry_run {
                return emit(
                    &json!({"planId":id,"issueIds":plan.ids,"changes":changes,"status":plan.status,"done":plan.done,"taskId":plan.task,"inferSubtaskTypeDefault":false}),
                    cli.compact,
                );
            }
            let task = if let Some(task) = plan.task {
                task
            } else {
                let request = cloud.issue_bulk_operations().submit_bulk_move(payload(
                    target.to_string(),
                    plan.ids[plan.done..end].to_vec(),
                    false,
                ));
                let _lock = db.submission_lock()?;
                db.claim(id, plan.done)?;
                let response = request.send_raw().await.map_err(|e| {
                    Failure(
                        6,
                        "CONFLICT",
                        format!(
                            "Plan {id} stopped ({}). Run --apply-plan {id} --yes again to reconcile without resubmitting.",
                            Failure::classify(&e).1
                        ),
                    )
                })?;
                let task=task_id(&response).map_err(|_|Failure(6,"CONFLICT",format!("Missing task ID. Run --apply-plan {id} --yes again to reconcile without resubmitting.")))?.to_owned();
                db.submitted(id, &task)?;
                task
            };
            let result = wait(&cloud, &task).await?;
            let processed = result["processedAccessibleIssues"]
                .as_array()
                .ok_or_else(|| {
                    Failure(
                        6,
                        "CONFLICT",
                        format!("Task {task} did not confirm the moved IDs. Check Jira."),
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
        }
    }
}

fn matches_reference(value: &Value, expected: &str) -> Result<bool> {
    let attr = if expected.bytes().all(|c| c.is_ascii_digit()) {
        "id"
    } else {
        "key"
    };
    let actual = value[attr]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            Failure(
                6,
                "CONFLICT",
                format!("Missing {attr} while checking move results"),
            )
        })?;
    Ok(actual.eq_ignore_ascii_case(expected))
}

async fn remaining_ids(cloud: &CloudClient, target: &str, ids: &[String]) -> Result<Vec<String>> {
    let mut parts = target.split(',');
    let project = parts.next().ok_or("Missing target project")?;
    let kind = parts.next().ok_or("Missing target issue type")?;
    let parent = parts.next();
    let result = cloud
        .issues()
        .bulk_fetch_issues(BulkFetchIssueRequest {
            fields: Some(vec!["project".into(), "issuetype".into(), "parent".into()]),
            issue_ids_or_keys: ids.to_vec(),
            ..Default::default()
        })
        .send_raw()
        .await?;
    let mut issues = BTreeMap::new();
    let incomplete = || {
        Failure(
            6,
            "CONFLICT",
            "Cannot verify all issue IDs. The plan was left unchanged.".into(),
        )
    };
    for row in result["issues"].as_array().ok_or_else(incomplete)? {
        let id = row["id"].as_str().ok_or_else(incomplete)?;
        if issues.insert(id, &row["fields"]).is_some() {
            return Err(incomplete().into());
        }
    }
    if issues.len() != ids.len() {
        return Err(incomplete().into());
    }
    let mut remaining = Vec::new();
    for id in ids {
        let fields = issues.get(id.as_str()).ok_or_else(incomplete)?;
        let same_project = matches_reference(&fields["project"], project)?;
        let same_type = matches_reference(&fields["issuetype"], kind)?;
        let same_parent = match parent {
            None => true,
            Some(_) if fields["parent"].is_null() => false,
            Some(key) => matches_reference(&fields["parent"], key)?,
        };
        if !(same_project && same_type && same_parent) {
            remaining.push(id.clone());
        }
    }
    Ok(remaining)
}

async fn track(cloud: &CloudClient, id: &str) -> Result<Value> {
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
                return Err(Failure(
                    15,
                    "MOVE_FAILED",
                    format!("Task {id} ended with status {status}"),
                )
                .into());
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
