use crate::{Cli, Config, Failure, Profile, Result, issues::valid_identifier};
use jira_rs_cli_core::project::Project;
use serde_json::{Value, json};

#[derive(clap::Args)]
pub struct Options {
    #[arg(long, required_unless_present_any=["local","ci"])]
    host: Option<String>,
    #[arg(long="type",default_value="cloud",value_parser=["cloud","dc"])]
    deployment: String,
    #[arg(long)]
    project: Option<String>,
    #[arg(long)]
    email: Option<String>,
    #[arg(long,conflicts_with_all=["ci","host","deployment","email","config","no_config","read_only"],help="Create .jira.toml in this directory without overwriting an existing file")]
    local: bool,
    #[arg(long,conflicts_with_all=["host","deployment","project","email","profile","config"],help="Check Jira environment variables without reading profiles, writing files or contacting Jira")]
    pub(super) ci: bool,
}

fn ci() -> Result<Value> {
    fn present(name: &str) -> Result<bool> {
        let Some(value) = std::env::var_os(name) else {
            return Ok(false);
        };
        if !value
            .to_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        {
            return Err(Failure::config(format!("Set a non-empty single-line {name}")).into());
        }
        Ok(true)
    }
    if present("JIRA_PROFILE")? {
        return Err(Failure::config("Unset JIRA_PROFILE for environment-only CI").into());
    }
    if !present("JIRA_HOST")? {
        return Err(Failure::config("Set JIRA_HOST for CI").into());
    }
    present("JIRA_TYPE")?;
    let p = Config::default().resolve(None)?;
    if present("JIRA_PROJECT")? && !valid_identifier(&std::env::var("JIRA_PROJECT")?) {
        return Err(Failure::config("Expected a project key or ID in JIRA_PROJECT").into());
    }
    let mut credentials = Vec::new();
    for key in [
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_PAT",
        "JIRA_USERNAME",
        "JIRA_PASSWORD",
    ] {
        if present(key)? {
            credentials.push(key);
        }
    }
    let method = match (p.deployment.as_str(), credentials.as_slice()) {
        ("cloud", ["JIRA_EMAIL", "JIRA_API_TOKEN"]) => "apiToken",
        ("dc", ["JIRA_PAT"]) => "pat",
        ("dc", ["JIRA_USERNAME", "JIRA_PASSWORD"]) => "basic",
        ("cloud", _) => {
            return Err(Failure::config(
                "Use only JIRA_EMAIL and JIRA_API_TOKEN for Cloud authentication",
            )
            .into());
        }
        _ => {
            return Err(Failure::config("Use JIRA_PAT or both JIRA_USERNAME and JIRA_PASSWORD for Data Center authentication").into());
        }
    };
    Ok(json!({"deployment":p.deployment,"authentication":method,"valid":true,"saved":false}))
}

pub fn run(cli: &Cli, options: &Options) -> Result<Value> {
    if options.ci {
        return ci();
    }
    if options.local {
        if options
            .project
            .as_deref()
            .is_some_and(|s| !valid_identifier(s))
        {
            return Err(Failure::config("Expected a project key or ID").into());
        }
        Project::init(
            options.project.as_deref(),
            cli.profile.as_deref(),
            cli.dry_run,
        )?;
        return Ok(
            json!({"path":".jira.toml","profile":cli.profile,"project":options.project,"saved":!cli.dry_run}),
        );
    }
    let mut cfg = Config::load()?;
    let key = cli.profile.as_deref().unwrap_or("default");
    if key.is_empty() || cfg.profiles.contains_key(key) {
        return Err(Failure::config("Choose an unused profile name").into());
    }
    let p = Profile {
        host: options.host.clone().ok_or("Specify --host")?,
        deployment: options.deployment.clone(),
        email: options.email.clone(),
        default_project: options.project.clone(),
        read_only: cli.read_only,
        ..Default::default()
    };
    p.validate()?;
    cfg.profiles.insert(key.to_owned(), p);
    cfg.active_profile = key.to_owned();
    if !cli.dry_run {
        cfg.save()?
    }
    Ok(json!({"profile":key,"saved":!cli.dry_run}))
}
