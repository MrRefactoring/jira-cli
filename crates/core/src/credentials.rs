use crate::{Failure, Profile, Result};
use jira::Auth;
use keyring::Entry;

impl Profile {
    fn credential(&self, name: &str) -> Result<Entry> {
        self.validate()?;
        let key = serde_json::to_string(&(name, &self.host, &self.deployment, &self.email))?;
        Entry::new("org.mrrefactoring.jira-cli", &key)
            .map_err(|_| Failure::config("System credential store is unavailable").into())
    }

    pub fn token_auth(&self, token: String) -> Result<Auth> {
        if token.is_empty() || token.chars().any(char::is_control) {
            return Err(Failure::config("Expected a single non-empty token").into());
        }
        match self.deployment.as_str() {
            "cloud" => Ok(Auth::api_token(
                self.email
                    .clone()
                    .ok_or_else(|| Failure::config("Create the Cloud profile with --email"))?,
                token,
            )),
            "dc" => Ok(Auth::bearer(token)),
            _ => Err(Failure::config("Unsupported deployment").into()),
        }
    }

    pub fn remember(&mut self, name: &str, token: &str) -> Result<()> {
        self.credential(name)?
            .set_password(token)
            .map_err(|_| Failure::config("Cannot save the credential in the system store"))?;
        self.use_keyring = true;
        Ok(())
    }

    pub fn forget(&mut self, name: &str) -> Result<()> {
        if self.use_keyring {
            match self.credential(name)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(_) => return Err(Failure::config("Cannot delete the stored credential").into()),
            }
            self.use_keyring = false;
        }
        Ok(())
    }

    pub(crate) fn saved_auth(&self) -> Result<Auth> {
        let name = self
            .profile
            .as_deref()
            .ok_or_else(|| Failure::config("Select a saved profile"))?;
        let token = self.credential(name)?.get_password().map_err(|_| {
            Failure::config("Cannot read the credential. Check the system store or sign in again.")
        })?;
        self.token_auth(token)
    }
}
