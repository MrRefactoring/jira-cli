mod api;
mod issues;
use clap::{Parser, Subcommand};
use jira_rs_cli_api as generated;
use jira_rs_cli_core::{Config, Failure, Profile, Result, config_path};
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "jira",
    version,
    about = "Jira Cloud and Data Center from the terminal"
)]
struct Cli {
    #[arg(long, short = 'p', global = true)]
    profile: Option<String>,
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    compact: bool,
    #[arg(long, global = true)]
    read_only: bool,
    #[arg(long, global = true)]
    dry_run: bool,
    #[arg(long, short = 'y', global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = "Show SDK and catalog versions")]
    Version,
    #[command(about = "List commands, search the catalog, or inspect a command")]
    Schema {
        #[arg(long)]
        all: bool,
        path: Vec<String>,
    },
    #[command(about = "Inspect compiled API support without connecting")]
    Capabilities,
    #[command(about = "Run a generated SDK operation", disable_help_flag = true)]
    Api {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = "Create a named profile without saving a token")]
    Init {
        #[arg(long)]
        host: String,
        #[arg(long="type",default_value="cloud",value_parser=["cloud","dc"])]
        deployment: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        email: Option<String>,
    },
    #[command(about = "Inspect configuration")]
    Config {
        #[arg(value_parser=["path","list","validate"])]
        action: String,
    },
    #[command(about = "Inspect or select a profile")]
    Auth {
        #[arg(value_parser=["list","status","switch"])]
        action: String,
        name: Option<String>,
    },
    #[command(about = "Check server and authentication using read-only requests")]
    Doctor,
    #[command(about="Search and view issues",visible_aliases=["i","issues"])]
    Issue {
        #[command(subcommand)]
        action: issues::Action,
    },
}

fn emit(v: &Value, compact: bool) -> Result<()> {
    let mut out = std::io::stdout().lock();
    if compact {
        serde_json::to_writer(&mut out, v)?
    } else {
        serde_json::to_writer_pretty(&mut out, v)?
    }
    writeln!(out)?;
    Ok(())
}

fn schema(path: &[String], all: bool) -> Result<Value> {
    use std::collections::BTreeSet;
    let search = path.first().is_some_and(|p| p == "search");
    let prefix = path.strip_prefix(&["api".into()]).unwrap_or(path);
    let key = if search {
        path[1..].join(" ")
    } else {
        prefix.join(" ")
    };
    if !search && prefix.len() == 3 {
        return Ok(serde_json::to_value(generated::find(&key)?)?);
    }
    if all {
        return Ok(Value::Array(
            generated::catalog()
                .map(|(_, l)| serde_json::from_str(l))
                .collect::<serde_json::Result<_>>()?,
        ));
    }
    let entries = generated::catalog()
        .filter_map(|(name, _)| {
            if search {
                return name.contains(&key).then_some(name);
            }
            if !key.is_empty() && !name.strip_prefix(&key)?.starts_with(' ') {
                return None;
            }
            name.split_whitespace().nth(prefix.len())
        })
        .collect::<BTreeSet<_>>();
    if entries.is_empty() {
        return Err("Unknown API group".into());
    }
    Ok(json!(entries))
}

fn resolve(cli: &Cli) -> Result<Profile> {
    let mut p = Config::load()?.resolve(cli.profile.as_deref())?;
    p.read_only |= cli.read_only;
    Ok(p)
}

async fn run(cli: &Cli) -> Result<()> {
    let v = match &cli.cmd {
        Cmd::Version => {
            json!({"version":env!("CARGO_PKG_VERSION"),"sdk":"0.6.0","operations":generated::catalog().count()})
        }
        Cmd::Capabilities => {
            json!({"compiled":schema(&[],false)?,"operations":generated::catalog().count()})
        }
        Cmd::Schema { path, all } => schema(path, *all)?,
        Cmd::Api { args } => return api::run(cli, args).await,
        Cmd::Init {
            host,
            deployment,
            project,
            email,
        } => {
            let mut cfg = Config::load()?;
            let key = cli.profile.as_deref().unwrap_or("default");
            if key.is_empty() || cfg.profiles.contains_key(key) {
                return Err(Failure::config("Choose an unused profile name").into());
            }
            let p = Profile {
                host: host.clone(),
                deployment: deployment.clone(),
                email: email.clone(),
                default_project: project.clone(),
                read_only: cli.read_only,
            };
            p.validate()?;
            cfg.profiles.insert(key.to_owned(), p);
            cfg.active_profile = key.to_owned();
            if !cli.dry_run {
                cfg.save()?
            }
            json!({"profile":key,"saved":!cli.dry_run})
        }
        Cmd::Config { action } if action == "path" => json!(config_path()?),
        Cmd::Config { action } if action == "validate" => {
            for p in Config::load()?.profiles.values() {
                p.validate()?
            }
            json!({"valid":true})
        }
        Cmd::Config { .. } | Cmd::Auth { action: _, name: _ }
            if matches!(&cli.cmd, Cmd::Config { .. })
                || matches!(&cli.cmd,Cmd::Auth{action,..} if action=="list") =>
        {
            let cfg = Config::load()?;
            json!({"active":cfg.active_profile,"profiles":cfg.profiles.keys().collect::<Vec<_>>()})
        }
        Cmd::Auth { action, name } if action == "switch" => {
            let mut cfg = Config::load()?;
            let key = name.as_deref().ok_or("Specify profile")?;
            cfg.resolve(Some(key))?;
            cfg.active_profile = key.to_owned();
            if !cli.dry_run {
                cfg.save()?
            }
            json!({"active":key,"saved":!cli.dry_run})
        }
        Cmd::Config { .. } => unreachable!(),
        Cmd::Auth { .. } | Cmd::Doctor => {
            let p = resolve(cli)?;
            let c = p.client(&p.deployment)?;
            let mut status = json!({"deployment":p.deployment,"readOnly":p.read_only});
            if matches!(cli.cmd, Cmd::Doctor) {
                let name = format!("{} server-info get", p.deployment);
                let info = c
                    .send_raw(&generated::request(&c, &name, generated::Args::default())?)
                    .await?;
                status["version"] = info["version"].clone();
            }
            let name = format!("{} myself get-current-user", p.deployment);
            let me = c
                .send_raw(&generated::request(&c, &name, generated::Args::default())?)
                .await?;
            status["user"] = me["displayName"].clone();
            status
        }
        Cmd::Issue { action } => return issues::run(cli, action).await,
    };
    emit(&v, cli.compact)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(v) => v,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(code as u8);
        }
    };
    match run(&cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if let Some(io) = e.downcast_ref::<std::io::Error>()
                && io.kind() == std::io::ErrorKind::BrokenPipe
            {
                return ExitCode::SUCCESS;
            }
            let failure = Failure::classify(e.as_ref());
            if cli.json
                || !std::io::stdout().is_terminal()
                || std::env::args().any(|a| a == "--json")
            {
                eprintln!("{}", failure.json())
            } else {
                eprintln!("Error: {failure}")
            }
            ExitCode::from(failure.0)
        }
    }
}
