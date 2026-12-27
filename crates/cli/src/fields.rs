use crate::{Cli, Result, resolve};
use clap::Subcommand;
use jira_rs_cli_core::fields::{Cache, find, list};
use serde_json::{Value, json};

#[derive(Subcommand)]
pub enum Action {
    List {
        #[arg(long)]
        custom: bool,
    },
    View {
        name: String,
    },
    Search {
        query: String,
    },
    Refresh,
}
pub fn cache(cli: &Cli, action: &str, kind: Option<&str>) -> Result<Value> {
    let clear = action == "clear" && !cli.dry_run;
    let (fields, labels) = Cache::manage(cli.profile.as_deref(), kind, clear)?;
    if clear {
        return Ok(json!({"cleared":fields + labels}));
    }
    Ok(json!({"fieldCatalogs":fields,"jqlLabels":labels}))
}
pub async fn run(cli: &Cli, action: &Action, no_cache: bool) -> Result<Value> {
    let p = resolve(cli)?;
    let lookup = match action {
        Action::View { name } => Some(wire(cli, name)),
        _ => None,
    };
    let fields = list(&p, matches!(action, Action::Refresh), no_cache, lookup).await?;
    Ok(match action {
        Action::List { custom } => json!(
            fields
                .iter()
                .filter(|f| !*custom || f.custom)
                .collect::<Vec<_>>()
        ),
        Action::View { name } => json!(find(&fields, wire(cli, name))?),
        Action::Search { query } => {
            let query = query.to_lowercase();
            json!(
                fields
                    .iter()
                    .filter(|f| f.name.to_lowercase().contains(&query)
                        || f.id.to_lowercase().contains(&query))
                    .collect::<Vec<_>>()
            )
        }
        Action::Refresh => json!({"fields":fields.len()}),
    })
}

#[derive(clap::Args)]
pub struct Selection {
    #[arg(long)]
    fields: Option<String>,
    #[arg(long, value_delimiter = ',')]
    add_fields: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    exclude_fields: Vec<String>,
}

pub struct Selected {
    pub wire: Vec<String>,
    pub columns: Vec<String>,
}

pub fn wire<'a>(cli: &'a Cli, name: &'a str) -> &'a str {
    match name {
        "type" => "issuetype",
        _ => cli
            .project
            .fields
            .aliases
            .get(name)
            .map_or(name, String::as_str),
    }
}

impl Selection {
    pub async fn select(
        &self,
        cli: &Cli,
        list: bool,
        profile: &crate::Profile,
    ) -> Result<Selected> {
        let mut resolver = Resolver::new(cli, profile);
        let names = if let Some(value) = &self.fields {
            value.split(',').map(str::to_owned).collect()
        } else if list {
            cli.project
                .issue
                .fields
                .clone()
                .unwrap_or_else(|| vec!["@default".into()])
        } else if self.add_fields.is_empty() && self.exclude_fields.is_empty() {
            vec![]
        } else {
            vec!["@all".into()]
        };
        let mut selected = Selected {
            wire: vec![],
            columns: vec![],
        };
        for token in names.iter().chain(&self.add_fields) {
            let group = match token.trim() {
                "@minimal" => vec!["key", "summary"],
                "@default" => vec!["key", "summary", "type", "status", "priority", "assignee"],
                "@detailed" => vec![
                    "key",
                    "summary",
                    "type",
                    "status",
                    "priority",
                    "assignee",
                    "description",
                    "reporter",
                    "labels",
                    "components",
                    "created",
                    "updated",
                ],
                "@all" => vec!["*all"],
                v if v.starts_with('@') => cli
                    .project
                    .fields
                    .presets
                    .get(&v[1..])
                    .ok_or_else(|| format!("Unknown field preset {v}"))?
                    .iter()
                    .map(String::as_str)
                    .collect(),
                v => vec![v],
            };
            for name in group {
                let name = name.trim();
                if name.is_empty() || name.starts_with('@') {
                    return Err("Expected a field name".into());
                }
                let id = resolver.id(name).await?;
                if id == "key"
                    || selected.wire.iter().any(|f| f == &id)
                    || self
                        .exclude_fields
                        .iter()
                        .any(|f| wire(cli, f.trim()) == id)
                {
                    continue;
                }
                selected.wire.push(id.to_owned());
                if id != "*all" {
                    selected.columns.push(
                        if name != id
                            && !cli.project.fields.aliases.contains_key(name)
                            && name != "type"
                        {
                            id.clone()
                        } else {
                            name.to_owned()
                        },
                    );
                }
            }
        }
        if selected.wire.iter().any(|v| v == "*all") {
            for name in &self.exclude_fields {
                selected.wire.push(format!("-{}", wire(cli, name.trim())));
            }
        } else if selected.wire.is_empty() && !names.is_empty() {
            selected.wire.push("key".into());
        }
        Ok(selected)
    }
}

pub struct Resolver<'a> {
    cli: &'a Cli,
    profile: &'a crate::Profile,
    fields: Option<Vec<jira_rs_cli_core::fields::Field>>,
}

impl<'a> Resolver<'a> {
    pub fn new(cli: &'a Cli, profile: &'a crate::Profile) -> Self {
        Self {
            cli,
            profile,
            fields: None,
        }
    }

    pub async fn id(&mut self, name: &str) -> Result<String> {
        let id = wire(self.cli, name.trim());
        if id.is_empty() {
            return Err("Field name cannot be empty".into());
        }
        if id.starts_with(['*', '-'])
            || id.starts_with("customfield_")
            || matches!(
                id,
                "key"
                    | "id"
                    | "summary"
                    | "description"
                    | "issuetype"
                    | "status"
                    | "priority"
                    | "project"
                    | "labels"
                    | "updated"
                    | "created"
                    | "reporter"
                    | "assignee"
                    | "creator"
                    | "resolution"
                    | "resolutiondate"
                    | "duedate"
                    | "fixVersions"
                    | "versions"
                    | "components"
                    | "attachment"
                    | "comment"
                    | "environment"
                    | "parent"
                    | "subtasks"
                    | "issuelinks"
                    | "timeestimate"
                    | "timeoriginalestimate"
                    | "timespent"
                    | "timetracking"
                    | "worklog"
                    | "watches"
                    | "security"
                    | "votes"
                    | "progress"
                    | "aggregateprogress"
                    | "aggregatetimespent"
                    | "aggregatetimeestimate"
                    | "aggregatetimeoriginalestimate"
                    | "lastViewed"
                    | "statuscategorychangedate"
                    | "workratio"
                    | "thumbnail"
            )
        {
            return Ok(id.to_owned());
        }
        if self.fields.is_none() {
            if self.cli.offline || self.profile.host == "https://example.invalid" {
                return Err(format!(
                    "Cannot resolve {name} offline. Use the field ID or configure [fields.aliases]."
                )
                .into());
            }
            self.fields = Some(list(self.profile, false, false, Some(id)).await?);
        }
        Ok(find(self.fields.as_deref().unwrap_or_default(), id)?
            .id
            .clone())
    }

    pub fn kind(&self, id: &str) -> Option<&str> {
        self.fields
            .as_ref()?
            .iter()
            .find(|f| f.id == id)?
            .schema
            .get("type")?
            .as_str()
    }
}
