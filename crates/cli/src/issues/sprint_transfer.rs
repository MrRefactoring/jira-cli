use super::{Profile, board};
use jira_rs_cli_tui::{IssueAction, IssueReply, IssueRequest, SprintRef};
use serde_json::Value;

type Result<T> = std::result::Result<T, &'static str>;

fn sprint(row: &Value, group: Option<&str>) -> Result<SprintRef> {
    let invalid = "Cannot verify sprint details.";
    let state = row["state"]
        .as_str()
        .or(group)
        .ok_or(invalid)?
        .to_ascii_lowercase();
    if !matches!(state.as_str(), "active" | "future") || group.is_some_and(|s| s != state) {
        return Err(invalid);
    }
    Ok(SprintRef {
        id: row["id"].as_i64().filter(|id| *id > 0).ok_or(invalid)?,
        name: row["name"].as_str().ok_or(invalid)?.into(),
        state,
    })
}

async fn source(p: &Profile, request: &IssueRequest) -> Result<Vec<SprintRef>> {
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let issue = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .issue()
            .get_issue(&request.key)
            .fields(["sprint"])
            .send_raw()
            .await
    } else {
        jira::agile::AgileClient::new(client)
            .issue()
            .get_issue(&request.key)
            .fields(["sprint"])
            .send_raw()
            .await
    }
    .map_err(|_| "Cannot read current sprint.")?;
    if issue["id"] != request.id || issue["key"] != request.key {
        return Err("Issue changed. Refresh first.");
    }
    let mut source = match issue["fields"].get("sprint") {
        Some(Value::Null) => vec![],
        Some(Value::Array(rows)) => rows
            .iter()
            .filter(|row| {
                !row["state"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("closed"))
            })
            .map(|row| sprint(row, None))
            .collect::<Result<Vec<_>>>()?,
        Some(row) => vec![sprint(row, None)?],
        None => return Err("Sprint field unavailable."),
    };
    source.sort_by_key(|s| s.id);
    Ok(source)
}

async fn targets(p: &Profile, id: i64, source: &[SprintRef]) -> Result<Vec<SprintRef>> {
    let mut options = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for state in ["active", "future"] {
        let rows = board::sprint_rows(p, id, state, 0, 50, usize::MAX)
            .await
            .map_err(|_| "Cannot load board sprints.")?;
        for row in rows {
            let target = sprint(&row, Some(state))?;
            if !seen.insert(target.id) {
                return Err("Sprints changed. Reopen to review.");
            }
            if !source.iter().any(|s| s.id == target.id) {
                options.push(target);
            }
        }
    }
    Ok(options)
}

pub(super) async fn run(p: &Profile, request: IssueRequest) -> Result<IssueReply> {
    let current = source(p, &request).await?;
    let Some(change) = request.transfer else {
        let options = match request.action {
            IssueAction::ToSprint(board) => targets(p, board, &current).await?,
            IssueAction::ToBacklog => vec![],
            _ => return Err("Invalid sprint action."),
        };
        if current.is_empty() && options.is_empty() {
            return Err(if request.action == IssueAction::ToBacklog {
                "Already in backlog."
            } else {
                "No active or future sprints."
            });
        }
        return Ok(IssueReply::Destinations(current, options));
    };
    if change.source != current {
        return Err("Current sprint changed. Reopen to review.");
    }
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let dc = p.deployment == "dc";
    let key = request.key;
    let result = if let Some(target) = change.target {
        let IssueAction::ToSprint(board) = request.action else {
            return Err("Invalid destination.");
        };
        if !targets(p, board, &current).await?.contains(&target) {
            return Err("Destination changed. Reopen to review.");
        }
        if dc {
            jira::server::ServerClient::new(client)
                .sprint()
                .move_issues_to_sprint_and_rank(
                    target.id,
                    jira::server::models::IssueAssignRequest {
                        issues: Some(vec![key]),
                    },
                )
                .send_raw()
                .await
        } else {
            jira::agile::AgileClient::new(client)
                .sprint()
                .move_issues_to_sprint_and_rank(
                    target.id,
                    jira::agile::models::IssueRankRequest {
                        issues: Some(vec![key]),
                        ..Default::default()
                    },
                )
                .send_raw()
                .await
        }
    } else if current.is_empty() {
        return Err("Already in backlog.");
    } else if dc {
        jira::server::ServerClient::new(client)
            .backlog()
            .move_issues_to_backlog([key])
            .send_raw()
            .await
    } else {
        jira::agile::AgileClient::new(client)
            .backlog()
            .move_issues_to_backlog([key])
            .send_raw()
            .await
    };
    match result {
        Ok(Value::Null) => Ok(IssueReply::Saved),
        Err(e) if matches!(e.status(), Some(400 | 403 | 404 | 409 | 422)) => {
            Err("Jira rejected the move. Check sprint state and permissions.")
        }
        _ => Ok(IssueReply::Blocked(
            "Move outcome unknown. Check Jira before retrying.",
        )),
    }
}
