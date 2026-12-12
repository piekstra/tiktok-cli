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

use std::cell::RefCell;
use std::path::Path;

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
    /// The post history to move or remove when the config change commits.
    pending: RefCell<Option<Pending>>,
    /// A test's injected failure after the vault step of a rename.
    #[cfg(test)]
    fail_after_vault: bool,
}

/// A profile's post history follows its name in the same locked step as the
/// config, where `posts create` writes it too ([`crate::commands::Ctx`]): a
/// post running meanwhile never leaves a record under a name that is gone.
enum Pending {
    Rename(ProfileName, ProfileName),
    Remove { name: ProfileName, adopted: bool },
}

impl<'a> Host<'a> {
    pub fn new(config: &'a ConfigStore, store: &'a Store, lock: &'a RefreshLock) -> Self {
        Host {
            config,
            store,
            lock,
            pending: RefCell::new(None),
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
        Ok(self.store.sign_ins_at(entries)? > 0)
    }

    /// Under the config's lock, with the change made to `now` and not yet
    /// written: the history follows. Already moved or gone is done.
    fn settle_history(&self, now: &Profiles) -> Result<(), CliError> {
        match &*self.pending.borrow() {
            Some(Pending::Rename(from, to)) if !now.contains(from) && now.contains(to) => self
                .history(from, false)?
                .move_to(&self.history(to, false)?)
                .map_err(|e| {
                    let remedy = format!(
                        "the sign-ins are under `{to}` already; `{BIN} profiles rename {from} \
                         {to}` again finishes it"
                    );
                    e.with_remedy(remedy)
                }),
            Some(Pending::Remove { name, adopted }) if !now.contains(name) => {
                // `history.json` is another profile's when the adopted one
                // was renamed meanwhile.
                if !adopted || now.legacy_owner().is_none() {
                    self.history(name, *adopted)?.remove()?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Say what the vault could not attribute to a profile.
fn note_unreadable(unreadable: usize, vault: &Path) {
    if unreadable > 0 {
        eprintln!(
            "note: {unreadable} file(s) in {} do not decrypt and were left as they are; \
             signing in again replaces a profile's own, and any other can be deleted there",
            vault.display()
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
        crate::config::update_profiles(self.config, &mut |now| {
            change(now)?;
            self.settle_history(now)
        })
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
        // sign-in reads the vault's key. `hold`, never `forget`: the move runs
        // once, after a renewal in flight has stored what it fetched.
        let moved = self.lock.hold(|| {
            if !self.holds(&entries)? {
                return Ok(None);
            }
            self.store
                .vault()
                .rename_profile(from.as_str(), to.as_str())
                .map(Some)
        })?;
        note_unreadable(moved.map_or(0, |m| m.unreadable), self.store.vault().dir());
        #[cfg(test)]
        if self.fail_after_vault {
            return Err(CliError::Other("injected failure after the vault".into()));
        }
        // The history, whose target was checked above, moves with the config.
        *self.pending.borrow_mut() = Some(Pending::Rename(from.clone(), to.clone()));
        Ok(())
    }

    fn remove_data(&self, name: &ProfileName, legacy: Option<&str>) -> Result<(), CliError> {
        let entries = Entries::of(&self.load_config()?.profiles, name);
        let vault = self.store.vault();
        // Each step finds nothing when it ran before, so a remove that
        // failed partway finishes when run again. The history goes with the
        // config.
        *self.pending.borrow_mut() = Some(Pending::Remove {
            name: name.clone(),
            adopted: legacy.is_some(),
        });
        if legacy.is_some() {
            // The sign-in from before profiles: its bare entries (deleting
            // reads no key), its history, and the top-level settings.
            self.lock.forget(|| {
                vault.delete(&entries.session)?;
                vault.delete(&entries.social)
            })?;
            crate::config::update(self.config, |cfg| {
                // Only while this profile still owns them: the deletes may
                // have waited, and another run changed the config meanwhile.
                if cfg.profiles.legacy_credential(name).is_some() {
                    cfg.legacy = Account::default();
                }
                Ok(())
            })?;
            return crate::config::scrub_pre_profiles(&self.config.path()?);
        }
        if self.holds(&entries)? {
            let removed = self.lock.forget(|| vault.remove_profile(name.as_str()))?;
            note_unreadable(removed.unreadable, vault.dir());
        }
        Ok(())
    }

    /// The vault entry `session`: where tiktok kept its sign-in before it
    /// had profiles (with `social-session` beside it for comments), when
    /// either is there, or when only 0.1's post history is (it was signed
    /// out): the profile that adopts it keeps that history, and its next
    /// `auth login` stores the sign-in in the entry. `Vault::contains` looks
    /// for the entry's file and decrypts nothing, so this never reads the
    /// keychain and never raises a dialog.
    fn legacy_credential(&self) -> Result<Option<String>, CliError> {
        let history = History::before_profiles(&self.config.path()?);
        let kept = self.store.has_legacy_sign_in()? || history.path().exists();
        Ok(kept.then(|| SESSION.to_string()))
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
    fn a_rename_waits_for_a_renewal_and_moves_what_it_stored() {
        let f = fixture("rename-renewal");
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        f.put("work/session");
        let renewed = "{\"synthetic\":\"renewed\"}";
        let (held, wait) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let f = &f;
            scope.spawn(move || {
                // Another run's renewal: it holds the lock from the read of
                // the sign-in to the write of the new one.
                RefreshLock::at(f.dir.join("token-refresh.lock"))
                    .hold(|| {
                        held.send(()).unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        f.store.vault().put("work/session", &Secret::new(renewed))
                    })
                    .unwrap();
            });
            wait.recv().unwrap();
            f.run(ProfilesCommand::Rename {
                from: "work".into(),
                to: "home".into(),
            })
            .unwrap();
        });
        assert_eq!(f.names(), ["home"]);
        assert!(!f.has("work/session"));
        let moved = f.store.vault().get("home/session").unwrap().unwrap();
        assert_eq!(moved.expose(), renewed);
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
    fn adopt_takes_a_history_left_without_a_sign_in() {
        let f = fixture("adopt-history");
        std::fs::write(f.dir.join("history.json"), "[]").unwrap();
        f.run(ProfilesCommand::Adopt {
            name: "home".into(),
        })
        .unwrap();
        let cfg: Config = f.config.load().unwrap();
        assert!(Entries::of(&cfg.profiles, &name("home")).adopted());
    }

    #[test]
    fn removing_the_adopted_profile_scrubs_the_rollback_copy() {
        let f = fixture("remove-scrub");
        f.put(SESSION);
        let copy = f.dir.join("config.json.pre-profiles");
        std::fs::write(
            f.dir.join("config.json"),
            r#"{"client_key":"awexamplekey0001","port":53700,"open_id":"_000001","username":"example.creator","social_client_id":"client-1"}"#,
        )
        .unwrap();
        f.run(ProfilesCommand::Adopt {
            name: "home".into(),
        })
        .unwrap();
        assert!(std::fs::read_to_string(&copy)
            .unwrap()
            .contains("example.creator"));
        // Another profile's removal leaves the copy alone.
        f.run(ProfilesCommand::Add {
            name: "work".into(),
        })
        .unwrap();
        let remove = |name: &str| {
            f.run(ProfilesCommand::Remove {
                name: name.into(),
                force: true,
            })
            .unwrap()
        };
        remove("work");
        assert!(std::fs::read_to_string(&copy)
            .unwrap()
            .contains("example.creator"));
        remove("home");
        let left: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&copy).unwrap()).unwrap();
        assert_eq!(
            left,
            serde_json::json!({"client_key": "awexamplekey0001", "port": 53700})
        );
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
