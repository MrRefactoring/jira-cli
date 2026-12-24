use super::Profile;
use jira::core::Body;
use jira_rs_cli_tui::{SprintAction, SprintChange, SprintError};
use serde_json::Value;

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
            Complete => body["state"] = "closed".into(),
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
