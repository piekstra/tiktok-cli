//! Where secrets are kept: the one seam that knows.
//!
//! tiktok keeps two secrets, both in its vault (`pk_cli_auth::vault`,
//! cli-common DESIGN.md §2.5): encrypted owner-only files under
//! `~/.config/tiktok/vault/`, all under one key, the keychain item
//! `vault-key` in `piekstra.tiktok`.
//!
//! - [`CLIENT_SECRET`]: the OAuth client's secret (`auth set-client`).
//! - [`SESSION`]: the sign-in, a `pk_cli_auth::oauth::TokenSet` as JSON.
//!
//! A run with nothing stored reads no keychain item at all.
//!
//! [`KEYCHAIN_SERVICE_ENV`] is for the tests and the smoke run: while it is
//! set, the vault is under `$XDG_CONFIG_HOME/tiktok/vault`, which must then be
//! set, and its key is a file beside it ([`TestFileKeys`]), not a keychain
//! item. No test reads or writes the keychain.

use std::path::PathBuf;
use std::sync::Arc;

use pk_cli_auth::oauth::TokenSet;
use pk_cli_auth::vault::{self, KeyStore, Vault};
use pk_cli_core::{CliError, Reason};
use pk_cli_secrets::Secret;

use crate::BIN;

/// Names the keychain service holding the vault's key instead of
/// `piekstra.tiktok`, and moves the vault under `$XDG_CONFIG_HOME`. For the
/// tests and the smoke run only.
pub const KEYCHAIN_SERVICE_ENV: &str = "TIKTOK_KEYCHAIN_SERVICE";

/// The vault entry holding the OAuth client's secret.
pub const CLIENT_SECRET: &str = "client-secret";

/// The vault entry holding the sign-in.
pub const SESSION: &str = "session";

/// The comments sign-in (TikTok's Social MCP server), a `TokenSet` as JSON.
pub const SOCIAL_SESSION: &str = "social-session";

/// tiktok's vault.
#[derive(Clone)]
pub struct Store {
    vault: Arc<Vault>,
}

impl Store {
    /// The store every command uses: the vault of `piekstra.tiktok`, or with
    /// [`KEYCHAIN_SERVICE_ENV`] a test's.
    pub fn open() -> Result<Store, CliError> {
        let vault = if hermetic() {
            let dir = test_vault_dir()?;
            Vault::new(
                TestFileKeys {
                    dir: dir.with_file_name("test-keys"),
                },
                dir,
            )
        } else {
            Vault::for_binary(BIN)?
        };
        Ok(Store {
            vault: Arc::new(vault),
        })
    }

    /// A store over `vault`: the unit tests' in-memory one.
    pub fn with_vault(vault: Vault) -> Store {
        Store {
            vault: Arc::new(vault),
        }
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    pub fn client_secret(&self) -> Result<Option<Secret>, CliError> {
        self.vault.get(CLIENT_SECRET).map_err(remedied)
    }

    pub fn set_client_secret(&self, secret: &Secret) -> Result<(), CliError> {
        self.vault.put(CLIENT_SECRET, secret).map_err(remedied)
    }

    /// The stored sign-in, `None` when there is none. A present entry that
    /// does not read is an error, never `None`: treating it as absent would
    /// read as an unexplained logout.
    pub fn session(&self) -> Result<Option<TokenSet>, CliError> {
        self.tokens(SESSION, "")
    }

    pub fn set_session(&self, tokens: &TokenSet) -> Result<(), CliError> {
        self.set_tokens(SESSION, tokens)
    }

    /// Whether a sign-in is stored, read without the key.
    pub fn has_session(&self) -> Result<bool, CliError> {
        self.vault.contains(SESSION)
    }

    pub fn social_session(&self) -> Result<Option<TokenSet>, CliError> {
        self.tokens(SOCIAL_SESSION, " --comments")
    }

    pub fn set_social_session(&self, tokens: &TokenSet) -> Result<(), CliError> {
        self.set_tokens(SOCIAL_SESSION, tokens)
    }

    pub fn has_social_session(&self) -> Result<bool, CliError> {
        self.vault.contains(SOCIAL_SESSION)
    }

    pub fn delete_social_session(&self) -> Result<bool, CliError> {
        self.vault.delete(SOCIAL_SESSION)
    }

    fn tokens(&self, entry: &str, login_flag: &str) -> Result<Option<TokenSet>, CliError> {
        let Some(text) = self.vault.get(entry).map_err(remedied)? else {
            return Ok(None);
        };
        serde_json::from_str(text.expose()).map(Some).map_err(|_| {
            CliError::Auth("the stored sign-in does not read".into())
                .because(Reason::CredentialUnreadable)
                .with_remedy(format!(
                    "`{BIN} auth login{login_flag}`; the new sign-in replaces it"
                ))
        })
    }

    fn set_tokens(&self, entry: &str, tokens: &TokenSet) -> Result<(), CliError> {
        let text = serde_json::to_string(tokens)
            .map_err(|_| CliError::Other("the sign-in did not serialize".into()))?;
        self.vault.put(entry, &Secret::new(text)).map_err(remedied)
    }

    pub fn has_client_secret(&self) -> Result<bool, CliError> {
        self.vault.contains(CLIENT_SECRET)
    }

    /// Remove the sign-in; whether there was one. Reads no keychain item.
    pub fn delete_session(&self) -> Result<bool, CliError> {
        self.vault.delete(SESSION)
    }

    /// Remove every entry and the vault's key; how many entries there were.
    pub fn clear(&self) -> Result<usize, CliError> {
        self.vault.clear()
    }
}

/// The vault's errors with tiktok's own commands as their remedies.
fn remedied(e: CliError) -> CliError {
    match e.remedy() {
        Some(vault::REMEDY_DELETE_ENTRY) => e
            .with_remedy(format!("`{BIN} auth logout`, then sign in again"))
            .because(Reason::CredentialUnreadable),
        Some(vault::REMEDY_CLEAR) => e.with_remedy(format!(
            "`{BIN} auth logout --forget` removes the sign-in, the client secret and the key; \
             then set the client and sign in again"
        )),
        _ => e,
    }
}

/// The vault's key as an owner-only file, for the tests and the smoke run
/// alone ([`KEYCHAIN_SERVICE_ENV`]): each `tiktok` a test runs is a new
/// process on a freshly built binary, which a keychain item would make ask
/// for approval.
struct TestFileKeys {
    dir: PathBuf,
}

impl TestFileKeys {
    fn path(&self, account: &str) -> PathBuf {
        self.dir.join(account.replace(['/', '\\'], "_"))
    }
}

impl KeyStore for TestFileKeys {
    fn get(&self, account: &str) -> Result<Option<Secret>, CliError> {
        match std::fs::read_to_string(self.path(account)) {
            Ok(v) => Ok(Some(Secret::new(v))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(CliError::Keychain(format!("reading the test key: {e}"))),
        }
    }

    fn set(&self, account: &str, value: &Secret) -> Result<(), CliError> {
        let io = |e: std::io::Error| CliError::Keychain(format!("writing the test key: {e}"));
        pk_cli_core::private_file::create_dir_all(&self.dir).map_err(io)?;
        pk_cli_core::private_file::write(
            &self.path(account),
            value.expose().as_bytes(),
            pk_cli_core::private_file::Replace::Always,
        )
        .map_err(io)
    }

    fn delete(&self, account: &str) -> Result<bool, CliError> {
        match std::fs::remove_file(self.path(account)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(CliError::Keychain(format!("removing the test key: {e}"))),
        }
    }
}

/// Whether [`KEYCHAIN_SERVICE_ENV`] points the store elsewhere: a test or the
/// smoke run. A value that is not UTF-8 still counts as set, so it never
/// falls back to the real service; a blank one names no service.
pub fn hermetic() -> bool {
    std::env::var_os(KEYCHAIN_SERVICE_ENV)
        .map(|v| v.to_string_lossy().trim().to_string())
        .is_some_and(|v| !v.is_empty())
}

/// A test's vault: under `$XDG_CONFIG_HOME/tiktok`, which must be set, so a
/// test never opens the owner's `~/.config/tiktok/vault`.
fn test_vault_dir() -> Result<PathBuf, CliError> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(base) => Ok(PathBuf::from(base).join(BIN).join("vault")),
        None => Err(CliError::Usage(format!(
            "{KEYCHAIN_SERVICE_ENV} is for tests and goes with XDG_CONFIG_HOME, so a test's \
             vault is never the owner's"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_cli_auth::vault::MemoryKeys;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tiktok-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_session_round_trips_and_a_bad_entry_is_an_error() {
        let dir = tmp("session");
        let store = Store::with_vault(Vault::new(MemoryKeys::new(), &dir));
        assert!(store.session().unwrap().is_none());
        assert!(!store.has_session().unwrap());
        let t: TokenSet = serde_json::from_value(serde_json::json!({
            "access_token": "synthetic-access",
            "token_type": "Bearer",
            "refresh_token": "synthetic-refresh",
            "obtained_at": 1
        }))
        .unwrap();
        store.set_session(&t).unwrap();
        assert!(store.has_session().unwrap());
        assert_eq!(
            store.session().unwrap().unwrap().access_token,
            "synthetic-access"
        );
        store.vault().put(SESSION, &Secret::new("{nope")).unwrap();
        let e = store.session().unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert!(!e.to_string().contains("nope"));
        assert!(store.delete_session().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
