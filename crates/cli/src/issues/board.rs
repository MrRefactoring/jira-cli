use super::{Cli, Filters, Profile, Result, Search, fields, normalize};
use jira::futures_util::{StreamExt, TryStreamExt};
use jira_rs_cli_tui::{Board, View};
use std::collections::HashMap;

pub(super) async fn load(
    cli: &Cli,
    p: &Profile,
    search: &Search,
    selected: &fields::Selected,
    id: i64,
) -> Result<(Filters, View)> {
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
    let mut title = format!("{name} · Kanban");
    let mut sprint = None;
    let scrum = config["type"].as_str() == Some("scrum");
    if scrum {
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
        match active.as_slice() {
            [(Some(sid), label)] => {
                sprint = Some(*sid);
                title = format!(
                    "{name} · Active sprint · {}",
                    label.as_deref().unwrap_or("Unnamed")
                );
                query.push_str(&format!(" AND sprint = {sid}"));
            }
            [] => title = format!("{name} · No active sprint"),
            _ => return Err("Expected one active sprint".into()),
        }
    }
    let mut columns = Vec::new();
    let mut statuses = HashMap::new();
    if let Some(configured) = config["columnConfig"]["columns"].as_array() {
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
        id,
        title,
        columns,
        positions: HashMap::new(),
    };
    let mut rows = Vec::new();
    if !scrum || sprint.is_some() {
        let (offset, limit) = search.window.bounds(100)?;
        let size = i64::from(
            search
                .window
                .page_size
                .map_or(limit.min(100) as u32, |v| v.get()),
        );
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
                None => server
                    .board()
                    .get_issues_for_board(id)
                    .fields(wire)
                    .max_results(size)
                    .start_at(offset.try_into()?)
                    .stream(),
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
                None => cloud
                    .board()
                    .get_issues_for_board(id)
                    .fields(wire)
                    .max_results(size)
                    .stream(),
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
                    .and_then(|id| statuses.get(id))
                    .copied()
                    .unwrap_or(unmapped);
                if col == board.columns.len() {
                    board.columns.push("Unmapped".into());
                }
                if let Some(key) = issue["key"].as_str() {
                    board.positions.insert(key.to_owned(), col);
                }
            }
            rows.push(normalize(issue, true, cli));
        }
    }
    Ok((
        filters,
        View {
            query,
            rows,
            board: Some(board),
        },
    ))
}
