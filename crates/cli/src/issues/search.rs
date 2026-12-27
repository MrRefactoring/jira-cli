use super::{Cli, List, Profile, Result, Search, api, fields, normalize, web};
use jira::futures_util::{StreamExt, TryStreamExt};
use serde_json::Value;
use std::io::Write;
use std::num::NonZeroU32;

impl Search {
    pub(crate) async fn run(&self, cli: &Cli, list: Option<&List>) -> Result<()> {
        if cli.offline && !cli.dry_run && !self.print_jql {
            return Err("Use --dry-run or --print-jql in offline mode".into());
        }
        if list.is_none() && !cli.dry_run && !self.print_jql && !cli.interactive() {
            return Err(
                "TUI requires an interactive terminal. Use jira issue list for scripts".into(),
            );
        }
        let (p, offline) = crate::request_profile(cli, self.print_jql)?;
        let mut filters = self.filters.clone();
        #[cfg(feature = "tui")]
        let home = matches!(cli.cmd, crate::Cmd::Tui(_))
            && filters == super::Filters::default()
            && self.jql.is_none()
            && self.text.is_none();
        #[cfg(not(feature = "tui"))]
        let home = false;
        #[cfg(feature = "tui")]
        if home && !cli.no_config {
            filters = jira_rs_cli_core::screen::load(&p).unwrap_or_default();
        }
        let source = filters.source(cli, &p, offline).await;
        let source = if home {
            match source {
                Ok(value) => value,
                Err(_) => {
                    filters = super::Filters::default();
                    None
                }
            }
        } else {
            source?
                .or_else(|| self.jql.clone())
                .or_else(|| cli.project.issue.jql.clone())
        };
        if !home && source.is_none() && filters.project.is_none() {
            filters.project.clone_from(&p.default_project);
        }
        #[cfg(feature = "tui")]
        let remember = !home
            && !cli.no_config
            && self.text.is_none()
            && (source.is_none() || filters.query.is_some() || filters.filter.is_some());
        let jql = filters.query(self.text.as_ref(), source.as_ref())?;
        if list.is_some_and(|args| args.open) {
            return web::search(cli, &p, &jql);
        }
        if self.print_jql {
            writeln!(std::io::stdout(), "{jql}")?;
            return Ok(());
        }
        let selected = self.selection.select(cli, true, &p).await?;
        if cli.dry_run {
            return self.fetch(cli, &p, &selected, jql, |_| Ok(())).await;
        }
        if let Some(args) = list {
            let mut rows = crate::output::Pipeline::new(
                cli,
                &args.output,
                &selected.columns,
                args.no_headers,
            )?;
            self.fetch(cli, &p, &selected, jql, |row| {
                rows.push(if args.output.filtered() {
                    row
                } else {
                    normalize(row, args.flat, cli)
                })
            })
            .await?;
            return rows.finish(cli.compact, &p);
        }
        #[cfg(feature = "tui")]
        let settings = if cli.no_config {
            None
        } else {
            crate::Config::load()?.tui
        };
        #[cfg(feature = "tui")]
        {
            let search = async |query| {
                let mut rows = Vec::new();
                self.fetch(cli, &p, &selected, query, |row| {
                    rows.push(normalize(row, true, cli));
                    Ok(())
                })
                .await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(rows)
            };
            use jira_rs_cli_tui::{BoardRequest, Target, View};
            let open = async |target, save: bool| {
                let (next, view) = if let Target::Board(request) = target {
                    super::board::load(cli, &p, self, &selected, request).await?
                } else {
                    let (next, query) = super::navigation::resolve(cli, &p, target).await?;
                    let rows = search(query.clone()).await?;
                    let project = next.project.clone();
                    (
                        next,
                        View {
                            project,
                            query,
                            rows,
                            board: None,
                        },
                    )
                };
                if save && !cli.no_config {
                    jira_rs_cli_core::screen::save(&p, &next)?;
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(view)
            };
            let initial = if let Some(id) = filters.board {
                open(Target::Board(BoardRequest::new(id)), false).await
            } else {
                search(jql.clone()).await.map(|rows| View {
                    project: filters.project.clone(),
                    query: jql,
                    rows,
                    board: None,
                })
            };
            let (view, unavailable) = match initial {
                Ok(view) => (view, false),
                Err(error) => {
                    let status = error
                        .downcast_ref::<jira::Error>()
                        .and_then(jira::Error::status);
                    if !home
                        || !matches!(status, Some(400 | 403 | 404))
                        || !filter_unavailable(&p, filters.filter.as_deref()).await
                    {
                        return Err(error);
                    }
                    let mine = super::Filters::default().query(None, None)?;
                    let rows = search(mine.clone()).await?;
                    (
                        View {
                            project: None,
                            query: mine,
                            rows,
                            board: None,
                        },
                        true,
                    )
                }
            };
            if remember {
                jira_rs_cli_core::screen::save(&p, &filters)?;
            }
            let labels = super::suggestions::Labels::default();
            if cli.no_config {
                labels.memory_only()
            }
            let drafts = if cli.no_config
                || p.read_only
                || settings.as_ref().and_then(|t| t.autosave) == Some(false)
            {
                None
            } else {
                Some(
                    crate::auth::current_user(&p)
                        .await
                        .inspect_err(|_| labels.memory_only())
                        .and_then(|me| {
                            let user = labels.identify(&p, &me);
                            jira_rs_cli_core::drafts::Store::open(
                                &p,
                                user.ok_or("Missing user identity")?,
                            )
                        }),
                )
            };
            return jira_rs_cli_tui::browse(
                jira_rs_cli_tui::Start {
                    view,
                    drafts,
                    refresh_seconds: settings.and_then(|t| t.refresh_seconds).unwrap_or(30),
                    read_only: p.read_only,
                    dc: p.deployment == "dc",
                    filter: async |request| crate::filters::interactive(cli, &p, request).await,
                    create: async |request| super::create_form::run(cli, &p, request).await,
                    rank: async |change| super::board::rank(&p, change).await,
                    issue: async |request| super::issue_actions::run(cli, &p, request).await,
                    transitions: async |key| super::card_moves::load(&p, key).await,
                    move_card: async |change| super::card_moves::save(&p, change).await,
                    preview: async |board, id| super::sprint_actions::preview(&p, board, id).await,
                    save: async |change| super::sprint_actions::save(&p, change).await,
                },
                async |section| super::navigation::load(cli, &p, section).await,
                open,
                unavailable.then_some(|| jira_rs_cli_core::screen::forget(&p, &filters)),
                async |query: String, visual: bool| {
                    let structured = if visual && !cli.no_config {
                        visual_filters(&query)
                    } else {
                        None
                    };
                    let rows = search(query).await?;
                    if let Some(filters) = structured {
                        jira_rs_cli_core::screen::save(&p, &filters)?;
                    }
                    Ok(rows)
                },
                async |query| validate(&p, query).await,
                |request| super::suggestions::lookup(&p, &labels, request),
            )
            .await;
        }
        #[cfg(not(feature = "tui"))]
        unreachable!()
    }

    async fn fetch(
        &self,
        cli: &Cli,
        p: &Profile,
        selected: &fields::Selected,
        jql: String,
        mut emit_row: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        use crate::emit;
        let (offset, limit) = self.window.bounds(100)?;
        let size = i64::from(
            self.window
                .page_size
                .map_or(limit.min(100) as u32, NonZeroU32::get),
        );
        let dc = p.deployment == "dc";
        let c = if cli.dry_run {
            api::offline_client()?
        } else {
            p.client(&p.deployment)?
        };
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

        while count < limit {
            let Some(row) = stream.try_next().await? else {
                break;
            };
            if skipped > 0 {
                skipped -= 1;
                continue;
            }
            emit_row(row?)?;
            count += 1;
        }
        Ok(())
    }
}

#[cfg(feature = "tui")]
async fn filter_unavailable(p: &Profile, filter: Option<&str>) -> bool {
    let Some(id) = filter.and_then(|id| id.parse::<i64>().ok()) else {
        return false;
    };
    let Ok(client) = p.client(&p.deployment) else {
        return false;
    };
    let error = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .filters()
            .get_filter(id)
            .send()
            .await
            .err()
    } else {
        jira::cloud::CloudClient::new(client)
            .filters()
            .get_filter(id)
            .send()
            .await
            .err()
    };
    matches!(error.and_then(|e| e.status()), Some(403 | 404))
}

#[cfg(feature = "tui")]
async fn validate(p: &Profile, query: String) -> Result<jira_rs_cli_tui::Validation> {
    use jira::cloud::{CloudClient, JqlQueriesToParse, ParseJqlQueriesRequestValidation};
    use jira_rs_cli_tui::Validation;
    let client = p.client(&p.deployment)?;
    let warnings = if p.deployment == "dc" {
        let result = jira::server::ServerClient::new(client)
            .issue_search()
            .search_issues()
            .jql(query)
            .validate_query(true)
            .max_results(0)
            .fields(["key"])
            .send()
            .await;
        match result {
            Ok(page)
                if page.total.is_some()
                    || page.issues.is_some()
                    || page.warning_messages.is_some() =>
            {
                page.warning_messages
            }
            Err(error) if error.status() == Some(400) => {
                let messages = error.error_messages();
                if messages.is_empty() {
                    return Ok(Validation::Failed);
                }
                return Ok(Validation::Invalid(messages.join(" ")));
            }
            _ => return Ok(Validation::Failed),
        }
    } else {
        let response = CloudClient::new(client)
            .jql()
            .parse_jql_queries(
                ParseJqlQueriesRequestValidation::Strict,
                JqlQueriesToParse {
                    queries: vec![query.clone()],
                },
            )
            .send()
            .await?;
        let [parsed] = response.queries.as_slice() else {
            return Ok(Validation::Failed);
        };
        if parsed.query != query {
            return Ok(Validation::Failed);
        }
        if let Some(errors) = &parsed.errors
            && !errors.is_empty()
        {
            return Ok(Validation::Invalid(errors.join(" ")));
        }
        if parsed.structure.is_none() {
            return Ok(Validation::Failed);
        }
        parsed.warnings.clone()
    };
    Ok(match warnings {
        Some(messages) if !messages.is_empty() => Validation::Warning(messages.join(" ")),
        _ => Validation::Valid,
    })
}

#[cfg(feature = "tui")]
fn visual_filters(query: &str) -> Option<super::Filters> {
    use jira::jql::parser::{Kind, parse};
    let tree = parse(query);
    if !tree.diagnostics().is_empty() {
        return None;
    }
    let mut pending = vec![tree.root()];
    let mut fields = super::Filters::default();
    while let Some(node) = pending.pop() {
        match node.kind {
            Kind::Query | Kind::And | Kind::Group => pending.extend(&node.children),
            Kind::Comparison => {
                let [name, op, value] = node.children.as_slice() else {
                    return None;
                };
                let name = query[name.span.clone()].to_ascii_lowercase();
                let op = &query[op.span.clone()];
                let raw = &query[value.span.clone()];
                if name == "resolution"
                    && op.eq_ignore_ascii_case("IS")
                    && raw.eq_ignore_ascii_case("EMPTY")
                {
                    fields.unresolved = true;
                    continue;
                }
                let slot = match name.as_str() {
                    "project" => &mut fields.project,
                    "issuetype" => &mut fields.kind,
                    "status" => &mut fields.status,
                    "assignee" => &mut fields.assignee,
                    "priority" => &mut fields.priority,
                    "labels" => &mut fields.label,
                    _ => return None,
                };
                if slot.is_some() {
                    return None;
                }
                if op == "=" && name == "assignee" && raw.eq_ignore_ascii_case("currentUser()") {
                    *slot = Some("@me".into());
                    continue;
                }
                let values = if op == "=" {
                    std::slice::from_ref(value)
                } else if op.eq_ignore_ascii_case("IN")
                    && value.kind == Kind::List
                    && value.children.len() > 1
                {
                    value.children.as_slice()
                } else {
                    return None;
                };
                let mut items = Vec::new();
                for node in values {
                    let raw = &query[node.span.clone()];
                    if node.kind != Kind::Literal
                        || raw.starts_with('\'')
                        || raw.eq_ignore_ascii_case("empty")
                        || raw.eq_ignore_ascii_case("null")
                    {
                        return None;
                    }
                    let item = if raw.starts_with('"') {
                        serde_json::from_str::<String>(raw).ok()?
                    } else {
                        raw.to_owned()
                    };
                    if item.contains(',') || item.is_empty() || item == "@me" || item.trim() != item
                    {
                        return None;
                    }
                    items.push(item);
                }
                *slot = Some(items.join(","));
            }
            _ => return None,
        }
    }
    (fields != super::Filters::default()).then_some(fields)
}

#[cfg(all(test, feature = "tui"))]
#[test]
fn restores_only_representable_lists() {
    let filters = visual_filters(r#"status IN ("In Review", Open)"#).unwrap();
    assert_eq!(filters.status.as_deref(), Some("In Review,Open"));
    for query in [
        r#"labels IN ("A, B", C)"#,
        "status NOT IN (Open, Closed)",
        "assignee IN (currentUser(), Bob)",
    ] {
        assert!(visual_filters(query).is_none());
    }
}
