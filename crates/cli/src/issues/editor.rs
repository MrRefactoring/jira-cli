use crate::{Cli, Result};
use atlassian_text::{Draft, WikiDraft};
use jira_rs_cli_core::{Failure, Profile};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, fs, process::Command};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    summary: String,
}

async fn snapshot(p: &Profile, key: &str) -> Result<Value> {
    let selection = ["summary", "description", "updated"];
    let client = p.client(&p.deployment)?;
    let issue = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .issues()
            .get_issue(key)
            .fields(selection)
            .send_raw()
            .await?
    } else {
        jira::cloud::CloudClient::new(client)
            .issues()
            .get_issue(key)
            .fields(selection)
            .send_raw()
            .await?
    };
    let fields = &issue["fields"];
    if !issue["id"].is_string()
        || !fields["summary"].is_string()
        || !fields["updated"].is_string()
        || fields.get("description").is_none()
    {
        return Err("Cannot verify issue identity, summary, description and update time".into());
    }
    Ok(json!({"id": issue["id"], "fields": fields}))
}

#[derive(clap::ValueEnum, Clone, Copy, Default)]
pub enum EditFormat {
    #[default]
    Markdown,
    Wiki,
    Plain,
}

enum Description {
    Cloud(Draft),
    Wiki(WikiDraft),
    Native,
}

pub struct Editor {
    dc: bool,
    format: EditFormat,
    dir: tempfile::TempDir,
    command: Vec<String>,
    original: Value,
}

impl Editor {
    pub async fn new(
        cli: &Cli,
        p: &Profile,
        key: Option<&str>,
        format: EditFormat,
    ) -> Result<Self> {
        if cli.no_input || env::var_os("CI").is_some() {
            return Err("--editor requires interactive mode".into());
        }
        let dc = p.deployment == "dc";
        if !dc && !matches!(format, EditFormat::Markdown) {
            return Err("Use Markdown for the Cloud editor".into());
        }
        if key.is_some() && cli.offline {
            return Err("Editing an existing issue requires online access".into());
        }
        let command = ["VISUAL", "EDITOR"]
            .into_iter()
            .filter_map(|k| env::var(k).ok())
            .find(|v| !v.trim().is_empty())
            .and_then(|v| shlex::split(&v))
            .filter(|v| !v.is_empty())
            .ok_or("Set VISUAL or EDITOR to an editor command")?;
        let original = match key {
            Some(key) => snapshot(p, key).await?,
            None => Value::Null,
        };
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.prefix("jira-").tempdir()?;
        Ok(Self {
            dc,
            format,
            dir,
            command,
            original,
        })
    }

    pub fn edit(&self, payload: &mut Value, allow_lossy: bool) -> Result<()> {
        let current = &self.original["fields"];
        for key in ["summary", "description"] {
            if payload["update"].get(key).is_some() {
                return Err("Use fields instead of update for editor fields".into());
            }
        }
        let fields = payload["fields"].as_object_mut().ok_or("Missing fields")?;
        let summary = fields.get("summary").unwrap_or(&current["summary"]);
        let desc = fields.get("description").unwrap_or(&current["description"]);
        if !current["description"].is_null() && desc != &current["description"] && !allow_lossy {
            return Err(
                "Use --allow-lossy to replace the original description before editing".into(),
            );
        }
        let empty = json!({"type":"doc","version":1,"content":[]});
        let raw = if self.dc && !desc.is_null() {
            desc.as_str()
                .ok_or("Expected a Data Center description string")?
        } else {
            ""
        };
        let draft = match (self.dc, self.format) {
            (false, _) => {
                Description::Cloud(Draft::new(if desc.is_null() { &empty } else { desc })?)
            }
            (true, EditFormat::Markdown) => Description::Wiki(WikiDraft::new(raw)?),
            _ => Description::Native,
        };
        let initial = match &draft {
            Description::Cloud(d) => d.markdown(),
            Description::Wiki(d) => d.markdown(),
            Description::Native => raw,
        };
        let path = self.dir.path().join("issue.md");
        let body = format!(
            "---\nsummary: {}\n---\n{}\n",
            json!(summary.as_str().unwrap_or_default()),
            initial
        );
        fs::write(&path, body)?;
        let status = Command::new(&self.command[0])
            .args(&self.command[1..])
            .arg(&path)
            .status()?;
        if !status.success() {
            return Err("Editor exited unsuccessfully".into());
        }
        let text = fs::read_to_string(path)?.replace("\r\n", "\n");
        let (header, markdown) = text
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .ok_or("Keep the YAML header between --- lines")?;
        let header: Header = serde_saphyr::from_str(header)
            .map_err(|_| "Expected a YAML header with a summary string")?;
        if header.summary.trim().is_empty() {
            return Err("Specify a nonempty summary".into());
        }
        let mut description = match draft {
            Description::Cloud(d) => d.restore(markdown, allow_lossy)?,
            Description::Wiki(d) => Value::String(d.restore(markdown, allow_lossy)?),
            Description::Native => {
                let text = markdown.strip_suffix('\n').unwrap_or(markdown);
                if text == raw.replace("\r\n", "\n") {
                    desc.clone()
                } else {
                    Value::String(text.to_owned())
                }
            }
        };
        if description == "" && desc != "" {
            description = Value::Null;
        }
        if description["content"] == json!([]) && (desc.is_null() || desc["content"] != json!([])) {
            description = Value::Null;
        }
        for (key, value) in [
            ("summary", json!(header.summary)),
            ("description", description),
        ] {
            if value == current[key] {
                fields.remove(key);
            } else {
                fields.insert(key.into(), value);
            }
        }
        Ok(())
    }

    pub async fn check(&self, p: &Profile, key: &str) -> Result<()> {
        if snapshot(p, key).await? != self.original {
            return Err(Failure(6, "CONFLICT", "Issue changed while editing".into()).into());
        }
        Ok(())
    }

    pub fn finish(self, result: Result<()>) -> Result<()> {
        result.map_err(|err| {
            let mut failure = Failure::classify(err.as_ref());
            if self.dir.path().join("issue.md").is_file() {
                let path = self.dir.keep().join("issue.md");
                failure
                    .2
                    .push_str(&format!(". Draft saved at {}", path.display()));
            }
            failure.into()
        })
    }
}
