use crate::{Cli, Config, Failure, Profile, Result, auth, emit, generated, select_profile};
use jira_rs_cli_core::{
    fields::{Cache, CacheStatus},
    project::Project,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, clap::ValueEnum)]
enum Check {
    Server,
    Authentication,
}

#[derive(clap::Args)]
pub struct Options {
    #[arg(
        long,
        conflicts_with = "check",
        help = "Preview a local field cache rebuild. Add --yes to back up and rebuild a corrupt cache"
    )]
    pub(super) fix: bool,
    #[arg(long, help = "Return a nonzero exit code for warnings")]
    strict: bool,
    #[arg(long, help = "Omit the user name, Jira version and backup path")]
    report: bool,
    #[arg(
        long,
        value_enum,
        conflicts_with = "offline",
        help = "Run only this network check after local validation"
    )]
    check: Option<Check>,
}

#[derive(Default)]
struct Report {
    checks: Vec<Value>,
    failure: Option<Failure>,
    warning: bool,
}

impl Report {
    fn skip(&mut self, check: &str, reason: &str) {
        self.checks
            .push(json!({"check":check,"status":"skipped","reason":reason}));
    }

    fn check<T>(&mut self, check: &str, result: Result<T>, hint: &str) -> Option<T> {
        match result {
            Ok(value) => {
                self.checks.push(json!({"check":check,"status":"ok"}));
                Some(value)
            }
            Err(err) => {
                let mut failure = Failure::classify(err.as_ref());
                failure.2 = hint.to_owned();
                self.checks
                    .push(json!({"check":check,"status":"error","code":failure.1,"hint":hint}));
                self.failure.get_or_insert(failure);
                None
            }
        }
    }

    fn cache(&mut self, cli: &Cli, options: &Options) {
        let apply = options.fix && cli.yes && !cli.dry_run;
        let mut entry = match Cache::diagnose(apply) {
            Ok(CacheStatus::Missing) => json!({"status":"skipped","reason":"No field cache"}),
            Ok(CacheStatus::Healthy) => json!({"status":"ok"}),
            Ok(CacheStatus::Corrupt) => {
                self.warning = true;
                json!({"status":"warning","reason":"Corrupt field cache","plan":["Back up cache.db","Replace cache.db with an empty field cache"],"hint":"Run jira doctor --fix --yes"})
            }
            Ok(CacheStatus::Rebuilt(path)) => {
                let mut result = json!({"status":"ok","rebuilt":true});
                if !options.report {
                    result["backup"] = json!(path.to_string_lossy());
                }
                result
            }
            Err(_) => {
                let hint =
                    "Close other cache users and check cache.db access, schema and SQLite journals";
                self.failure.get_or_insert_with(|| Failure::config(hint));
                json!({"status":"error","code":"CONFIGURATION","hint":hint})
            }
        };
        entry["check"] = json!("fieldCache");
        self.checks.push(entry);
    }

    fn local(&mut self, cli: &Cli) -> Option<Profile> {
        let config = if cli.no_config {
            self.skip("config", "--no-config");
            Config::default()
        } else {
            let Some(cfg) = self.check(
                "config",
                Config::load(),
                "Check config.toml and its file permissions",
            ) else {
                self.skip("project", "Configuration unavailable");
                self.skip("profile", "Configuration unavailable");
                return None;
            };
            cfg
        };
        let project = if cli.no_config {
            self.skip("project", "--no-config");
            Project::default()
        } else {
            let Some(project) = self.check(
                "project",
                Project::load(&config, cli.config.as_deref())
                    .map_err(|_| Failure::config("Invalid project settings").into()),
                "Check the project file and its profile reference",
            ) else {
                self.skip("profile", "Project settings unavailable");
                return None;
            };
            project
        };
        let selected = self.check(
            "profile",
            select_profile(cli, None, &config, &project),
            "Check the selected profile, JIRA_HOST and JIRA_TYPE",
        );
        if let Some(profile) = &selected {
            let count = config
                .profiles
                .iter()
                .filter(|(name, p)| profile.profile.as_ref() != Some(name) && p.validate().is_err())
                .count();
            if count > 0 {
                self.warning = true;
                self.checks.push(json!({"check":"otherProfiles","status":"warning","count":count,"hint":"Run jira config validate and correct unused profiles"}));
            }
        }
        selected
    }
}

async fn version(client: &jira::Client, deployment: &str) -> Result<Value> {
    let name = format!("{deployment} server-info get");
    let info = client
        .send_raw(&generated::request(
            client,
            &name,
            generated::Args::default(),
        )?)
        .await?;
    let value = info["version"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Failure(7, "VALIDATION", "Missing Jira version".into()))?;
    Ok(json!(value))
}

async fn diagnose(cli: &Cli, options: &Options, report: &mut Report, output: &mut Value) {
    let profile = report.local(cli);
    if let Some(p) = &profile {
        output["deployment"] = json!(p.deployment);
        output["readOnly"] = json!(p.read_only);
    }
    let client = match &profile {
        Some(p) if !cli.offline => report
            .check(
                "client",
                p.client(&p.deployment),
                "Check the credential source and profile settings",
            )
            .map(|c| (c, &p.deployment)),
        _ => {
            report.skip(
                "client",
                if cli.offline {
                    "--offline"
                } else {
                    "Profile unavailable"
                },
            );
            None
        }
    };
    if let Some((client, deployment)) = client {
        if matches!(options.check, Some(Check::Authentication)) {
            report.skip("server", "--check authentication");
        } else if let Some(value) = report.check(
            "server",
            version(&client, deployment).await,
            "Check the Jira URL and access to serverInfo",
        ) && !options.report
        {
            output["version"] = value;
        }
        if matches!(options.check, Some(Check::Server)) {
            report.skip("authentication", "--check server");
        } else if let Some(name) = report.check(
            "authentication",
            auth::identity(&client, deployment).await,
            "Check the credentials and access to myself",
        ) && !options.report
        {
            output["user"] = name;
        }
    } else {
        let reason = if cli.offline {
            "--offline"
        } else {
            "Client unavailable"
        };
        report.skip("server", reason);
        report.skip("authentication", reason);
    }
}

pub async fn run(cli: &Cli, options: &Options) -> Result<()> {
    let mut report = Report::default();
    let mut output = json!({});
    if !options.fix {
        diagnose(cli, options, &mut report, &mut output).await;
    }
    report.cache(cli, options);
    if options.strict && report.warning && report.failure.is_none() {
        report.failure = Some(Failure::config("Strict mode rejected diagnostic warnings"));
    }
    output["ok"] = json!(report.failure.is_none());
    output["checks"] = Value::Array(report.checks);
    emit(&output, cli.compact)?;
    if let Some(error) = report.failure {
        return Err(error.into());
    }
    Ok(())
}
