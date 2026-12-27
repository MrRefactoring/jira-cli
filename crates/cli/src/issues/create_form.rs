use super::{Cli, Profile, metadata, prompts, schema, templates, text::Format, valid_identifier};
use jira_rs_cli_tui::{CreateField, CreatePage, CreateReply, CreateRequest};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

async fn board_project(p: &Profile, board: i64) -> Option<String> {
    let client = p.client(&p.deployment).ok()?;
    let data = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .board()
            .get_projects(board)
            .max_results(2)
            .send_raw()
            .await
    } else {
        jira::agile::AgileClient::new(client)
            .board()
            .get_projects(board)
            .max_results(2)
            .send_raw()
            .await
    }
    .ok()?;
    let [project] = data["values"].as_array()?.as_slice() else {
        return None;
    };
    if data["isLast"] == false || data["total"].as_u64().is_some_and(|n| n > 1) {
        return None;
    }
    project["key"].as_str().map(str::to_owned)
}

async fn setup(
    cli: &Cli,
    p: &Profile,
    project: Option<String>,
    board: Option<i64>,
    sprint: Option<i64>,
) -> CreatePage {
    let project = match board {
        Some(id) => board_project(p, id).await,
        None => project.or_else(|| p.default_project.clone()),
    }
    .unwrap_or_default();
    let mut names = vec!["bug", "task", "story"];
    names.extend(cli.project.issue.templates.keys().map(String::as_str));
    names.sort_unstable();
    names.dedup();
    let mut fields = Vec::new();
    for (key, name, value, hint) in [
        (
            "project",
            "Project",
            project.clone(),
            "Project key or numeric ID".to_string(),
        ),
        (
            "kind",
            "Issue type",
            String::new(),
            format!(
                "Name or ID. Leave blank for the template or default type ({}).",
                cli.project.issue.default_type.as_deref().unwrap_or("auto")
            ),
        ),
        (
            "template",
            "Template",
            String::new(),
            format!("Optional: {}", names.join(", ")),
        ),
        (
            "vars",
            "Variables",
            String::new(),
            "One NAME=value per line. Ctrl+S loads fields.".into(),
        ),
    ] {
        fields.push(CreateField {
            key: key.into(),
            name: name.into(),
            value,
            required: key == "project",
            multiline: key == "vars",
            hint,
            ..Default::default()
        });
    }
    CreatePage {
        project,
        fields,
        sprint,
        note: sprint.map_or_else(
            || "Enter or Ctrl+S loads Jira fields.".into(),
            |s| format!("Current sprint #{s}. Check the Sprint field before creating."),
        ),
        kind: None,
        edit: None,
    }
}

fn kind(field: &Value) -> &str {
    field["schema"]["type"].as_str().unwrap_or("")
}
pub(super) fn sprint_field(field: &Value) -> bool {
    field["schema"]["custom"] == "com.pyxis.greenhopper.jira:gh-sprint"
}
fn markdown(id: &str, field: &Value) -> bool {
    matches!(id, "description" | "environment")
        || field["schema"]["custom"]
            .as_str()
            .is_some_and(|s| s.ends_with(":textarea"))
}
fn options(field: &Value) -> Option<&Vec<Value>> {
    field["allowedValues"].as_array().filter(|v| !v.is_empty())
}
fn required(field: &Value) -> bool {
    field["required"] == true && field["hasDefaultValue"] != true && field["defaultValue"].is_null()
}

pub(super) fn hint(id: &str, field: &Value) -> String {
    if sprint_field(field) {
        return "Sprint ID. Clear to omit.".into();
    }
    if markdown(id, field) {
        return "Markdown · Enter for a new line".into();
    }
    if let Some(choices) = options(field) {
        let names = choices
            .iter()
            .map(|v| match v["id"].as_str() {
                Some(id) => format!("{} ({id})", prompts::display(v)),
                None => prompts::display(v).to_owned(),
            })
            .collect::<Vec<_>>();
        return format!(
            "{} · {}",
            if kind(field) == "array" {
                "Comma-separated choices"
            } else {
                "Name or ID"
            },
            names.join(", ")
        );
    }
    match (id, kind(field)) {
        ("summary", _) => "Short summary",
        ("parent", _) => "Parent issue key",
        ("labels", _) => "Comma-separated labels",
        ("priority", _) => "Priority name or ID",
        _ if jira_rs_cli_tui::multiple(field) && jira_rs_cli_tui::selectable(id, field) => {
            "Comma-separated IDs"
        }
        _ if jira_rs_cli_tui::selectable(id, field) && kind(field) != "user" => "Enter ID",
        (_, "user") => "Cloud account ID or Data Center username",
        (_, t @ ("number" | "integer" | "string" | "boolean" | "date" | "datetime" | "option")) => {
            t
        }
        _ => "JSON value",
    }
    .into()
}

pub(super) async fn sprint_open(p: &Profile, id: i64) -> bool {
    let Ok(client) = p.client(&p.deployment) else {
        return false;
    };
    let row = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .sprint()
            .get_sprint(id)
            .send_raw()
            .await
    } else {
        jira::agile::AgileClient::new(client)
            .sprint()
            .get_sprint(id)
            .send_raw()
            .await
    };
    row.is_ok_and(|s| s["id"] == id && matches!(s["state"].as_str(), Some("active" | "future")))
}

async fn prepare(cli: &Cli, p: &Profile, setup: CreatePage) -> Result<CreatePage> {
    let input = |key: &str| {
        setup
            .fields
            .iter()
            .find(|f| f.key == key)
            .map_or("", |f| f.value.trim())
    };
    let project = input("project");
    if !valid_identifier(project) {
        return Err("Enter a project key or ID.".into());
    }
    let mut payload = json!({"fields":{}});
    if !input("kind").is_empty() {
        payload["fields"]["issuetype"] = json!({"name":input("kind")});
    }
    if !input("template").is_empty() {
        let vars = input("vars")
            .lines()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        templates::fill(
            &cli.project.issue,
            input("template"),
            &vars,
            &mut payload,
            |s| Ok(json!(s)),
        )
        .map_err(|e| e.to_string())?;
    }
    let defaults = &payload["fields"];
    let mut issue_type = defaults["issuetype"]["name"]
        .as_str()
        .or(cli.project.issue.default_type.as_deref())
        .unwrap_or("")
        .to_string();
    let types = metadata::create(p, project, None)
        .await
        .map_err(|_| "Cannot load issue types for this project.")?;
    if issue_type.is_empty() && types.len() == 1 {
        issue_type = types[0]["id"].as_str().unwrap_or("").to_owned();
    }
    let selected = types
        .iter()
        .find(|t| t["id"] == issue_type)
        .or_else(|| metadata::by_name(&types, &issue_type).ok())
        .ok_or_else(|| {
            let names = types
                .iter()
                .map(|t| {
                    format!(
                        "{} ({})",
                        prompts::display(t),
                        t["id"].as_str().unwrap_or("?")
                    )
                })
                .collect::<Vec<_>>();
            format!("Choose an issue type: {}", names.join(", "))
        })?;
    let id = selected["id"].as_str().ok_or("Missing type ID.")?;
    let (_, mut meta) = schema::create(p, project, id)
        .await
        .map_err(|_| "Cannot load Jira creation fields.")?;
    let map = meta.as_object_mut().ok_or("Missing creation fields.")?;
    map.entry("summary")
        .or_insert(json!({"name":"Summary","required":true}));
    let mut fields = Vec::new();
    let mut note = format!("{} · * required", prompts::display(selected));
    let mut sprint = None;
    if let Some(sid) = setup.sprint {
        if setup.project.eq_ignore_ascii_case(project)
            && map.values().filter(|f| sprint_field(f)).count() == 1
            && sprint_open(p, sid).await
        {
            sprint = Some(sid);
        }
        if sprint.is_none() {
            note = format!(
                "Sprint #{sid} not applied. Check project, sprint state and creation fields."
            );
        }
    }
    for (key, field) in map.iter() {
        if matches!(key.as_str(), "project" | "issuetype") {
            continue;
        }
        let needed = key == "summary" || required(field);
        if field["operations"]
            .as_array()
            .is_some_and(|ops| !ops.iter().any(|op| op == "set"))
        {
            if needed || defaults.get(key).is_some() {
                return Err(format!("Jira does not allow setting {key}."));
            }
            if sprint_field(field) {
                note = "Sprint cannot be set on creation.".into();
            }
            continue;
        }
        let value = if sprint_field(field) {
            sprint.map(|id| id.to_string()).unwrap_or_default()
        } else if key == "labels" {
            defaults[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            defaults[key]
                .as_str()
                .or_else(|| defaults[key]["name"].as_str())
                .unwrap_or("")
                .to_owned()
        };
        fields.push(CreateField {
            key: key.clone(),
            meta: field.clone(),
            initial: String::new(),
            name: field["name"].as_str().unwrap_or(key).into(),
            required: needed,
            extra: !needed && key != "description" && value.is_empty(),
            multiline: markdown(key, field),
            hint: hint(key, field),
            value,
        });
    }
    for k in ["priority", "labels", "description"] {
        if defaults.get(k).is_some() && !fields.iter().any(|f| f.key == k) {
            return Err(format!(
                "Template field {k} unavailable for this issue type."
            ));
        }
    }
    fields.sort_by_key(|f| (f.extra, f.key != "summary", !f.required));
    Ok(CreatePage {
        project: project.into(),
        kind: Some(id.into()),
        edit: None,
        fields,
        note,
        sprint,
    })
}

pub(super) fn value(input: &CreateField, field: &Value, dc: bool) -> Option<Value> {
    let id = input.key.as_str();
    let raw = input.value.trim();
    if id == "summary" {
        return Some(json!(raw));
    }
    if markdown(id, field) {
        return Format::Markdown.convert(&input.value, dc).ok();
    }
    if jira_rs_cli_tui::selectable(id, field) {
        return jira_rs_cli_tui::choice_value(id, field, raw, dc);
    }
    Some(match (id, kind(field)) {
        ("parent", _) => json!({"key":raw}),

        ("labels", _) => json!(
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        ),

        (_, "string" | "date" | "datetime") => json!(raw),
        (_, "option") => json!({"value":raw}),
        (_, "number") => Value::Number(raw.parse().ok()?),
        (_, "integer") => json!(raw.parse::<i64>().ok()?),
        (_, "boolean") => json!(raw.parse::<bool>().ok()?),
        _ => serde_json::from_str::<Value>(raw)
            .ok()
            .filter(|v| !v.is_null() && (kind(field) != "array" || v.is_array()))?,
    })
}

async fn submit(p: &Profile, page: CreatePage) -> Result<CreateReply> {
    let id = page.kind.as_deref().ok_or("Missing issue type.")?;
    let (_, meta) = schema::create(p, &page.project, id)
        .await
        .map_err(|_| "Cannot verify creation fields.")?;
    let dc = p.deployment == "dc";
    let project = if page.project.bytes().all(|c| c.is_ascii_digit()) {
        json!({"id":page.project})
    } else {
        json!({"key":page.project})
    };
    let mut fields = json!({"project":project,"issuetype":{"id":id}});
    for input in &page.fields {
        if input.value.trim().is_empty() {
            continue;
        }
        let field = &meta[&input.key];
        if input.key != "summary" && field.is_null() {
            return Err(format!("{} no longer available.", input.name));
        }
        let parsed = value(input, field, dc)
            .ok_or_else(|| format!("Invalid {} ({}).", input.name, input.key))?;
        if sprint_field(field)
            && !sprint_open(p, parsed.as_i64().ok_or("Invalid sprint ID.")?).await
        {
            return Err("Sprint unavailable. Clear or change the sprint ID.".into());
        }
        fields[&input.key] = parsed;
    }
    for (key, field) in meta.as_object().ok_or("Missing fields.")? {
        if required(field) && fields[key].is_null() {
            return Err(format!(
                "Missing required field {key}. Reopen to reload fields."
            ));
        }
    }
    if fields["summary"].is_null() {
        return Err("Missing summary.".into());
    }
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let mut req = if dc {
        jira::server::ServerClient::new(client.clone())
            .issues()
            .create_issue(Default::default())
            .config()
    } else {
        jira::cloud::CloudClient::new(client.clone())
            .issues()
            .create_issue(Default::default())
            .config()
    }
    .map_err(|_| "Cannot prepare issue.")?;
    req.body = Some(jira::core::Body::Json(json!({"fields":fields})));
    match client.send_raw(&req).await {
        Ok(v) if v["key"].as_str().is_some_and(valid_identifier) => {
            Ok(CreateReply::Created(v["key"].as_str().unwrap().into()))
        }
        Err(e) if matches!(e.status(), Some(400 | 403 | 404 | 409 | 422)) => {
            Err("Jira rejected creation. Check fields and permissions.".into())
        }
        _ => Ok(CreateReply::Error(
            "Creation outcome unknown. Check Jira before retrying.".into(),
            true,
        )),
    }
}

async fn restore(p: &Profile, mut page: CreatePage) -> Result<CreatePage> {
    let meta = if let Some((key, _, _)) = &page.edit {
        schema::edit(p, key)
            .await
            .map_err(|_| "Cannot load editable fields.")?
    } else if let Some(id) = &page.kind {
        if !valid_identifier(&page.project) || !valid_identifier(id) {
            return Err("Invalid project or type.".into());
        }
        schema::create(p, &page.project, id)
            .await
            .map_err(|_| "Cannot load creation fields.")?
            .1
    } else {
        return Ok(page);
    };
    for f in &mut page.fields {
        let m = &meta[&f.key];
        if m["schema"] != f.meta["schema"]
            || (m.is_null() && f.key != "summary")
            || m["operations"]
                .as_array()
                .is_some_and(|ops| !ops.iter().any(|op| op == "set"))
        {
            return Err("Field changed.".into());
        }
        f.hint = hint(&f.key, m);
        f.meta = m.clone();
    }
    Ok(page)
}
pub(super) async fn run(cli: &Cli, p: &Profile, request: CreateRequest) -> CreateReply {
    if jira_rs_cli_core::guard(p.read_only, "POST", true, false).is_err() {
        return CreateReply::Error("Read-only profile.".into(), true);
    }
    let result = match request {
        CreateRequest::Restore(page) => restore(p, page).await.map(CreateReply::Page),
        CreateRequest::Open {
            project,
            board,
            sprint,
        } => Ok(CreateReply::Page(
            setup(cli, p, project, board, sprint).await,
        )),
        CreateRequest::Continue(page) if page.edit.is_some() => {
            super::issue_actions::save_fields(cli, p, page).await
        }
        CreateRequest::Continue(page) if page.kind.is_none() => {
            prepare(cli, p, page).await.map(CreateReply::Page)
        }
        CreateRequest::Continue(page) => submit(p, page).await,
    };
    result.unwrap_or_else(|e| CreateReply::Error(e, false))
}
