use crate::{Cli, Profile, Result, fields};
use clap::Args;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Args, Default)]
#[group(skip)]
pub struct Updates {
    #[arg(long = "field")]
    fields: Vec<String>,
    #[arg(long = "field-json")]
    exact: Vec<String>,
    #[arg(long)]
    add: Vec<String>,
    #[arg(long)]
    remove: Vec<String>,
    #[arg(long)]
    clear: Vec<String>,
    #[arg(long)]
    read_modify_write: bool,
}

fn entry(s: &str) -> Result<(&str, &str)> {
    s.split_once('=')
        .filter(|(k, _)| !k.trim().is_empty())
        .ok_or_else(|| "Use field=value".into())
}

fn equivalent(a: &Value, b: &Value) -> bool {
    a == b
        || ["id", "accountId", "name", "value"]
            .iter()
            .any(|key| a[*key].is_string() && a[*key] == b[*key])
}

fn convert(key: &str, text: &str, kind: Option<&str>) -> Result<Value> {
    if text.starts_with(['[', '{']) {
        return Ok(serde_json::from_str(text)?);
    }
    if matches!(key, "labels" | "summary" | "description" | "environment") || kind == Some("string")
    {
        return Ok(json!(text));
    }
    if matches!(
        key,
        "components" | "versions" | "fixVersions" | "priority" | "issuetype"
    ) {
        return Ok(json!({"name":text}));
    }
    match kind {
        Some("number") => Ok(Value::Number(text.parse()?)),
        Some("boolean") => Ok(Value::Bool(text.parse()?)),
        Some("option") => Ok(json!({"value":text})),
        _ => Ok(serde_json::from_str(text).unwrap_or_else(|_| json!(text))),
    }
}

impl Updates {
    pub async fn apply(
        &self,
        cli: &Cli,
        p: &Profile,
        key: Option<&str>,
        payload: &mut Value,
    ) -> Result<()> {
        let mut resolver = fields::Resolver::new(cli, p);
        let mut mutations: BTreeMap<String, Vec<(&str, Value)>> = BTreeMap::new();
        for (action, values) in [
            ("set", &self.fields),
            ("json", &self.exact),
            ("add", &self.add),
            ("remove", &self.remove),
            ("clear", &self.clear),
        ] {
            for pair in values {
                let (name, text) = if action == "clear" {
                    (pair.as_str(), "")
                } else {
                    entry(pair)?
                };
                let id = resolver.id(name).await?;
                let kind = resolver.kind(&id);
                let value = match action {
                    "json" => serde_json::from_str(text)?,
                    "clear"
                        if kind == Some("array")
                            || matches!(
                                id.as_str(),
                                "labels" | "components" | "versions" | "fixVersions"
                            ) =>
                    {
                        json!([])
                    }
                    "clear" => Value::Null,
                    _ if text == "@me"
                        && (kind == Some("user")
                            || matches!(id.as_str(), "assignee" | "reporter")) =>
                    {
                        if cli.offline {
                            return Err("Resolving @me requires a connection".into());
                        }
                        let dc = p.deployment == "dc";
                        let user = p
                            .client(&p.deployment)?
                            .get(if dc {
                                "/rest/api/2/myself"
                            } else {
                                "/rest/api/3/myself"
                            })
                            .send_raw()
                            .await?;
                        let attr = if dc { "name" } else { "accountId" };
                        json!({(attr):user[attr].as_str().ok_or("Missing user identity")?})
                    }
                    _ => convert(&id, text, kind)?,
                };
                if matches!(action, "add" | "remove") {
                    mutations.entry(id).or_default().push((action, value));
                } else {
                    payload["fields"][&id] = value;
                }
            }
        }
        let current = if self.read_modify_write {
            let key = key.ok_or("--read-modify-write requires an existing issue")?;
            if mutations.is_empty() || cli.offline {
                return Err("Use --read-modify-write with --add or --remove while online".into());
            }
            let client = p.client(&p.deployment)?;
            let names = mutations.keys().cloned().collect::<Vec<_>>();
            Some(if p.deployment == "dc" {
                jira::server::ServerClient::new(client)
                    .issues()
                    .get_issue(key)
                    .fields(names)
                    .send_raw()
                    .await?
            } else {
                jira::cloud::CloudClient::new(client)
                    .issues()
                    .get_issue(key)
                    .fields(names)
                    .send_raw()
                    .await?
            })
        } else {
            None
        };
        for (id, operations) in mutations {
            if payload["fields"].get(&id).is_some() {
                return Err(format!("Cannot replace and update {id} together").into());
            }
            if let Some(issue) = &current {
                let mut values = issue["fields"][&id]
                    .as_array()
                    .ok_or_else(|| format!("Expected an existing collection for {id}"))?
                    .clone();
                for (action, value) in operations {
                    if action == "remove" {
                        values.retain(|v| !equivalent(v, &value));
                    } else if !values.iter().any(|v| equivalent(v, &value)) {
                        values.push(value);
                    }
                }
                payload["fields"][&id] = Value::Array(values);
            } else {
                let map = payload
                    .as_object_mut()
                    .unwrap()
                    .entry("update")
                    .or_insert(json!({}))
                    .as_object_mut()
                    .ok_or("Expected update object")?;
                let values = map
                    .entry(id)
                    .or_insert(json!([]))
                    .as_array_mut()
                    .ok_or("Expected update array")?;
                for (action, value) in operations {
                    values.push(json!({(action):value}));
                }
            }
        }
        if let Some(updates) = payload["update"].as_object()
            && updates
                .keys()
                .any(|key| payload["fields"].get(key).is_some())
        {
            return Err("Do not use the same field in fields and update".into());
        }
        Ok(())
    }
}
