use super::{Profile, transition, transition_plan};
use jira_rs_cli_tui::CardMove;
use serde_json::Value;

pub(super) async fn load(p: &Profile, key: String) -> Result<Vec<Value>, &'static str> {
    if p.read_only {
        return Err(" Read-only profile.");
    }
    let client = p
        .client(&p.deployment)
        .map_err(|_| " Cannot open profile.")?;
    let mut data = transition_plan::individual(&client, p.deployment == "dc", &key)
        .await
        .map_err(|_| " Cannot read transitions.")?;
    match data["transitions"].take() {
        Value::Array(rows) => Ok(rows
            .into_iter()
            .filter(|row| row["isAvailable"] != false && row["id"].is_string())
            .collect()),
        _ => Err(" Missing transitions."),
    }
}

pub(super) async fn save(p: &Profile, change: CardMove) -> Result<(), &'static str> {
    jira_rs_cli_core::guard(p.read_only, "POST", true, false).map_err(|_| "Read-only profile.")?;
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let key = &change.key;
    let current = if p.deployment == "dc" {
        jira::server::ServerClient::new(client.clone())
            .issues()
            .get_issue(key)
            .fields(["status"])
            .send_raw()
            .await
    } else {
        jira::cloud::CloudClient::new(client.clone())
            .issues()
            .get_issue(key)
            .fields(["status"])
            .send_raw()
            .await
    }
    .map_err(|_| "Cannot verify issue. Refresh before retrying.")?;
    if current["id"] != change.issue_id
        || current["key"] != *key
        || current["fields"]["status"]["id"] != change.source
    {
        return Err("Issue changed. Refresh the board.");
    }
    let selected = &change.transition;
    let rows = load(p, key.clone()).await?;
    if !rows.iter().any(|row| {
        row["id"] == selected["id"]
            && row["name"] == selected["name"]
            && row["to"]["id"] == selected["to"]["id"]
            && row["fields"] == selected["fields"]
    }) {
        return Err("Transition changed. Refresh the board.");
    }
    let id = selected["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or("Invalid transition ID.")?;
    let mut request = transition(&client, p, key, id).map_err(|_| "Cannot prepare transition.")?;
    if !change.fields.is_empty() {
        let Some(jira::core::Body::Json(body)) = &mut request.body else {
            return Err("Cannot prepare fields.");
        };
        body["fields"] = change.fields.into();
    }
    client
        .send_raw(&request)
        .await
        .map(|_| ())
        .map_err(|error| match error.status() {
            Some(400 | 403 | 404 | 409 | 422) => {
                "Jira rejected this transition. Refresh the board."
            }
            _ => "Outcome unknown. Check Jira before retrying.",
        })
}
