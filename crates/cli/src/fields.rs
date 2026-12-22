use crate::{Cli, Result, resolve};
use clap::Subcommand;
use jira_rs_cli_core::fields::{Cache, find, list};
use serde_json::{Value, json};

#[derive(Subcommand)]
pub enum Action {
    List {
        #[arg(long)]
        custom: bool,
    },
    View {
        name: String,
    },
    Search {
        query: String,
    },
    Refresh,
}
pub fn cache(cli: &Cli, action: &str) -> Result<Value> {
    let db = Cache::open()?;
    if action == "clear" && !cli.dry_run {
        return Ok(json!({"cleared":db.clear()?}));
    }
    Ok(json!({"fieldCatalogs":db.count()?}))
}
pub async fn run(cli: &Cli, action: &Action, no_cache: bool) -> Result<Value> {
    let p = resolve(cli)?;
    let lookup = match action {
        Action::View { name } => Some(name.as_str()),
        _ => None,
    };
    let fields = list(&p, matches!(action, Action::Refresh), no_cache, lookup).await?;
    Ok(match action {
        Action::List { custom } => json!(
            fields
                .iter()
                .filter(|f| !*custom || f.custom)
                .collect::<Vec<_>>()
        ),
        Action::View { name } => json!(find(&fields, name)?),
        Action::Search { query } => {
            let query = query.to_lowercase();
            json!(
                fields
                    .iter()
                    .filter(|f| f.name.to_lowercase().contains(&query)
                        || f.id.to_lowercase().contains(&query))
                    .collect::<Vec<_>>()
            )
        }
        Action::Refresh => json!({"fields":fields.len()}),
    })
}
