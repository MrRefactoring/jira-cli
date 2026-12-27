mod credentials;
pub mod drafts;
pub mod plans;
pub mod project;
pub mod screen;
use jira::{Auth, Client};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, fs, path::PathBuf};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug)]
pub struct Failure(pub u8, pub &'static str, pub String);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.2)
    }
}
impl std::error::Error for Failure {}
impl Failure {
    pub fn config(msg: impl Into<String>) -> Self {
        Self(12, "CONFIGURATION", msg.into())
    }
    pub fn http(status: u16) -> Self {
        let (code, name) = match status {
            401 => (3, "AUTHENTICATION"),
            403 => (4, "FORBIDDEN"),
            404 => (5, "NOT_FOUND"),
            409 => (6, "CONFLICT"),
            429 => (8, "RATE_LIMIT"),
            500..=599 => (15, "SERVER"),
            _ => (7, "VALIDATION"),
        };
        Self(code, name, format!("Jira request failed ({name})"))
    }
    pub fn classify(e: &(dyn std::error::Error + 'static)) -> Self {
        if let Some(err) = e.downcast_ref::<Self>() {
            return Self(err.0, err.1, err.2.clone());
        }
        if let Some(err) = e.downcast_ref::<jira::Error>() {
            if err.is_network() {
                return Self(9, "NETWORK", "Jira request failed (NETWORK)".into());
            }
            if err.is_config() {
                return Self::config("Jira request failed (CONFIGURATION)");
            }
            return Self::http(err.status().unwrap_or_default());
        }
        Self(2, "INVALID_ARGUMENTS", e.to_string())
    }
    pub fn json(&self) -> Value {
        json!({"error":{"exitCode":self.0,"code":self.1,"message":self.2}})
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tui {
    pub autosave: Option<bool>,
    pub refresh_seconds: Option<u32>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub tui: Option<Tui>,
    pub active_profile: String,
    pub profiles: BTreeMap<String, Profile>,
    pub aliases: BTreeMap<String, String>,
    pub fields: project::Fields,
    pub issue: project::Issue,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub host: String,
    #[serde(rename = "type")]
    pub deployment: String,
    pub email: Option<String>,
    pub default_project: Option<String>,
    pub read_only: bool,
    pub use_keyring: bool,
    #[serde(skip)]
    pub profile: Option<String>,
}
fn var(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.is_empty())
}
pub fn config_path() -> Result<PathBuf> {
    let root = var("JIRA_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("org", "MrRefactoring", "jira")
                .map(|d| d.config_dir().to_owned())
        })
        .ok_or_else(|| Failure::config("Set JIRA_CONFIG_DIR"))?;
    Ok(root.join("config.toml"))
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path()?;
        match fs::read_to_string(path) {
            Ok(s) => Ok(toml::from_str(&s).map_err(|_| Failure::config("Invalid config.toml"))?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(Failure::config(e.to_string()).into()),
        }
    }
    pub fn save(&self) -> Result<()> {
        let path = config_path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        use std::io::Write;
        let mut f = fs::File::create_new(&temp)?;
        f.write_all(toml::to_string(self)?.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(temp, path)?;
        Ok(())
    }
    pub fn resolve(&self, name: Option<&str>) -> Result<Profile> {
        let explicit = name.map(str::to_owned).or_else(|| var("JIRA_PROFILE"));
        let key = explicit.as_ref().unwrap_or(&self.active_profile);
        let mut p = if key.is_empty() {
            Profile::default()
        } else {
            self.profiles
                .get(key)
                .ok_or_else(|| Failure::config("Unknown profile"))?
                .clone()
        };
        if !key.is_empty() {
            p.profile = Some(key.clone());
        }
        if explicit.is_none()
            && let Some(host) = var("JIRA_HOST")
        {
            p = Profile {
                host,
                read_only: p.read_only,
                ..Default::default()
            };
        }
        if p.deployment.is_empty() {
            p.deployment = var("JIRA_TYPE").unwrap_or("cloud".into())
        }
        if p.email.is_none() {
            p.email = var("JIRA_EMAIL")
        }
        p.validate()?;
        Ok(p)
    }
}
impl Profile {
    pub fn validate(&self) -> Result<()> {
        let url = url::Url::parse(&self.host)
            .map_err(|_| Failure::config("Set JIRA_HOST or run jira init --host <url>"))?;
        if !matches!(self.deployment.as_str(), "cloud" | "dc") {
            return Err(Failure::config("Use cloud or dc").into());
        }
        if url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        {
            return Err(Failure::config(
                "Use HTTPS without embedded credentials, query or fragment",
            )
            .into());
        }
        Ok(())
    }
    fn endpoint(&self, surface: &str) -> Result<(String, Option<Auth>)> {
        self.validate()?;
        let dc = matches!(
            surface,
            "server" | "serviceDeskServer" | "assetsServer" | "dc"
        );
        if dc != (self.deployment == "dc") {
            return Err(Failure(
                14,
                "UNSUPPORTED",
                "Profile deployment does not match the API".into(),
            )
            .into());
        }
        let mut host = self.host.clone();
        let external = matches!(surface, "admin" | "userManagement" | "userProvisioning");
        if !external
            && !self.use_keyring
            && let Some(host) = var("JIRA_HOST")
            && self.host.trim_end_matches('/') != host.trim_end_matches('/')
        {
            return Err(Failure::config("JIRA_HOST differs from the selected profile. Unset the conflicting environment before connecting.").into());
        }
        let auth = match surface {
            "admin" | "userManagement" | "userProvisioning" => {
                host = "https://api.atlassian.com".to_owned();
                let key = if surface == "userProvisioning" {
                    "JIRA_PROVISIONING_API_KEY"
                } else {
                    "JIRA_ADMIN_API_KEY"
                };
                Some(Auth::bearer(
                    var(key).ok_or_else(|| Failure::config(format!("Set {key}")))?,
                ))
            }
            _ if dc && self.use_keyring => Some(self.saved_auth()?),
            _ if dc => var("JIRA_PAT").map(Auth::bearer).or_else(|| {
                var("JIRA_USERNAME")
                    .zip(var("JIRA_PASSWORD"))
                    .map(|(u, p)| Auth::password(u, p))
            }),
            _ => {
                if surface == "assets" {
                    let id = var("JIRA_WORKSPACE_ID")
                        .ok_or_else(|| Failure::config("Set JIRA_WORKSPACE_ID"))?;
                    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        return Err(Failure::config("Invalid workspace ID").into());
                    }
                    host = format!("https://api.atlassian.com/jsm/assets/workspace/{id}/v1");
                }
                if self.use_keyring {
                    Some(self.saved_auth()?)
                } else {
                    var("JIRA_API_TOKEN")
                        .map(|t| self.token_auth(t))
                        .transpose()?
                }
            }
        };
        Ok((host, auth))
    }
    pub fn client(&self, surface: &str) -> Result<Client> {
        let (host, auth) = self.endpoint(surface)?;
        Self::transport(&host, auth)
    }
    pub fn http_request(
        &self,
        method: jira::reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<jira::reqwest::RequestBuilder> {
        let (host, auth) = self.endpoint(&self.deployment)?;
        let mut url = relative_url(&host, path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let req = transport_http()?.request(method, url);
        Ok(match auth {
            None => req,
            Some(Auth::Basic { username, password }) => req.basic_auth(username, Some(password)),
            Some(Auth::Bearer { token }) => req.bearer_auth(token),
            _ => return Err(Failure::config("Unsupported authentication method").into()),
        })
    }
    pub fn transport(host: &str, auth: Option<Auth>) -> Result<Client> {
        let http = transport_http()?;
        let mut c = Client::builder()
            .host(host)
            .http_client(http)
            .timeout(std::time::Duration::from_secs(30));
        if let Some(auth) = auth {
            c = c.auth(auth)
        }
        Ok(c.build()?)
    }
}

fn transport_http() -> Result<jira::reqwest::Client> {
    Ok(jira::reqwest::Client::builder()
        .redirect(jira::reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()?)
}

pub fn relative_url(host: &str, path: &str) -> Result<url::Url> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains(['#', '\\'])
        || path.chars().any(char::is_control)
    {
        return Err("Expected a relative Jira API path beginning with /".into());
    }
    let base = url::Url::parse(host)?;
    let prefix = base.path().trim_end_matches('/');
    let target = url::Url::parse(&format!("{}{path}", host.trim_end_matches('/')))?;
    if target.origin() != base.origin() || !target.path().starts_with(&format!("{prefix}/")) {
        return Err("Path is outside the configured Jira site".into());
    }
    Ok(target)
}

pub fn guard(read_only: bool, method: &str, yes: bool, dry_run: bool) -> Result<()> {
    if method != "GET" && !dry_run {
        if read_only {
            return Err(Failure(4, "READ_ONLY", "This profile only allows reads".into()).into());
        }
        if !yes {
            return Err(Failure(
                13,
                "CONFIRMATION_REQUIRED",
                "Review --dry-run, then pass --yes to confirm".into(),
            )
            .into());
        }
    }
    Ok(())
}
pub mod fields;
