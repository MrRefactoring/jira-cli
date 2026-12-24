use super::{Cli, Filters, Profile, Result, Search, fields, normalize};
use jira::futures_util::{StreamExt, TryStreamExt};
use jira_rs_cli_tui::{Board, BoardRequest, BoardTab, SPRINT_GROUPS, View};
use std::collections::HashMap;

pub(super) async fn load(
    cli: &Cli,
    p: &Profile,
    search: &Search,
    selected: &fields::Selected,
    mut request: BoardRequest,
) -> Result<(Filters, View)> {
    let id = request.id;
    let client = p.client(&p.deployment)?;
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::agile::AgileClient::new(client);
    let dc = p.deployment == "dc";
    let config = if dc {
        server.board().get_configuration(id).send_raw().await?
    } else {
        cloud.board().get_configuration(id).send_raw().await?
    };
    let filter = config["filter"]["id"]
        .as_str()
        .ok_or("Board has no accessible filter")?;
    let mut filters = Filters {
        board: Some(id),
        filter: Some(filter.into()),
        ..Default::default()
    };
    let mut query = filters
        .source(cli, p, true)
        .await?
        .ok_or("Missing board filter")?;
    let name = config["name"].as_str().unwrap_or("Board");
    let mut sprints = Vec::new();
    let mut sprint = None;
    let mut combined = None;
    let scrum = config["type"].as_str() == Some("scrum");
    let mut tab = request.tab.unwrap_or(BoardTab::Board);
    let title = if tab == BoardTab::Sprints {
        if !scrum {
            return Err("Sprints require a Scrum board".into());
        }
        format!("{name} · Sprints")
    } else if tab == BoardTab::Backlog {
        format!("{name} · Backlog")
    } else if let Some(sid) = request.sprint_issues {
        sprint = Some(sid);
        query.push_str(&format!(" AND sprint = {sid}"));
        format!("{name} · Sprint #{sid}")
    } else if scrum {
        let active = if dc {
            server
                .board()
                .get_all_sprints(id)
                .state(jira::server::GetAllSprintsRequestState::Active)
                .stream()
                .map_ok(|s| (s.id, s.name))
                .try_collect::<Vec<_>>()
                .await?
        } else {
            cloud
                .board()
                .get_all_sprints(id)
                .state(jira::agile::GetAllSprintsRequestState::Active)
                .stream()
                .map_ok(|s| (s.id, s.name))
                .try_collect::<Vec<_>>()
                .await?
        };
        for (sid, _) in &active {
            sprints.push(sid.ok_or("Active sprint has no ID")?);
        }
        let selected_index = if active.len() == 1 {
            Some(0)
        } else {
            sprints.iter().position(|&sid| Some(sid) == request.sprint)
        };
        request.sprint = selected_index
            .filter(|_| active.len() > 1)
            .map(|i| sprints[i]);
        if active.is_empty() && request.tab.is_none() {
            tab = BoardTab::Backlog;
            format!("{name} · Backlog · No active sprint")
        } else if active.is_empty() {
            format!("{name} · No active sprint")
        } else if let Some(i) = selected_index {
            let sid = sprints[i];
            sprint = Some(sid);
            query.push_str(&format!(" AND sprint = {sid}"));
            let label = active[i].1.as_deref().unwrap_or("Unnamed");
            format!("{name} · Active sprint · {label} (#{sid})")
        } else {
            let ids = sprints
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let clause = format!("sprint in ({ids})");
            query.push_str(" AND ");
            query.push_str(&clause);
            combined = Some(clause);
            format!("{name} · All active sprints ({})", sprints.len())
        }
    } else {
        format!("{name} · Kanban")
    };
    let mut columns = Vec::new();
    let mut statuses = HashMap::new();
    if tab.issues()
        && let Some(configured) = config["columnConfig"]["columns"].as_array()
    {
        for column in configured {
            let index = columns.len();
            columns.push(column["name"].as_str().unwrap_or("Unnamed").to_string());
            if let Some(values) = column["statuses"].as_array() {
                for status in values {
                    if let Some(key) = status["id"].as_str() {
                        statuses.insert(key.to_owned(), index);
                    }
                }
            }
        }
    }
    let mut board = Board {
        rank_field: config["ranking"]["rankCustomFieldId"]
            .as_i64()
            .filter(|id| *id > 0),
        request,
        tab,
        scrum,
        title,
        sprints,
        columns,
        status_columns: statuses,
        card_statuses: HashMap::new(),
        positions: HashMap::new(),
    };
    let mut rows = Vec::new();

    let (offset, limit) = search.window.bounds(100)?;
    let size = i64::from(
        search
            .window
            .page_size
            .map_or(limit.min(100) as u32, |v| v.get()),
    );
    if tab == BoardTab::Sprints {
        let start = offset.try_into()?;
        for (i, group) in SPRINT_GROUPS.iter().enumerate() {
            if !request.expanded[i] {
                continue;
            }
            let state = group.to_ascii_lowercase();
            for mut row in sprint_rows(p, id, &state, start, size, limit).await? {
                let sid = row["id"].as_i64().ok_or("Sprint has no ID")?;
                row["key"] = format!("#{sid}").into();
                row["summary"] = row["name"].take();
                row["status"] = if row["state"].is_null() {
                    state.clone().into()
                } else {
                    row["state"].take()
                };
                rows.push(row);
            }
        }
        return Ok((
            filters,
            View {
                project: None,
                query,
                rows,
                board: Some(board),
            },
        ));
    }
    let mut wire = selected.wire.clone();
    for field in ["summary", "status"] {
        if !wire.iter().any(|f| f == field || f == "*all") {
            wire.push(field.into());
        }
    }
    let mut stream = if dc {
        let issues = match sprint {
            Some(sid) => server
                .board()
                .get_board_issues_for_sprint(id, sid)
                .fields(wire)
                .max_results(size)
                .start_at(offset.try_into()?)
                .stream(),
            None if tab == BoardTab::Backlog => server
                .board()
                .get_issues_for_backlog(id)
                .fields(wire)
                .max_results(size)
                .start_at(offset.try_into()?)
                .stream(),
            None => {
                let request = server
                    .board()
                    .get_issues_for_board(id)
                    .fields(wire)
                    .max_results(size)
                    .start_at(offset.try_into()?);
                match combined {
                    Some(jql) => request.jql(jql),
                    None => request,
                }
                .stream()
            }
        };
        issues.map_ok(serde_json::to_value).boxed()
    } else {
        let issues = match sprint {
            Some(sid) => cloud
                .board()
                .get_board_issues_for_sprint(id, sid)
                .fields(wire)
                .max_results(size)
                .stream(),
            None if tab == BoardTab::Backlog => cloud
                .board()
                .get_issues_for_backlog(id)
                .fields(wire)
                .max_results(size)
                .stream(),
            None => {
                let request = cloud
                    .board()
                    .get_issues_for_board(id)
                    .fields(wire)
                    .max_results(size);
                match combined {
                    Some(jql) => request.jql(jql),
                    None => request,
                }
                .stream()
            }
        };
        issues.map_ok(serde_json::to_value).boxed()
    };
    let mut skipped = if dc { 0 } else { offset };
    let unmapped = board.columns.len();
    while rows.len() < limit {
        let Some(issue) = stream.try_next().await? else {
            break;
        };
        let issue = issue?;
        if skipped > 0 {
            skipped -= 1;
            continue;
        }
        if unmapped > 0 {
            let col = issue["fields"]["status"]["id"]
                .as_str()
                .and_then(|id| board.status_columns.get(id))
                .copied()
                .unwrap_or(unmapped);
            if col == board.columns.len() {
                board.columns.push("Unmapped".into());
            }
            if let Some(key) = issue["key"].as_str() {
                board.positions.insert(key.to_owned(), col);
                if let Some(status) = issue["fields"]["status"]["id"].as_str() {
                    board
                        .card_statuses
                        .insert(key.to_owned(), status.to_owned());
                }
            }
        }
        rows.push(normalize(issue, true, cli));
    }
    Ok((
        filters,
        View {
            project: None,
            query,
            rows,
            board: Some(board),
        },
    ))
}

pub(super) async fn rank(
    p: &Profile,
    change: jira_rs_cli_tui::RankChange,
) -> std::result::Result<(), &'static str> {
    jira_rs_cli_core::guard(p.read_only, "PUT", true, false).map_err(|_| "Read-only profile.")?;
    if change.issue == change.anchor
        || !super::valid_identifier(&change.issue)
        || !super::valid_identifier(&change.anchor)
    {
        return Err("Invalid issue keys.");
    }
    let client = p
        .client(&p.deployment)
        .map_err(|_| "Cannot open profile.")?;
    let (before, after) = if change.before {
        (Some(change.anchor), None)
    } else {
        (None, Some(change.anchor))
    };
    let result = if p.deployment == "dc" {
        jira::server::ServerClient::new(client)
            .issue()
            .rank_issues(jira::server::models::IssueRankRequest {
                issues: Some(vec![change.issue]),
                rank_before_issue: before,
                rank_after_issue: after,
                rank_custom_field_id: change.field,
            })
            .send_raw()
            .await
    } else {
        jira::agile::AgileClient::new(client)
            .issue()
            .rank_issues(jira::agile::models::IssueRankRequest {
                issues: Some(vec![change.issue]),
                rank_before_issue: before,
                rank_after_issue: after,
                rank_custom_field_id: change.field,
            })
            .send_raw()
            .await
    };
    match result {
        Ok(serde_json::Value::Null) => Ok(()),
        Ok(_) => Err("Partial rank result. Check Jira before retrying."),
        Err(e) if matches!(e.status(), Some(400 | 403 | 404 | 409 | 422)) => {
            Err("Jira rejected the rank change. Check board settings and permissions.")
        }
        Err(_) => Err("Rank outcome unknown. Check Jira before retrying."),
    }
}

pub(super) async fn sprint_rows(
    p: &Profile,
    id: i64,
    state: &str,
    start: i64,
    size: i64,
    limit: usize,
) -> Result<Vec<serde_json::Value>> {
    let client = p.client(&p.deployment)?;
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::agile::AgileClient::new(client);
    let dc = p.deployment == "dc";
    let mut rows = Vec::new();
    let stream = if dc {
        server
            .board()
            .get_all_sprints(id)
            .state(state)
            .start_at(start)
            .max_results(size)
            .stream()
            .map_ok(serde_json::to_value)
            .boxed()
    } else {
        cloud
            .board()
            .get_all_sprints(id)
            .state(state)
            .start_at(start)
            .max_results(size)
            .stream()
            .map_ok(serde_json::to_value)
            .boxed()
    };
    let mut page = stream.take(limit);
    while let Some(item) = page.try_next().await? {
        rows.push(item?);
    }
    Ok(rows)
}
