use crate::{Cli, Config, Failure, Profile, Result, issues};
use clap::{Args, ValueEnum};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, fs, path::PathBuf};

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Source {
    Ankitpokhrel,
    Rvben,
}

#[derive(Args)]
pub struct Options {
    #[arg(
        long,
        value_enum,
        help = "Source CLI. Required outside interactive terminals"
    )]
    from: Option<Source>,
    #[arg(
        long,
        requires = "from",
        help = "Read this file instead of the standard configuration"
    )]
    file: Option<PathBuf>,
    #[arg(
        long,
        help = "Select a named rvben profile instead of its active profile"
    )]
    from_profile: Option<String>,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Ankitpokhrel => "ankitpokhrel",
            Self::Rvben => "rvben",
        }
    }

    fn path(self) -> Result<PathBuf> {
        let variable = |key| {
            env::var_os(key)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        if self == Self::Ankitpokhrel
            && let Some(file) = variable("JIRA_CONFIG_FILE")
        {
            return Ok(file);
        }
        #[cfg(windows)]
        if self == Self::Rvben {
            return Ok(variable("APPDATA")
                .ok_or("Set APPDATA or use --file")?
                .join("jira/config.toml"));
        }
        let base = variable("XDG_CONFIG_HOME")
            .or_else(|| env::home_dir().map(|p| p.join(".config")))
            .ok_or("Use --from and --file to select the source configuration")?;
        Ok(match self {
            Self::Ankitpokhrel => base.join(".jira/.config.yml"),
            Self::Rvben => base.join("jira/config.toml"),
        })
    }

    fn select(cli: &Cli) -> Result<Self> {
        if !cli.interactive() {
            return Err(
                "Specify --from ankitpokhrel or --from rvben in CI and non-interactive sessions"
                    .into(),
            );
        }
        let mut sources = vec![];
        for source in [Self::Ankitpokhrel, Self::Rvben] {
            if source.path()?.is_file() {
                sources.push(source);
            }
        }
        match sources.as_slice() {
            [] => Err(
                Failure::config("No Jira CLI configuration found. Use --from and --file").into(),
            ),
            [only] => Ok(*only),
            _ => {
                let labels: Vec<_> = sources.iter().map(|s| json!(s.name())).collect();
                let selected = issues::choose("Source CLI", &labels, false)?[0];
                sources
                    .into_iter()
                    .find(|s| selected == s.name())
                    .ok_or_else(|| "Invalid source".into())
            }
        }
    }
}

#[derive(Deserialize)]
struct Ankit {
    installation: String,
    server: String,
    login: Option<String>,
    project: Option<Project>,
}

#[derive(Deserialize)]
struct Project {
    key: String,
}

#[derive(Default, Deserialize)]
struct Site {
    host: Option<String>,
    email: Option<String>,
    api_version: Option<u8>,
    read_only: Option<bool>,
}

#[derive(Deserialize)]
struct Rvben {
    active_profile: Option<String>,
    #[serde(default)]
    default: Site,
    #[serde(default)]
    profiles: BTreeMap<String, Site>,
    #[serde(flatten)]
    root: Site,
}

fn ankit(text: &str) -> Result<Profile> {
    let file: Ankit = serde_saphyr::from_str(text)
        .map_err(|_| Failure::config("Invalid ankitpokhrel YAML configuration"))?;
    let cloud = match file.installation.as_str() {
        "Cloud" => true,
        "Local" => false,
        _ => return Err(Failure::config("Expected Cloud or Local installation").into()),
    };
    Ok(Profile {
        host: file.server,
        deployment: if cloud { "cloud" } else { "dc" }.into(),
        email: if cloud { file.login } else { None },
        default_project: file.project.map(|p| p.key),
        ..Default::default()
    })
}

fn rvben(text: &str, requested: Option<&str>) -> Result<Profile> {
    let mut file: Rvben =
        toml::from_str(text).map_err(|_| Failure::config("Invalid rvben TOML configuration"))?;
    let name = requested
        .or(file.active_profile.as_deref())
        .unwrap_or("default");
    let site = if name == "default" {
        Site {
            host: file.default.host.or(file.root.host),
            email: file.default.email.or(file.root.email),
            api_version: file.default.api_version.or(file.root.api_version),
            read_only: file.default.read_only.or(file.root.read_only),
        }
    } else {
        file.profiles
            .remove(name)
            .ok_or_else(|| Failure::config("Unknown rvben profile. Specify --from-profile"))?
    };
    let cloud = match site.api_version.unwrap_or(3) {
        2 => false,
        3 => true,
        _ => return Err(Failure::config("Expected rvben api_version 2 or 3").into()),
    };
    let host = site
        .host
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| Failure::config("Missing rvben host"))?;
    Ok(Profile {
        host: if host.contains("://") {
            host
        } else {
            format!("https://{host}")
        },
        deployment: if cloud { "cloud" } else { "dc" }.into(),
        email: if cloud { site.email } else { None },
        read_only: site.read_only.unwrap_or(false),
        ..Default::default()
    })
}

pub fn run(cli: &Cli, options: &Options) -> Result<Value> {
    if cli.no_config || cli.config.is_some() {
        return Err("Use --file to select the migration source".into());
    }
    let source = match options.from {
        Some(s) => s,
        None => Source::select(cli)?,
    };
    if source != Source::Rvben && options.from_profile.is_some() {
        return Err("--from-profile requires rvben".into());
    }
    let path = match &options.file {
        Some(file) => file.clone(),
        None => source.path()?,
    };
    if !path.is_file() {
        return Err(
            Failure::config("Missing source configuration. Check --from and --file").into(),
        );
    }
    let target = crate::config_path()?;
    if target.try_exists()? && path.canonicalize()? == target.canonicalize()? {
        return Err(Failure::config(
            "Source and destination are the same file. Set JIRA_CONFIG_DIR to a separate directory",
        )
        .into());
    }
    let text = fs::read_to_string(path)
        .map_err(|_| Failure::config("Cannot read the source configuration"))?;
    let mut profile = match source {
        Source::Ankitpokhrel => ankit(&text)?,
        Source::Rvben => rvben(&text, options.from_profile.as_deref())?,
    };
    profile.read_only |= cli.read_only;
    profile.validate()?;
    if profile
        .default_project
        .as_deref()
        .is_some_and(|s| !issues::valid_identifier(s))
    {
        return Err(Failure::config("Invalid project key in source configuration").into());
    }
    let key = cli.profile.as_deref().unwrap_or(source.name());
    let mut config = Config::load()?;
    if key.trim().is_empty() || config.profiles.contains_key(key) {
        return Err(Failure::config("Choose an unused target name with --profile").into());
    }
    let saved = cli.yes && !cli.dry_run;
    let preview = json!({"source":source.name(),"profile":key,"deployment":profile.deployment,"host":profile.host,"project":profile.default_project,"readOnly":profile.read_only,"hasEmail":profile.email.is_some(),"saved":saved});
    if saved {
        config.profiles.insert(key.to_owned(), profile);
        config.save()?;
    }
    Ok(preview)
}
