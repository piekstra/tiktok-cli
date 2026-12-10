# Fixtures

Every file here is invented. None is a capture of a real account: no
username, id, token, comment or address in them belongs to anyone.

- `tiktok/` follows TikTok's Login Kit, Display API and Content Posting API
  references (docs/api.md links each page): the `{data, error}` envelope
  whose `error.code` is `ok` on success, a posting cap answered as HTTP 200
  with an error code, `publicaly_available_post_id` spelled as TikTok
  spells it and holding numbers, and the flat token answer.
- `social/` follows TikTok's Social MCP server and the Accounts API it
  wraps: JSON-RPC answers whose tool result is the Accounts API's
  `{code, message, request_id, data}` envelope as text, comment ids as
  strings at the top level and as numbers inside `reply_list`.

Rules for adding one:

- Usernames end in `.example` (`pixel.example`), open ids are
  `_0000…`, ids are mostly zeros (`7000000000000000001`), times are round
  (`1800000000`), tokens say `synthetic`, and every address is
  `www.tiktok.com` or at an `.example` host.
- Keep the structure of the real answer exactly: keys, nesting, types, and
  null versus absent. Replace every value that identifies a person or an
  account.
- Never commit a raw capture: an upload URL is a live credential for an
  hour. `tests/no_personal_data.rs` checks every tracked file for
  personal-data shapes and every fixture identity for the shapes above.
