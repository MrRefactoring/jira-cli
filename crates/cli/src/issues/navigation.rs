use super::{Cli, Filters, Profile, Result};
use jira::futures_util::TryStreamExt;
use jira_rs_cli_tui::{Entry, Section, Target};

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

pub(super) async fn load(cli: &Cli, p: &Profile, section: Section) -> Result<Vec<Entry>> {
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
        Section::Filters if dc => items.push(Entry("Open by ID…".into(), Target::EnterId)),
        Section::Filters => {
            let client = jira::cloud::CloudClient::new(p.client(&p.deployment)?);
            let mut stream = client.filters().get_filters_paginated().stream();
            while let Some(f) = stream.try_next().await? {
                items.extend(filter(f.name, f.id));
            }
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
            let mut stream = client.projects().search_projects().stream();
            while let Some(p) = stream.try_next().await? {
                items.extend(project(p.key, p.name));
            }
        }
        Section::Boards if dc => {
            let client = jira::server::ServerClient::new(p.client(&p.deployment)?);
            let mut stream = client.board().get_all_boards().stream();
            while let Some(b) = stream.try_next().await? {
                items.extend(board(b.id, b.name));
            }
        }
        Section::Boards => {
            let client = jira::agile::AgileClient::new(p.client(&p.deployment)?);
            let mut stream = client.board().get_all_boards().stream();
            while let Some(b) = stream.try_next().await? {
                items.extend(board(b.id, b.name));
            }
        }
    }
    Ok(items)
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
