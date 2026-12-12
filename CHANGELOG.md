# Changelog

## 0.2.0

### Changed (breaking for callers)

- **`--profile <NAME>` is required** on every command that acts on an
  account or its credentials: `auth login|status|logout|key`,
  `account`, `accounts list`, `posts create|status|list|get`,
  `comments list|unanswered|reply`, `social tools|call` and `api`. Without
  it the command exits 2 before reading the vault or reaching TikTok, and
  lists the profiles there are (or names `tiktok profiles add <NAME>` and
  `tiktok profiles adopt <NAME>` when there are none). There is no default profile, no environment variable,
  and a lone profile is never picked. Callers, scheduled jobs included, must
  pass it: `tiktok --profile <NAME> posts create …`.
- Still without `--profile`: `--help`, `--version`, `info`, `registration`,
  `config path|show|set|unset` and `auth set-client` (the app's settings
  and client secret, which every profile shares), `profiles …`,
  `self-update` and `completions`.
- `auth logout --forget` removes that profile's sign-ins and settings. It
  clears the vault (the client secret and the key) only when no other
  sign-in is left in it: a profile's (`vault_kept_for`), the 0.1 one while
  no profile has adopted it (`unadopted_sign_in_kept`), or one no profile
  names, such as a half-finished rename's (`unclaimed_entries_kept`).
  The check and the clear run under the refresh lock, with the config read
  inside it.
- `auth status`, `auth login` and `auth logout` answer with `profile`.
- Messages that name a command include the profile, e.g.
  `tiktok --profile work auth login --comments`.

### Added

- The first time 0.2 writes a config 0.1 wrote, it keeps a copy as
  `~/.config/tiktok/config.json.pre-profiles`. See "Rolling back". After a
  rollback, the next upgrade replaces it with what 0.1 left then.
  0.2 marks every config it writes with `config_version`; a config with none
  is 0.1's. `auth logout --forget` and `profiles remove` of the adopted
  profile take the account's details out of the copy.
- `profiles rename` and `profiles remove` can be run again after a failure
  partway: every check comes before the first move, and a step already done
  counts as done.

- `tiktok profiles list|add|rename|remove|adopt` (cli-common's
  `ProfilesCommand`; `profile-list/v1`, `profile-change/v1`).
- Each profile keeps its own sign-ins (vault entries `<profile>/session`
  and `<profile>/social-session`), account settings (`profiles.<profile>`
  in the config) and post history (`history-<profile>.json`). One TikTok
  app (client key and secret) serves every profile.

### Upgrading from 0.1

The sign-in 0.1 stored stays where it is. Name it once, at the keyboard:

```sh
tiktok profiles adopt <NAME>
tiktok --profile <NAME> auth key
tiktok --profile <NAME> auth status --check
```

`adopt` looks for the bare `session` and `social-session` vault entries by
file and reads no keychain item. The adopted profile keeps reading those
entries, the account keys at the top of the config and `history.json`; its
first sign-in or logout moves the account keys under `profiles.<NAME>`.

While 0.1 left a sign-in or a post history that no profile has adopted:

- `profiles add` says so on stderr and names `profiles adopt`.
- `posts create` checks 0.1's `history.json` too, and refuses a video it
  holds unless `--again` is given, so signing in again instead of adopting
  does not post it twice. It skips the check when 0.1's account is known to
  be a different one.
- `profiles adopt` takes a history alone, when 0.1 was signed out.

### Rolling back to 0.1

0.1 does not know `profiles`. It loads a 0.2 config, ignores the key, and
drops it on its next write. To go back:

1. Install 0.1.
2. Restore the 0.1 config: `cp ~/.config/tiktok/config.json.pre-profiles
   ~/.config/tiktok/config.json`. Settings changed under 0.2 since (`config
   set`) are lost with it; set them again.
   After the adopted profile was removed or forgotten, the copy holds only
   the app's settings.
3. The profile that adopted the 0.1 sign-in used the bare `session`,
   `social-session` and `history.json` in place, so 0.1 finds them, unless
   that profile was removed or forgot its sign-in: then run `tiktok auth
   login` (and `auth login --comments`) again.
4. Sign-ins of profiles added under 0.2 (`<profile>/session`) stay in the
   vault, unseen by 0.1. `tiktok auth logout --forget` under 0.1 removes
   them with everything else.

With no `config.json.pre-profiles`, 0.2 never wrote the config or started it
itself, and there is nothing to restore.

### Other

- `auth set-client` stores the client secret under the token renewal's lock,
  so a `logout --forget` in another run does not delete it.
- cli-common v0.51.0, up from v0.46.0.
- Every config write is a locked read-modify-write (cli-common's
  `ConfigStore::update`), so two runs writing at once both land. The lock is
  the empty file `~/.config/tiktok/config.json.lock`. A run that cannot get
  it within 10 seconds exits 5 with the config unchanged. 0.1 takes no lock:
  the protection starts once every copy of tiktok in use is 0.2.
- `auth login`, `auth logout`, `profiles rename` and `profiles remove` exit
  1, naming what to run, when another run renamed, removed or changed the
  profile while they worked.
- `auth login` keeps a new sign-in and its account's details together: when
  the details cannot be written, the sign-in stored before is put back. It
  is refused when the TikTok app was changed while it ran.
- `posts create` stops before the upload when its profile was renamed,
  removed or signed in to another account meanwhile, or when another run has
  just sent the same video. A post history moves or goes with its profile in
  the same locked step.
- A post TikTok already took no longer fails when its history record cannot
  be updated: it warns.
- `profiles rename` and `profiles remove` hold the token renewal's lock
  while the sign-ins move or go.
