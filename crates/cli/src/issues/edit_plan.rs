use crate::Result;
use jira::cloud::{CloudClient, models::IssueBulkEditPayload};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub fn names(body: &Value) -> Vec<String> {
    ["fields", "update"]
        .iter()
        .filter_map(|k| body[k].as_object())
        .flat_map(|m| m.keys().cloned())
        .collect()
}

pub fn validate(body: &Value) -> Result<()> {
    if names(body).is_empty()
        || body.as_object().is_none_or(|obj| {
            obj.keys()
                .any(|k| !matches!(k.as_str(), "fields" | "update"))
        })
    {
        return Err("Supply only issue fields and updates for a bulk edit".into());
    }
    if names(body).iter().any(|key| {
        matches!(
            key.as_str(),
            "comment" | "worklog" | "attachment" | "issuelinks"
        )
    }) {
        return Err("Use a dedicated command for comments, worklogs, attachments or links".into());
    }
    if let Some(update) = body.get("update") {
        for ops in update.as_object().ok_or("Expected update object")?.values() {
            let ops = ops.as_array().ok_or("Expected update array")?;
            if ops.is_empty()
                || ops.iter().any(|op| {
                    op.as_object().is_none_or(|m| {
                        m.len() != 1
                            || m.keys()
                                .any(|k| !matches!(k.as_str(), "add" | "remove" | "set"))
                    })
                })
            {
                return Err("Expected add, remove or set operations".into());
            }
        }
    }
    Ok(())
}

async fn metadata(
    cloud: &CloudClient,
    ids: &[String],
    names: &[String],
) -> Result<BTreeMap<String, Value>> {
    let mut found = BTreeMap::new();
    let mut cursors = BTreeSet::new();
    let mut cursor = None;
    loop {
        let api = cloud.issue_bulk_operations();
        let mut req = api.get_bulk_editable_fields(ids.join(","));
        if let Some(value) = cursor {
            req = req.starting_after(value);
        }
        let page = req.send_raw().await?;
        for field in page["fields"]
            .as_array()
            .ok_or("Missing bulk edit metadata")?
        {
            if let Some(id) = field["id"].as_str()
                && names.iter().any(|s| s == id)
            {
                found.insert(id.to_string(), field.clone());
            }
        }
        let Some(next) = page["startingAfter"].as_str().filter(|s| !s.is_empty()) else {
            break;
        };
        if found.len() == names.len() {
            break;
        }
        if !cursors.insert(next.to_owned()) {
            return Err("Repeated bulk metadata cursor".into());
        }
        cursor = Some(next.to_owned());
    }
    Ok(found)
}

fn collection(body: &Value, id: &str) -> Option<(&'static str, Vec<Value>)> {
    if let Some(values) = body["fields"].get(id) {
        let items = values.as_array()?;
        return Some((
            if items.is_empty() {
                "REMOVE_ALL"
            } else {
                "REPLACE"
            },
            items.clone(),
        ));
    }
    let ops = body["update"][id].as_array()?;
    for (key, mode) in [("add", "ADD"), ("remove", "REMOVE")] {
        if let Some(items) = ops
            .iter()
            .map(|op| op.get(key).cloned())
            .collect::<Option<Vec<_>>>()
        {
            return Some((mode, items));
        }
    }
    None
}

fn reference(v: &Value, meta: &Value) -> Option<String> {
    if v.as_object()?.len() != 1 {
        return None;
    }
    if let Some(id) = v["id"].as_str() {
        if let Some(options) = meta["fieldOptions"].as_array()
            && !options.iter().any(|option| option["id"] == id)
        {
            return None;
        }
        return Some(id.into());
    }
    let name = v["name"].as_str()?;
    let mut found = meta["fieldOptions"]
        .as_array()?
        .iter()
        .filter(|opt| ["name", "priority", "value"].iter().any(|k| opt[k] == name));
    let id = found.next()?["id"].as_str()?;
    found.next().is_none().then(|| id.to_owned())
}

fn add(input: &mut Value, id: &str, body: &Value, meta: &Value) -> Option<()> {
    let v = &body["fields"][id];
    match id {
        "labels" | "components" => {
            let (mode, values) = collection(body, id)?;
            if let Some(options) = meta["multiSelectFieldOptions"].as_array()
                && !options.iter().any(|v| v == mode)
            {
                return None;
            }
            if id == "labels" {
                let labels = values
                    .iter()
                    .map(|v| Some(json!({"name":v.as_str()?})))
                    .collect::<Option<Vec<_>>>()?;
                input["labelsFields"] =
                    json!([{"fieldId":id,"bulkEditMultiSelectFieldOption":mode,"labels":labels}]);
            } else {
                let components = values
                    .iter()
                    .map(|v| Some(json!({"componentId":reference(v,meta)?.parse::<i64>().ok()?})))
                    .collect::<Option<Vec<_>>>()?;
                input["multiselectComponents"] = json!({"fieldId":id,"bulkEditMultiSelectFieldOption":mode,"components":components});
            }
        }
        "priority" => input["priority"] = json!({"priorityId":reference(v,meta)?}),
        "issuetype" => input["issueType"] = json!({"issueTypeId":reference(v,meta)?}),
        "summary" => input["singleLineTextFields"] = json!([{"fieldId":id,"text":v.as_str()?}]),
        "assignee" | "reporter" => {
            if v.as_object()?.len() != 1 {
                return None;
            }
            let entry = json!({"fieldId":id,"user":{"accountId":v["accountId"].as_str()?}});
            input
                .as_object_mut()?
                .entry("singleSelectClearableUserPickerFields")
                .or_insert(json!([]))
                .as_array_mut()?
                .push(entry);
        }
        _ => return None,
    }
    Some(())
}

pub async fn prepare(cloud: &CloudClient, dc: bool, ids: &[String], body: &Value) -> Result<Value> {
    let sequential = |reason: &str| json!({"strategy":"sequential","reason":reason,"payload":body});
    if dc {
        return Ok(sequential("Data Center uses individual issue updates"));
    }
    let names = names(body);
    if names.len() > 200 {
        return Ok(sequential("More than 200 fields"));
    }
    if let Some(field) = names.iter().find(|f| {
        !matches!(
            f.as_str(),
            "priority"
                | "summary"
                | "issuetype"
                | "assignee"
                | "reporter"
                | "labels"
                | "components"
        )
    }) {
        return Ok(sequential(&format!("No lossless bulk mapping for {field}")));
    }
    let mut template = None;
    for batch in ids.chunks(100) {
        let fields = metadata(cloud, batch, &names).await?;
        let mut input = json!({});
        for id in &names {
            let Some(meta) = fields
                .get(id)
                .filter(|v| v["unavailableMessage"].as_str().is_none_or(str::is_empty))
            else {
                return Ok(sequential(&format!("Bulk Edit unavailable for {id}")));
            };
            if add(&mut input, id, body, meta).is_none() {
                return Ok(sequential(&format!(
                    "Bulk Edit cannot represent the operation on {id}"
                )));
            }
        }
        if template.as_ref().is_some_and(|t| t != &input) {
            return Ok(sequential("Field options differ between issues"));
        }
        template = Some(input);
    }
    let changes = json!({"strategy":"bulk","reason":"All requested changes are available in Cloud Bulk Edit","payload":body,"editedFieldsInput":template});
    let compiled = request(&changes, &[])?;
    if serde_json::to_value(compiled.edited_fields_input)? != changes["editedFieldsInput"] {
        return Ok(sequential(
            "The SDK cannot preserve the entire bulk payload",
        ));
    }
    Ok(changes)
}

pub fn request(changes: &Value, ids: &[String]) -> Result<IssueBulkEditPayload> {
    Ok(IssueBulkEditPayload {
        selected_issue_ids_or_keys: ids.to_vec(),
        selected_actions: names(&changes["payload"]),
        edited_fields_input: serde_json::from_value(changes["editedFieldsInput"].clone())?,
        send_bulk_notification: None,
    })
}

fn same(actual: &Value, expected: &Value) -> bool {
    match expected {
        Value::Object(map) => {
            !map.is_empty()
                && map
                    .iter()
                    .all(|(k, v)| actual.get(k).is_some_and(|a| same(a, v)))
        }
        Value::Array(list) => actual.as_array().is_some_and(|items| {
            items.len() == list.len() && list.iter().zip(items).all(|(v, a)| same(a, v))
        }),
        _ => actual == expected,
    }
}

pub fn matches(fields: &Value, body: &Value) -> Result<bool> {
    let mut matched = true;
    for key in names(body) {
        let actual = fields
            .get(&key)
            .ok_or("Missing field while checking an interrupted edit")?;
        if let Some(expected) = body["fields"].get(&key) {
            matched &= same(actual, expected);
        } else {
            for op in body["update"][&key]
                .as_array()
                .ok_or("Missing update array")?
            {
                if let Some(v) = op.get("set") {
                    matched &= same(actual, v);
                    continue;
                }
                let items = actual
                    .as_array()
                    .ok_or("Cannot verify a non-collection update")?;
                let add = op.get("add");
                let expected = add.unwrap_or(&op["remove"]);
                matched &= items.iter().any(|item| same(item, expected)) == add.is_some();
            }
        }
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_options_and_extra_input_require_individual_requests() {
        let meta =
            json!({"fieldOptions":[{"id":"7","priority":"High"},{"id":"8","priority":"High"}]});
        assert_eq!(reference(&json!({"id":"7"}), &meta), Some("7".into()));
        for value in [
            json!({"id":"9"}),
            json!({"name":"High"}),
            json!({"id":"7","name":"Other"}),
        ] {
            assert!(reference(&value, &meta).is_none());
        }
        assert!(
            collection(
                &json!({"update":{"labels":[{"add":"new"},{"remove":"old"}]}}),
                "labels"
            )
            .is_none()
        );
        assert!(matches(&json!({}), &json!({"fields":{"priority":null}})).is_err());
    }
}
