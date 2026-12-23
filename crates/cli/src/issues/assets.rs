use super::{text::Format, uploads::Files};
use crate::{Failure, Profile, Result, generated};
use atlassian_text::Markdown;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

pub struct Assets {
    markdown: Markdown,
    names: Vec<String>,
}

fn image_path(root: &Path, source: &str) -> Result<PathBuf> {
    let path = Path::new(source);
    if source.contains([':', '\\', '?', '#'])
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("Use a relative image path inside the Markdown directory".into());
    }
    let extension = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif" | "svg" | "tif" | "tiff"
    ) {
        return Err("Expected a local image file".into());
    }
    let mut file = root.to_owned();
    for component in path.components() {
        file.push(component);
        if file.symlink_metadata()?.file_type().is_symlink() {
            return Err("Image paths must not use symbolic links".into());
        }
    }
    if !file.is_file() || !file.canonicalize()?.starts_with(root) {
        return Err("Image is outside the document directory or is not a regular file".into());
    }
    Ok(file)
}

pub fn render(
    value: Option<&str>,
    file: Option<&Path>,
    format: Format,
    upload_assets: bool,
    dc: bool,
    files: &mut Files,
) -> Result<(Value, Option<Assets>)> {
    let content;
    let (text, root) = if let Some(file) = file {
        let file = file.canonicalize()?;
        content = std::fs::read_to_string(&file)?;
        (
            content.as_str(),
            file.parent()
                .ok_or("Missing document directory")?
                .to_owned(),
        )
    } else {
        (
            value.ok_or("Specify text or a document file")?,
            std::env::current_dir()?,
        )
    };
    if !upload_assets {
        return Ok((format.convert(text, dc)?, None));
    }
    if !matches!(format, Format::Markdown) || text.trim().is_empty() {
        return Err("--upload-assets requires Markdown text".into());
    }
    let markdown = Markdown::parse(text)?;
    let mut names = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for src in markdown.images() {
        let path = image_path(&root, src)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Missing image filename")?
            .to_owned();
        if seen.insert(path.clone()) {
            if files.paths.iter().any(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name))
            }) || files
                .stdin_name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(&name))
            {
                return Err(format!("Duplicate attachment filename: {name}").into());
            }
            files.paths.push(path);
        }
        names.push(name);
    }
    if dc {
        return Ok((markdown.wiki()?.into(), None));
    }
    let body = markdown.adf(&[])?;
    Ok((
        body,
        (!names.is_empty()).then_some(Assets { markdown, names }),
    ))
}

pub fn partial(key: &str, step: &str) -> Failure {
    Failure(
        10,
        "PARTIAL_FAILURE",
        format!("Check issue {key}. {step} Do not repeat the upload without checking Jira."),
    )
}

impl Assets {
    pub fn preview(&self) -> Result<Value> {
        let links = self
            .names
            .iter()
            .map(|name| format!("attachment:{name}"))
            .collect::<Vec<_>>();
        Ok(self.markdown.adf(&links)?)
    }

    pub fn linked(&self, p: &Profile, attachments: &Value) -> Result<Value> {
        let rows = attachments
            .as_array()
            .ok_or("Expected uploaded attachments")?;
        let mut urls = Vec::new();
        for name in &self.names {
            let mut matching = rows.iter().filter(|row| row["filename"] == *name);
            let row = matching.next().ok_or("Jira did not return this filename")?;
            if matching.next().is_some() {
                return Err("Ambiguous attachment response".into());
            }
            let id = match &row["id"] {
                Value::Number(n) if n.is_u64() => n.to_string(),
                Value::String(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
                    s.clone()
                }
                _ => return Err("Missing attachment ID".into()),
            };
            urls.push(
                jira_rs_cli_core::relative_url(
                    &p.host,
                    &format!("/rest/api/3/attachment/content/{id}"),
                )?
                .to_string(),
            );
        }
        Ok(self.markdown.adf(&urls)?)
    }

    pub async fn update(&self, p: &Profile, key: &str, attachments: &Value) -> Result<()> {
        let description = self.linked(p, attachments)?;
        let c = p.client("cloud")?;
        let current = jira::cloud::CloudClient::new(c.clone())
            .issues()
            .get_issue(key)
            .fields(["description"])
            .send_raw()
            .await?;
        if current["fields"]["description"] != self.markdown.adf(&[])? {
            return Err("Description changed during upload".into());
        }
        let payload = json!({"fields":{"description":description}});
        let mut req = generated::request(
            &c,
            "cloud issues update",
            generated::Args(
                [
                    ("issue-id-or-key".into(), json!(key)),
                    ("issue-update-details".into(), payload.clone()),
                ]
                .into(),
            ),
        )?;
        req.body = Some(jira::core::Body::Json(payload));
        c.send_raw(&req).await?;
        Ok(())
    }
}
