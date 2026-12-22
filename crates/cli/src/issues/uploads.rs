use crate::{Cli, Failure, Profile, Result, api, emit};
use clap::Args;
use reqwest::{
    Method,
    multipart::{Form, Part},
};
use serde_json::{Value, json};
use std::io::{Read, Seek};
use std::path::PathBuf;

#[derive(Args, Default, Clone)]
#[group(skip)]
pub struct Files {
    #[arg(
        long = "attach",
        value_name = "FILE",
        help = "Repeat for each file. Use - for stdin"
    )]
    pub paths: Vec<PathBuf>,
    #[arg(long, value_name = "NAME")]
    pub(super) stdin_name: Option<String>,
}

pub struct Upload {
    form: Form,
    files: Vec<Value>,
}

impl Files {
    pub fn validate(&self, input: Option<&str>) -> Result<()> {
        let stdin = self.paths.iter().filter(|p| p.as_os_str() == "-").count();
        if stdin > 1 || (stdin == 1 && input == Some("-")) {
            return Err("Use stdin only once".into());
        }
        if self.stdin_name.is_some() && stdin == 0 {
            return Err("--stdin-name requires --attach -".into());
        }
        Ok(())
    }

    pub async fn prepare(&self, cli: &Cli, p: &Profile) -> Result<Upload> {
        if self.paths.is_empty() {
            return Err("Specify at least one --attach FILE".into());
        }
        let limit = if cli.dry_run {
            u64::MAX
        } else {
            let c = p.client(&p.deployment)?;
            let settings = if p.deployment == "dc" {
                jira::server::ServerClient::new(c)
                    .issue_attachments()
                    .get_attachment_meta()
                    .send_raw()
                    .await?
            } else {
                jira::cloud::CloudClient::new(c)
                    .issue_attachments()
                    .get_attachment_meta()
                    .send_raw()
                    .await?
            };
            if settings["enabled"] != true {
                return Err("Attachments are disabled or unavailable".into());
            }
            settings["uploadLimit"]
                .as_u64()
                .ok_or("Missing Jira upload limit")?
        };
        let mut files = Vec::new();
        let mut form = Form::new();
        for path in &self.paths {
            let stdin = path.as_os_str() == "-";
            let name = if stdin {
                self.stdin_name.as_deref().unwrap_or("stdin")
            } else {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("Missing attachment filename")?
            };
            if name.is_empty()
                || matches!(name, "." | "..")
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
            {
                return Err("Invalid attachment filename".into());
            }
            if stdin && cli.dry_run {
                files.push(json!({"name":name,"size":null}));
                continue;
            }
            let file = if stdin {
                let mut file = tempfile::tempfile()?;
                std::io::copy(
                    &mut std::io::stdin().lock().take(limit.saturating_add(1)),
                    &mut file,
                )?;
                file.rewind()?;
                file
            } else {
                if !path.is_file() {
                    return Err(format!("Expected a regular file: {}", path.display()).into());
                }
                std::fs::File::open(path)?
            };
            let size = file.metadata()?.len();
            if size > limit {
                return Err(
                    format!("{name} exceeds the Jira upload limit of {limit} bytes").into(),
                );
            }
            files.push(json!({"name":name,"size":size}));
            if !cli.dry_run {
                let part = Part::stream_with_length(tokio::fs::File::from_std(file), size)
                    .file_name(name.to_owned());
                form = form.part("file", part);
            }
        }
        Ok(Upload { form, files })
    }
}

impl Upload {
    pub fn preview(&self) -> Value {
        json!({"method":"POST","files":self.files})
    }
    pub async fn send(self, p: &Profile, key: &str) -> Result<Value> {
        let client = api::offline_client()?;
        let req = if p.deployment == "dc" {
            jira::server::ServerClient::new(client)
                .issue_attachments()
                .add_attachment(key, [])
                .config()?
        } else {
            jira::cloud::CloudClient::new(client)
                .issue_attachments()
                .add_attachment(key, [])
                .config()?
        };
        let mut request = p.http_request(Method::POST, &req.url, &[])?;
        for (name, value) in req.headers {
            request = request.header(name, value);
        }
        let response = request.multipart(self.form).send().await.map_err(|_| {
            Failure(
                9,
                "NETWORK",
                format!("Upload outcome unknown. Check {key} before retrying."),
            )
        })?;
        if !response.status().is_success() {
            return Err(Failure::http(response.status().as_u16()).into());
        }
        let result: Value = response.json().await.map_err(|_| {
            Failure(
                15,
                "SERVER",
                "Invalid attachment response. Check Jira before retrying.".into(),
            )
        })?;
        if result
            .as_array()
            .is_none_or(|a| a.len() != self.files.len())
        {
            return Err(Failure(
                10,
                "PARTIAL_FAILURE",
                format!("Jira did not confirm every attachment. Check {key} before retrying."),
            )
            .into());
        }
        Ok(result)
    }
    pub async fn after_change(
        self,
        cli: &Cli,
        p: &Profile,
        result: Value,
        existing: Option<&str>,
        assets: Option<super::assets::Assets>,
    ) -> Result<()> {
        let key = result["key"]
            .as_str()
            .or(existing)
            .or_else(|| result["id"].as_str())
            .ok_or_else(|| {
                Failure(
                    10,
                    "PARTIAL_FAILURE",
                    "Jira accepted the change without an issue key. Check Jira before uploading."
                        .into(),
                )
            })?;
        let attachments = self.send(p, key).await.map_err(|err| {
            Failure(
                10,
                "PARTIAL_FAILURE",
                format!(
                    "Saved {key}. Upload unconfirmed ({}). Check attachments before retrying.",
                    Failure::classify(err.as_ref()).1
                ),
            )
        })?;
        if let Some(assets) = assets {
            assets.update(p, key, &attachments).await.map_err(|_| {
                super::assets::partial(
                    key,
                    "Issue and files saved. Check the description before editing links.",
                )
            })?;
        }
        emit(
            &json!({"key":key,"issue":result,"attachments":attachments}),
            cli.compact,
        )
    }
}
