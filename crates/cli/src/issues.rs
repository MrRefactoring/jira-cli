use crate::{Cli, Result, api, emit, fields, generated, resolve};
use clap::{Args, Subcommand};
use jira::futures_util::{StreamExt, TryStreamExt};
use jira::jql::{field, func};
use jira_rs_cli_core::{Config, Profile, guard};
use serde_json::{Value, json};
use std::io::Write;
use std::num::NonZeroU32;

#[derive(Subcommand)]
pub enum Action {
    #[command(visible_aliases=["v","get"],about="Show an issue by key or ID")]
    View {
        key: String,
        #[command(flatten)]
        selection: fields::Selection,
        #[arg(long)]
        raw: bool,
        #[arg(long)]
        flat: bool,
    },
    #[command(
        visible_alias = "ls",
        about = "Search issues with JQL or structured filters"
    )]
    List(Box<List>),
    #[command(
        visible_alias = "new",
        about = "Create an issue with fields or a JSON document"
    )]
    Create(Change),
    #[command(about = "Update an issue with fields or a JSON document")]
    Edit {
        key: String,
        #[command(flatten)]
        change: Change,
    },
}

#[derive(Args)]
pub struct Change {
    #[arg(long)]
    summary: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long)]
    priority: Option<String>,
    #[arg(long = "field")]
    fields: Vec<String>,
    #[arg(long)]
    input: Option<String>,
}

#[derive(Args)]
pub struct List {
    text: Option<String>,
    #[arg(long, short = 'q')]
    jql: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long)]
    assignee: Option<String>,
    #[arg(long)]
    status: Option<String>,
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long)]
    priority: Option<String>,
    #[arg(long)]
    label: Option<String>,
    #[arg(long)]
    unresolved: bool,
    #[arg(long)]
    print_jql: bool,
    #[command(flatten)]
    selection: fields::Selection,
    #[arg(long,conflicts_with_all=["paginate","all"])]
    limit: Option<usize>,
    #[arg(long, conflicts_with = "paginate")]
    offset: Option<usize>,
    #[arg(long, conflicts_with = "all")]
    paginate: Option<String>,
    #[arg(long)]
    page_size: Option<NonZeroU32>,
    #[arg(long)]
    all: bool,
    #[arg(long)]
    flat: bool,
    #[command(flatten)]
    output: crate::output::Output,
    #[arg(long)]
    no_headers: bool,
}

impl List {
    fn bounds(&self) -> Result<(usize, usize)> {
        let (offset, limit) = if let Some(spec) = &self.paginate {
            let (o, l) = spec.split_once(':').unwrap_or(("0", spec));
            (o.parse()?, l.parse()?)
        } else {
            (
                self.offset.unwrap_or_default(),
                if self.all {
                    usize::MAX
                } else {
                    self.limit.unwrap_or(100)
                },
            )
        };
        if limit == 0 {
            return Err("Limit must be positive".into());
        }
        Ok((offset, limit))
    }

    fn query(&self, default: Option<&String>, default_jql: Option<&String>) -> Result<String> {
        let mut clauses = Vec::new();
        let jql = self.jql.as_ref().or(default_jql);
        let project = self
            .project
            .as_ref()
            .or_else(|| if jql.is_none() { default } else { None });
        for (name, value) in [
            ("project", project),
            ("status", self.status.as_ref()),
            ("issuetype", self.kind.as_ref()),
            ("priority", self.priority.as_ref()),
            ("labels", self.label.as_ref()),
            ("assignee", self.assignee.as_ref()),
        ] {
            if let Some(s) = value {
                let clause = if name == "assignee" && s == "@me" {
                    field(name).eq(func("currentUser"))
                } else if s.contains(',') {
                    field(name).is_in(s.split(',').map(str::trim))
                } else {
                    field(name).eq(s)
                };
                clauses.push(clause.to_string())
            }
        }
        if self.unresolved {
            clauses.push(field("resolution").is_empty().to_string())
        }
        if let Some(text) = &self.text {
            clauses.push(field("text").contains(text).to_string())
        }
        if let Some(raw) = jql {
            if clauses.is_empty() {
                return Ok(raw.clone());
            }
            if raw
                .split_whitespace()
                .map(str::to_ascii_lowercase)
                .collect::<Vec<_>>()
                .windows(2)
                .any(|s| s == ["order", "by"])
            {
                return Err("Use a complete --jql expression when specifying ORDER BY".into());
            }
            clauses.insert(0, format!("({raw})"));
        }
        if clauses.is_empty() {
            clauses.push(field("assignee").eq(func("currentUser")).to_string())
        }
        Ok(clauses.join(" AND "))
    }
}

fn normalize(mut v: Value, flat: bool, cli: &Cli) -> Value {
    let mut result = json!({"id":v["id"],"key":v["key"]});
    if let Value::Object(fields) = v["fields"].take() {
        for (k, mut item) in fields {
            let name = if k == "issuetype" {
                "type"
            } else {
                cli.project
                    .fields
                    .aliases
                    .iter()
                    .find(|(_, id)| **id == k)
                    .map_or(k.as_str(), |(alias, _)| alias.as_str())
            };
            if matches!(name, "id" | "key") {
                continue;
            }
            if let Value::Object(obj) = &mut item {
                obj.remove("self");
                obj.remove("iconUrl");
                obj.remove("avatarUrls");
                if let Some(id) = obj.remove("accountId") {
                    obj.insert("id".into(), id);
                }
                if flat && let Some(s) = obj.get("displayName").or_else(|| obj.get("name")) {
                    item = s.clone()
                }
            }
            result[name] = item
        }
    }
    result
}

pub async fn run(cli: &Cli, action: &Action) -> Result<()> {
    let p = if cli.dry_run || matches!(action,Action::List(args) if args.print_jql) {
        let cfg = if cli.no_config {
            Config::default()
        } else {
            Config::load()?
        };
        if cli.profile.is_some()
            || cli.project.profile.is_some()
            || std::env::var_os("JIRA_PROFILE").is_some()
            || !cfg.active_profile.is_empty()
            || std::env::var_os("JIRA_HOST").is_some()
        {
            resolve(cli)?
        } else {
            Profile {
                host: "https://example.invalid".into(),
                default_project: std::env::var("JIRA_PROJECT")
                    .ok()
                    .or_else(|| cli.project.project.clone()),
                deployment: std::env::var("JIRA_TYPE").unwrap_or("cloud".into()),
                ..Default::default()
            }
        }
    } else {
        resolve(cli)?
    };
    let dc = p.deployment == "dc";
    let client = || {
        if cli.dry_run {
            api::offline_client()
        } else {
            p.client(&p.deployment)
        }
    };

    match action {
        Action::List(args) => {
            let jql = args.query(p.default_project.as_ref(), cli.project.issue.jql.as_ref())?;
            if args.print_jql {
                writeln!(std::io::stdout(), "{jql}")?;
                return Ok(());
            }
            let selected = args.selection.select(cli, true)?;
            let (offset, limit) = args.bounds()?;
            let size = i64::from(
                args.page_size
                    .map_or(limit.min(100) as u32, NonZeroU32::get),
            );
            let c = client()?;
            let cloud = jira::cloud::CloudClient::new(c.clone());
            let server = jira::server::ServerClient::new(c);
            let mut stream = if dc {
                let r = server
                    .issue_search()
                    .search_issues()
                    .jql(jql)
                    .fields(selected.wire.clone())
                    .max_results(size)
                    .start_at(offset.try_into()?);
                if cli.dry_run {
                    return emit(&api::preview(&r.config()?), cli.compact);
                }
                r.stream().map_ok(serde_json::to_value).boxed()
            } else {
                let r = cloud
                    .issue_search()
                    .search_issues()
                    .jql(jql)
                    .fields(selected.wire.clone())
                    .max_results(size);
                if cli.dry_run {
                    return emit(&api::preview(&r.config()?), cli.compact);
                }
                r.stream().map_ok(serde_json::to_value).boxed()
            };
            let mut skipped = if dc { 0 } else { offset };
            let mut count = 0;
            let mut rows = crate::output::Pipeline::new(
                cli,
                &args.output,
                &selected.columns,
                args.no_headers,
            )?;
            while count < limit {
                let Some(row) = stream.try_next().await? else {
                    break;
                };
                if skipped > 0 {
                    skipped -= 1;
                    continue;
                }
                let row = row?;
                rows.push(if args.output.filtered() {
                    row
                } else {
                    normalize(row, args.flat, cli)
                })?;
                count += 1;
            }
            rows.finish(cli.compact, &p)
        }
        Action::View {
            key,
            selection,
            raw,
            flat,
        } => {
            let c = client()?;
            let fields = selection.select(cli, false)?.wire;
            let req = if dc {
                let client = jira::server::ServerClient::new(c.clone());
                let r = client.issues().get_issue(key);
                if fields.is_empty() {
                    r.config()?
                } else {
                    r.fields(fields).config()?
                }
            } else {
                let client = jira::cloud::CloudClient::new(c.clone());
                let r = client.issues().get_issue(key);
                if fields.is_empty() {
                    r.config()?
                } else {
                    r.fields(fields).config()?
                }
            };
            if cli.dry_run || *raw {
                return api::send(&c, &req, cli.dry_run, *raw, cli.compact).await;
            }
            emit(&normalize(c.send_raw(&req).await?, *flat, cli), cli.compact)
        }
        Action::Create(change) | Action::Edit { change, .. } => {
            let edit = matches!(action, Action::Edit { .. });
            let cmd = format!(
                "{} issues {}",
                p.deployment,
                if edit { "update" } else { "create" }
            );
            let op = generated::find(&cmd)?;
            guard(p.read_only, &op.method, cli.yes, cli.dry_run)?;
            let mut payload = if let Some(file) = &change.input {
                api::input(file)?
            } else {
                json!({"fields":{}})
            };
            let obj = payload.as_object_mut().ok_or("Expected a JSON object")?;
            let fields = obj
                .entry("fields")
                .or_insert(json!({}))
                .as_object_mut()
                .ok_or("Expected a fields object")?;
            if let Some(v) = &change.summary {
                fields.insert("summary".into(), json!(v));
            }
            if let Some(v) = &change.priority {
                fields.insert("priority".into(), json!({"name":v}));
            }
            if let Some(v) = &change.kind {
                fields.insert("issuetype".into(), json!({"name":v}));
            }
            if !edit && let Some(v) = &cli.project.issue.default_type {
                fields.entry("issuetype").or_insert(json!({"name":v}));
            }
            if let Some(v) = &change.project {
                fields.insert("project".into(), json!({"key":v}));
            } else if !edit && let Some(v) = &p.default_project {
                fields.entry("project").or_insert(json!({"key":v}));
            }
            for pair in &change.fields {
                let (key, value) = pair.split_once('=').ok_or("Use --field key=value")?;
                fields.insert(
                    fields::wire(cli, key).into(),
                    serde_json::from_str(value).unwrap_or_else(|_| json!(value)),
                );
            }
            if !edit {
                for key in ["project", "issuetype", "summary"] {
                    if !fields.contains_key(key) {
                        return Err(format!("Missing {key}").into());
                    }
                }
            }
            let mut args = generated::Args::default();
            for f in &op.fields {
                if f.location == "path"
                    && let Action::Edit { key, .. } = action
                {
                    args.0.insert(f.name.clone(), json!(key));
                }
                if matches!(f.location.as_str(), "body" | "extends") {
                    args.0.insert(f.name.clone(), payload.clone());
                }
            }
            let c = client()?;
            let req = generated::request(&c, &cmd, args)?;
            api::send(&c, &req, cli.dry_run, false, cli.compact).await
        }
    }
}
