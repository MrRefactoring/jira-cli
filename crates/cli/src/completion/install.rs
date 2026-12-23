use super::{Options, registration};
use crate::{Cli, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    scripts: BTreeMap<String, String>,
    disabled: bool,
    asked: bool,
    version: String,
    activated: bool,
}

fn variable(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(fs::read_to_string(path)?)),
        Ok(_) => Err(format!("Expected a regular file at {}", path.display()).into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn save(path: &Path, old: Option<&str>, text: &str) -> Result<()> {
    let dir = path.parent().ok_or("Missing parent directory")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    if let Some(old) = old {
        file.as_file()
            .set_permissions(fs::metadata(path)?.permissions())?;
        if read(path)?.as_deref() != Some(old) {
            return Err("File changed during completion setup".into());
        }
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

fn confirm(cli: &Cli, auto: bool, path: &Path, remove: bool) -> Result<bool> {
    if !auto && cli.yes {
        return Ok(true);
    }
    if !cli.interactive() {
        return Ok(false);
    }
    let action = if remove { "Remove" } else { "Add" };
    eprint!(
        "{action} Jira completion setup in {}? [y/N] ",
        path.display()
    );
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn hook(shell: &str, path: &Path) -> Result<String> {
    let raw = path.to_str().ok_or("Expected a UTF-8 completion path")?;
    if raw.chars().any(char::is_control) {
        return Err("Invalid completion path".into());
    }
    if shell == "powershell" {
        let file = raw.replace('\'', "''");
        return Ok(format!(
            "if (Test-Path -LiteralPath '{file}') {{ . '{file}' }}"
        ));
    }
    let file = raw.replace('\'', "'\\''");
    Ok(format!("[[ ! -r '{file}' ]] || source '{file}'"))
}

pub(super) fn manage(cli: &Cli, options: &Options) -> Result<Value> {
    let auto = options.automatic;
    if auto && (env::var_os("CI").is_some() || env::var("JIRA_NO_COMPLETION").as_deref() == Ok("1"))
    {
        return Ok(json!({"skipped":true}));
    }
    let detected = options
        .shell
        .map(|s| s.to_string())
        .or_else(|| {
            env::var_os("SHELL")
                .and_then(|s| Path::new(&s).file_stem()?.to_str().map(str::to_owned))
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "powershell".into()
            } else {
                String::new()
            }
        });
    let shell = match detected.as_str() {
        "pwsh" | "powershell" => "powershell",
        "bash" | "zsh" | "fish" => detected.as_str(),
        _ if auto => return Ok(json!({"skipped":true})),
        _ => return Err("Select --shell bash, zsh, fish or powershell".into()),
    };
    let home = env::home_dir().ok_or("Missing home directory")?;
    let data = variable("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
    let config = variable("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let state_path = data
        .join("jira-rs-cli/completions")
        .join(format!("{shell}.json"));
    let previous = read(&state_path)?;
    let mut state: State = previous
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let remove = options.action == "uninstall";
    let write = options.action != "status" && !cli.dry_run;
    if auto && (state.disabled || (state.asked && state.version == env!("CARGO_PKG_VERSION"))) {
        return Ok(json!({"skipped":true}));
    }
    let (dir, profile) = match shell {
        "bash" => (
            variable("BASH_COMPLETION_USER_DIR")
                .unwrap_or_else(|| data.join("bash-completion"))
                .join("completions"),
            Some(home.join(".bashrc")),
        ),
        "zsh" => (
            data.join("zsh/site-functions"),
            Some(
                variable("ZDOTDIR")
                    .unwrap_or_else(|| home.clone())
                    .join(".zshrc"),
            ),
        ),
        "fish" => (config.join("fish/completions"), None),
        _ => {
            let folder = if cfg!(windows) {
                home.join("Documents/PowerShell")
            } else {
                config.join("powershell")
            };
            (folder.join("Completions"), Some(folder.join("profile.ps1")))
        }
    };
    if options.activate && shell != "bash" {
        return Err("--activate is only needed for Bash".into());
    }
    let mut files = vec![];
    let mut lines = vec![];
    let mut scripts = vec![];
    for bin in ["jira", "jrs"] {
        let file = match shell {
            "zsh" => format!("_{bin}"),
            "fish" => format!("{bin}.fish"),
            "powershell" => format!("{bin}.ps1"),
            _ => bin.to_owned(),
        };
        let path = dir.join(file);
        let old = read(&path)?;
        if old.is_some() && state.scripts.get(bin) != old.as_ref() {
            if auto {
                return Ok(json!({"skipped":true}));
            }
            if write {
                return Err(format!(
                    "Refusing to replace an unmanaged or modified file at {}",
                    path.display()
                )
                .into());
            }
            files.push(json!({"path":path,"status":"unmanaged"}));
            continue;
        }
        let script = registration(shell, bin)?;
        let status = if write {
            if remove { "missing" } else { "installed" }
        } else if old.is_none() {
            "missing"
        } else if old.as_ref() == Some(&script) {
            "installed"
        } else {
            "outdated"
        };
        files.push(json!({"path":path,"status":status}));
        lines.push(hook(shell, &path)?);
        scripts.push((bin, path, old, script));
    }
    if shell == "zsh" {
        lines.insert(
            0,
            "if (( ! $+functions[compdef] )); then autoload -Uz compinit && compinit; fi"
                .to_owned(),
        );
    }
    let block = format!("\n{}\n", lines.join("\n"));
    let mut activation = "shell";
    let mut change = None;
    let via_fpath = shell == "zsh"
        && env::var_os("FPATH").is_some_and(|paths| env::split_paths(&paths).any(|p| p == dir));
    let needs_hook = match shell {
        "bash" => options.activate,
        "zsh" => !via_fpath,
        "powershell" => true,
        _ => false,
    };
    if let Some(profile) = &profile
        && (needs_hook || state.activated)
    {
        let old = read(profile)?;
        let text = old.as_deref().unwrap_or_default();
        let active = text.contains(&block);
        activation = if active {
            "enabled"
        } else if needs_hook {
            "pending"
        } else {
            "shell"
        };
        let should_change = if remove {
            state.activated && active
        } else {
            needs_hook && !active
        };
        if should_change && write && (!auto || !state.asked) {
            if confirm(cli, auto, profile, remove)? {
                let updated = if remove {
                    text.replacen(&block, "", 1)
                } else {
                    format!("{text}{block}")
                };
                change = Some((profile, old, updated));
                activation = if remove { "removed" } else { "enabled" };
                state.activated = !remove;
            } else if remove {
                return Err("Confirm profile changes to uninstall completions".into());
            } else if cli.interactive() {
                state.asked = true;
            }
        }
    }
    if write {
        if remove && let Some((path, old, new)) = &change {
            save(path, old.as_deref(), new)?;
        }
        for (bin, path, old, script) in scripts {
            if remove {
                if old.is_some() {
                    fs::remove_file(path)?;
                }
                state.scripts.remove(bin);
            } else {
                if old.as_ref() != Some(&script) {
                    save(&path, old.as_deref(), &script)?;
                }
                state.scripts.insert(bin.to_owned(), script);
            }
        }
        state.disabled = remove;
        state.version = env!("CARGO_PKG_VERSION").into();
        if activation != "pending" {
            state.asked = true;
        }
        if remove {
            state.asked = false;
            state.activated = false;
        }
        let next = serde_json::to_string(&state)?;
        if previous.as_deref() != Some(&next) {
            save(&state_path, previous.as_deref(), &next)?;
        }
    }
    if !remove && let Some((path, old, new)) = change {
        save(path, old.as_deref(), &new)?;
    }
    Ok(
        json!({"profile":profile,"shell":shell,"action":options.action,"files":files,"activation":activation,"applied":write}),
    )
}
