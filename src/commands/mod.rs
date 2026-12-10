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
use pk_cli_config::ConfigStore;
use pk_cli_core::{CliError, CommonArgs, Reason};
use pk_cli_http::BlockingTransport;
use pk_cli_selfupdate::Updater;
use serde_json::Value;

use crate::cli::{AccountsCmd, Cli, Command};
use crate::client::{login_remedy, Session};
use crate::config::Config;
use crate::history::History;
use crate::oauth::App;
use crate::store::{self, Store};
use crate::{tiktok, BIN, REPO};

/// Points every TikTok host (the authorization page and the API) at one
/// root, for the tests and the smoke run. Honored only with
/// `TIKTOK_KEYCHAIN_SERVICE` set, so it can never send the owner's real
/// token elsewhere.
pub const TEST_ROOT_ENV: &str = "TIKTOK_TEST_ROOT";

pub fn run(cli: &Cli) -> Result<(), CliError> {
    let ctx = Ctx::new(cli.common.clone(), cli.config.clone());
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

pub struct Ctx {
    pub common: CommonArgs,
    pub store_cfg: ConfigStore,
}

impl Ctx {
    pub fn new(common: CommonArgs, config: Option<PathBuf>) -> Self {
        Ctx {
            common,
            store_cfg: ConfigStore::new(BIN).with_override(config),
        }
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

    pub fn save_config(&self, cfg: &Config) -> Result<(), CliError> {
        self.store_cfg.save(cfg)
    }

    /// The post history beside the config.
    pub fn history(&self) -> Result<History, CliError> {
        Ok(History::beside(&self.store_cfg.path()?))
    }

    /// The vault. Opening it reads no keychain item.
    pub fn store(&self) -> Result<Store, CliError> {
        Store::open()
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
            store: self.store()?,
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
            CliError::Auth("tiktok is not signed in".into())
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
        let cfg = self.config()?;
        let not_signed_in = || {
            CliError::Auth("tiktok is not signed in for comments".into())
                .because(Reason::NoCredential)
                .with_remedy(crate::social::login_remedy())
        };
        let client_id = cfg.social_client_id.clone().ok_or_else(not_signed_in)?;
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
    fn one_line_flattens_and_cuts() {
        assert_eq!(one_line("a\nb\tc", 10), "a b c");
        assert_eq!(one_line("abcdefghij", 5), "abcd…");
        assert_eq!(one_line("\u{1b}[31mred", 20), "[31mred");
    }
}
