//! `tiktok profiles list|add|rename|remove|adopt`: cli-common's command,
//! with what tiktok keeps per profile.
//!
//! Per profile, tiktok keeps two vault entries (`<profile>/session` and
//! `<profile>/social-session`), its account settings under
//! `profiles.<profile>` in the config, and its post history
//! (`history-<profile>.json`). The profile that adopted the sign-in from
//! before profiles keeps what that version wrote where it wrote it: the bare
//! `session` and `social-session` entries, the top-level account settings
//! and `history.json`.

use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_config::profile::command::{Change, ProfileHost};
use pk_cli_config::profile::{ProfileName, Profiles};
use pk_cli_config::ConfigStore;
use pk_cli_core::CliError;

use crate::config::{Account, Config};
use crate::history::History;
use crate::store::{Entries, Store, SESSION};
use crate::BIN;

/// The `profiles` command's view of tiktok.
///
/// `rename_data` and `remove_data` can be run again after a failure partway:
/// each checks what can refuse before it changes anything, each step treats
/// "already moved" or "already gone" as done, and cli-common writes the
/// config only after they return, so the same command run again finishes
/// the job. They run outside the config's lock, since the vault can prompt;
/// cli-common then re-checks the profile under it.
pub struct Host<'a> {
    config: &'a ConfigStore,
    store: &'a Store,
    /// The renewal lock, held while a profile's sign-ins move or go, so a
    /// renewal in another run never stores one under the old name behind it.
    lock: &'a RefreshLock,
    /// A test's injected failure after the vault step of a rename.
    #[cfg(test)]
    fail_after_vault: bool,
}

impl<'a> Host<'a> {
    pub fn new(config: &'a ConfigStore, store: &'a Store, lock: &'a RefreshLock) -> Self {
        Host {
            config,
            store,
            lock,
            #[cfg(test)]
            fail_after_vault: false,
        }
    }
}

impl Host<'_> {
    fn load_config(&self) -> Result<Config, CliError> {
        self.config.load()
    }

    fn history(&self, name: &ProfileName, adopted: bool) -> Result<History, CliError> {
        Ok(History::beside(
            &self.config.path()?,
            name.as_str(),
            adopted,
        ))
    }

    /// Whether either of `entries` is in the vault. Reads no keychain item.
    fn holds(&self, entries: &Entries) -> Result<bool, CliError> {
        let vault = self.store.vault();
        Ok(vault.contains(&entries.session)? || vault.contains(&entries.social)?)
    }
}

/// Say what the vault could not attribute to a profile.
fn note_unreadable(unreadable: usize) {
    if unreadable > 0 {
        eprintln!(
            "note: {unreadable} file(s) in tiktok's vault do not decrypt and were left as they \
             are; `{BIN} --profile <NAME> auth logout --forget` on the last profile clears the \
             vault"
        );
    }
}

impl ProfileHost for Host<'_> {
    fn bin(&self) -> &str {
        BIN
    }

    fn load(&self) -> Result<Profiles, CliError> {
        Ok(self.load_config()?.profiles)
    }

    fn save(&self, profiles: &Profiles) -> Result<(), CliError> {
        self.update(&mut |now| {
            *now = profiles.clone();
            Ok(())
        })
    }

    fn update(&self, change: Change<'_>) -> Result<(), CliError> {
        crate::config::update_profiles(self.config, change)
    }

    fn rename_data(&self, from: &ProfileName, to: &ProfileName) -> Result<(), CliError> {
        let cfg = self.load_config()?;
        let entries = Entries::of(&cfg.profiles, from);
        if entries.adopted() {
            // The adopted profile points at the entries, settings and
            // history from before profiles: they stay where they are.
            return Ok(());
        }
        // Every precondition before the first move. The history: both
        // files there is a clash; only the new one there is a history this
        // rename moved before it failed. The vault entries: `rename_profile`
        // checks every target before it writes one, and refuses a different
        // value already under `to`.
        let (old_history, new_history) = (self.history(from, false)?, self.history(to, false)?);
        if old_history.path().exists() && new_history.path().exists() {
            return Err(CliError::Usage(format!(
                "{} exists already; move it aside first",
                new_history.path().display()
            )));
        }
        // The vault first: it is resumable (an entry already under `to` with
        // the same value only has its source removed), and with nothing
        // left under `from` there is nothing to move. Only a profile with a
        // sign-in reads the vault's key.
        if self.holds(&entries)? {
            let moved = self.lock.hold(|| {
                self.store
                    .vault()
                    .rename_profile(from.as_str(), to.as_str())
            })?;
            note_unreadable(moved.unreadable);
        }
        #[cfg(test)]
        if self.fail_after_vault {
            return Err(CliError::Other("injected failure after the vault".into()));
        }
        // Then the history, whose target was checked above: a history
        // already moved is done.
        old_history.move_to(&new_history).map_err(|e| {
            let remedy = format!(
                "the sign-ins are under `{to}` already; `{BIN} profiles rename {from} {to}` \
                 again finishes it"
            );
            e.with_remedy(remedy)
        })
    }

    fn remove_data(&self, name: &ProfileName, legacy: Option<&str>) -> Result<(), CliError> {
        let entries = Entries::of(&self.load_config()?.profiles, name);
        let vault = self.store.vault();
        // Each step finds nothing when it ran before, so a remove that
        // failed partway finishes when run again.
        if legacy.is_some() {
            // The sign-in from before profiles: its bare entries (deleting
            // reads no key), its history, and the top-level settings.
            self.lock.forget(|| {
                vault.delete(&entries.session)?;
                vault.delete(&entries.social)
            })?;
            self.history(name, true)?.remove()?;
            return crate::config::update(self.config, |cfg| {
                // Only while this profile still owns them: the deletes may
                // have waited, and another run changed the config meanwhile.
                if cfg.profiles.legacy_credential(name).is_some() {
                    cfg.legacy = Account::default();
                }
                Ok(())
            });
        }
        if self.holds(&entries)? {
            let removed = self.lock.forget(|| vault.remove_profile(name.as_str()))?;
            note_unreadable(removed.unreadable);
        }
        self.history(name, false)?.remove()?;
        Ok(())
    }

    /// The vault entry `session`: where tiktok kept its sign-in before it
    /// had profiles (with `social-session` beside it for comments), when
    /// either is there. `Vault::contains` looks for the entry's file and
    /// decrypts nothing, so this never reads the keychain and never raises a
    /// dialog.
    fn legacy_credential(&self) -> Result<Option<String>, CliError> {
        Ok(self
            .store
            .has_legacy_sign_in()?
            .then(|| SESSION.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_cli_auth::vault::{MemoryKeys, Vault};
    use pk_cli_config::profile::command::{run, ProfilesCommand};
    use pk_cli_core::CommonArgs;
    use pk_cli_secrets::Secret;

    use crate::store::SOCIAL_SESSION;

    struct Fixture {
        dir: std::path::PathBuf,
        config: ConfigStore,
        store: Store,
        lock: RefreshLock,
    }

    /// A config in `dir`, its lock there too and never in the real home.
    fn config_in(dir: &std::path::Path) -> ConfigStore {
        ConfigStore::new(BIN)
            .with_override(Some(dir.join("config.json")))
            .with_lock_dir(dir)
    }

    fn fixture(name: &str) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("tiktok-profiles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = config_in(&dir);
        let store = Store::with_vault(Vault::new(MemoryKeys::new(), dir.join("vault")));
        let lock = RefreshLock::at(dir.join("token-refresh.lock"));
        Fixture {
            dir,
            config,
            store,
            lock,
        }
    }

    impl Fixture {
        fn host(&self) -> Host<'_> {
            Host::new(&self.config, &self.store, &self.lock)
        }
        fn run(&self, cmd: ProfilesCommand) -> Result<(), CliError> {
            let common = CommonArgs {
                json: true,
                quiet: true,
                ..CommonArgs::default()
            };
            run(&cmd, &self.host(), &common)
        }
        fn names(&self) -> Vec<String> {
            self.host()
                .load()
                .unwrap()
                .names()
                .map(|n| n.to_string())
                .collect()
        }
        fn put(&self, entry: &str) {
            self.store
                .vault()
                .put(entry, &Secret::new("{\"synthetic\":true}"))
                .unwrap();
        }
        fn has(&self, entry: &str) -> bool {
            self.store.vault().contains(entry).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn name(s: &str) -> ProfileName {
        ProfileName::parse(s).unwrap()
    }

    #[test]
    fn a_new_profile_keeps_its_sign_ins_under_its_name() {
        let f = fixture("entries");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        let cfg: Config = f.config.load().unwrap();
        let e = Entries::of(&cfg.profiles, &name("work"));
        assert_eq!(e.session, "work/session");
        assert_eq!(e.social, "work/social-session");
        assert!(!e.adopted());
    }

    #[test]
    fn rename_moves_the_entries_and_the_history() {
        let f = fixture("rename");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("work/session");
        f.put("work/social-session");
        std::fs::write(f.dir.join("history-work.json"), "[]").unwrap();
        f.run(ProfilesCommand::Rename {
            from: "work".into(),
            to: "home".into(),
        })
        .unwrap();
        assert_eq!(f.names(), ["home"]);
        assert!(f.has("home/session") && f.has("home/social-session"));
        assert!(!f.has("work/session") && !f.has("work/social-session"));
        assert!(f.dir.join("history-home.json").exists());
        assert!(!f.dir.join("history-work.json").exists());
    }

    #[test]
    fn a_rename_that_fails_after_the_vault_finishes_when_run_again() {
        let f = fixture("rename-resume");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("work/session");
        f.put("work/social-session");
        std::fs::write(f.dir.join("history-work.json"), "[]").unwrap();
        let rename = ProfilesCommand::Rename {
            from: "work".into(),
            to: "home".into(),
        };
        let common = CommonArgs {
            json: true,
            quiet: true,
            ..CommonArgs::default()
        };
        let mut failing = f.host();
        failing.fail_after_vault = true;
        assert!(run(&rename, &failing, &common).is_err());
        // Half done: the sign-ins moved, the history and the config did not.
        assert_eq!(f.names(), ["work"]);
        assert!(f.has("home/session") && !f.has("work/session"));
        assert!(f.dir.join("history-work.json").exists());
        // The same command again finishes it.
        f.run(rename).unwrap();
        assert_eq!(f.names(), ["home"]);
        assert!(f.has("home/session") && f.has("home/social-session"));
        assert!(!f.has("work/session") && !f.has("work/social-session"));
        assert!(f.dir.join("history-home.json").exists());
        assert!(!f.dir.join("history-work.json").exists());
    }

    #[test]
    fn a_rename_whose_config_write_failed_finishes_when_run_again() {
        // Everything moved and only the config still names `work`.
        let f = fixture("rename-config");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("home/session");
        std::fs::write(f.dir.join("history-home.json"), "[]").unwrap();
        f.run(ProfilesCommand::Rename {
            from: "work".into(),
            to: "home".into(),
        })
        .unwrap();
        assert_eq!(f.names(), ["home"]);
        assert!(f.has("home/session"));
    }

    /// `profiles add` in several runs and a setting written at the same
    /// moment all land, and the 0.1 config is copied whole.
    #[test]
    fn concurrent_config_writes_all_land() {
        const ADDERS: usize = 6;
        let f = fixture("concurrent");
        let old = r#"{"client_key":"awexamplekey0001","username":"example.creator"}"#;
        std::fs::write(f.dir.join("config.json"), old).unwrap();
        let barrier = std::sync::Barrier::new(ADDERS + 1);
        std::thread::scope(|scope| {
            let (f, barrier) = (&f, &barrier);
            for i in 0..ADDERS {
                scope.spawn(move || {
                    barrier.wait();
                    f.run(ProfilesCommand::Add {
                        name: format!("p{i}"),
                    })
                    .unwrap();
                });
            }
            scope.spawn(move || {
                barrier.wait();
                crate::config::update(&config_in(&f.dir), |cfg| cfg.set("port", "53700")).unwrap();
            });
        });
        assert_eq!(f.names().len(), ADDERS);
        let cfg: Config = f.config.load().unwrap();
        assert_eq!(cfg.port, Some(53700));
        assert_eq!(cfg.legacy.username.as_deref(), Some("example.creator"));
        let backup = f.dir.join("config.json.pre-profiles");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), old);
    }

    #[test]
    fn a_remove_run_again_after_its_entries_went_finishes() {
        let f = fixture("remove-resume");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("work/session");
        // A first run deleted the entries and stopped before the config.
        f.store.vault().delete("work/session").unwrap();
        std::fs::write(f.dir.join("history-work.json"), "[]").unwrap();
        f.run(ProfilesCommand::Remove {
            name: "work".into(),
            force: true,
        })
        .unwrap();
        assert!(f.names().is_empty());
        assert!(!f.dir.join("history-work.json").exists());
    }

    #[test]
    fn rename_refuses_onto_another_history_and_moves_nothing() {
        let f = fixture("rename-clash");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("work/session");
        std::fs::write(f.dir.join("history-work.json"), "[]").unwrap();
        std::fs::write(f.dir.join("history-home.json"), "[]").unwrap();
        let err = f
            .run(ProfilesCommand::Rename {
                from: "work".into(),
                to: "home".into(),
            })
            .unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert_eq!(f.names(), ["work"]);
        assert!(f.has("work/session") && !f.has("home/session"));
    }

    #[test]
    fn remove_deletes_only_that_profiles_entries() {
        let f = fixture("remove");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.run(ProfilesCommand::Add {
            name: "home".into(),
        })
        .unwrap();
        f.put("work/session");
        f.put("home/session");
        std::fs::write(f.dir.join("history-work.json"), "[]").unwrap();
        f.run(ProfilesCommand::Remove {
            name: "work".into(),
            force: true,
        })
        .unwrap();
        assert_eq!(f.names(), ["home"]);
        assert!(!f.has("work/session"));
        assert!(f.has("home/session"));
        assert!(!f.dir.join("history-work.json").exists());
    }

    #[test]
    fn adopt_names_the_bare_entries_and_reads_no_key() {
        let keys = std::sync::Arc::new(MemoryKeys::new());
        let f = fixture("adopt");
        let store = Store::with_vault(Vault::new(keys.clone(), f.dir.join("vault2")));
        store
            .vault()
            .put(SESSION, &Secret::new("{\"synthetic\":true}"))
            .unwrap();
        let reads = keys.reads();
        let host = Host::new(&f.config, &store, &f.lock);
        assert_eq!(host.legacy_credential().unwrap().as_deref(), Some(SESSION));
        assert_eq!(keys.reads(), reads, "looking for it read the keychain");

        // The pre-profiles account settings sit at the top level.
        std::fs::write(
            f.dir.join("config.json"),
            r#"{"client_key":"awexamplekey0001","open_id":"_000001","username":"example.creator"}"#,
        )
        .unwrap();
        let common = CommonArgs {
            json: true,
            quiet: true,
            ..CommonArgs::default()
        };
        run(
            &ProfilesCommand::Adopt {
                name: "home".into(),
            },
            &host,
            &common,
        )
        .unwrap();
        let cfg: Config = f.config.load().unwrap();
        let home = name("home");
        assert_eq!(cfg.profiles.legacy_credential(&home), Some(SESSION));
        let e = Entries::of(&cfg.profiles, &home);
        assert_eq!(
            (e.session.as_str(), e.social.as_str()),
            (SESSION, SOCIAL_SESSION)
        );
        assert!(e.adopted());
        assert_eq!(
            cfg.account(&home).unwrap().username.as_deref(),
            Some("example.creator")
        );
        assert_eq!(cfg.client_key.as_deref(), Some("awexamplekey0001"));

        // A rename leaves the entries where they are.
        run(
            &ProfilesCommand::Rename {
                from: "home".into(),
                to: "studio".into(),
            },
            &host,
            &common,
        )
        .unwrap();
        assert!(store.vault().contains(SESSION).unwrap());
        let cfg: Config = f.config.load().unwrap();
        assert_eq!(
            cfg.account(&name("studio")).unwrap().open_id.as_deref(),
            Some("_000001")
        );

        // Remove deletes them and the top-level settings, and keeps the app.
        run(
            &ProfilesCommand::Remove {
                name: "studio".into(),
                force: true,
            },
            &host,
            &common,
        )
        .unwrap();
        assert!(!store.vault().contains(SESSION).unwrap());
        let cfg: Config = f.config.load().unwrap();
        assert!(cfg.profiles.is_empty());
        assert_eq!(cfg.legacy, Account::default());
        assert_eq!(cfg.client_key.as_deref(), Some("awexamplekey0001"));
    }

    #[test]
    fn adopt_with_no_earlier_sign_in_is_a_usage_error() {
        let f = fixture("adopt-none");
        let err = f
            .run(ProfilesCommand::Adopt {
                name: "home".into(),
            })
            .unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(f.names().is_empty());
    }
}
