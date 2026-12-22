use crate::{Cli, Result};
use std::io::{IsTerminal, Write};
use std::process::Command;

fn current_branch() -> Result<String> {
    let out = Command::new("git")
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .output()?;
    if !out.status.success() {
        return Err("No current Git branch. Pass an issue key explicitly.".into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn keys(branch: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for (i, _) in branch.match_indices('-') {
        let project = branch[..i]
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default();
        let number = branch[i + 1..]
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default();
        if project.starts_with(|c: char| c.is_ascii_uppercase())
            && !project.contains(|c: char| c.is_ascii_lowercase())
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            let key = format!("{project}-{number}");
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

#[derive(clap::Args)]
#[group(skip)]
pub struct Target {
    key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Select an issue from the current Git branch"
    )]
    from_branch: bool,
}

impl Target {
    pub fn resolve(&self, cli: &Cli, write: bool) -> Result<String> {
        if let Some(key) = &self.key {
            return Ok(key.clone());
        }
        if write && !self.from_branch {
            return Err("Pass an issue key or --from-branch for changes".into());
        }
        let options = keys(&current_branch()?);
        match options.as_slice() {
            [] => Err("No issue key found in this branch. Pass an explicit key.".into()),
            [key] => Ok(key.clone()),
            _ => choose(cli, &options),
        }
    }
}

fn choose(cli: &Cli, options: &[String]) -> Result<String> {
    if cli.no_input
        || cli.json
        || cli.compact
        || std::env::var_os("CI").is_some()
        || !std::io::stdin().is_terminal()
        || !std::io::stderr().is_terminal()
        || !std::io::stdout().is_terminal()
    {
        return Err(format!("Select an issue explicitly: {}", options.join(", ")).into());
    }
    for (i, key) in options.iter().enumerate() {
        eprintln!("{}. {key}", i + 1);
    }
    eprint!("Select an issue number: ");
    std::io::stderr().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    input
        .trim()
        .parse::<usize>()?
        .checked_sub(1)
        .and_then(|i| options.get(i))
        .cloned()
        .ok_or_else(|| "Invalid selection".into())
}

#[derive(clap::Args)]
pub struct Switch {
    key: String,
    #[arg(long)]
    branch: Option<String>,
    #[arg(
        long,
        value_name = "ID",
        help = "Transition in Jira after switching branches. Requires --yes"
    )]
    pub transition: Option<std::num::NonZeroU64>,
}

fn git(args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).output()?;
    if !out.status.success() {
        return Err(format!(
            "Git {} failed. Check the repository and working tree.",
            if args[0] == "-c" { "switch" } else { args[0] }
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}

pub fn status() -> Result<serde_json::Value> {
    let branch = current_branch()?;
    Ok(serde_json::json!({"branch":branch,"issues":keys(&branch)}))
}

impl Switch {
    fn existing(&self) -> Result<String> {
        let branches = git(&["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"])?;
        let matches = branches
            .lines()
            .filter(|branch| keys(branch).contains(&self.key))
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [branch] => Ok(branch.to_string()),
            [] => Err("No matching local branch. Use issue start to create one.".into()),
            _ => Err(format!("Select a branch with --branch: {}", matches.join(", ")).into()),
        }
    }

    async fn switch(
        &self,
        cli: &Cli,
        branch: String,
        create: bool,
        profile: Option<&crate::Profile>,
    ) -> Result<()> {
        use crate::{Failure, api, emit, generated};
        use serde_json::json;
        if branch.starts_with('-') || !keys(&branch).contains(&self.key) {
            return Err("The branch must contain the selected Jira key".into());
        }
        git(&["check-ref-format", &format!("refs/heads/{branch}")])?;
        let reference = format!("refs/heads/{branch}");
        let exists = git(&["for-each-ref", "--format=%(refname)", &reference])?
            .lines()
            .any(|r| r == reference);
        if exists == create {
            return Err(if create {
                "Branch exists. Use issue checkout."
            } else {
                "Local branch does not exist."
            }
            .into());
        }
        let mut result =
            json!({"branch":branch,"issue":self.key,"create":create,"dryRun":cli.dry_run});
        let transition = if let Some(id) = self.transition {
            let p = profile.ok_or("Missing Jira profile")?;

            let client = if cli.dry_run {
                api::offline_client()?
            } else {
                p.client(&p.deployment)?
            };
            let req = generated::request(
                &client,
                &format!("{} issues do-transition", p.deployment),
                generated::Args(
                    [
                        ("issue-id-or-key".into(), json!(self.key)),
                        (
                            "issue-update-details".into(),
                            json!({"transition":{"id":id.to_string()}}),
                        ),
                    ]
                    .into(),
                ),
            )?;
            result["transition"] = if cli.dry_run {
                api::preview(&req)
            } else {
                json!(id)
            };
            Some((client, req))
        } else {
            None
        };
        if !cli.dry_run {
            let hooks = tempfile::tempdir()?;
            let config = format!("core.hooksPath={}", hooks.path().display());
            let mut args = vec!["-c", &config, "switch", "--no-guess"];
            if create {
                args.push("-c");
            }
            args.push(&branch);
            git(&args)?;
            if current_branch()? != branch {
                return Err("Could not verify branch. Skipped Jira transition.".into());
            }
            if let Some((client, req)) = transition
                && let Err(e) = client.send_raw(&req).await
            {
                let cause = Failure::classify(&e);
                return Err(Failure(10,"PARTIAL_FAILURE",format!("Switched to {branch}. Jira transition unconfirmed ({}). Check {} before retrying.",cause.1,self.key)).into());
            }
        }
        emit(&result, cli.compact)
    }

    fn format<'a>(&self, cli: &'a Cli) -> &'a str {
        cli.project
            .git
            .branch_format
            .as_deref()
            .unwrap_or("feature/{key}-{summary}")
    }

    pub fn local(&self, cli: &Cli, create: bool) -> bool {
        self.transition.is_none()
            && (!create || self.branch.is_some() || !self.format(cli).contains("{summary}"))
    }

    pub async fn run(&self, cli: &Cli, create: bool, p: Option<&crate::Profile>) -> Result<()> {
        if keys(&self.key) != [self.key.clone()] {
            return Err("Supply a Jira issue key such as OPS-42".into());
        }
        if self.transition.is_some() {
            jira_rs_cli_core::guard(
                p.ok_or("Missing Jira profile")?.read_only,
                "POST",
                cli.yes,
                cli.dry_run,
            )?;
        }
        let branch = if let Some(name) = &self.branch {
            name.clone()
        } else if !create {
            self.existing()?
        } else {
            let format = self.format(cli);
            let mut name = format.replace("{key}", &self.key);
            if format.contains("{summary}") {
                if cli.offline {
                    return Err("Use --branch to create a branch offline".into());
                }
                let p = p.ok_or("A Jira profile is required for the issue summary")?;
                if p.host == "https://example.invalid" && cli.dry_run {
                    return Err("Use --branch or configure Jira to read the summary".into());
                }
                let client = p.client(&p.deployment)?;
                let fields = vec!["summary".to_owned()];
                let issue = if p.deployment == "dc" {
                    jira::server::ServerClient::new(client)
                        .issues()
                        .get_issue(&self.key)
                        .fields(fields)
                        .send_raw()
                        .await?
                } else {
                    jira::cloud::CloudClient::new(client)
                        .issues()
                        .get_issue(&self.key)
                        .fields(fields)
                        .send_raw()
                        .await?
                };
                let summary = issue["fields"]["summary"]
                    .as_str()
                    .ok_or("Missing issue summary. Use --branch.")?;
                let slug = summary
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("-")
                    .to_lowercase();
                let short = slug.chars().take(48).collect::<String>();
                name = name.replace("{summary}", short.trim_end_matches('-'));
            }
            name.trim_end_matches('-').to_string()
        };
        self.switch(cli, branch, create, p).await
    }
}
