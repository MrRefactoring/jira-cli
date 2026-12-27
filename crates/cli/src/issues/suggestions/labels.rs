use super::{Profile, Response, Result};
use jira_rs_cli_core::fields::Cache;
use jira_rs_cli_tui::Entity;
use serde_json::{Value, json};
use std::{
    cell::{Cell, OnceCell},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Labels {
    scope: OnceCell<Option<String>>,
    next: Cell<Option<Instant>>,
}

impl Labels {
    pub fn identify<'a>(&self, p: &Profile, me: &'a Value) -> Option<&'a str> {
        let user = if p.deployment == "dc" {
            me["key"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| me["name"].as_str())
        } else {
            me["accountId"].as_str()
        }
        .filter(|v| !v.trim().is_empty());
        let _ = self
            .scope
            .set(user.map(|u| json!([p.host, p.deployment, p.profile, u]).to_string()));
        user
    }

    pub fn memory_only(&self) {
        let _ = self.scope.set(None);
    }

    pub async fn lookup(&self, p: &Profile, entity: Entity) -> Result<Response> {
        if self.scope.get().is_none() {
            match crate::auth::current_user(p).await {
                Ok(me) => {
                    self.identify(p, &me);
                }
                Err(_) => self.memory_only(),
            }
        }
        let (kind, id) = match &entity {
            Entity::User(user) => ("user", user.clone()),
            Entity::Sprint(n) => ("sprint", n.to_string()),
            Entity::Version(n) => ("version", n.to_string()),
        };
        let scope = self.scope.get().cloned().flatten();
        if let Some(key) = scope.clone() {
            let id = id.clone();
            if let Ok(Ok(Some(name))) =
                tokio::task::spawn_blocking(move || Cache::open()?.label(&key, kind, &id)).await
                && valid(&name)
            {
                return Ok(Response::Label(name));
            }
        }
        if let Some(next) = self.next.get() {
            tokio::time::sleep(next.saturating_duration_since(Instant::now())).await;
        }
        let client = p.client(&p.deployment)?;
        let dc = p.deployment == "dc";
        self.next
            .set(Some(Instant::now() + Duration::from_millis(350)));
        let response = match (&entity, dc) {
            (Entity::User(user), true) => {
                jira::server::ServerClient::new(client)
                    .users()
                    .get_user()
                    .username(user)
                    .send_raw()
                    .await
            }
            (Entity::User(user), false) => {
                jira::cloud::CloudClient::new(client)
                    .users()
                    .get_user(user)
                    .send_raw()
                    .await
            }
            (Entity::Sprint(n), true) => {
                jira::server::ServerClient::new(client)
                    .sprint()
                    .get_sprint(*n)
                    .send_raw()
                    .await
            }
            (Entity::Sprint(n), false) => {
                jira::agile::AgileClient::new(client)
                    .sprint()
                    .get_sprint(*n)
                    .send_raw()
                    .await
            }
            (Entity::Version(_), true) => {
                jira::server::ServerClient::new(client)
                    .project_versions()
                    .get_version(&id)
                    .send_raw()
                    .await
            }
            (Entity::Version(_), false) => {
                jira::cloud::CloudClient::new(client)
                    .project_versions()
                    .get_version(&id)
                    .send_raw()
                    .await
            }
        };
        let row = response.inspect_err(|error| {
            if error.status() == Some(429) || error.retry_after().is_some() {
                let wait = error
                    .retry_after()
                    .unwrap_or(Duration::from_secs(60))
                    .max(Duration::from_secs(1));
                let now = Instant::now();
                self.next.set(Some(
                    now.checked_add(wait)
                        .unwrap_or(now + Duration::from_secs(86400)),
                ));
            }
        })?;
        let name = match entity {
            Entity::User(_) if row[if dc { "name" } else { "accountId" }] == id => {
                row["displayName"].as_str()
            }
            Entity::Sprint(n) | Entity::Version(n) if row["id"] == n || row["id"] == id => {
                row["name"].as_str()
            }
            _ => None,
        }
        .filter(|v| valid(v) && *v != id)
        .ok_or("Missing Jira label")?
        .trim()
        .to_owned();
        if let Some(key) = scope {
            let value = name.clone();
            let _ = tokio::task::spawn_blocking(move || {
                Cache::open()?.save_label(&key, kind, &id, &value)
            })
            .await;
        }
        Ok(Response::Label(name))
    }
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}
