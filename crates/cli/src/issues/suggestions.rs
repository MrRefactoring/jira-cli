use super::{Profile, Result};
use jira_rs_cli_tui::{Catalog, Lookup, Response, Suggestion};

pub(super) async fn lookup(profile: &Profile, request: Lookup) -> Result<Response> {
    let client = profile.client(&profile.deployment)?;
    let dc = profile.deployment == "dc";
    Ok(match request {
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
