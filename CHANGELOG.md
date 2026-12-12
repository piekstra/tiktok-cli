# Changelog

## 0.2.0

### Changed (breaking for callers)

- **`--profile <NAME>` is required** on every command that acts on an
  account or its credentials: `auth login|status|logout|set-client|key`,
  `account`, `accounts list`, `posts create|status|list|get`,
  `comments list|unanswered|reply`, `social tools|call` and `api`. Without
  it the command exits 2 before reading the vault or reaching TikTok, and
  lists the profiles there are (or names `tiktok profiles add <NAME>` when
  there are none). There is no default profile, no environment variable,
  and a lone profile is never picked. Callers, scheduled jobs included, must
  pass it: `tiktok --profile <NAME> posts create …`.
- Still without `--profile`: `--help`, `--version`, `info`, `registration`,
  `config path|show|set|unset` (the app's settings, which every profile
  shares), `profiles …`, `self-update` and `completions`.
- `auth logout --forget` removes that profile's sign-ins and settings. It
  clears the vault (the client secret and the key) only when no other
  profile holds a sign-in, and says which profiles kept it otherwise
  (`vault_kept_for`).
- `auth status`, `auth login` and `auth logout` answer with `profile`.
- Messages that name a command include the profile, e.g.
  `tiktok --profile work auth login --comments`.

### Added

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

### Other

- cli-common v0.49.0, up from v0.46.0.
