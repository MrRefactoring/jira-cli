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
    guard(p.read_only, &op.method, cli.yes, cli.dry_run)?;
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
