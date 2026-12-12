//! Command implementations. [`run`] builds a [`Ctx`] and dispatches.

pub mod account;
pub mod api;
pub mod auth;
pub mod comments;
pub mod config;
pub mod posts;
pub mod setup;
pub mod social;

use std::path::PathBuf;

use clap::CommandFactory;
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_config::profile::command::ProfilesCommand;
use pk_cli_config::profile::{ProfileArg, ProfileName};
use pk_cli_config::ConfigStore;
use pk_cli_core::{CliError, CommonArgs, Reason};
use pk_cli_http::BlockingTransport;
use pk_cli_selfupdate::Updater;
use serde_json::Value;

use crate::cli::{AccountsCmd, AuthCmd, Cli, Command};
use crate::client::{login_remedy, Session};
use crate::config::{Account, Config};
use crate::history::{History, Record};
use crate::oauth::App;
use crate::store::{self, Entries, Store};
use crate::{tiktok, BIN, REPO};

/// Points every TikTok host (the authorization page and the API) at one
/// root, for the tests and the smoke run. Honored only with
/// `TIKTOK_KEYCHAIN_SERVICE` set, so it can never send the owner's real
/// token elsewhere.
pub const TEST_ROOT_ENV: &str = "TIKTOK_TEST_ROOT";

pub fn run(cli: &Cli) -> Result<(), CliError> {
    let ctx = Ctx::new(cli.common.clone(), cli.config.clone(), cli.profile.clone());
    // Every command that acts on an account checks `--profile` first, before
    // any keychain read or request: one without it fails here, exit 2,
    // listing the profiles.
    if needs_profile(&cli.command) {
        ctx.profile()?;
    }
    match &cli.command {
        Command::Auth(cmd) => auth::run(&ctx, cmd),
        Command::Registration => setup::registration(&ctx),
        Command::Account => account::run(&ctx),
        Command::Accounts(AccountsCmd::List) => account::list(&ctx),
        Command::Posts(cmd) => posts::run(&ctx, cmd),
        Command::Comments(cmd) => comments::run(&ctx, cmd),
        Command::Social(cmd) => social::run(&ctx, cmd),
        Command::Api(a) => api::run(&ctx, a),
        Command::Config(cmd) => config::run(&ctx, cmd),
        Command::Profiles(cmd) => {
            let unadopted = matches!(cmd, ProfilesCommand::Add { .. }) && ctx.unadopted()?;
            let store = ctx.store()?;
            let lock = ctx.lock()?;
            pk_cli_config::profile::command::run(
                cmd,
                &crate::profiles::Host::new(&ctx.store_cfg, &store, &lock),
                &ctx.common,
            )?;
            if let (true, ProfilesCommand::Add { name }) = (unadopted, cmd) {
                ctx.note(format!(
                    "note: a sign-in or post history from before profiles is here, and no \
                     profile has it. If `{name}` is that account, run `{BIN} profiles remove \
                     {name}`, then `{BIN} profiles adopt {name}`; else `{BIN} profiles adopt \
                     <NAME>` names it"
                ));
            }
            Ok(())
        }
        Command::SelfUpdate(args) => Updater {
            repo: REPO.into(),
            binary: BIN.into(),
            target: env!("BUILD_TARGET").into(),
            current: env!("CARGO_PKG_VERSION").into(),
        }
        .run(args, ctx.json(), ctx.common.quiet),
        Command::Completions { shell } => {
            clap_complete::generate(*shell, &mut Cli::command(), BIN, &mut std::io::stdout());
            Ok(())
        }
        Command::Info => setup::info(&ctx),
    }
}

/// Whether `command` acts on an account or its credentials, and so needs
/// `--profile`. The rest touch none: help and version (clap answers those),
/// `info`, `registration`, `config` and `auth set-client` (the app's
/// settings and secret, shared by every profile), `profiles`, `self-update`
/// and `completions`.
pub fn needs_profile(command: &Command) -> bool {
    match command {
        // The app's client key and secret, which every profile shares, as
        // `config` is.
        Command::Auth(AuthCmd::SetClient(_)) => false,
        Command::Auth(_)
        | Command::Account
        | Command::Accounts(_)
        | Command::Social(_)
        | Command::Posts(_)
        | Command::Comments(_)
        | Command::Api(_) => true,
        Command::Registration
        | Command::Config(_)
        | Command::Profiles(_)
        | Command::SelfUpdate(_)
        | Command::Completions { .. }
        | Command::Info => false,
    }
}

pub struct Ctx {
    pub common: CommonArgs,
    pub store_cfg: ConfigStore,
    pub profile_arg: ProfileArg,
}

impl Ctx {
    pub fn new(common: CommonArgs, config: Option<PathBuf>, profile_arg: ProfileArg) -> Self {
        Ctx {
            common,
            store_cfg: ConfigStore::new(BIN).with_override(config),
            profile_arg,
        }
    }

    /// The profile named by `--profile`, which must be configured: exit 2
    /// listing the profiles otherwise. Reads the config file only.
    pub fn profile(&self) -> Result<ProfileName, CliError> {
        let cfg = self.config()?;
        let name = self.profile_arg.require(&cfg.profiles, BIN)?;
        crate::set_profile(name.as_str());
        Ok(name)
    }

    /// The profile's account settings.
    pub fn account(&self) -> Result<(ProfileName, Account), CliError> {
        let name = self.profile()?;
        let account = self.config()?.account(&name)?;
        Ok((name, account))
    }

    /// Change profile `name`'s account settings, and answer them as saved.
    /// `entries` is where the work before this kept the profile's sign-ins:
    /// a profile renamed, removed or added again since is refused.
    pub fn update_account(
        &self,
        name: &ProfileName,
        entries: &Entries,
        f: impl FnOnce(&mut Account) -> Result<(), CliError>,
    ) -> Result<Account, CliError> {
        self.update_config(|cfg| {
            same_profile(cfg, name, entries)?;
            let mut account = cfg.account(name)?;
            f(&mut account)?;
            cfg.set_account(name, &account)?;
            Ok(account)
        })
    }

    /// Where the profile's sign-ins are kept.
    pub fn entries(&self) -> Result<Entries, CliError> {
        let name = self.profile()?;
        Ok(Entries::of(&self.config()?.profiles, &name))
    }

    pub fn json(&self) -> bool {
        self.common.json
    }

    pub fn note(&self, msg: impl AsRef<str>) {
        if !self.common.quiet {
            eprintln!("{}", msg.as_ref());
        }
    }

    pub fn config(&self) -> Result<Config, CliError> {
        self.store_cfg.load()
    }

    /// Change the config under its lock ([`crate::config::update`]).
    pub fn update_config<R>(
        &self,
        f: impl FnOnce(&mut Config) -> Result<R, CliError>,
    ) -> Result<R, CliError> {
        crate::config::update(&self.store_cfg, f)
    }

    /// The profile's post history beside the config.
    pub fn history(&self) -> Result<History, CliError> {
        let name = self.profile()?;
        let adopted = self.entries()?.adopted();
        Ok(History::beside(
            &self.store_cfg.path()?,
            name.as_str(),
            adopted,
        ))
    }

    /// Whether 0.1 left a sign-in or a post history that no profile has
    /// adopted. Looks for files only: no keychain item is read.
    pub fn unadopted(&self) -> Result<bool, CliError> {
        Ok(self.config()?.profiles.legacy_owner().is_none()
            && (self.store()?.has_legacy_sign_in()?
                || History::before_profiles(&self.store_cfg.path()?)
                    .path()
                    .exists()))
    }

    /// The unadopted post history `account` must be checked against before
    /// it posts: its owner may have signed the same account in again instead
    /// of adopting. `None` once a profile has adopted it, or when 0.1's
    /// account is known to be another one.
    pub fn unadopted_history(&self, account: &Account) -> Result<Option<History>, CliError> {
        let cfg = self.config()?;
        if cfg.profiles.legacy_owner().is_some() || cfg.legacy.is_another_account(account) {
            return Ok(None);
        }
        Ok(Some(History::before_profiles(&self.store_cfg.path()?)))
    }

    /// Write a post's first record, before its video is uploaded, in one
    /// step under the config's lock: only while the profile is still the one
    /// the post was made for, under the same name and signed in to the same
    /// account, and (unless `again`) no other run has just sent the same
    /// video. `profiles rename` and `remove` move or delete the history
    /// under that lock too, so a record never lands under a name that is gone.
    pub fn record_post(
        &self,
        name: &ProfileName,
        entries: &Entries,
        account: &Account,
        record: &Record,
        again: bool,
    ) -> Result<(), CliError> {
        let path = self.store_cfg.path()?;
        self.update_config(|cfg| {
            same_profile(cfg, name, entries)?;
            if cfg.account(name)?.open_id != account.open_id {
                return Err(CliError::Other(format!(
                    "profile `{name}` was signed in to another account while this command ran"
                )));
            }
            let history = History::beside(&path, name.as_str(), entries.adopted());
            if !again && history.by_hash(&record.sha256)?.is_some() {
                return Err(CliError::Usage(
                    "another run sent this video meanwhile; pass --again to send it again".into(),
                ));
            }
            history.put(record)
        })
    }

    /// Update the record of a post TikTok already has, wherever a rename
    /// took it. The post is made and its first record kept, so a record that
    /// cannot be updated is a warning, never a failure a caller would retry.
    pub fn update_post(&self, record: &Record) {
        let updated = self.store_cfg.path().and_then(|path| {
            self.update_config(|cfg| {
                for name in cfg.profiles.names() {
                    let adopted = Entries::of(&cfg.profiles, name).adopted();
                    let history = History::beside(&path, name.as_str(), adopted);
                    if history.by_publish_id(&record.publish_id)?.is_some() {
                        return history.put(record);
                    }
                }
                Err(CliError::NotFound("its profile was removed".into()))
            })
        });
        if let Err(e) = updated {
            eprintln!(
                "warning: the post history does not have this post's latest status: {}",
                e.message()
            );
        }
    }

    /// The vault, for what every profile shares (the client secret, the
    /// key). Opening it reads no keychain item.
    pub fn store(&self) -> Result<Store, CliError> {
        Store::open()
    }

    /// The vault, its sign-ins those of the profile. Opening it reads no
    /// keychain item.
    pub fn profile_store(&self) -> Result<Store, CliError> {
        Ok(Store::open()?.for_profile(self.entries()?))
    }

    /// The renewal lock: tiktok's own, or a test's beside its config.
    pub fn lock(&self) -> Result<RefreshLock, CliError> {
        if store::hermetic() {
            let path = self.store_cfg.path()?;
            let dir = path.parent().unwrap_or(std::path::Path::new("."));
            Ok(RefreshLock::at(dir.join("token-refresh.lock")))
        } else {
            RefreshLock::for_binary(BIN)
        }
    }

    /// TikTok's hosts, or the test root for both.
    pub fn hosts(&self) -> Hosts {
        let root = std::env::var(TEST_ROOT_ENV)
            .ok()
            .filter(|r| !r.trim().is_empty() && store::hermetic());
        match root {
            Some(r) => {
                let r = r.trim_end_matches('/').to_string();
                Hosts {
                    authorize_url: format!("{r}/v2/auth/authorize/"),
                    social: format!("{r}/open_mcp/tt-ads-mcp-organic-social"),
                    api: r,
                }
            }
            None => Hosts {
                authorize_url: tiktok::AUTHORIZE_URL.to_string(),
                api: tiktok::API_ROOT.to_string(),
                social: crate::social::MCP_URL.to_string(),
            },
        }
    }

    /// The configured client key, or the error that says how to set one,
    /// before anything is read from the Keychain.
    pub fn client_key(&self, cfg: &Config) -> Result<String, CliError> {
        cfg.client_key.clone().ok_or_else(|| {
            CliError::Usage("no TikTok app is configured".into()).with_remedy(format!(
                "create one at developers.tiktok.com (`{BIN} registration`), then `{BIN} auth \
                 set-client --client-key <KEY> --stdin` with its client secret on standard input"
            ))
        })
    }

    /// The app, its secret read from the vault.
    pub fn app(&self, cfg: &Config, store: &Store) -> Result<App, CliError> {
        let client_key = self.client_key(cfg)?;
        let client_secret = store.client_secret()?.ok_or_else(|| {
            CliError::Usage("the app's client secret is not stored".into()).with_remedy(format!(
                "`{BIN} auth set-client --stdin` with the secret on standard input"
            ))
        })?;
        Ok(App {
            client_key,
            client_secret,
        })
    }

    /// What a session borrows.
    pub fn parts(&self) -> Result<Parts, CliError> {
        Ok(Parts {
            transport: BlockingTransport::new()?,
            store: self.profile_store()?,
            lock: self.lock()?,
        })
    }

    /// The signed-in account: checks what needs no Keychain first (an app
    /// configured, a sign-in on disk), then reads the vault.
    pub fn session<'a>(
        &self,
        parts: &'a Parts,
    ) -> Result<Session<'a, BlockingTransport>, CliError> {
        let cfg = self.config()?;
        self.client_key(&cfg)?;
        let not_signed_in = || {
            CliError::Auth("this profile is not signed in".into())
                .because(Reason::NoCredential)
                .with_remedy(login_remedy())
        };
        if !parts.store.has_session()? {
            return Err(not_signed_in());
        }
        let tokens = parts.store.session()?.ok_or_else(not_signed_in)?;
        let app = self.app(&cfg, &parts.store)?;
        Ok(Session::new(
            &parts.transport,
            &parts.store,
            &parts.lock,
            app,
            self.hosts().api,
            tokens,
        ))
    }
}

impl Ctx {
    /// The comments sign-in: checks what needs no Keychain first, then
    /// reads the vault.
    pub fn social<'a>(
        &self,
        parts: &'a Parts,
    ) -> Result<crate::social::Social<'a, BlockingTransport>, CliError> {
        let (_, account) = self.account()?;
        let not_signed_in = || {
            CliError::Auth("this profile is not signed in for comments".into())
                .because(Reason::NoCredential)
                .with_remedy(crate::social::login_remedy())
        };
        let client_id = account.social_client_id.clone().ok_or_else(not_signed_in)?;
        if !parts.store.has_social_session()? {
            return Err(not_signed_in());
        }
        let tokens = parts.store.social_session()?.ok_or_else(not_signed_in)?;
        Ok(crate::social::Social::new(
            &parts.transport,
            &parts.store,
            &parts.lock,
            crate::social::Endpoints::at(&self.hosts().social),
            client_id,
            tokens,
        ))
    }
}

/// Refuse when profile `name` is no longer the one whose sign-ins are at
/// `entries`: another run renamed or removed it while this one waited.
pub fn same_profile(cfg: &Config, name: &ProfileName, entries: &Entries) -> Result<(), CliError> {
    if cfg.profiles.contains(name) && Entries::of(&cfg.profiles, name) == *entries {
        return Ok(());
    }
    Err(CliError::Other(format!(
        "profile `{name}` was renamed or removed while this command ran; its settings are unchanged"
    ))
    .with_remedy(format!(
        "`{BIN} profiles list`, then run this again with the profile's name now"
    )))
}

/// The hosts a run talks to.
pub struct Hosts {
    pub authorize_url: String,
    pub api: String,
    /// TikTok's Social MCP server.
    pub social: String,
}

pub struct Parts {
    pub transport: BlockingTransport,
    pub store: Store,
    pub lock: RefreshLock,
}

/// A DTO as JSON.
pub fn to_json<T: serde::Serialize>(dto: &T) -> Result<Value, CliError> {
    serde_json::to_value(dto).map_err(|e| CliError::Other(format!("serializing the output: {e}")))
}

/// `text` on one line, cut to `max` characters: names and comments are
/// other people's words, printed after the command's own, never as part of
/// it.
pub fn one_line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_post_record_follows_its_profile_and_never_a_name_that_is_gone() {
        let dir = std::env::temp_dir().join(format!("tiktok-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ctx = Ctx::new(CommonArgs::default(), None, ProfileArg::default());
        ctx.store_cfg = ConfigStore::new(BIN)
            .with_override(Some(dir.join("config.json")))
            .with_lock_dir(&dir);
        let name = |s: &str| ProfileName::parse(s).unwrap();
        let (work, home) = (name("work"), name("home"));
        let entries = ctx
            .update_config(|cfg| {
                cfg.profiles.add(work.clone());
                Ok(Entries::of(&cfg.profiles, &work))
            })
            .unwrap();
        let account = Account::default();
        let mut record = Record {
            publish_id: "v_inbox_file~v2.1".into(),
            sha256: "aa".into(),
            status: "uploading".into(),
            ..Record::default()
        };
        let put = |r: &Record, again| ctx.record_post(&work, &entries, &account, r, again);
        put(&record, false).unwrap();
        // Two runs of one video: the second to get here stops.
        let second = Record {
            publish_id: "v_inbox_file~v2.2".into(),
            ..record.clone()
        };
        assert_eq!(put(&second, false).unwrap_err().exit_code(), 2);
        put(&second, true).unwrap();
        // Signed in to another account meanwhile.
        let other = Account {
            open_id: Some("_000002".into()),
            ..Account::default()
        };
        ctx.record_post(&work, &entries, &other, &record, true)
            .unwrap_err();

        // Renamed after the first record: a later status follows the name.
        let history = |p: &str| History::beside(&dir.join("config.json"), p, false);
        ctx.update_config(|cfg| {
            cfg.profiles.rename(&work, &home)?;
            history("work").move_to(&history("home"))
        })
        .unwrap();
        record.status = "draft".into();
        ctx.update_post(&record);
        let kept = history("home").by_publish_id(&record.publish_id).unwrap();
        assert_eq!(kept.unwrap().status, "draft");
        // And no new record is made under the old one.
        assert_eq!(put(&record, true).unwrap_err().exit_code(), 1);
        assert!(!history("work").path().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_account_change_refuses_a_profile_renamed_meanwhile() {
        let dir = std::env::temp_dir().join(format!("tiktok-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ctx = Ctx::new(CommonArgs::default(), None, ProfileArg::default());
        ctx.store_cfg = ConfigStore::new(BIN)
            .with_override(Some(dir.join("config.json")))
            .with_lock_dir(&dir);
        let name = |s: &str| ProfileName::parse(s).unwrap();
        let (work, home) = (name("work"), name("home"));
        let entries = ctx
            .update_config(|cfg| {
                cfg.profiles.add(work.clone());
                Ok(Entries::of(&cfg.profiles, &work))
            })
            .unwrap();
        let sign_in = |a: &mut Account| {
            a.username = Some("example.creator".into());
            Ok(())
        };
        ctx.update_account(&work, &entries, sign_in).unwrap();

        ctx.update_config(|cfg| cfg.profiles.rename(&work, &home))
            .unwrap();
        let before = ctx.config().unwrap();
        let err = ctx
            .update_account(&work, &entries, |a| {
                a.clear_posting();
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert_eq!(ctx.config().unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_line_flattens_and_cuts() {
        assert_eq!(one_line("a\nb\tc", 10), "a b c");
        assert_eq!(one_line("abcdefghij", 5), "abcd…");
        assert_eq!(one_line("\u{1b}[31mred", 20), "[31mred");
    }
}
