use crate::{Cli, Config, Result};
use clap::Subcommand;
use serde_json::{Value, json};

#[derive(Subcommand)]
pub enum Action {
    List,
    View {
        name: String,
    },
    #[command(about = "Save a query in the user configuration")]
    Set {
        name: String,
        jql: String,
    },
    #[command(about = "Remove a query from the user configuration")]
    Remove {
        name: String,
    },
}

pub fn run(cli: &Cli, action: &Action) -> Result<Value> {
    let queries = &cli.project.issue.queries;
    let (name, value) = match action {
        Action::List => return Ok(json!(queries)),
        Action::View { name } => return Ok(json!(queries.get(name).ok_or("Unknown local query")?)),
        Action::Set { name, jql } => (name, Some(jql)),
        Action::Remove { name } => (name, None),
    };
    if cli.no_config {
        return Err("Cannot change user queries with --no-config".into());
    }
    if name.trim().is_empty() || value.is_some_and(|s| s.trim().is_empty()) {
        return Err("Expected a query name and non-empty JQL".into());
    }
    let mut config = Config::load()?;
    if let Some(jql) = value {
        config.issue.queries.insert(name.clone(), jql.clone());
    } else {
        config
            .issue
            .queries
            .remove(name)
            .ok_or("Unknown user query")?;
    }
    if !cli.dry_run {
        config.save()?;
    }
    Ok(json!({"query":name,"jql":value,"saved":!cli.dry_run}))
}
