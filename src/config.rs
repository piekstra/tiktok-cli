//! Non-secret settings (`~/.config/tiktok/config.json`).
//!
//! The client key is configuration, never code: the owner registers their
//! own app at developers.tiktok.com, and TikTok's guidelines forbid putting
//! a client secret in an open-source project. The secret is kept in the
//! vault (`auth set-client --stdin`), never here.
//!
//! The app is shared by every profile; each profile's account settings are
//! under `profiles.<name>`.

use pk_cli_config::profile::{ProfileName, Profiles};
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};

use crate::tiktok;

pub const KEYS: &str = "client_key, port, scopes";

/// The loopback port a sign-in listens on unless `port` is set. The app's
/// Login Kit settings register `http://127.0.0.1:53690/callback`, or the
/// same with the wildcard port `*`.
pub const DEFAULT_PORT: u16 = 53690;

/// The settings. `client_key`, `port` and `scopes` belong to the TikTok app,
/// which every profile shares. What belongs to one account is kept per
/// profile, under `profiles.<name>` ([`Account`]).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The app's client key, from its Credentials section at
    /// developers.tiktok.com.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key: Option<String>,
    /// The loopback port the sign-in's redirect comes back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The scopes `auth login` asks for, comma-separated. Default: every
    /// scope tiktok uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<String>,
    /// The account tiktok signed in to before it had profiles, at the top
    /// level where that version wrote it. Read only for the profile that
    /// adopted that sign-in (`profiles adopt`), and moved under it the first
    /// time that profile's account settings are written.
    #[serde(flatten)]
    pub legacy: Account,
    /// The profiles, one per TikTok account: name to [`Account`]. Every
    /// command that acts on an account names one with `--profile`.
    #[serde(default, skip_serializing_if = "Profiles::is_empty")]
    pub profiles: Profiles,
}

/// What tiktok records about one signed-in account.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The account's open id. Set by `auth login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_id: Option<String>,
    /// The account's username (`@…`), for post addresses. Set by `auth
    /// login` when `user.info.profile` was granted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The account's display name. Set by `auth login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The scopes TikTok granted at the last `auth login`, so a command
    /// whose scope is missing says so before any request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_scopes: Option<String>,
    /// The client id TikTok's Social MCP server issued at `auth login
    /// --comments` (dynamic registration; no secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub social_client_id: Option<String>,
    /// The redirect that client was registered with: a sign-in on another
    /// port registers again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub social_redirect_uri: Option<String>,
    /// The scopes TikTok granted at the last `auth login --comments`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub social_scopes: Option<String>,
}

impl Account {
    /// Forget the account `auth login` recorded.
    pub fn clear_posting(&mut self) {
        self.open_id = None;
        self.username = None;
        self.display_name = None;
        self.granted_scopes = None;
    }

    /// Forget the comments sign-in's scopes; the client registration stays
    /// for the next sign-in.
    pub fn clear_social(&mut self) {
        self.social_scopes = None;
    }
}

impl Config {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }

    /// The scopes a sign-in asks for, comma-separated.
    pub fn scopes(&self) -> Result<String, CliError> {
        match &self.scopes {
            Some(s) => tiktok::parse_scopes(s),
            None => Ok(tiktok::default_scopes()),
        }
    }

    /// `config set <key> <value>`, checked before it is saved.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), CliError> {
        let value = value.trim();
        if value.is_empty() {
            return Err(CliError::Usage(format!("`{key}`: the value is empty")));
        }
        match key {
            "client_key" | "client-key" => {
                check_client_key(value)?;
                self.client_key = Some(value.to_string());
            }
            "port" => {
                let p: u16 = value.parse().ok().filter(|p| *p >= 1024).ok_or_else(|| {
                    CliError::Usage("`port` is a number from 1024 to 65535".into())
                })?;
                self.port = Some(p);
            }
            "scopes" => self.scopes = Some(tiktok::parse_scopes(value)?),
            _ => {
                return Err(CliError::Usage(format!(
                    "unknown key `{key}` (keys: {KEYS})"
                )))
            }
        }
        Ok(())
    }

    pub fn unset(&mut self, key: &str) -> Result<(), CliError> {
        match key {
            "client_key" | "client-key" => self.client_key = None,
            "port" => self.port = None,
            "scopes" => self.scopes = None,
            _ => {
                return Err(CliError::Usage(format!(
                    "unknown key `{key}` (keys: {KEYS})"
                )))
            }
        }
        Ok(())
    }

    /// The account settings of profile `name`. The profile that adopted the
    /// sign-in from before profiles reads the old top-level ones until its
    /// own are first written.
    pub fn account(&self, name: &ProfileName) -> Result<Account, CliError> {
        let own: Account = self.profiles.settings(name)?;
        if own == Account::default() && self.profiles.legacy_credential(name).is_some() {
            return Ok(self.legacy.clone());
        }
        Ok(own)
    }

    /// Write profile `name`'s account settings. For the adopted profile this
    /// moves the old top-level ones under it: [`Config::account`] read them
    /// into `account` first.
    pub fn set_account(&mut self, name: &ProfileName, account: &Account) -> Result<(), CliError> {
        self.profiles.set_settings(name, account)?;
        if self.profiles.legacy_credential(name).is_some() {
            self.legacy = Account::default();
        }
        Ok(())
    }
}

/// A TikTok client key: letters and digits, as the developer portal shows
/// it. The message names no part of the value.
pub fn check_client_key(key: &str) -> Result<(), CliError> {
    let ok = (8..=64).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric());
    if ok {
        Ok(())
    } else {
        Err(CliError::Usage(
            "a TikTok client key is 8 to 64 letters and digits, from the app's Credentials \
             section at developers.tiktok.com"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_checks_each_key() {
        let mut c = Config::default();
        c.set("client_key", "awexamplekey0001").unwrap();
        assert!(c.set("client_key", "no spaces").is_err());
        assert!(c.set("client_key", "short").is_err());
        c.set("port", "53690").unwrap();
        assert!(c.set("port", "80").is_err());
        c.set("scopes", "user.info.basic video.upload").unwrap();
        assert_eq!(c.scopes().unwrap(), "user.info.basic,video.upload");
        assert!(c.set("scopes", "video.delete").is_err());
        assert!(c.set("colour", "x").is_err());
        c.unset("port").unwrap();
        assert_eq!(c.port(), DEFAULT_PORT);
        c.unset("scopes").unwrap();
        assert_eq!(c.scopes().unwrap(), tiktok::default_scopes());
    }
}
