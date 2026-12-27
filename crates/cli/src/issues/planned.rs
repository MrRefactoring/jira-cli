use super::{bulk, delete_plan, edit_plan, transition_plan};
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

pub enum Operation<'a> {
    Delete,
    Assign(Option<&'a str>),
    Edit(&'a Value),
    Transition(Option<std::num::NonZeroU64>, Option<&'a str>),
}

#[derive(Args)]
#[group(skip)]
pub struct Options {
    #[arg(long,conflicts_with_all=["key","from_branch"],help="Save a plan for the matching IDs. Requires --limit or --all")]
    pub jql: Option<String>,
    #[arg(long, requires = "jql", conflicts_with = "all")]
    limit: Option<std::num::NonZeroUsize>,
    #[arg(long, requires = "jql")]
    all: bool,
    #[arg(long,conflicts_with_all=["key","from_branch","jql"],help="Apply or resume a saved plan")]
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
    changes: &Value,
) -> Result<Vec<String>> {
    let names = if changes.get("transitions").is_some() {
        vec!["status".into()]
    } else if changes.get("payload").is_some() {
        edit_plan::names(&changes["payload"])
    } else {
        vec!["assignee".to_owned()]
    };
    let rows = if let Some(server) = dc {
        vec![
            server
                .issues()
                .get_issue(ids[0].clone())
                .fields(names)
                .send_raw()
                .await?,
        ]
    } else if ids.len() == 1 && changes["strategy"] == "sequential" {
        vec![
            cloud
                .issues()
                .get_issue(ids[0].clone())
                .fields(names)
                .send_raw()
                .await?,
        ]
    } else {
        let mut rows = Vec::with_capacity(ids.len());
        let size = if names
            .iter()
            .any(|id| matches!(id.as_str(), "labels" | "components"))
        {
            100
        } else {
            1000
        };
        for batch in ids.chunks(size) {
            let mut result = cloud
                .issues()
                .bulk_fetch_issues(BulkFetchIssueRequest {
                    fields: Some(names.clone()),
                    issue_ids_or_keys: batch.to_vec(),
                    ..Default::default()
                })
                .send_raw()
                .await?;
            let Value::Array(page) = result["issues"].take() else {
                return Err("Missing verification results".into());
            };
            rows.extend(page);
        }
        rows
    };
    let mut verified = BTreeMap::new();
    let attr = if dc.is_some() { "name" } else { "accountId" };
    let incomplete = || Failure(6, "CONFLICT", "Cannot verify all planned IDs".into());
    for row in &rows {
        let id = row["id"].as_str().ok_or_else(incomplete)?;
        let matches = if let Some(saved) = changes.get("transitions") {
            let actual = row["fields"]["status"]["id"]
                .as_str()
                .ok_or_else(incomplete)?;
            saved[id]["statusId"] == actual
        } else if let Some(body) = changes.get("payload") {
            edit_plan::matches(&row["fields"], body)?
        } else {
            let assignee = row["fields"].get("assignee").ok_or_else(incomplete)?;
            !assignee.is_null()
                && assignee[attr].as_str().ok_or_else(incomplete)? == changes["assignee"]
        };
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
    pub async fn run(&self, cli: &Cli, p: &Profile, operation: Operation<'_>) -> Result<()> {
        let op = match operation {
            Operation::Delete => "delete",
            Operation::Assign(_) => "assign",
            Operation::Transition(..) => "transition",
            Operation::Edit(body) => {
                if self.jql.is_some() {
                    edit_plan::validate(body)?;
                }
                "edit"
            }
        };
        if cli.offline || p.host == "https://example.invalid" {
            return Err("Issue plans require an online Jira profile".into());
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
        let server = dc.then(|| ServerClient::new(client.clone()));
        let db = Plans::open()?;
        if let Some(jql) = &self.jql {
            let (mut ids, keys) = bulk::targets(
                &cloud,
                server.as_ref(),
                jql,
                self.limit.map_or(usize::MAX, |n| n.get()),
            )
            .await?;
            let changes = match operation {
                Operation::Delete => {
                    delete_plan::prepare(&cloud, server.as_ref(), &mut ids, &keys).await?
                }
                Operation::Transition(id, to) => {
                    transition_plan::prepare(&client, dc, &ids, &keys, id, to).await?
                }
                Operation::Assign(user) => {
                    let name = match user {
                        Some("@me") => account,
                        Some(name) if !name.trim().is_empty() && name != "-1" => name,
                        _ => return Err("Specify a fixed account ID or username".into()),
                    };
                    json!({"assignee":name})
                }
                Operation::Edit(body) => edit_plan::prepare(&cloud, dc, &ids, body).await?,
            };
            let id = if cli.dry_run {
                None
            } else {
                Some(db.save(&scope, op, &ids, &changes)?)
            };
            return emit(
                &json!({"planId":id,"count":ids.len(),"issueIds":ids,"changes":changes}),
                cli.compact,
            );
        }
        let id = self.apply_plan.as_deref().ok_or("Missing plan ID")?;
        let mut plan = db.get(&scope, op, id)?;
        if plan.status == "complete" {
            return emit(
                &json!({"planId":id,"status":plan.status,"done":plan.done}),
                cli.compact,
            );
        }
        if plan.status == "unconfirmed" {
            if cli.dry_run {
                return emit(
                    &json!({"planId":id,"status":plan.status,"issueIds":plan.ids,"done":plan.done,"unconfirmedIssueId":plan.ids.get(plan.done)}),
                    cli.compact,
                );
            }
            return Err(Failure(
                6,
                "CONFLICT",
                "Deletion unconfirmed. Check Jira before preparing a new plan.".into(),
            )
            .into());
        }
        if !matches!(plan.status.as_str(), "ready" | "tracking" | "submitting") {
            return Err(Failure(
                6,
                "CONFLICT",
                "Plan expired or replaced. Inspect jira plan.".into(),
            )
            .into());
        }
        let changes = plan.changes.as_ref().ok_or("Missing planned changes")?;
        let edit = changes.get("payload");
        if edit.is_some() != (op == "edit") {
            return Err("Unexpected plan payload".into());
        }
        let user = changes["assignee"].as_str();
        let sequential = dc || changes["strategy"] == "sequential";
        if cli.dry_run {
            return emit(
                &json!({"planId":id,"issueIds":plan.ids,"changes":changes,"done":plan.done,"status":plan.status,"taskId":plan.task}),
                cli.compact,
            );
        }
        if op == "delete" {
            return delete_plan::apply(cli, p, &db, id, &plan).await;
        }
        let mut checked = None;
        while plan.done < plan.ids.len() {
            let end = (plan.done + if sequential { 1 } else { 1000 }).min(plan.ids.len());
            let batch = &plan.ids[plan.done..end];
            let uncertain = plan.status == "submitting";
            if uncertain || (plan.status == "ready" && changes["recheck"] == true) {
                let _lock = db.submission_lock()?;
                let mut rest = remaining(&cloud, server.as_ref(), batch, changes).await?;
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
                        &json!({"status":"confirmation_required","previousPlanId":id,"planId":next,"issueIds":rest,"count":rest.len(),"changes":changes}),
                        cli.compact,
                    );
                }
            }
            if op == "transition" && plan.task.is_none() && checked.is_none() {
                checked = Some(
                    transition_plan::check(&client, dc, &plan.ids[plan.done..], changes).await?,
                );
            }
            if sequential {
                let issue = &batch[0];
                let request = if op == "transition" {
                    let transition =
                        transition_plan::transition_id(&changes["transitions"][issue])?;
                    super::transition(&client, p, issue, transition)?
                } else if let Some(body) = edit {
                    let mut request = if let Some(server) = &server {
                        server
                            .issues()
                            .edit_issue(issue, Default::default())
                            .config()?
                    } else {
                        cloud
                            .issues()
                            .edit_issue(issue, Default::default())
                            .config()?
                    };
                    request.body = Some(jira::core::Body::Json(body.clone()));
                    request
                } else {
                    let assignee = User {
                        name: Some(user.ok_or("Missing planned assignee")?.into()),
                        ..Default::default()
                    };
                    server
                        .as_ref()
                        .ok_or("Missing DC client")?
                        .issues()
                        .assign_issue(issue, assignee)
                        .config()?
                };
                let _lock = db.submission_lock()?;
                db.claim(id, plan.done)?;
                if let Err(e) = client.send_raw(&request).await {
                    let reason = Failure::classify(&e).1;
                    let message = format!(
                        "Plan {id} stopped at {issue} ({reason}). Resume with --apply-plan {id} --yes to verify the result."
                    );
                    return Err(Failure(10, "PARTIAL_FAILURE", message).into());
                }
                db.finish_verified(id, plan.done, end)?;
            } else if op == "transition" {
                let body = transition_plan::request(checked.as_ref().unwrap_or(changes), batch)?;
                bulk::submit_batch(&db, &cloud, id, &plan, end, "TRANSITION_FAILED", || async {
                    cloud
                        .issue_bulk_operations()
                        .submit_bulk_transition(body)
                        .send_raw()
                        .await
                })
                .await?;
            } else {
                let (body, failure) = if edit.is_some() {
                    (edit_plan::request(changes, batch)?, "EDIT_FAILED")
                } else {
                    (
                        payload(batch, user.ok_or("Missing planned assignee")?),
                        "ASSIGN_FAILED",
                    )
                };
                bulk::submit_batch(&db, &cloud, id, &plan, end, failure, || async {
                    cloud
                        .issue_bulk_operations()
                        .submit_bulk_edit(body)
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
