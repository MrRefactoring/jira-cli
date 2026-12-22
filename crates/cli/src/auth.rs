use crate::{Cli, Config, Failure, Result, generated, resolve};
use clap::Subcommand;
use serde_json::{Value, json};
use std::io::IsTerminal;

#[derive(Subcommand)]
pub enum Action {
    List,
    Switch {
        name: String,
    },
    Status,
    #[command(about = "Verify a token and store it in the system credential store")]
    Login {
        #[arg(long)]
        with_token: bool,
    },
    #[command(about = "Remove the stored credential for a named profile")]
    Logout,
}
pub fn list() -> Result<Value> {
    let cfg = Config::load()?;
    Ok(json!({"active":cfg.active_profile,"profiles":cfg.profiles.keys().collect::<Vec<_>>()}))
}
pub async fn user_id(cli: &Cli, p: &crate::Profile) -> Result<String> {
    if cli.offline {
        return Err("Resolving @me requires a connection".into());
    }
    let dc = p.deployment == "dc";
    let me = p
        .client(&p.deployment)?
        .get(if dc {
            "/rest/api/2/myself"
        } else {
            "/rest/api/3/myself"
        })
        .send_raw()
        .await?;
    Ok(me[if dc { "name" } else { "accountId" }]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("Missing user identity")?
        .to_owned())
}

async fn identity(client: &jira::Client, deployment: &str) -> Result<Value> {
    let name = format!("{deployment} myself get-current-user");
    let me = client
        .send_raw(&generated::request(
            client,
            &name,
            generated::Args::default(),
        )?)
        .await?;
    if me
        .get("accountId")
        .or_else(|| me.get("name"))
        .or_else(|| me.get("key"))
        .and_then(Value::as_str)
        .is_none()
    {
        return Err(Failure(3, "AUTHENTICATION", "Unable to verify identity".into()).into());
    }
    Ok(me["displayName"].clone())
}
pub async fn status(cli: &Cli, doctor: bool) -> Result<Value> {
    let p = resolve(cli)?;
    let c = p.client(&p.deployment)?;
    let mut status = json!({"deployment":p.deployment,"readOnly":p.read_only});
    if doctor {
        let name = format!("{} server-info get", p.deployment);
        let info = c
            .send_raw(&generated::request(&c, &name, generated::Args::default())?)
            .await?;
        status["version"] = info["version"].clone();
    }
    status["user"] = identity(&c, &p.deployment).await?;
    Ok(status)
}

pub async fn run(cli: &Cli, action: &Action) -> Result<Value> {
    let mut cfg = Config::load()?;
    match action {
        Action::List => list(),
        Action::Status => status(cli, false).await,
        Action::Switch { name } => {
            cfg.resolve(Some(name))?;
            cfg.active_profile = name.clone();
            if !cli.dry_run {
                cfg.save()?
            }
            Ok(json!({"active":name,"saved":!cli.dry_run}))
        }
        Action::Login { .. } | Action::Logout => {
            let name = cli
                .profile
                .clone()
                .or_else(|| std::env::var("JIRA_PROFILE").ok())
                .unwrap_or_else(|| cfg.active_profile.clone());
            let p = cfg
                .profiles
                .get_mut(&name)
                .ok_or_else(|| Failure::config("Create a profile with jira init first"))?;
            p.validate()?;
            if cli.dry_run {
                return Ok(json!({"profile":name,"host":p.host,"dryRun":true}));
            }
            if let Action::Login { with_token } = action {
                let token = if *with_token {
                    if std::io::stdin().is_terminal() {
                        return Err("Use a pipe for --with-token".into());
                    }
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line)?;
                    line.trim_end().to_owned()
                } else if !cli.no_input
                    && std::io::stdin().is_terminal()
                    && std::io::stderr().is_terminal()
                {
                    rpassword::prompt_password(format!("Token for {}: ", p.host))?
                } else {
                    return Err("Pass --with-token and supply the token on stdin".into());
                };
                let auth = p.token_auth(token.clone())?;
                let client = crate::Profile::transport(&p.host, Some(auth))?;
                let user = identity(&client, &p.deployment).await?;
                p.remember(&name, &token)?;
                cfg.save()?;
                Ok(json!({"profile":name,"user":user,"stored":true}))
            } else {
                p.forget(&name)?;
                cfg.save()?;
                Ok(json!({"profile":name,"stored":false}))
            }
        }
    }
}
