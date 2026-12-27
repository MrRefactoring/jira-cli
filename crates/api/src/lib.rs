use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

#[path = "generated/dispatch.rs"]
mod dispatch;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub const CATALOG: &str = include_str!("generated/catalog.jsonl");

#[derive(Serialize, Deserialize, Debug)]
pub struct Operation {
    pub command: String,
    pub surface: String,
    pub operation: String,
    pub method: String,
    pub path: String,
    pub stability: String,
    pub streaming: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pagination: Option<Pagination>,
    pub sender: String,
    pub fields: Vec<Field>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Pagination {
    pub kind: String,
    pub items: String,
    pub position: Option<String>,
    #[serde(default)]
    pub in_body: bool,
    pub size: Option<String>,
    #[serde(default)]
    pub size_in_body: bool,
    pub next: Option<String>,
    #[serde(default)]
    pub url: bool,
    pub last: Option<String>,
    pub total: Option<String>,
    pub start: Option<String>,
    pub stride: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Field {
    pub name: String,
    pub wire: String,
    pub location: String,
    pub optional: bool,
    #[serde(rename = "type")]
    pub kind: String,
}

pub fn catalog() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOG.lines().map(|line| {
        let name = line
            .strip_prefix("{\"command\":\"")
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        (name, line)
    })
}

pub fn find(command: &str) -> Result<Operation> {
    let (_, line) = catalog()
        .find(|(k, _)| *k == command)
        .ok_or("Unknown API command. Run jira schema search <text>")?;
    Ok(serde_json::from_str(line)?)
}

#[derive(Default)]
pub struct Args(pub BTreeMap<String, Value>);

impl Args {
    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn take<T: DeserializeOwned>(&mut self, name: &str) -> Result<T> {
        let v = self
            .0
            .remove(name)
            .ok_or_else(|| format!("Missing --{name}"))?;
        serde_json::from_value(v).map_err(|_| format!("Invalid value for --{name}").into())
    }

    fn files(&mut self, name: &str) -> Result<Vec<jira::Attachment>> {
        self.take::<Vec<String>>(name)?
            .into_iter()
            .map(|file| {
                let filename = Path::new(&file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("Invalid filename")?;
                Ok(jira::Attachment::new(filename, std::fs::read(&file)?))
            })
            .collect()
    }

    fn bytes(&mut self, name: &str) -> Result<Vec<u8>> {
        Ok(std::fs::read(self.take::<String>(name)?)?)
    }
}

pub fn request(
    client: &jira::Client,
    command: &str,
    mut args: Args,
) -> Result<jira::core::RequestConfig> {
    let request = dispatch::build(client, command, &mut args)?;
    if let Some(key) = args.0.keys().next() {
        return Err(format!("Unexpected argument: {key}").into());
    }
    Ok(request)
}
