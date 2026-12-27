use super::bulk::{self, task_id, wait};
use jira::cloud::models::BulkFetchIssueRequest;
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

impl Move {
    fn destination(&self) -> Result<String> {
        let project = self.project.as_deref().ok_or("Pass --project")?;
        let kind = self.kind.ok_or("Pass --type ISSUE_TYPE_ID")?;
        if !super::valid_identifier(project)
            || self
                .parent
                .as_deref()
                .is_some_and(|s| !super::valid_identifier(s))
        {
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
        if key.as_deref().is_some_and(|s| !super::valid_identifier(s)) {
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
        emit(&wait(&cloud, id, "MOVE_FAILED").await?, cli.compact)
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
            let (ids, _) = bulk::targets(&cloud, None, jql, limit).await?;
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
            bulk::submit_batch(&db, &cloud, id, &plan, end, "MOVE_FAILED", || async {
                cloud
                    .issue_bulk_operations()
                    .submit_bulk_move(payload(
                        target.to_string(),
                        plan.ids[plan.done..end].to_vec(),
                        false,
                    ))
                    .send_raw()
                    .await
            })
            .await?;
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
