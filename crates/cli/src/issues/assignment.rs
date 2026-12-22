use super::bulk;
use crate::{Cli, Failure, Profile, Result, emit};
use clap::Args;
use jira::cloud::{
    CloudClient,
    models::{
        BulkFetchIssueRequest, IssueBulkEditPayload, JiraIssueFields,
        JiraSingleSelectUserPickerField, JiraUserField,
    },
};
use jira::server::{ServerClient, models::User};
use jira_rs_cli_core::{guard, plans::Plans};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Args)]
#[group(skip)]
pub struct Options {
    #[arg(long,conflicts_with_all=["key","from_branch"],help="Save an assignment plan for the matching IDs. Requires --limit or --all")]
    pub jql: Option<String>,
    #[arg(long, requires = "jql", conflicts_with = "all")]
    limit: Option<std::num::NonZeroUsize>,
    #[arg(long, requires = "jql")]
    all: bool,
    #[arg(long,conflicts_with_all=["key","from_branch","jql","user"],help="Apply or resume a saved assignment plan")]
    pub apply_plan: Option<String>,
}

fn payload(ids: &[String], account: &str) -> IssueBulkEditPayload {
    IssueBulkEditPayload {
        selected_issue_ids_or_keys: ids.to_vec(),
        selected_actions: vec!["assignee".into()],
        edited_fields_input: JiraIssueFields {
            single_select_clearable_user_picker_fields: Some(vec![
                JiraSingleSelectUserPickerField {
                    field_id: "assignee".into(),
                    user: Some(JiraUserField {
                        account_id: account.into(),
                    }),
                },
            ]),
            ..Default::default()
        },
        send_bulk_notification: None,
    }
}

async fn remaining(
    cloud: &CloudClient,
    dc: Option<&ServerClient>,
    ids: &[String],
    user: &str,
) -> Result<Vec<String>> {
    let rows = if let Some(server) = dc {
        vec![
            server
                .issues()
                .get_issue(ids[0].clone())
                .fields(["assignee"])
                .send_raw()
                .await?,
        ]
    } else {
        let mut result = cloud
            .issues()
            .bulk_fetch_issues(BulkFetchIssueRequest {
                fields: Some(vec!["assignee".into()]),
                issue_ids_or_keys: ids.to_vec(),
                ..Default::default()
            })
            .send_raw()
            .await?;
        let Value::Array(rows) = result["issues"].take() else {
            return Err("Missing assignment verification results".into());
        };
        rows
    };
    let mut verified = BTreeMap::new();
    let attr = if dc.is_some() { "name" } else { "accountId" };
    let incomplete = || {
        Failure(
            6,
            "CONFLICT",
            "Cannot verify assignees for all planned IDs".into(),
        )
    };
    for row in &rows {
        let id = row["id"].as_str().ok_or_else(incomplete)?;
        let assignee = row["fields"].get("assignee").ok_or_else(incomplete)?;
        let matches =
            !assignee.is_null() && assignee[attr].as_str().ok_or_else(incomplete)? == user;
        if verified.insert(id, matches).is_some() {
            return Err(incomplete().into());
        }
    }
    if verified.len() != ids.len() {
        return Err(incomplete().into());
    }
    let mut rest = Vec::new();
    for id in ids {
        if !*verified.get(id.as_str()).ok_or_else(incomplete)? {
            rest.push(id.clone());
        }
    }
    Ok(rest)
}

impl Options {
    pub async fn run(&self, cli: &Cli, p: &Profile, user: Option<&str>) -> Result<()> {
        if cli.offline || p.host == "https://example.invalid" {
            return Err("Assignment plans require an online Jira profile".into());
        }
        if self.jql.is_some() {
            if self.limit.is_none() && !self.all {
                return Err("Specify --limit N or --all to freeze the target set".into());
            }
        } else {
            guard(p.read_only, "PUT", cli.yes, cli.dry_run)?;
        }
        let client = p.client(&p.deployment)?;
        let dc = p.deployment == "dc";
        let me = client
            .get(if dc {
                "/rest/api/2/myself"
            } else {
                "/rest/api/3/myself"
            })
            .send_raw()
            .await?;
        let account = me[if dc { "name" } else { "accountId" }]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Cannot verify Jira account")?;
        let identity = if dc {
            me["key"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(account)
        } else {
            account
        };
        let scope = json!([p.host, p.profile, p.deployment, identity]).to_string();
        let cloud = CloudClient::new(client.clone());
        let server = dc.then(|| ServerClient::new(client));
        let db = Plans::open()?;
        if let Some(jql) = &self.jql {
            let user = match user {
                Some("@me") => account,
                Some(name) if !name.trim().is_empty() && name != "-1" => name,
                _ => return Err("Specify a fixed account ID or username".into()),
            };
            let ids = bulk::ids(
                &cloud,
                server.as_ref(),
                jql,
                self.limit.map_or(usize::MAX, |n| n.get()),
            )
            .await?;
            let changes = json!({"assignee":user});
            let id = if cli.dry_run {
                None
            } else {
                Some(db.save(&scope, "assign", &ids, &changes)?)
            };
            return emit(
                &json!({"planId":id,"count":ids.len(),"issueIds":ids,"changes":changes}),
                cli.compact,
            );
        }
        let id = self.apply_plan.as_deref().ok_or("Missing plan ID")?;
        let mut plan = db.get(&scope, "assign", id)?;
        if plan.status == "complete" {
            return emit(
                &json!({"planId":id,"status":plan.status,"done":plan.done}),
                cli.compact,
            );
        }
        if !matches!(plan.status.as_str(), "ready" | "tracking" | "submitting") {
            return Err(Failure(
                6,
                "CONFLICT",
                "Plan expired or replaced. Inspect jira plan.".into(),
            )
            .into());
        }
        let changes = plan.changes.as_ref().ok_or("Missing assignment changes")?;
        let user = changes["assignee"]
            .as_str()
            .ok_or("Missing planned assignee")?;
        if cli.dry_run {
            return emit(
                &json!({"planId":id,"issueIds":plan.ids,"changes":changes,"done":plan.done,"status":plan.status,"taskId":plan.task}),
                cli.compact,
            );
        }
        while plan.done < plan.ids.len() {
            let end = (plan.done + if dc { 1 } else { 1000 }).min(plan.ids.len());
            let batch = &plan.ids[plan.done..end];
            let uncertain = plan.status == "submitting";
            if uncertain || (plan.status == "ready" && changes["recheck"] == true) {
                let _lock = db.submission_lock()?;
                let mut rest = remaining(&cloud, server.as_ref(), batch, user).await?;
                if rest.is_empty() {
                    if !uncertain {
                        db.claim(id, plan.done)?;
                    }
                    db.finish_verified(id, plan.done, end)?;
                    plan.done = end;
                    plan.status = "ready".into();
                    continue;
                }
                if uncertain || rest.len() != batch.len() {
                    rest.extend_from_slice(&plan.ids[end..]);
                    let next = db.reconcile(id, &plan, &rest)?;
                    return emit(
                        &json!({"status":"confirmation_required","previousPlanId":id,"planId":next,"issueIds":rest,"count":rest.len(),"changes":{"assignee":user}}),
                        cli.compact,
                    );
                }
            }
            if let Some(server) = &server {
                let _lock = db.submission_lock()?;
                db.claim(id, plan.done)?;
                let issue = &batch[0];
                let assignee = User {
                    name: Some(user.into()),
                    ..Default::default()
                };
                server.issues().assign_issue(issue,assignee).send_raw().await.map_err(|e|{
                    let reason=Failure::classify(&e).1;
                    let message=format!("Plan {id} stopped at {issue} ({reason}). Resume with --apply-plan {id} --yes to verify the assignee.");
                    Failure(10,"PARTIAL_FAILURE",message)
                })?;
                db.finish_verified(id, plan.done, end)?;
            } else {
                bulk::submit_batch(&db, &cloud, id, &plan, end, "ASSIGN_FAILED", || async {
                    cloud
                        .issue_bulk_operations()
                        .submit_bulk_edit(payload(batch, user))
                        .send_raw()
                        .await
                })
                .await?;
            }
            plan.done = end;
            plan.status = "ready".into();
            plan.task = None;
        }
        emit(
            &json!({"planId":id,"status":"complete","done":plan.done}),
            cli.compact,
        )
    }
}
