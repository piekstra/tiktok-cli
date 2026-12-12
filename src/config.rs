//! Non-secret settings (`~/.config/tiktok/config.json`).
//!
//! The client key is configuration, never code: the owner registers their
//! own app at developers.tiktok.com, and TikTok's guidelines forbid putting
//! a client secret in an open-source project. The secret is kept in the
//! vault (`auth set-client --stdin`), never here.
//!
//! The app is shared by every profile; each profile's account settings are
//! under `profiles.<name>`.

use std::path::{Path, PathBuf};

use pk_cli_config::profile::command::{update_in, Change};
use pk_cli_config::profile::{ProfileName, Profiles};
use pk_cli_config::ConfigStore;
use pk_cli_core::private_file::{self, Replace};
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tiktok;

pub const KEYS: &str = "client_key, port, scopes";

/// The loopback port a sign-in listens on unless `port` is set. The app's
/// Login Kit settings register `http://127.0.0.1:53690/callback`, or the
/// same with the wildcard port `*`.
pub const DEFAULT_PORT: u16 = 53690;

/// What 0.2 writes as `config_version`. 0.1 wrote none, and drops it.
pub const CONFIG_VERSION: u32 = 2;

/// The settings. `client_key`, `port` and `scopes` belong to the TikTok app,
/// which every profile shares. What belongs to one account is kept per
/// profile, under `profiles.<name>` ([`Account`]).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// [`CONFIG_VERSION`] in every file 0.2 has written; absent from one 0.1
    /// wrote last, which is copied before 0.2 first changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_version: Option<u32>,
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
    /// Whether `other` is certainly a different TikTok account: both ids and
    /// both usernames are known and neither matches. One alone does not say
    /// so: a username can be changed, and TikTok gives one account another
    /// open id in another app.
    pub fn is_another_account(&self, other: &Account) -> bool {
        let differ = |a: &Option<String>, b: &Option<String>| matches!((a, b), (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b));
        differ(&self.open_id, &other.open_id) && differ(&self.username, &other.username)
    }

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

/// Appended to the config's file name for the copy taken before 0.2 first
/// writes it: `config.json.pre-profiles`, what a rollback to 0.1 restores.
pub const PRE_PROFILES_SUFFIX: &str = ".pre-profiles";

/// Change the config: `ConfigStore::update`, its locked read-modify-write,
/// so a change another run makes at the same moment also lands. Every write
/// goes through this or [`update_profiles`]. `f` does no network or keychain
/// work; that comes first, and `f` re-checks what it relied on.
///
/// A config 0.1 wrote (one with no `config_version`) is first copied to
/// `config.json.pre-profiles`, under the same lock. 0.2 moves the
/// account settings under a profile and 0.1 would drop that key, so the copy
/// is what a rollback restores (CHANGELOG, "Rolling back").
pub fn update<R>(
    store: &ConfigStore,
    f: impl FnOnce(&mut Config) -> Result<R, CliError>,
) -> Result<R, CliError> {
    let path = store.path()?;
    store.update(|cfg: &mut Config| {
        let before = cfg.clone();
        let result = f(cfg)?;
        if *cfg != before {
            backup_pre_profiles(&path)?;
            cfg.config_version = Some(CONFIG_VERSION);
        }
        Ok(result)
    })
}

/// [`update`] for the `profiles` command, through cli-common's `update_in`.
pub fn update_profiles(store: &ConfigStore, change: Change<'_>) -> Result<(), CliError> {
    let path = store.path()?;
    update_in(
        store,
        |cfg: &mut Config| {
            cfg.config_version = Some(CONFIG_VERSION);
            &mut cfg.profiles
        },
        // The version alone makes this write a file 0.1 wrote, so the copy
        // is taken whenever the change is accepted.
        &mut |profiles| {
            change(profiles)?;
            backup_pre_profiles(&path)
        },
    )
}

/// Where the pre-profiles copy of the config at `path` goes.
pub fn pre_profiles_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(PRE_PROFILES_SUFFIX);
    path.with_file_name(name)
}

/// Copy the config at `path` before 0.2 first changes it, when 0.1 wrote it
/// last. It replaces the copy of an earlier upgrade: 0.1 ran again since, and
/// what it left now is what a rollback wants. A file 0.2 wrote is never
/// copied, so a write that fails after the copy can run again.
fn backup_pre_profiles(path: &Path) -> Result<(), CliError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(CliError::Other(format!("reading {}: {e}", path.display()))),
    };
    let written_by_0_2 = serde_json::from_str::<Value>(&text)
        .ok()
        .is_some_and(|v| v.get("config_version").is_some());
    if written_by_0_2 {
        return Ok(());
    }
    let backup = pre_profiles_path(path);
    private_file::write(&backup, text.as_bytes(), Replace::Always).map_err(|e| {
        CliError::Other(format!(
            "keeping a copy of the config at {}: {e}",
            backup.display()
        ))
    })
}

/// Take the account's settings out of `config.json.pre-profiles`, when the
/// profile that adopted the 0.1 sign-in is forgotten or removed. The app's
/// settings stay for a rollback. Nothing to do without a copy, so it can run
/// again.
pub fn scrub_pre_profiles(config: &Path) -> Result<(), CliError> {
    let copy = pre_profiles_path(config);
    let failed = |e: std::io::Error| {
        CliError::Other(format!(
            "removing the account's details from {}: {e}",
            copy.display()
        ))
        .with_remedy(format!("delete {}", copy.display()))
    };
    let text = match std::fs::read_to_string(&copy) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failed(e)),
    };
    let Ok(mut old) = serde_json::from_str::<Config>(&text) else {
        // No use to a rollback, and nothing can be taken out of it.
        return std::fs::remove_file(&copy).map_err(failed);
    };
    old.legacy = Account::default();
    let body = serde_json::to_string_pretty(&old)
        .map_err(|e| CliError::Other(format!("serializing the config: {e}")))?;
    private_file::write(&copy, body.as_bytes(), Replace::Always).map_err(failed)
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
    fn a_config_0_2_started_is_never_copied() {
        let dir = std::env::temp_dir().join(format!("tiktok-config-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let store = ConfigStore::new("tiktok")
            .with_override(Some(path.clone()))
            .with_lock_dir(&dir);
        // No file, then two writes with no profile in it, then a profile.
        update(&store, |cfg| cfg.set("port", "53700")).unwrap();
        update(&store, |cfg| cfg.set("client_key", "awexamplekey0001")).unwrap();
        let saved: Config = store.load().unwrap();
        assert!(saved.profiles.is_empty());
        assert_eq!(saved.config_version, Some(CONFIG_VERSION));
        update_profiles(&store, &mut |p| {
            p.add(ProfileName::parse("work").unwrap());
            Ok(())
        })
        .unwrap();
        assert!(!pre_profiles_path(&path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_save_keeps_a_copy_of_a_0_1_config() {
        let dir = std::env::temp_dir().join(format!("tiktok-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let store = ConfigStore::new("tiktok")
            .with_override(Some(path.clone()))
            .with_lock_dir(&dir);
        let old = r#"{"client_key":"awexamplekey0001","username":"example.creator"}"#;
        std::fs::write(&path, old).unwrap();
        let home = ProfileName::parse("home").unwrap();
        let backup = pre_profiles_path(&path);
        // A refused change, or one that changes nothing, copies nothing.
        update(&store, |cfg| cfg.set("port", "80")).unwrap_err();
        update(&store, |_| Ok(())).unwrap();
        assert!(!backup.exists());
        // `profiles adopt` is the first write; then the account moves.
        update_profiles(&store, &mut |p| {
            p.adopt_legacy(home.clone(), "session").map(|_| ())
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);
        update(&store, |cfg| {
            let account = cfg.account(&home)?;
            cfg.set_account(&home, &account)
        })
        .unwrap();
        assert!(backup.ends_with("config.json.pre-profiles"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);
        // Later saves leave the copy as it was.
        update(&store, |cfg| cfg.set("port", "53700")).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);
        let saved: Config = store.load().unwrap();
        assert_eq!(saved.legacy, Account::default());
        assert_eq!(
            saved.account(&home).unwrap().username.as_deref(),
            Some("example.creator")
        );
        // A config 0.2 wrote first gets no copy.
        std::fs::remove_file(&backup).unwrap();
        update(&store, |cfg| cfg.set("port", "53701")).unwrap();
        assert!(!backup.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_upgrade_copies_what_0_1_left_since_the_rollback() {
        let dir = std::env::temp_dir().join(format!("tiktok-config-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let store = ConfigStore::new("tiktok")
            .with_override(Some(path.clone()))
            .with_lock_dir(&dir);
        let copy = pre_profiles_path(&path);
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        let upgrade = || {
            update_profiles(&store, &mut |p| {
                p.adopt_legacy(ProfileName::parse("home").unwrap(), "session")
                    .map(|_| ())
            })
            .unwrap()
        };
        let first = r#"{"client_key":"awexamplekey0001","username":"example.creator"}"#;
        std::fs::write(&path, first).unwrap();
        upgrade();
        assert_eq!(read(&copy), first);

        // Rolled back by restoring the copy, then changed by 0.1.
        std::fs::copy(&copy, &path).unwrap();
        let second = r#"{"client_key":"awexamplekey0002","username":"example.second"}"#;
        std::fs::write(&path, second).unwrap();
        // A write that failed after its copy leaves 0.1's file: run again,
        // it copies the same one.
        backup_pre_profiles(&path).unwrap();
        upgrade();
        assert_eq!(read(&copy), second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // 0.2's own file never replaces it.
        update(&store, |cfg| cfg.set("port", "53700")).unwrap();
        assert_eq!(read(&copy), second);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
