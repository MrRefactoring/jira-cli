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
