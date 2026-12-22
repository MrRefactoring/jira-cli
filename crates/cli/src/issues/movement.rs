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
    project: String,
    #[arg(long = "type", value_name = "ISSUE_TYPE_ID")]
    kind: std::num::NonZeroU64,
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
}

impl Move {
    pub async fn run(&self, cli: &Cli, p: &Profile) -> Result<()> {
        let key = self.target.resolve(cli, true)?;
        for id in [&key, &self.project].into_iter().chain(self.parent.iter()) {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return Err("Expected a Jira key or ID".into());
            }
        }
        if p.deployment == "dc" {
            return Err(Failure(
                14,
                "UNSUPPORTED",
                format!(
                    "Move this issue manually in Jira: {}/browse/{}",
                    p.host.trim_end_matches('/'),
                    key
                ),
            )
            .into());
        }
        guard(p.read_only, "POST", cli.yes, cli.dry_run)?;
        let client = if cli.dry_run {
            api::offline_client()?
        } else {
            p.client("cloud")?
        };
        let cloud = CloudClient::new(client.clone());
        let bulk = cloud.issue_bulk_operations();
        let mut target = format!("{},{}", self.project, self.kind);
        if let Some(parent) = &self.parent {
            target.push(',');
            target.push_str(parent);
        }
        let mapping = TargetToSourcesMapping {
            infer_classification_defaults: true,
            infer_field_defaults: true,
            infer_status_defaults: true,
            infer_subtask_type_default: self.include_subtasks,
            issue_ids_or_keys: Some(vec![key]),
            ..Default::default()
        };
        let request = bulk
            .submit_bulk_move(IssueBulkMovePayload {
                target_to_sources_mapping: Some([(target, mapping)].into()),
                ..Default::default()
            })
            .config()?;
        if cli.dry_run {
            return emit(&api::preview(&request), cli.compact);
        }
        let submitted = client.send_raw(&request).await?;
        let id = submitted["taskId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                Failure(
                    15,
                    "SERVER",
                    "Missing task ID. Check Jira before resubmitting.".into(),
                )
            })?;
        if self.no_wait {
            return emit(&submitted, cli.compact);
        }
        let result = tokio::time::timeout(Duration::from_secs(120), track(&cloud, id))
            .await
            .map_err(|_| {
                Failure(
                    9,
                    "TIMEOUT",
                    format!("Stopped waiting for task {id}. Check its status before resubmitting."),
                )
            })??;
        emit(&result, cli.compact)
    }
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
