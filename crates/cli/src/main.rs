mod aliases;
mod api;
mod auth;
mod changes;
mod completion;
mod doctor;
mod download;
mod fields;
mod filter;
mod filters;
mod git;
mod issues;
mod manual;
mod output;
mod pagination;
mod queries;
use clap::{Parser, Subcommand};
use jira_rs_cli_api as generated;
use jira_rs_cli_core::{Config, Failure, Profile, Result, config_path};
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    args_override_self = true,
    name = "jira",
    version,
    about = "Jira Cloud and Data Center from the terminal"
)]
struct Cli {
    #[arg(long, global = true, conflicts_with = "no_config")]
    config: Option<std::path::PathBuf>,
    #[arg(long, global = true)]
    no_config: bool,
    #[arg(long, global = true)]
    offline: bool,
    #[arg(long, global = true)]
    no_input: bool,
    #[arg(skip)]
    project: jira_rs_cli_core::project::Project,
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

impl Cli {
    fn interactive(&self) -> bool {
        !self.no_input
            && !self.json
            && !self.compact
            && std::env::var_os("CI").is_none()
            && std::io::stdin().is_terminal()
            && std::io::stderr().is_terminal()
            && std::io::stdout().is_terminal()
    }
}

#[derive(Subcommand)]
enum Cmd {
    #[command(external_subcommand)]
    External(Vec<String>),
    #[command(about = "Manage global aliases and inspect project aliases")]
    Alias {
        #[command(subcommand)]
        action: aliases::Action,
    },
    #[command(about = "Manage local JQL queries")]
    Query {
        #[command(subcommand)]
        action: queries::Action,
    },
    #[command(about = "Manage saved Jira filters by ID")]
    Filter {
        #[command(subcommand)]
        action: filters::Action,
    },
    #[command(about = "Find Jira fields by name or ID")]
    Field {
        #[command(subcommand)]
        action: fields::Action,
        #[arg(long, global = true)]
        no_cache: bool,
    },
    #[command(about = "Inspect or clear local field metadata")]
    Cache {
        #[arg(value_parser=["status","clear"])]
        action: String,
    },
    #[command(about = "Show SDK and catalog versions")]
    Version,
    #[command(about = "List commands, search the catalog, or inspect a command")]
    Schema {
        #[arg(long)]
        all: bool,
        #[arg(long, conflicts_with_all=["all","offline"], help="Read current Jira fields for issue create or issue edit")]
        live: bool,
        #[arg(long, help = "Project key or ID for issue create")]
        project: Option<String>,
        #[arg(long = "type", help = "Issue type name or ID for issue create")]
        kind: Option<String>,
        path: Vec<String>,
    },
    #[command(about = "Inspect compiled API support without connecting")]
    Capabilities,
    #[command(about = "Show the current Git branch and Jira issue keys")]
    Status,
    #[command(about = "List local plans or clear one with --clear ID --yes")]
    Plan {
        #[arg(long, value_name = "ID")]
        clear: Option<String>,
    },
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
    #[command(about = "Manage accounts and saved credentials")]
    Auth {
        #[command(subcommand)]
        action: auth::Action,
    },
    #[command(about = "Generate shell completion scripts")]
    Completion { shell: clap_complete::Shell },
    #[command(
        about = "Check local settings, Jira connectivity and identity. Use --offline for local checks only"
    )]
    Doctor(doctor::Options),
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
        return Ok(api::schema_flags(serde_json::to_value(generated::find(
            &key,
        )?)?));
    }
    if all {
        return Ok(Value::Array(
            generated::catalog()
                .map(|(_, l)| serde_json::from_str(l).map(api::schema_flags))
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
    resolve_profile(cli, None)
}

fn resolve_profile(cli: &Cli, explicit: Option<&str>) -> Result<Profile> {
    let cfg = if cli.no_config {
        Config::default()
    } else {
        Config::load()?
    };
    select_profile(cli, explicit, &cfg, &cli.project)
}

fn select_profile(
    cli: &Cli,
    explicit: Option<&str>,
    cfg: &Config,
    project: &jira_rs_cli_core::project::Project,
) -> Result<Profile> {
    let profile = explicit.or(cli.profile.as_deref()).or_else(|| {
        if std::env::var_os("JIRA_PROFILE").is_some() || std::env::var_os("JIRA_HOST").is_some() {
            None
        } else {
            project.profile.as_deref()
        }
    });
    let mut p = cfg.resolve(profile)?;
    p.default_project = std::env::var("JIRA_PROJECT")
        .ok()
        .or_else(|| project.project.clone())
        .or(p.default_project);
    p.read_only |= cli.read_only;
    Ok(p)
}

fn request_profile(cli: &Cli, print_jql: bool) -> Result<(Profile, bool)> {
    let mut offline = cli.offline;
    let p = if cli.dry_run || print_jql {
        let cfg = if cli.no_config {
            Config::default()
        } else {
            Config::load()?
        };
        if cli.profile.is_some()
            || cli.project.profile.is_some()
            || std::env::var_os("JIRA_PROFILE").is_some()
            || !cfg.active_profile.is_empty()
            || std::env::var_os("JIRA_HOST").is_some()
        {
            resolve(cli)?
        } else {
            offline = true;
            Profile {
                host: "https://example.invalid".into(),
                default_project: std::env::var("JIRA_PROJECT")
                    .ok()
                    .or_else(|| cli.project.project.clone()),
                deployment: std::env::var("JIRA_TYPE").unwrap_or("cloud".into()),
                ..Default::default()
            }
        }
    } else {
        resolve(cli)?
    };
    Ok((p, offline))
}

async fn run(cli: &Cli) -> Result<()> {
    if cli.offline
        && matches!(
            &cli.cmd,
            Cmd::Field { .. }
                | Cmd::Auth {
                    action: auth::Action::Status
                }
        )
    {
        return Err("This command requires a connection".into());
    }
    if cli.offline
        && !cli.dry_run
        && matches!(
            &cli.cmd,
            Cmd::Auth {
                action: auth::Action::Login { .. }
            } | Cmd::Issue { .. }
                | Cmd::Filter { .. }
        )
        && !matches!(&cli.cmd,Cmd::Issue{action} if action.local(cli))
    {
        return Err("Use --dry-run or --print-jql in offline mode".into());
    }
    let v = match &cli.cmd {
        Cmd::External(_) => unreachable!(),
        Cmd::Status => git::status()?,
        Cmd::Plan { clear } => {
            let plans = jira_rs_cli_core::plans::Plans::open()?;
            if let Some(id) = clear {
                jira_rs_cli_core::guard(false, "DELETE", cli.yes, cli.dry_run)?;
                if cli.dry_run {
                    json!({"clear":id})
                } else {
                    json!({"removed":plans.clear(id)?})
                }
            } else {
                plans.list()?
            }
        }
        Cmd::Query { action } => queries::run(cli, action)?,
        Cmd::Filter { action } => filters::run(cli, action).await?,
        Cmd::Alias { action } => aliases::manage(cli, action)?,
        Cmd::Field { action, no_cache } => fields::run(cli, action, *no_cache).await?,
        Cmd::Cache { action } => fields::cache(cli, action)?,
        Cmd::Version => {
            json!({"version":env!("CARGO_PKG_VERSION"),"sdk":"0.6.0","operations":generated::catalog().count()})
        }
        Cmd::Capabilities => {
            json!({"compiled":schema(&[],false)?,"operations":generated::catalog().count()})
        }
        Cmd::Schema {
            path,
            all,
            live,
            project,
            kind,
        } => {
            if path.first().is_some_and(|s| s == "issue") {
                if *all {
                    return Err("--all is only available for the API catalog".into());
                }
                issues::schema::describe(
                    cli,
                    &path[1..],
                    *live,
                    project.as_deref(),
                    kind.as_deref(),
                )
                .await?
            } else {
                if *live || project.is_some() || kind.is_some() {
                    return Err("Use --live with schema issue create or schema issue edit".into());
                }
                schema(path, *all)?
            }
        }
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
                ..Default::default()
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
        Cmd::Config { .. } => auth::list()?,
        Cmd::Auth { action } => auth::run(cli, action).await?,
        Cmd::Doctor(options) => return doctor::run(cli, options).await,
        Cmd::Completion { shell } => {
            use clap::CommandFactory;
            let name = completion::name();
            clap_complete::generate(*shell, &mut Cli::command(), name, &mut std::io::stdout());
            return Ok(());
        }
        Cmd::Issue { action } => return issues::run(cli, action).await,
    };
    emit(&v, cli.compact)
}

fn main() -> ExitCode {
    completion::complete();
    execute()
}

#[tokio::main(flavor = "current_thread")]
async fn execute() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(v) => v,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(code as u8);
        }
    };
    let json = cli.json;
    let result = async {
        let cli = aliases::prepare(cli)?;
        run(&cli).await
    }
    .await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if let Some(io) = e.downcast_ref::<std::io::Error>()
                && io.kind() == std::io::ErrorKind::BrokenPipe
            {
                return ExitCode::SUCCESS;
            }
            let failure = Failure::classify(e.as_ref());
            if json || !std::io::stdout().is_terminal() || std::env::args().any(|a| a == "--json") {
                eprintln!("{}", failure.json())
            } else {
                eprintln!("Error: {failure}")
            }
            ExitCode::from(failure.0)
        }
    }
}
