use crate::{Failure, Result};
use jira::cloud::{
    CloudClient,
    models::{BulkTransitionSubmitInput, IssueBulkTransitionPayload},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};

fn number(v: &Value) -> Option<NonZeroU64> {
    v.as_u64()
        .and_then(NonZeroU64::new)
        .or_else(|| v.as_str()?.parse().ok())
}

fn choose(
    rows: &[Value],
    id: Option<NonZeroU64>,
    to: Option<&str>,
) -> std::result::Result<Value, &'static str> {
    let mut matches = Vec::new();
    for row in rows {
        if row["isAvailable"] == false {
            continue;
        }
        let transition = number(&row["transitionId"]).or_else(|| number(&row["id"]));
        let status = &row["to"];
        let name = status["statusName"]
            .as_str()
            .or_else(|| status["name"].as_str())
            .unwrap_or("");
        if let Some(requested) = id {
            if transition != Some(requested) {
                continue;
            }
        } else if to
            .is_none_or(|s| s.trim().is_empty() || s.trim().to_lowercase() != name.to_lowercase())
        {
            continue;
        }
        let status_id = number(&status["statusId"])
            .or_else(|| number(&status["id"]))
            .ok_or("missing status ID")?;
        let transition = transition.ok_or("missing transition ID")?;
        if row["fields"].as_object().is_some_and(|fields| {
            fields.values().any(|f| {
                f["required"] == true && f["hasDefaultValue"] != true && f["defaultValue"].is_null()
            })
        }) {
            return Err("transition requires additional fields");
        }
        matches.push(json!({"transitionId":transition.to_string(),"statusId":status_id.to_string(),"status":name}));
    }
    match matches.len() {
        0 => Err("transition unavailable"),
        1 => Ok(matches.remove(0)),
        _ => Err("ambiguous transition"),
    }
}

pub(super) async fn individual(client: &jira::Client, dc: bool, key: &str) -> Result<Value> {
    let mut req = if dc {
        jira::server::ServerClient::new(client.clone())
            .issues()
            .get_transitions(key)
            .config()?
    } else {
        CloudClient::new(client.clone())
            .issues()
            .get_transitions(key)
            .config()?
    };
    req.query.push((
        "expand".into(),
        jira::core::QueryValue::Scalar("transitions.fields".into()),
    ));
    Ok(client.send_raw(&req).await?)
}

pub fn transition_id(row: &Value) -> Result<NonZeroU64> {
    number(&row["transitionId"]).ok_or_else(|| "Missing planned transition ID".into())
}

pub async fn single(client: &jira::Client, dc: bool, key: &str, to: &str) -> Result<NonZeroU64> {
    let data = individual(client, dc, key).await?;
    let row = choose(
        data["transitions"]
            .as_array()
            .ok_or("Missing transitions")?,
        None,
        Some(to),
    )
    .map_err(|e| format!("{key}: {e}"))?;
    transition_id(&row)
}

async fn workflows(cloud: &CloudClient, ids: &[String]) -> Result<Vec<Value>> {
    let mut groups = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursor = None;
    loop {
        let api = cloud.issue_bulk_operations();
        let mut req = api.get_available_transitions(ids.join(","));
        if let Some(value) = cursor {
            req = req.starting_after(value);
        }
        let mut data = req.send_raw().await?;
        groups.append(
            data["availableTransitions"]
                .as_array_mut()
                .ok_or("Missing workflow information")?,
        );
        let Some(next) = data["startingAfter"].as_str().filter(|v| !v.is_empty()) else {
            break;
        };
        if !seen.insert(next.to_owned()) {
            return Err("Repeated workflow cursor".into());
        }
        cursor = Some(next.to_owned());
    }
    Ok(groups)
}

pub async fn prepare(
    client: &jira::Client,
    dc: bool,
    ids: &[String],
    keys: &BTreeMap<String, String>,
    id: Option<NonZeroU64>,
    to: Option<&str>,
) -> Result<Value> {
    let mut entries = json!({});
    let mut errors = Vec::new();
    let cloud = CloudClient::new(client.clone());
    let mut destinations = BTreeSet::new();
    for batch in ids.chunks(100) {
        let mut groups = Vec::new();
        if !dc {
            groups = workflows(&cloud, batch).await?;
        }
        let mut by_issue = BTreeMap::new();
        for (index, group) in groups.iter().enumerate() {
            for value in group["issues"]
                .as_array()
                .ok_or("Missing workflow issue IDs")?
            {
                let key = value.as_str().ok_or("Invalid workflow issue key")?;
                if by_issue.insert(key, index).is_some() {
                    return Err(format!("Duplicate workflow for {key}").into());
                }
            }
        }
        for issue in batch {
            let key = keys.get(issue).unwrap_or(issue);
            let mut selected = if dc {
                let data = individual(client, true, issue).await?;
                choose(
                    data["transitions"]
                        .as_array()
                        .ok_or("Missing transitions")?,
                    id,
                    to,
                )
            } else {
                let Some(&index) = by_issue
                    .get(key.as_str())
                    .or_else(|| by_issue.get(issue.as_str()))
                else {
                    errors.push(format!("{key}: no matching workflow"));
                    continue;
                };
                let group = &groups[index];
                let rows = group["transitions"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let mut selected = choose(rows, id, to);
                if group["isTransitionsFiltered"] == true && selected.is_ok() {
                    let data = individual(client, false, issue).await?;
                    let exact = choose(
                        data["transitions"]
                            .as_array()
                            .ok_or("Missing transitions")?,
                        id,
                        to,
                    );
                    if exact != selected {
                        selected = Err("filtered or ambiguous workflow")
                    }
                }
                if let Ok(row) = &mut selected {
                    row["group"] = json!(format!("{}-{index}", batch[0]));
                }
                selected
            };
            match &mut selected {
                Ok(row) => {
                    row["key"] = json!(key);
                    destinations.insert(row["statusId"].clone().to_string());
                    entries[issue] = row.take();
                }
                Err(reason) => errors.push(format!("{key}: {reason}")),
            }
        }
    }
    if destinations.len() > 1 {
        for issue in ids {
            if let Some(row) = entries.get(issue) {
                errors.push(format!(
                    "{}: conflicting destination {}",
                    row["key"], row["statusId"]
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(Failure(6, "CONFLICT", errors.join(", ")).into());
    }
    Ok(json!({"strategy":if dc{"sequential"}else{"bulk"},"transitions":entries,"id":id,"to":to}))
}

pub async fn check(
    client: &jira::Client,
    dc: bool,
    ids: &[String],
    changes: &Value,
) -> Result<Value> {
    let saved = &changes["transitions"];
    let keys = ids
        .iter()
        .map(|id| {
            Ok((
                id.clone(),
                saved[id]["key"]
                    .as_str()
                    .ok_or("Missing issue key")?
                    .to_owned(),
            ))
        })
        .collect::<Result<_>>()?;
    let fresh = prepare(
        client,
        dc,
        ids,
        &keys,
        number(&changes["id"]),
        changes["to"].as_str(),
    )
    .await?;
    let mut changed = Vec::new();
    for id in ids {
        let row = &fresh["transitions"][id];
        if ["transitionId", "statusId"]
            .iter()
            .any(|k| row[k] != saved[id][k])
        {
            changed.push(keys[id].clone());
        }
    }
    if !changed.is_empty() {
        return Err(Failure(
            6,
            "CONFLICT",
            format!(
                "Workflow changed for {}. Create a new plan.",
                changed.join(", ")
            ),
        )
        .into());
    }
    Ok(fresh)
}

pub fn request(changes: &Value, ids: &[String]) -> Result<IssueBulkTransitionPayload> {
    let mut groups = BTreeMap::new();
    for id in ids {
        let row = &changes["transitions"][id];
        let group = row["group"].as_str().ok_or("Missing workflow group")?;
        let transition = transition_id(row)?.to_string();
        groups
            .entry((group, transition))
            .or_insert_with(Vec::new)
            .push(id.clone());
    }
    Ok(IssueBulkTransitionPayload {
        bulk_transition_inputs: groups
            .into_iter()
            .map(
                |((_, transition_id), selected_issue_ids_or_keys)| BulkTransitionSubmitInput {
                    transition_id,
                    selected_issue_ids_or_keys,
                },
            )
            .collect(),
        send_bulk_notification: None,
    })
}
