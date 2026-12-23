use crate::{Cli, Result, api, emit, fields, generated, resolve};
use clap::{Args, Subcommand};
use jira::futures_util::{StreamExt, TryStreamExt};
use jira::jql::{field, func};
use jira_rs_cli_core::{Config, Profile, guard};
use serde_json::{Value, json};
use std::io::Write;
use std::num::NonZeroU32;

mod assets;
mod bulk;
mod delete_plan;
mod edit_plan;
mod editor;
mod movement;
mod planned;
mod prompts;
mod queries;
mod templates;
mod text;
mod transition_plan;
mod uploads;
mod web;
#[derive(Subcommand)]
pub enum Action {
    #[command(visible_aliases=["v","get"],about="Show an issue by key or ID")]
    View {
        #[arg(long,conflicts_with_all=["raw","flat"],help="Open this issue in the browser")]
        open: bool,
        #[command(flatten)]
        target: crate::git::Target,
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
    Create {
        #[arg(long, help = "Open the created issue after all changes succeed")]
        open: bool,
        #[command(flatten)]
        change: Box<Change>,
        #[arg(long)]
        description: Option<String>,
        #[arg(
            long,
            help = "Use a configured issue template or the built-in bug, task or story"
        )]
        template: Option<String>,
        #[arg(
            long = "var",
            requires = "template",
            value_name = "NAME=VALUE",
            help = "Set a template variable. Repeat for more variables"
        )]
        variables: Vec<String>,
        #[arg(long, conflicts_with = "description")]
        description_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            help = "Upload local Markdown images from the document directory"
        )]
        upload_assets: bool,
        #[arg(long = "description-format", value_enum)]
        description_format: Option<text::Format>,
    },
    #[command(about = "Add a comment to an issue")]
    Comment {
        #[command(flatten)]
        target: crate::git::Target,
        #[arg(long, required_unless_present = "body_file")]
        body: Option<String>,
        #[arg(long, conflicts_with = "body")]
        body_file: Option<std::path::PathBuf>,
        #[arg(
            long,
            help = "Upload local Markdown images from the document directory"
        )]
        upload_assets: bool,
        #[arg(long, default_value = "markdown", value_enum)]
        format: text::Format,
    },
    #[command(about = "Move a Cloud issue or plan a move by JQL")]
    Move(movement::Move),
    #[command(about = "Upload one or more files in a single request")]
    Attach {
        #[command(flatten)]
        target: crate::git::Target,
        #[command(flatten)]
        files: uploads::Files,
    },
    #[command(about = "List available workflow transitions")]
    Transitions(crate::git::Target),
    #[command(about = "Apply a transition by ID or destination status")]
    Transition {
        #[command(flatten)]
        target: crate::git::Target,
        #[command(flatten)]
        plan: planned::Options,
        #[arg(long,required_unless_present_any=["to","apply_plan"],conflicts_with_all=["to","apply_plan"])]
        id: Option<std::num::NonZeroU64>,
        #[arg(
            long,
            value_name = "STATUS",
            conflicts_with = "apply_plan",
            help = "Select a unique transition by destination status name"
        )]
        to: Option<String>,
    },
    #[command(about = "Assign an issue by Cloud account ID or Data Center username")]
    Assign {
        #[command(flatten)]
        target: crate::git::Target,
        #[arg(
            long,
            required_unless_present = "apply_plan",
            conflicts_with = "apply_plan",
            value_name = "ACCOUNT_ID_OR_USERNAME"
        )]
        user: Option<String>,
        #[command(flatten)]
        plan: planned::Options,
    },
    #[command(about = "Delete an issue and optionally its subtasks")]
    Delete {
        #[command(flatten)]
        target: crate::git::Target,
        #[command(flatten)]
        plan: planned::Options,
        #[arg(long,conflicts_with_all=["jql","apply_plan"],help="Also delete subtasks of a single issue. Unavailable for plans")]
        delete_subtasks: bool,
    },
    #[command(about = "Switch to an existing local branch for this issue")]
    Checkout(crate::git::Switch),
    #[command(about = "Create a local feature branch from the issue key and summary")]
    Start(crate::git::Switch),
    #[command(about = "Update an issue with fields or a JSON document")]
    Edit {
        #[command(flatten)]
        plan: planned::Options,
        #[command(flatten)]
        target: crate::git::Target,
        #[command(flatten)]
        change: Box<Change>,
        #[arg(
            long,
            requires = "editor",
            help = "Allow removal of protected ADF or wiki content"
        )]
        allow_lossy: bool,
        #[arg(
            long,
            requires = "editor",
            value_enum,
            help = "Edit Markdown or use the original Data Center wiki or plain text"
        )]
        description_format: Option<editor::EditFormat>,
    },
}

#[derive(Args)]
pub struct Change {
    #[arg(
        long,
        help = "Edit a summary and Markdown description in VISUAL or EDITOR"
    )]
    editor: bool,
    #[command(flatten)]
    files: uploads::Files,
    #[arg(long)]
    summary: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long)]
    priority: Option<String>,
    #[command(flatten)]
    updates: crate::changes::Updates,
    #[arg(long)]
    input: Option<String>,
}

#[derive(Args)]
pub struct List {
    #[arg(
        long,
        conflicts_with = "print_jql",
        help = "Open this search in the browser"
    )]
    open: bool,
    text: Option<String>,
    #[arg(long, help = "Use a local JQL query from [issue.queries]", conflicts_with_all = ["jql", "filter"])]
    query: Option<String>,
    #[arg(
        long,
        help = "Use a Jira filter ID or exact name (DC favourites only by name)",
        conflicts_with = "jql"
    )]
    filter: Option<String>,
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
    pub print_jql: bool,
    #[command(flatten)]
    selection: fields::Selection,
    #[command(flatten)]
    window: crate::pagination::Window,
    #[arg(long)]
    flat: bool,
    #[command(flatten)]
    output: crate::output::Output,
    #[arg(long)]
    no_headers: bool,
}

impl List {
    fn query(&self, default: Option<&String>, jql: Option<&String>) -> Result<String> {
        let mut clauses = Vec::new();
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

pub fn transition(
    client: &jira::Client,
    p: &Profile,
    key: &str,
    id: std::num::NonZeroU64,
) -> Result<jira::core::RequestConfig> {
    generated::request(
        client,
        &format!("{} issues do-transition", p.deployment),
        generated::Args(
            [
                ("issue-id-or-key".into(), json!(key)),
                (
                    "issue-update-details".into(),
                    json!({"transition":{"id":id.to_string()}}),
                ),
            ]
            .into(),
        ),
    )
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl Action {
    pub fn local(&self, cli: &Cli) -> bool {
        match self {
            Self::Start(args) => args.local(cli, true),
            Self::Checkout(args) => args.local(cli, false),
            Self::List(args) => args.print_jql,
            _ => false,
        }
    }
}

pub async fn run(cli: &Cli, action: &Action) -> Result<()> {
    if let Action::Start(args) | Action::Checkout(args) = action
        && action.local(cli)
    {
        return args
            .run(cli, matches!(action, Action::Start(_)), None)
            .await;
    }
    let mut offline = cli.offline;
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
            offline = true;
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
        Action::Start(args) | Action::Checkout(args) => {
            args.run(cli, matches!(action, Action::Start(_)), Some(&p))
                .await
        }
        Action::Move(args) => args.run(cli, &p).await,
        Action::Comment {
            target,
            body,
            body_file,
            upload_assets,
            format,
        } => {
            let key = target.resolve(cli, true)?;
            if key.is_empty() || matches!(key.as_str(), "." | "..") {
                return Err("Expected an issue key or ID".into());
            }
            guard(p.read_only, "POST", cli.yes, cli.dry_run)?;
            let mut files = uploads::Files::default();
            let (mut text, assets) = assets::render(
                body.as_deref(),
                body_file.as_deref(),
                *format,
                *upload_assets,
                dc,
                &mut files,
            )?;
            let c = client()?;
            let mut preview = None;
            let mut uploaded = None;
            if !files.paths.is_empty() {
                let upload = files.prepare(cli, &p).await?;
                if cli.dry_run {
                    preview = Some(upload.preview());
                    if let Some(assets) = assets {
                        text = assets.preview()?;
                    }
                } else {
                    let result = upload.send(&p, &key).await?;
                    if let Some(assets) = assets {
                        text = assets.linked(&p, &result).map_err(|_| {
                            assets::partial(
                                &key,
                                "Files uploaded. Cannot identify attachment links.",
                            )
                        })?;
                    }
                    uploaded = Some(result);
                }
            }
            let payload = json!({"body":text});
            let mut req = generated::request(
                &c,
                &format!("{} comments add", p.deployment),
                generated::Args(
                    [
                        ("issue-id-or-key".into(), json!(key)),
                        ("comment-input".into(), payload.clone()),
                    ]
                    .into(),
                ),
            )?;
            req.body = Some(jira::core::Body::Json(payload));
            if let Some(upload) = preview {
                let mut out = api::preview(&req);
                out["upload"] = upload;
                return emit(&out, cli.compact);
            }
            if let Some(attachments) = uploaded {
                let comment = c
                    .send_raw(&req)
                    .await
                    .map_err(|_| assets::partial(&key, "Files uploaded. Comment unconfirmed."))?;
                return emit(
                    &json!({"key":key,"comment":comment,"attachments":attachments}),
                    cli.compact,
                );
            }
            api::send(&c, &req, cli.dry_run, false, cli.compact).await
        }
        Action::Attach { target, files } => {
            let key = target.resolve(cli, true)?;
            if key.is_empty() || matches!(key.as_str(), "." | "..") {
                return Err("Expected an issue key or ID".into());
            }
            guard(p.read_only, "POST", cli.yes, cli.dry_run)?;
            files.validate(None)?;
            let upload = files.prepare(cli, &p).await?;
            if cli.dry_run {
                return emit(&json!({"key":key,"upload":upload.preview()}), cli.compact);
            }
            emit(&upload.send(&p, &key).await?, cli.compact)
        }
        Action::Delete { plan, .. } if plan.jql.is_some() || plan.apply_plan.is_some() => {
            plan.run(cli, &p, planned::Operation::Delete).await
        }
        Action::Assign { plan, user, .. } if plan.jql.is_some() || plan.apply_plan.is_some() => {
            plan.run(cli, &p, planned::Operation::Assign(user.as_deref()))
                .await
        }
        Action::Transition { plan, id, to, .. }
            if plan.jql.is_some() || plan.apply_plan.is_some() =>
        {
            plan.run(cli, &p, planned::Operation::Transition(*id, to.as_deref()))
                .await
        }
        Action::Transitions(target)
        | Action::Transition { target, .. }
        | Action::Assign { target, .. }
        | Action::Delete { target, .. } => {
            let read = matches!(action, Action::Transitions(_));
            let key = target.resolve(cli, !read)?;
            if key.is_empty() || matches!(key.as_str(), "." | "..") {
                return Err("Expected an issue key or ID".into());
            }
            let operation = match action {
                Action::Transitions(_) => "get-transitions",
                Action::Transition { .. } => "do-transition",
                Action::Assign { .. } => "assign-issue",
                Action::Delete { .. } => "delete",
                _ => unreachable!(),
            };
            let name = format!("{} issues {operation}", p.deployment);
            guard(
                p.read_only,
                &generated::find(&name)?.method,
                cli.yes,
                cli.dry_run,
            )?;
            let c = client()?;
            let req = if let Action::Transition { id, to, .. } = action {
                let id = match id {
                    Some(id) => *id,
                    None => {
                        if offline {
                            return Err("Resolving --to requires an online Jira profile".into());
                        }
                        transition_plan::single(
                            &p.client(&p.deployment)?,
                            dc,
                            &key,
                            to.as_deref().ok_or("Missing destination status")?,
                        )
                        .await?
                    }
                };
                transition(&c, &p, &key, id)?
            } else {
                let mut args = generated::Args::default();
                args.0.insert("issue-id-or-key".into(), json!(key));
                match action {
                    Action::Assign {
                        user: Some(user), ..
                    } => {
                        if user.trim().is_empty() {
                            return Err("Specify a user ID or username".into());
                        }
                        let value = if user == "@me" {
                            crate::auth::user_id(cli, &p).await?
                        } else {
                            user.clone()
                        };
                        if dc {
                            args.0.insert("user".into(), json!({"name":value}));
                        } else {
                            args.0.insert("account-id".into(), json!(value));
                        }
                    }
                    Action::Delete {
                        delete_subtasks: true,
                        ..
                    } => {
                        args.0.insert("delete-subtasks".into(), json!(true));
                    }
                    _ => {}
                }
                generated::request(&c, &name, args)?
            };
            api::send(&c, &req, cli.dry_run, false, cli.compact).await
        }
        Action::List(args) => {
            let source = args.source(cli, &p, offline).await?;
            let jql = args.query(p.default_project.as_ref(), source.as_ref())?;
            if args.open {
                return web::search(cli, &p, &jql);
            }
            if args.print_jql {
                writeln!(std::io::stdout(), "{jql}")?;
                return Ok(());
            }
            let selected = args.selection.select(cli, true, &p).await?;
            let (offset, limit) = args.window.bounds(100)?;
            let size = i64::from(
                args.window
                    .page_size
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
            open,
            target,
            selection,
            raw,
            flat,
        } => {
            let key = target.resolve(cli, false)?;
            if *open {
                return web::browse(cli, &p, &key);
            }
            let c = client()?;
            let fields = selection.select(cli, false, &p).await?.wire;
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
        Action::Create { change, .. } | Action::Edit { change, .. } => {
            let plan = match action {
                Action::Edit { plan, .. } if plan.jql.is_some() || plan.apply_plan.is_some() => {
                    Some(plan)
                }
                _ => None,
            };
            if let Some(plan) = plan {
                if change.editor
                    || !change.files.paths.is_empty()
                    || change.files.stdin_name.is_some()
                {
                    return Err("Editor and attachments require a single issue".into());
                }
                if plan.apply_plan.is_some() {
                    if change.input.is_some()
                        || change.summary.is_some()
                        || change.project.is_some()
                        || change.kind.is_some()
                        || change.priority.is_some()
                        || !change.updates.is_empty()
                    {
                        return Err("Do not supply new changes with --apply-plan".into());
                    }
                    return plan
                        .run(cli, &p, planned::Operation::Edit(&Value::Null))
                        .await;
                }
            }
            let issue_key = match action {
                Action::Edit { .. } if plan.is_some() => None,
                Action::Edit { target, .. } => Some(target.resolve(cli, true)?),
                _ => None,
            };
            let edit = matches!(action, Action::Edit { .. });
            let cmd = format!(
                "{} issues {}",
                p.deployment,
                if edit { "update" } else { "create" }
            );
            let op = generated::find(&cmd)?;
            if plan.is_none() {
                guard(p.read_only, &op.method, cli.yes, cli.dry_run)?;
            }
            if change.editor
                && matches!(
                    action,
                    Action::Create {
                        upload_assets: true,
                        ..
                    }
                )
            {
                return Err("Use --upload-assets separately from --editor".into());
            }
            change.files.validate(change.input.as_deref())?;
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
            let mut files = change.files.clone();
            let mut assets = None;
            let mut asset_description = None;
            if let Action::Create {
                description,
                description_file,
                description_format,
                upload_assets,
                ..
            } = action
                && (description.is_some()
                    || description_file.is_some()
                    || (description_format.is_some() && !change.editor)
                    || *upload_assets)
            {
                let (body, links) = assets::render(
                    description.as_deref(),
                    description_file.as_deref(),
                    description_format.unwrap_or_default(),
                    *upload_assets,
                    dc,
                    &mut files,
                )?;
                assets = links;
                if files.paths.len() > change.files.paths.len() {
                    asset_description = Some(body.clone());
                }
                fields.insert("description".into(), body);
            }
            if let Some(v) = &change.summary {
                fields.insert("summary".into(), json!(v));
            }
            if let Some(v) = &change.priority {
                fields.insert("priority".into(), json!({"name":v}));
            }
            if let Some(v) = &change.kind {
                fields.insert("issuetype".into(), json!({"name":v}));
            }
            if let Some(v) = &change.project {
                fields.insert("project".into(), json!({"key":v}));
            } else if !edit && let Some(v) = &p.default_project {
                fields.entry("project").or_insert(json!({"key":v}));
            }
            change
                .updates
                .apply(cli, &p, issue_key.as_deref(), &mut payload)
                .await?;
            if let Some(plan) = plan {
                return plan.run(cli, &p, planned::Operation::Edit(&payload)).await;
            }
            if let Action::Create {
                template,
                variables,
                ..
            } = action
            {
                if let Some(name) = template {
                    templates::apply(&cli.project.issue, name, variables, dc, &mut payload)?;
                }
                if let Some(v) = &cli.project.issue.default_type
                    && payload["fields"].get("issuetype").is_none()
                    && payload["update"].get("issuetype").is_none()
                {
                    payload["fields"]["issuetype"] = json!({"name":v});
                }
            }
            let editor = if change.editor {
                let format = match action {
                    Action::Create {
                        description_format, ..
                    } => match description_format {
                        Some(text::Format::Wiki) => editor::EditFormat::Wiki,
                        Some(text::Format::Plain) if dc => editor::EditFormat::Plain,
                        _ => editor::EditFormat::Markdown,
                    },
                    Action::Edit {
                        description_format, ..
                    } => description_format.unwrap_or_default(),
                    _ => unreachable!(),
                };
                Some(editor::Editor::new(cli, &p, issue_key.as_deref(), format).await?)
            } else {
                None
            };
            let result: Result<()> = async {
                if let Some(editor) = &editor {
                    let allow_lossy = matches!(
                        action,
                        Action::Edit {
                            allow_lossy: true,
                            ..
                        }
                    );
                    editor.edit(&mut payload, allow_lossy)?;
                    if edit && payload == json!({"fields":{}}) && files.paths.is_empty() {
                        return emit(&json!({"changed":false}), cli.compact);
                    }
                }
                if !edit && cli.interactive() {
                    prompts::complete(&p, offline, &mut payload).await?;
                }
                let fields = &payload["fields"];
                if asset_description.is_some_and(|body| fields["description"] != body) {
                    return Err("Do not override an image description with another field".into());
                }
                if !edit {
                    for key in ["project", "issuetype", "summary"] {
                        if fields.get(key).is_none_or(Value::is_null) {
                            return Err(format!("Missing {key}").into());
                        }
                    }
                }
                let mut args = generated::Args::default();
                for f in &op.fields {
                    if f.location == "path"
                        && let Some(key) = &issue_key
                    {
                        args.0.insert(f.name.clone(), json!(key));
                    }
                    if matches!(f.location.as_str(), "body" | "extends") {
                        args.0.insert(f.name.clone(), payload.clone());
                    }
                }
                let c = client()?;
                let mut req = generated::request(&c, &cmd, args)?;
                req.body = Some(jira::core::Body::Json(payload));
                let upload = if files.paths.is_empty() {
                    None
                } else {
                    Some(files.prepare(cli, &p).await?)
                };
                if let (Some(editor), Some(key)) = (&editor, &issue_key)
                    && !cli.dry_run
                {
                    editor.check(&p, key).await?;
                }
                let open = matches!(action, Action::Create { open: true, .. });
                if cli.dry_run {
                    let mut preview = api::preview(&req);
                    if open {
                        preview["openInBrowser"] = json!(true);
                    }
                    if let Some(upload) = upload {
                        preview["upload"] = upload.preview();
                        if let Some(assets) = assets {
                            let body = json!({"fields":{"description":assets.preview()?}});
                            preview["afterUpload"] = json!({"method":"PUT","body":body});
                        }
                    }
                    return emit(&preview, cli.compact);
                }
                let mut result = c.send_raw(&req).await?;
                if let Some(upload) = upload {
                    result = upload
                        .after_change(&p, result, issue_key.as_deref(), assets)
                        .await?;
                }
                if open {
                    web::created(&p, &result)?;
                }
                emit(&result, cli.compact)
            }
            .await;
            match editor {
                Some(editor) => editor.finish(result),
                None => result,
            }
        }
    }
}
