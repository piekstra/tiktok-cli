# Security

## What tiktok keeps

| What | Where |
|---|---|
| The app's client key, the loopback port, the scopes, the account's open id, username and display name, the scopes TikTok granted, the Social MCP client id and its redirect | `~/.config/tiktok/config.json` (owner-only) |
| The posting history: publish id, file name, SHA-256, caption, status | `~/.config/tiktok/history.json` (owner-only) |
| The app's client secret | the vault entry `client-secret` |
| The posting sign-in (access and refresh token) | the vault entry `session` |
| The comments sign-in | the vault entry `social-session` |
| The vault's key | the Keychain, service `piekstra.tiktok`, account `vault-key` |

The vault is encrypted owner-only files under `~/.config/tiktok/vault/`
(cli-common's `pk_cli_auth::vault`). Nothing secret goes on argv, into the
environment or into a log; the client secret is read from standard input.
TikTok's guidelines forbid shipping a client secret in open-source code, so
none is in this repository: each install uses its owner's app.

## Renewal

The posting access token lasts two hours and the comments token a day. Both
are renewed under the family's refresh lock
(`~/.config/tiktok/token-refresh.lock`), so two tiktok processes never
renew at once. TikTok rotates the posting refresh token on every renewal,
and the new one is stored before the old one is used again.

## Uploads

An upload address is a credential for an hour. tiktok sends the video to it
as TikTok gave it, sends no token with it, and never logs it.

## Revoking

`tiktok auth logout --revoke` revokes the sign-ins at TikTok and removes
them; `--comments` limits that to the comments sign-in. `--forget` also
removes the client secret and the vault's key. A sign-in can also be
removed in the TikTok app under Settings, Security, Manage app permissions.

## Reporting

Report a vulnerability privately through GitHub's "Report a vulnerability"
on this repository.
