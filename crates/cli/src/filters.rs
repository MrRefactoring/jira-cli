use crate::{Cli, Result, api, generated, pagination::Window, request_profile};
use clap::Subcommand;
use jira::futures_util::TryStreamExt;
use jira_rs_cli_core::guard;
use serde_json::{Value, json};

#[derive(Subcommand)]
pub enum Action {
    #[command(about = "List visible Cloud filters or Data Center favourites")]
    List {
        #[command(flatten)]
        window: Window,
    },
    View {
        #[arg(value_parser=clap::value_parser!(i64).range(1..))]
        id: i64,
    },
    #[command(about = "Create a filter using Jira's default sharing settings")]
    Create {
        #[arg(long)]
        name: String,
        #[arg(long, short = 'q')]
        jql: String,
        #[arg(long)]
        description: Option<String>,
    },
    Edit {
        #[arg(value_parser=clap::value_parser!(i64).range(1..))]
        id: i64,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, short = 'q')]
        jql: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    Delete {
        #[arg(value_parser=clap::value_parser!(i64).range(1..))]
        id: i64,
    },
}

async fn list(c: &jira::Client, dc: bool, window: &Window, dry: bool) -> Result<Value> {
    let (offset, limit) = window.bounds(100)?;
    if dc {
        let sdk = jira::server::ServerClient::new(c.clone());
        let request = sdk.filters().get_favourite_filters();
        if dry {
            return Ok(api::preview(&request.config()?));
        }
        let rows = request.send().await?;
        return Ok(json!(
            rows.into_iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>()
        ));
    }
    let sdk = jira::cloud::CloudClient::new(c.clone());
    let size = window.page_size.map_or(100, |v| v.get()) as usize;
    let request = sdk
        .filters()
        .get_filters_paginated()
        .start_at(offset.try_into()?)
        .max_results(size.min(limit).try_into()?);
    if dry {
        return Ok(api::preview(&request.config()?));
    }
    let mut stream = request.stream();
    let mut rows = Vec::new();
    while rows.len() < limit {
        let Some(row) = stream.try_next().await? else {
            break;
        };
        rows.push(row);
    }
    Ok(json!(rows))
}

fn body(
    name: Option<&String>,
    jql: Option<&String>,
    description: Option<&String>,
) -> Result<Value> {
    let mut fields = serde_json::Map::new();
    for (key, value) in [("name", name), ("jql", jql), ("description", description)] {
        if let Some(value) = value {
            if key != "description" && value.trim().is_empty() {
                return Err("Name and JQL cannot be blank".into());
            }
            fields.insert(key.into(), json!(value));
        }
    }
    if fields.is_empty() {
        return Err("Specify --name, --jql or --description".into());
    }
    Ok(Value::Object(fields))
}

pub async fn run(cli: &Cli, action: &Action) -> Result<Value> {
    let (p, offline) = request_profile(cli, false)?;
    execute(cli, &p, action, offline, cli.yes).await
}

async fn execute(
    cli: &Cli,
    p: &crate::Profile,
    action: &Action,
    offline: bool,
    confirmed: bool,
) -> Result<Value> {
    let dc = p.deployment == "dc";
    let client = || p.client(&p.deployment);
    let mut args = generated::Args::default();
    let (operation, id) = match action {
        Action::List { window } => {
            let c = if cli.dry_run {
                api::offline_client()?
            } else {
                client()?
            };
            return list(&c, dc, window, cli.dry_run).await;
        }
        Action::View { id } => ("get", Some(*id)),
        Action::Delete { id } => ("delete", Some(*id)),
        Action::Create {
            name,
            jql,
            description,
        } => {
            args.0.insert(
                "filter".into(),
                body(Some(name), Some(jql), description.as_ref())?,
            );
            ("create", None)
        }
        Action::Edit {
            id,
            name,
            jql,
            description,
        } => {
            args.0.insert(
                "body".into(),
                body(name.as_ref(), jql.as_ref(), description.as_ref())?,
            );
            ("update", Some(*id))
        }
    };
    let command = format!("{} filters {operation}", p.deployment);
    let op = generated::find(&command)?;
    guard(p.read_only, &op.method, confirmed, cli.dry_run)?;
    if let Some(id) = id {
        args.0.insert("id".into(), json!(id));
    }
    let needs_name = !dc && matches!(action, Action::Edit { name: None, .. });
    if needs_name && offline {
        return Err("Specify --name for an offline Cloud filter edit".into());
    }
    let c = if cli.dry_run && !needs_name {
        api::offline_client()?
    } else {
        client()?
    };
    if needs_name && let Action::Edit { id, .. } = action {
        let current = jira::cloud::CloudClient::new(c.clone())
            .filters()
            .get_filter(*id)
            .send()
            .await?;
        args.0.get_mut("body").ok_or("Missing filter body")?["name"] = json!(current.name);
    }
    let req = generated::request(&c, &command, args)?;
    if cli.dry_run {
        return Ok(api::preview(&req));
    }
    Ok(c.send_raw(&req).await?)
}

#[cfg(feature = "tui")]
pub(crate) async fn interactive(
    cli: &Cli,
    p: &crate::Profile,
    request: jira_rs_cli_tui::FilterRequest,
) -> std::result::Result<jira_rs_cli_tui::FilterReply, &'static str> {
    use jira_rs_cli_tui::{FilterReply, FilterRequest};
    let read = async |id| {
        let value = execute(cli, p, &Action::View { id }, false, false)
            .await
            .map_err(|_| "Cannot read filter. Check its ID and permissions.")?;
        filter_value(&value, Some(id))
    };
    let (action, expected) = match request {
        FilterRequest::Open(id) => return read(id).await.map(FilterReply::Opened),
        _ if p.read_only || cli.dry_run => return Err("Cannot write filters in this mode."),
        FilterRequest::Favorite(id, add) => {
            if p.deployment != "cloud" || id <= 0 {
                return Err("Favorites can only be changed on Cloud.");
            }
            let error = "Favorite change not confirmed. Reopen favorites to check.";
            let sdk = jira::cloud::CloudClient::new(p.client(&p.deployment).map_err(|_| error)?);
            let value = if add {
                sdk.filters().set_favourite_for_filter(id).send_raw().await
            } else {
                sdk.filters()
                    .delete_favourite_for_filter(id)
                    .send_raw()
                    .await
            }
            .map_err(|_| error)?;
            if filter_id(&value) != Some(id) {
                return Err(error);
            }
            if value["favourite"].as_bool() != Some(add)
                && read(id).await.map_err(|_| error)?.info.favorite != Some(add)
            {
                return Err(error);
            }
            return Ok(FilterReply::Favorite);
        }
        FilterRequest::Create(name, jql) => (
            Action::Create {
                name,
                jql,
                description: None,
            },
            None,
        ),
        FilterRequest::Update(original, jql) => {
            let current = read(original.info.id).await?;
            if current.info.writable == Some(false) || original.info.writable == Some(false) {
                return Err("View only. Save a copy instead.");
            }
            if current.info.name != original.info.name || current.jql != original.jql {
                return Err("Filter changed in Jira. Reopen it or save a copy.");
            }
            (
                Action::Edit {
                    id: original.info.id,
                    name: (p.deployment != "dc").then_some(original.info.name),
                    jql: Some(jql),
                    description: None,
                },
                Some(original.info.id),
            )
        }
    };
    let value = execute(cli, p, &action, false, true)
        .await
        .map_err(|_| "Save not confirmed. Check Jira before retrying.")?;
    filter_value(&value, expected)
        .map(FilterReply::Saved)
        .map_err(|_| "Save not confirmed. Check Jira before retrying.")
}

#[cfg(feature = "tui")]
fn filter_value(
    value: &Value,
    expected: Option<i64>,
) -> std::result::Result<jira_rs_cli_tui::SavedFilter, &'static str> {
    let invalid = "Incomplete Jira filter response.";
    let info = filter_info(value)
        .filter(|f| expected.is_none_or(|id| id == f.id))
        .ok_or(invalid)?;
    let jql = value["jql"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or(invalid)?;
    Ok(jira_rs_cli_tui::SavedFilter {
        info,
        jql: jql.to_owned(),
    })
}

#[cfg(feature = "tui")]
fn filter_id(value: &Value) -> Option<i64> {
    value["id"]
        .as_i64()
        .or_else(|| value["id"].as_str()?.parse().ok())
        .filter(|&id| id > 0)
}

#[cfg(feature = "tui")]
fn filter_info(value: &Value) -> Option<jira_rs_cli_tui::FilterInfo> {
    let id = filter_id(value)?;
    let name = value["name"]
        .as_str()
        .filter(|v| !v.trim().is_empty())?
        .to_owned();
    let owner = ["displayName", "name"]
        .into_iter()
        .find_map(|k| value["owner"][k].as_str().filter(|v| !v.trim().is_empty()))
        .map(str::to_owned);
    Some(jira_rs_cli_tui::FilterInfo {
        id,
        name,
        owner,
        favorite: value["favourite"].as_bool(),
        writable: value["isWritable"]
            .as_bool()
            .or_else(|| value["editable"].as_bool()),
    })
}

#[cfg(feature = "tui")]
pub(crate) async fn search(
    client: jira::Client,
    dc: bool,
    favorites: bool,
    query: String,
    offset: i64,
) -> Result<jira_rs_cli_tui::Response> {
    use jira_rs_cli_tui::Response;
    if dc || favorites {
        let data = if dc {
            jira::server::ServerClient::new(client)
                .filters()
                .get_favourite_filters()
                .send_raw()
                .await?
        } else {
            jira::cloud::CloudClient::new(client)
                .filters()
                .get_favourite_filters()
                .send_raw()
                .await?
        };
        let mut items: Vec<_> = data
            .as_array()
            .ok_or("Missing favorites")?
            .iter()
            .filter_map(filter_info)
            .collect();
        for f in &mut items {
            f.favorite = Some(true);
        }
        return Ok(Response::Filters(items, None));
    }
    let sdk = jira::cloud::CloudClient::new(client);
    let mut req = sdk
        .filters()
        .get_filters_paginated()
        .start_at(offset)
        .max_results(50)
        .expand(["owner", "favourite", "isWritable"]);
    if !query.is_empty() {
        req = req.filter_name(query).is_substring_match(true);
    }
    let page = req.send_raw().await?;
    let rows = page["values"].as_array().ok_or("Missing filters")?;
    let end = page["startAt"]
        .as_i64()
        .unwrap_or(offset)
        .checked_add(rows.len().try_into()?)
        .ok_or("Invalid filter offset")?;
    let next = (!rows.is_empty()
        && end > offset
        && page["isLast"] != true
        && page["total"]
            .as_i64()
            .map_or(page["isLast"] == false, |total| end < total))
    .then_some(end);
    Ok(Response::Filters(
        rows.iter().filter_map(filter_info).collect(),
        next,
    ))
}
