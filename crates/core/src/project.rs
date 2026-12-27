use crate::{Config, Failure, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, fs, path::Path};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fields {
    pub aliases: BTreeMap<String, String>,
    pub presets: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct IssueTemplate {
    pub summary: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub priority: Option<String>,
    pub labels: Option<Vec<String>>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Issue {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub queries: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub templates: BTreeMap<String, IssueTemplate>,
    pub default_type: Option<String>,
    pub fields: Option<Vec<String>>,
    pub jql: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Git {
    pub branch_format: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Project {
    pub project: Option<String>,
    pub profile: Option<String>,
    pub aliases: BTreeMap<String, String>,
    pub fields: Fields,
    pub issue: Issue,
    pub git: Git,
}

impl Project {
    pub fn init(project: Option<&str>, profile: Option<&str>, dry_run: bool) -> Result<()> {
        use std::io::Write;
        let path = Path::new(".jira.toml");
        match fs::symlink_metadata(path) {
            Ok(_) => return Err(Failure::config(".jira.toml already exists").into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let mut settings = BTreeMap::new();
        if let Some(key) = project {
            settings.insert("project", key);
        }
        if let Some(name) = profile {
            if !Config::load()?.profiles.contains_key(name) {
                return Err(Failure::config("Choose an existing profile for .jira.toml").into());
            }
            settings.insert("profile", name);
        }
        let content = if settings.is_empty() {
            "[issue]\n".to_owned()
        } else {
            toml::to_string(&settings)?
        };
        if !dry_run {
            let mut file = tempfile::NamedTempFile::new_in(".")?;
            file.write_all(content.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(path)?;
        }
        Ok(())
    }

    pub fn load(config: &Config, path: Option<&Path>) -> Result<Self> {
        let mut result = Self {
            aliases: config.aliases.clone(),
            fields: config.fields.clone(),
            issue: config.issue.clone(),
            ..Self::default()
        };
        if let Some(path) = path {
            result.overlay(path)?;
        } else {
            let cwd = env::current_dir()?;
            let root = cwd
                .ancestors()
                .find(|dir| dir.join(".git").exists())
                .unwrap_or(&cwd);
            for dir in cwd
                .ancestors()
                .take_while(|d| d.starts_with(root))
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                let file = dir.join(".jira.toml");
                if file.try_exists()? {
                    result.overlay(&file)?;
                }
            }
        }
        if let Some(name) = &result.profile
            && !config.profiles.contains_key(name)
        {
            return Err(Failure::config(format!("Unknown project profile: {name}")).into());
        }
        Ok(result)
    }

    fn overlay(&mut self, path: &Path) -> Result<()> {
        let local: Self = toml::from_str(&fs::read_to_string(path)?).map_err(|_| {
            Failure::config(format!("Invalid project settings in {}", path.display()))
        })?;
        self.project = local.project.or(self.project.take());
        self.profile = local.profile.or(self.profile.take());
        self.issue.queries.extend(local.issue.queries);
        self.issue.templates.extend(local.issue.templates);
        self.issue.fields = local.issue.fields.or(self.issue.fields.take());
        self.issue.default_type = local.issue.default_type.or(self.issue.default_type.take());
        self.issue.jql = local.issue.jql.or(self.issue.jql.take());
        self.git.branch_format = local.git.branch_format.or(self.git.branch_format.take());
        self.aliases.extend(local.aliases);
        self.fields.presets.extend(local.fields.presets);
        self.fields.aliases.extend(local.fields.aliases);
        Ok(())
    }
}
