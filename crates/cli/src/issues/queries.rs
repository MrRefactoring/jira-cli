use super::{Cli, Filters, Profile, Result, prompts};
use jira::futures_util::TryStreamExt;
use serde_json::Value;
use std::collections::BTreeSet;

impl Filters {
    pub(super) async fn source(
        &mut self,
        cli: &Cli,
        p: &Profile,
        offline: bool,
    ) -> Result<Option<String>> {
        let issue = &cli.project.issue;
        if let Some(name) = &self.query {
            let query = issue
                .queries
                .get(name)
                .filter(|s| !name.trim().is_empty() && !s.trim().is_empty())
                .ok_or("Unknown or empty local query. Check [issue.queries]")?;
            return Ok(Some(query.clone()));
        }
        if let Some(filter) = &self.filter {
            let id = filter_id(cli, p, offline, filter.trim()).await?;
            self.filter = Some(id.to_string());
            return Ok(Some(format!("filter = {id}")));
        }
        Ok(None)
    }
}

fn parse_id(id: &str) -> Result<u64> {
    id.parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| "Expected a positive Jira filter ID".into())
}

async fn filter_id(cli: &Cli, p: &Profile, offline: bool, name: &str) -> Result<u64> {
    if name.bytes().all(|b| b.is_ascii_digit()) {
        return parse_id(name);
    }
    if offline {
        return Err("Filter names require an online Jira profile. Use --filter ID".into());
    }
    let client = p.client(&p.deployment)?;
    let mut ids = BTreeSet::new();
    let mut record = |id: Option<String>| -> Result<()> {
        ids.insert(parse_id(&id.ok_or("Missing Jira filter ID")?)?);
        Ok(())
    };
    if p.deployment == "dc" {
        let sdk = jira::server::ServerClient::new(client);
        for filter in sdk.filters().get_favourite_filters().send().await? {
            if filter.name.as_deref() == Some(name) {
                record(filter.id)?;
            }
        }
        if ids.is_empty() {
            return Err(
                "No matching favourite in Data Center. Use --filter ID for other filters".into(),
            );
        }
    } else {
        let sdk = jira::cloud::CloudClient::new(client);
        let mut filters = sdk
            .filters()
            .get_filters_paginated()
            .filter_name(name)
            .is_substring_match(true)
            .stream();
        while let Some(filter) = filters.try_next().await? {
            if filter.name == name {
                record(filter.id)?;
            }
        }
    }
    match ids.len() {
        0 => Err("No Jira filter with that exact name".into()),
        1 => Ok(*ids.first().unwrap()),
        _ if cli.interactive() => {
            let options: Vec<_> = ids
                .into_iter()
                .map(|id| Value::String(id.to_string()))
                .collect();
            parse_id(
                prompts::choose("Filter ID", &options, false)?[0]
                    .as_str()
                    .unwrap(),
            )
        }
        _ => {
            Err(format!("Multiple Jira filters match. Use --filter ID with one of {ids:?}").into())
        }
    }
}
