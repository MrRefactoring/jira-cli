use crate::{Cli, Cmd, Config, Failure, Result};
use clap::{CommandFactory, Parser, Subcommand};
use jira_rs_cli_core::project::Project;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Subcommand)]
pub enum Action {
    List,
    View { name: String },
    Set { name: String, command: String },
    Remove { name: String },
}

fn validate(name: &str, command: &str) -> Result<Vec<String>> {
    if name.is_empty()
        || name.starts_with('-')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        || name == "help"
        || Cli::command().find_subcommand(name).is_some()
    {
        return Err(Failure::config(format!("Invalid or reserved alias: {name}")).into());
    }
    let parts = shlex::split(command).ok_or_else(|| Failure::config("Unclosed quote in alias"))?;
    if parts.is_empty() || parts[0].starts_with(['!', '-', '$']) {
        return Err(Failure::config("An alias must start with a CLI command").into());
    }
    if parts.iter().any(|arg| {
        arg == "--yes"
            || arg.starts_with("--yes=")
            || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('y'))
    }) {
        return Err(Failure::config("Pass --yes directly on the command line").into());
    }
    Ok(parts)
}

pub fn manage(cli: &Cli, action: &Action) -> Result<Value> {
    let mut config = Config::load()?;
    let aliases = &cli.project.aliases;
    let (name, value) = match action {
        Action::List => return Ok(json!(aliases)),
        Action::View { name } => return Ok(json!(aliases.get(name).ok_or("Unknown alias")?)),
        Action::Set { name, command } => {
            validate(name, command)?;
            config.aliases.insert(name.clone(), command.clone());
            (name, command.as_str())
        }
        Action::Remove { name } => {
            config.aliases.remove(name).ok_or("Unknown global alias")?;
            (name, "")
        }
    };
    if !cli.dry_run {
        config.save()?;
    }
    Ok(json!({"alias":name,"command":value,"saved":!cli.dry_run}))
}

fn substitute(parts: Vec<String>, args: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut consumed = 0;
    let mut all = false;
    for part in parts {
        if part == "$@" {
            if all {
                return Err("Use $@ only once".into());
            }
            all = true;
            out.extend_from_slice(args);
        } else if let Some(index) = part.strip_prefix('$').and_then(|s| s.parse::<usize>().ok()) {
            let value = index
                .checked_sub(1)
                .and_then(|i| args.get(i))
                .ok_or_else(|| format!("Missing alias argument {part}"))?;
            consumed = consumed.max(index);
            out.push(value.clone());
        } else {
            out.push(part);
        }
    }
    if !all {
        out.extend_from_slice(&args[consumed..]);
    }
    Ok(out)
}

pub fn prepare(mut cli: Cli) -> Result<Cli> {
    if matches!(
        cli.cmd,
        Cmd::Version
            | Cmd::Doctor(_)
            | Cmd::Schema { live: false, .. }
            | Cmd::Capabilities
            | Cmd::Completion(_)
            | Cmd::Init(_)
            | Cmd::Migrate(_)
            | Cmd::Config { .. }
            | Cmd::Auth {
                action: crate::auth::Action::Login { .. }
                    | crate::auth::Action::Logout
                    | crate::auth::Action::Switch { .. }
                    | crate::auth::Action::List
            }
    ) {
        return Ok(cli);
    }
    let config = if cli.no_config {
        Config::default()
    } else {
        Config::load()?
    };
    let project = if cli.no_config {
        Project::default()
    } else {
        Project::load(&config, cli.config.as_deref())?
    };
    let mut local = false;
    let mut seen = BTreeSet::new();
    while let Cmd::External(args) = &cli.cmd {
        let name = &args[0];
        let command = project
            .aliases
            .get(name)
            .ok_or_else(|| format!("Unknown command: {name}"))?;
        if !seen.insert(name.clone()) {
            return Err(Failure::config("Alias cycle").into());
        }
        local |= config.aliases.get(name) != Some(command);
        let parts = substitute(validate(name, command)?, &args[1..])?;
        if local
            && parts.iter().any(|arg| {
                matches!(
                    arg.split('=').next(),
                    Some(
                        "--output-file"
                            | "--meta-file"
                            | "--overwrite"
                            | "--upload-assets"
                            | "--editor"
                            | "--open"
                            | "--allow-lossy"
                            | "--body-file"
                            | "--description-file"
                            | "--attach"
                    )
                )
            })
        {
            return Err(Failure::config("Use a direct command for local files").into());
        }
        let mut next = Cli::try_parse_from(std::iter::once("jira".to_string()).chain(parts))?;
        if local
            && (matches!(
                &next.cmd,
                Cmd::Init(_)
                    | Cmd::Completion(_)
                    | Cmd::Migrate(_)
                    | Cmd::Auth {
                        action: crate::auth::Action::Login { .. }
                            | crate::auth::Action::Logout
                            | crate::auth::Action::Switch { .. }
                    }
                    | Cmd::Query {
                        action: crate::queries::Action::Set { .. }
                            | crate::queries::Action::Remove { .. }
                    }
                    | Cmd::Alias {
                        action: Action::Set { .. } | Action::Remove { .. }
                    }
                    | Cmd::Issue {
                        action: crate::issues::Action::Start(_)
                            | crate::issues::Action::Checkout(_)
                    }
                    | Cmd::Plan { clear: Some(_) }
            ) || matches!(&next.cmd,Cmd::Cache{action,..} if action=="clear")
                || matches!(&next.cmd,Cmd::Doctor(options) if options.fix))
        {
            return Err(Failure::config(
                "Use a direct command to change local settings, branches or stored data",
            )
            .into());
        }
        next.yes |= cli.yes;
        next.dry_run |= cli.dry_run;
        next.read_only |= cli.read_only;
        next.offline |= cli.offline;
        next.no_input |= cli.no_input;
        next.compact |= cli.compact;
        next.json |= cli.json;
        next.profile = cli.profile.or(next.profile);
        next.no_config = cli.no_config;
        next.config = cli.config;
        cli = next;
    }
    cli.project = project;
    Ok(cli)
}
