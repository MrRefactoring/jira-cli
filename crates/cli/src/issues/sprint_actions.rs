use super::Profile;
use jira::core::Body;
use jira::futures_util::{StreamExt, TryStreamExt};
use jira_rs_cli_tui::{SprintAction, SprintChange, SprintError, SprintTotals};
use serde_json::Value;

pub(super) async fn preview(p: &Profile, board: i64, id: i64) -> Result<SprintTotals, SprintError> {
    use SprintError::Rejected;
    let client = p
        .client(&p.deployment)
        .map_err(|_| Rejected("Cannot open Jira profile"))?;
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::agile::AgileClient::new(client);
    let dc = p.deployment == "dc";
    let config = if dc {
        server.board().get_configuration(board).send_raw().await
    } else {
        cloud.board().get_configuration(board).send_raw().await
    }
    .map_err(|_| Rejected("Cannot read board configuration."))?;
    let invalid = || Rejected("Cannot identify the board's completed statuses.");
    let done = config["columnConfig"]["columns"]
        .as_array()
        .and_then(|columns| columns.last())
        .and_then(|column| column["statuses"].as_array())
        .ok_or_else(invalid)?
        .iter()
        .map(|status| status["id"].as_str().ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let mut issues = if dc {
        server
            .sprint()
            .get_issues_for_sprint(id)
            .fields(["status"])
            .max_results(100)
            .stream()
            .map_ok(|issue| issue.fields)
            .boxed()
    } else {
        cloud
            .sprint()
            .get_issues_for_sprint(id)
            .fields(["status"])
            .max_results(100)
            .stream()
            .map_ok(|issue| issue.fields)
            .boxed()
    };
    let mut totals = SprintTotals {
        completed: 0,
        incomplete: 0,
    };
    while let Some(fields) = issues
        .try_next()
        .await
        .map_err(|_| Rejected("Cannot load all sprint issues."))?
    {
        let status = fields
            .as_ref()
            .and_then(|f| f.get("status"))
            .and_then(|s| s["id"].as_str())
            .ok_or(Rejected("Missing issue status."))?;
        if done.contains(&status) {
            totals.completed += 1;
        } else {
            totals.incomplete += 1;
        }
    }
    Ok(totals)
}

pub(super) async fn save(p: &Profile, change: SprintChange) -> Result<(), SprintError> {
    use SprintAction::*;
    use SprintError::*;
    jira_rs_cli_core::guard(p.read_only, "POST", true, false)
        .map_err(|_| Rejected("Read-only profile"))?;
    let client = p
        .client(&p.deployment)
        .map_err(|_| Rejected("Cannot open Jira profile"))?;
    let dc = p.deployment == "dc";
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::agile::AgileClient::new(client.clone());
    let invalid = || Rejected("Invalid sprint change");
    let mut body = change.patch;
    let mut request = if change.action == Create {
        let name = body["name"].as_str().ok_or_else(invalid)?;
        let config = if dc {
            server
                .sprint()
                .create_sprint(name)
                .origin_board_id(change.board)
                .config()
        } else {
            cloud
                .sprint()
                .create_sprint(name)
                .origin_board_id(change.board)
                .config()
        };
        body["originBoardId"] = change.board.into();
        config
    } else {
        let id = change.original["id"].as_i64().ok_or_else(invalid)?;
        let current = if dc {
            server.sprint().get_sprint(id).send_raw().await
        } else {
            cloud.sprint().get_sprint(id).send_raw().await
        }
        .map_err(|_| Rejected("Could not verify the sprint. Nothing sent."))?;
        let state = current["state"].as_str().unwrap_or_default();
        let allowed = match change.action {
            Edit => matches!(state, "future" | "active") || (!dc && state == "closed"),
            Start => state == "future",
            Complete => state == "active",
            _ => false,
        };
        if !allowed || current["id"] != id || current["state"] != change.original["state"] {
            return Err(Rejected("Sprint changed. Close this dialog and refresh."));
        }
        if matches!(change.action, Start | Complete)
            && ["name", "startDate", "endDate"]
                .iter()
                .any(|key| current[key] != change.original[key])
        {
            return Err(Rejected(
                "Sprint details changed. Refresh before confirming.",
            ));
        }
        let fields = body.as_object_mut().ok_or_else(invalid)?;
        for (key, value) in fields.iter() {
            if current[key] != change.original[key] && current[key] != *value {
                return Err(Conflict(key.clone(), current[key].clone()));
            }
        }
        fields.retain(|key, value| current[key] != *value);
        match change.action {
            Start => body["state"] = "active".into(),
            Complete => {
                let expected = change.totals.ok_or_else(invalid)?;
                if preview(p, change.board, id).await? != expected {
                    return Err(Rejected("Sprint counts changed. Reopen to review."));
                }
                body["state"] = "closed".into();
            }
            Edit if fields.is_empty() => return Ok(()),
            _ => {}
        }
        if dc {
            server.sprint().partially_update_sprint(id).config()
        } else {
            cloud.sprint().partially_update_sprint(id).config()
        }
    }
    .map_err(|_| Rejected("Cannot prepare the sprint request"))?;
    let expected_state = body["state"].as_str().map(str::to_owned);
    request.body = Some(Body::Json(body));
    match client.send_raw(&request).await {
        Ok(response)
            if response.get("id").and_then(Value::as_i64).is_some()
                && (change.action == Create || response["id"] == change.original["id"])
                && expected_state.is_none_or(|s| response["state"] == s) =>
        {
            Ok(())
        }
        Err(e) if e.status() == Some(403) => {
            Err(Rejected("Jira denied permission to manage this sprint."))
        }
        Err(e) if matches!(e.status(), Some(400 | 409 | 422)) => Err(Rejected(
            "Jira rejected the changes. Check the fields and sprint state.",
        )),
        _ => Err(Uncertain),
    }
}
