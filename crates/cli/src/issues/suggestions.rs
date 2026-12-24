use super::{Profile, Result};
use jira_rs_cli_tui::{Catalog, Lookup, Response, Suggestion};

pub(super) async fn lookup(profile: &Profile, request: Lookup) -> Result<Response> {
    let client = profile.client(&profile.deployment)?;
    let dc = profile.deployment == "dc";
    Ok(match request {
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
