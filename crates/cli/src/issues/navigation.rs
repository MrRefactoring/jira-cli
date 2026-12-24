use super::{Cli, Filters, Profile, Result};
use jira_rs_cli_tui::{Entry, NavPage, NavRequest, Section, Target};

const PAGE_SIZE: i64 = 50;

fn filter(name: String, id: Option<String>) -> Option<Entry> {
    let id = id?;
    Some(Entry(format!("{id} {name}"), Target::Filter(id)))
}

fn project(key: Option<String>, name: Option<String>) -> Option<Entry> {
    let key = key?;
    Some(Entry(
        format!("{key} {}", name.unwrap_or_default()),
        Target::Project(key),
    ))
}

fn board(id: Option<i64>, name: Option<String>) -> Option<Entry> {
    let id = id?;
    Some(Entry(
        format!("{id} {}", name.unwrap_or_default()),
        Target::Board(id),
    ))
}

fn next_offset(start: i64, size: usize, last: bool, total: Option<i64>) -> Option<i64> {
    let next = start.checked_add(size.try_into().ok()?)?;
    (size > 0 && !last && total.is_none_or(|n| next < n)).then_some(next)
}

pub(super) async fn load(cli: &Cli, p: &Profile, request: NavRequest) -> Result<NavPage> {
    let NavRequest {
        section,
        offset,
        query,
    } = request;
    let mut next = None;
    let mut local = true;
    let dc = p.deployment == "dc";
    let mut items = Vec::new();
    match section {
        Section::Mine => {
            items.push(Entry("Assigned to me".into(), Target::Mine(false)));
            items.push(Entry("Unresolved".into(), Target::Mine(true)));
        }
        Section::Queries => items.extend(
            cli.project
                .issue
                .queries
                .keys()
                .map(|name| Entry(name.clone(), Target::Query(name.clone()))),
        ),
        Section::Filters if dc => {
            local = false;
            if query.is_empty() {
                items.push(Entry("Open by ID…".into(), Target::EnterId));
            } else if query.parse::<i64>().is_ok_and(|n| n > 0) {
                items.push(Entry(
                    format!("Filter {query}"),
                    Target::Filter(query.clone()),
                ));
            }
        }
        Section::Filters => {
            let client = jira::cloud::CloudClient::new(p.client(&p.deployment)?);
            local = false;
            let mut req = client
                .filters()
                .get_filters_paginated()
                .start_at(offset)
                .max_results(PAGE_SIZE);
            if !query.is_empty() {
                req = req.filter_name(&query).is_substring_match(true);
            }
            let page = req.send().await?;
            next = next_offset(
                page.start_at,
                page.values.len(),
                page.is_last,
                Some(page.total),
            );
            items.extend(page.values.into_iter().filter_map(|f| filter(f.name, f.id)));
        }
        Section::Favorites if dc => {
            let client = jira::server::ServerClient::new(p.client(&p.deployment)?);
            items.extend(
                client
                    .filters()
                    .get_favourite_filters()
                    .send()
                    .await?
                    .into_iter()
                    .filter_map(|f| filter(f.name?, f.id)),
            );
        }
        Section::Favorites => {
            let client = jira::cloud::CloudClient::new(p.client(&p.deployment)?);
            items.extend(
                client
                    .filters()
                    .get_favourite_filters()
                    .send()
                    .await?
                    .into_iter()
                    .filter_map(|f| filter(f.name, f.id)),
            );
        }
        Section::Projects if dc => {
            let client = jira::server::ServerClient::new(p.client(&p.deployment)?);
            if !query.is_empty() {
                let matches = client
                    .projects()
                    .get_projects_picker()
                    .query(&query)
                    .max_results(100)
                    .send()
                    .await?;
                let projects = matches.projects.unwrap_or_default();
                if matches.total.is_none_or(|n| n <= projects.len() as i64) {
                    items.extend(projects.into_iter().filter_map(|p| project(p.key, p.name)));
                    return Ok(NavPage { items, next: None });
                }
            }
            items.extend(
                client
                    .projects()
                    .search_projects()
                    .send()
                    .await?
                    .into_iter()
                    .filter_map(|p| project(p.key, p.name)),
            );
        }
        Section::Projects => {
            let client = jira::cloud::CloudClient::new(p.client(&p.deployment)?);
            local = false;
            let mut req = client
                .projects()
                .search_projects()
                .start_at(offset)
                .max_results(PAGE_SIZE);
            if !query.is_empty() {
                req = req.query(&query);
            }
            let page = req.send().await?;
            next = next_offset(
                page.start_at,
                page.values.len(),
                page.is_last,
                Some(page.total),
            );
            items.extend(
                page.values
                    .into_iter()
                    .filter_map(|p| project(p.key, p.name)),
            );
        }
        Section::Boards if dc => {
            let client = jira::server::ServerClient::new(p.client(&p.deployment)?);
            local = false;
            let mut req = client
                .board()
                .get_all_boards()
                .start_at(offset)
                .max_results(PAGE_SIZE);
            if !query.is_empty() {
                req = req.name(&query);
            }
            let page = req.send().await?;
            next = next_offset(page.start_at, page.values.len(), page.is_last, page.total);
            items.extend(page.values.into_iter().filter_map(|b| board(b.id, b.name)));
        }
        Section::Boards => {
            let client = jira::agile::AgileClient::new(p.client(&p.deployment)?);
            local = false;
            let mut req = client
                .board()
                .get_all_boards()
                .start_at(offset)
                .max_results(PAGE_SIZE);
            if !query.is_empty() {
                req = req.name(&query);
            }
            let page = req.send().await?;
            next = next_offset(
                page.start_at,
                page.values.len(),
                page.is_last,
                Some(page.total),
            );
            items.extend(page.values.into_iter().filter_map(|b| board(b.id, b.name)));
        }
    }
    if local && !query.is_empty() {
        let needle = query.to_lowercase();
        items.retain(|entry| entry.0.to_lowercase().contains(&needle));
    }
    Ok(NavPage {
        items,
        next: next.filter(|&n| n > offset),
    })
}

pub(super) async fn resolve(cli: &Cli, p: &Profile, target: Target) -> Result<(Filters, String)> {
    let mut filters = Filters::default();
    match target {
        Target::Mine(unresolved) => {
            filters.assignee = Some("@me".into());
            filters.unresolved = unresolved;
        }
        Target::Query(name) => filters.query = Some(name),
        Target::Filter(id) => filters.filter = Some(id),
        Target::Project(key) => filters.project = Some(key),
        Target::Board(id) => {
            let client = p.client(&p.deployment)?;
            let id = if p.deployment == "dc" {
                jira::server::ServerClient::new(client)
                    .board()
                    .get_configuration(id)
                    .send()
                    .await?
                    .filter
                    .and_then(|f| f.id)
            } else {
                jira::agile::AgileClient::new(client)
                    .board()
                    .get_configuration(id)
                    .send()
                    .await?
                    .filter
                    .and_then(|f| f.id)
            }
            .ok_or("Board has no accessible filter")?;
            filters.filter = Some(id);
        }
        Target::EnterId => return Err("Missing filter ID".into()),
    }
    let source = filters.source(cli, p, true).await?;
    let jql = filters.query(None, source.as_ref())?;
    Ok((filters, jql))
}
