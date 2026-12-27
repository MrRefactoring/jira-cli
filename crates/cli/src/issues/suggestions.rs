mod labels;
use super::{Profile, Result};
use jira_rs_cli_tui::{Catalog, Lookup, Response, Source, Suggestion};
pub(super) use labels::Labels;
use serde_json::Value;

pub(super) async fn lookup(
    profile: &Profile,
    labels: &Labels,
    request: Lookup,
) -> Result<Response> {
    let dc = profile.deployment == "dc";
    let request = match request {
        Lookup::Choices(Source::Sprints(None), prefix) => Lookup::Values(jira_rs_cli_tui::Values {
            field: "sprint".into(),
            predicate: None,
            prefix,
        }),
        other => other,
    };
    if let Lookup::Label(entity) = request {
        return labels.lookup(profile, entity).await;
    }
    let client = profile.client(&profile.deployment)?;
    Ok(match request {
        Lookup::Label(_) => unreachable!(),
        Lookup::Filters {
            favorites,
            query,
            offset,
        } => crate::filters::search(client, dc, favorites, query, offset).await?,
        Lookup::Choices(source, query) => Response::Values(choices(profile, source, query).await?),
        Lookup::Assignees { key, query } => {
            if profile.read_only || !super::valid_identifier(&key) {
                return Err("Cannot search assignees".into());
            }
            let users: Vec<_> = if dc {
                jira::server::ServerClient::new(client)
                    .user_search()
                    .find_assignable_users()
                    .issue_key(key)
                    .username(query)
                    .max_results(20)
                    .send()
                    .await?
                    .into_iter()
                    .filter(|u| u.deleted != Some(true))
                    .map(|u| (u.name, u.display_name, u.active))
                    .collect()
            } else {
                jira::cloud::CloudClient::new(client)
                    .user_search()
                    .find_assignable_users()
                    .issue_key(key)
                    .query(query)
                    .max_results(20)
                    .send()
                    .await?
                    .into_iter()
                    .map(|u| (u.account_id, u.display_name, u.active))
                    .collect()
            };
            let mut seen = std::collections::HashSet::new();
            Response::Values(
                users
                    .into_iter()
                    .filter_map(|(id, name, active)| {
                        let id = id?;
                        if active == Some(false)
                            || id.trim().is_empty()
                            || id.chars().any(char::is_control)
                            || !seen.insert(id.clone())
                        {
                            return None;
                        }
                        Some(Suggestion::new(id, name))
                    })
                    .collect(),
            )
        }
        Lookup::FieldContext(project, kind) => {
            let (_, fields) = super::schema::create(profile, &project, &kind).await?;
            Response::FieldContext(
                fields
                    .as_object()
                    .ok_or("Missing field context")?
                    .keys()
                    .cloned()
                    .collect(),
            )
        }
        Lookup::Fields => {
            Response::Fields(jira_rs_cli_core::fields::list(profile, false, true, None).await?)
        }
        Lookup::Catalog if dc => {
            let data = jira::server::ServerClient::new(client)
                .jql()
                .get_auto_complete()
                .send()
                .await?;
            Response::Catalog(Catalog {
                fields: data
                    .visible_field_names
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| (Suggestion::new(f.value, f.display_name), f.operators))
                    .collect(),
                functions: data
                    .visible_function_names
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| Suggestion::new(f.value, f.display_name))
                    .collect(),
            })
        }
        Lookup::Catalog => {
            let data = jira::cloud::CloudClient::new(client)
                .jql()
                .get_auto_complete()
                .send()
                .await?;
            Response::Catalog(Catalog {
                fields: data
                    .visible_field_names
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|f| {
                        Some((
                            Suggestion::new(f.value.or(f.cfid)?, f.display_name),
                            f.operators.unwrap_or_default(),
                        ))
                    })
                    .collect(),
                functions: data
                    .visible_function_names
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|f| Some(Suggestion::new(f.value?, f.display_name)))
                    .collect(),
            })
        }
        Lookup::Values(key) if dc => {
            let server = jira::server::ServerClient::new(client);
            let request = server
                .jql()
                .get_field_auto_complete_for_query_string()
                .field_name(key.field);
            let request = match key.predicate {
                Some(name) => request.predicate_name(name).predicate_value(key.prefix),
                None => request.field_value(key.prefix),
            };
            Response::Values(
                request
                    .send()
                    .await?
                    .results
                    .unwrap_or_default()
                    .into_iter()
                    .map(|v| Suggestion::new(v.value, v.display_name))
                    .collect(),
            )
        }
        Lookup::Values(key) => {
            let cloud = jira::cloud::CloudClient::new(client);
            let request = cloud
                .jql()
                .get_field_auto_complete_for_query_string()
                .field_name(key.field);
            let request = match key.predicate {
                Some(name) => request.predicate_name(name).predicate_value(key.prefix),
                None => request.field_value(key.prefix),
            };
            Response::Values(
                request
                    .send()
                    .await?
                    .results
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|v| Some(Suggestion::new(v.value?, v.display_name)))
                    .collect(),
            )
        }
    })
}

async fn choices(p: &Profile, source: Source, q: String) -> Result<Vec<Suggestion>> {
    let client = p.client(&p.deployment)?;
    let dc = p.deployment == "dc";
    let server = jira::server::ServerClient::new(client.clone());
    let cloud = jira::cloud::CloudClient::new(client);
    let mut key = "id";
    let rows = match source {
        Source::Projects | Source::ProjectIds => {
            if matches!(source, Source::Projects) {
                key = "key";
            }
            if dc {
                if q.is_empty() {
                    server.projects().search_projects().send_raw().await?
                } else {
                    server
                        .projects()
                        .get_projects_picker()
                        .query(q)
                        .max_results(100)
                        .send_raw()
                        .await?["projects"]
                        .take()
                }
            } else {
                let mut req = cloud
                    .projects()
                    .search_projects()
                    .start_at(0)
                    .max_results(50);
                if !q.is_empty() {
                    req = req.query(q)
                }
                req.send_raw().await?["values"].take()
            }
        }
        Source::Types(project) => {
            if !super::valid_identifier(&project) {
                return Err("Invalid project".into());
            }
            Value::Array(super::metadata::create(p, &project, None).await?)
        }
        Source::Users | Source::Assignees(_) => {
            key = if dc { "name" } else { "accountId" };
            if let Source::Assignees(project) = source {
                if dc {
                    server
                        .user_search()
                        .find_assignable_users()
                        .project(project)
                        .username(q)
                        .max_results(20)
                        .send_raw()
                        .await?
                } else {
                    cloud
                        .user_search()
                        .find_assignable_users()
                        .project(project)
                        .query(q)
                        .max_results(20)
                        .send_raw()
                        .await?
                }
            } else if dc {
                server
                    .user_search()
                    .find_users()
                    .username(q)
                    .max_results(20)
                    .send_raw()
                    .await?
            } else {
                cloud
                    .user_search()
                    .find_users()
                    .query(q)
                    .max_results(20)
                    .send_raw()
                    .await?
            }
        }
        Source::Components(project) => {
            if dc {
                server
                    .project_components()
                    .get_project_components(project)
                    .send_raw()
                    .await?
            } else {
                cloud
                    .project_components()
                    .get_project_components(project)
                    .send_raw()
                    .await?
            }
        }
        Source::Versions(project) => {
            if dc {
                server
                    .project_versions()
                    .get_project_versions(project)
                    .send_raw()
                    .await?
            } else {
                cloud
                    .project_versions()
                    .get_project_versions(project)
                    .send_raw()
                    .await?
            }
        }
        Source::Priorities => {
            if dc {
                server
                    .issue_priorities()
                    .get_priorities()
                    .send_raw()
                    .await?
            } else {
                cloud
                    .issue_priorities()
                    .search_priorities()
                    .send_raw()
                    .await?["values"]
                    .take()
            }
        }
        Source::Sprints(Some(board)) => Value::Array(
            super::board::sprint_rows(p, board, "active,future", 0, 50, usize::MAX).await?,
        ),
        Source::Sprints(None) => unreachable!(),
    };
    let mut seen = std::collections::HashSet::new();
    Ok(rows
        .as_array()
        .ok_or("Missing choices")?
        .iter()
        .filter_map(|row| {
            let id = row[key]
                .as_str()
                .map(String::from)
                .or_else(|| row[key].as_i64().map(|v| v.to_string()))?;
            if row["active"] == false
                || row["deleted"] == true
                || id.trim().is_empty()
                || id.chars().any(char::is_control)
                || !seen.insert(id.clone())
            {
                return None;
            }
            Some(Suggestion::new(id, super::prompts::display(row).to_owned()))
        })
        .collect())
}
