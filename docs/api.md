# TikTok's APIs as tiktok uses them

Read December 2026. tiktok uses three surfaces:

| Surface | Host | Sign-in | Used for |
|---|---|---|---|
| Login Kit, Display API, Content Posting API | `open.tiktokapis.com` | `auth login`: the owner's developer app | posting, posts and counts, the account |
| Social MCP server | `business-api.tiktok.com/open_mcp/tt-ads-mcp-organic-social` | `auth login --comments`: no app | comments and replies |

The Login Kit API has no comment endpoints and no comment scope. The
Accounts API on business-api.tiktok.com does, but it onboards only companies
as developers, needs a separate access application, and takes only `https`
redirects without a port. The Social MCP server wraps the same Accounts API
endpoints behind OAuth 2.1 with dynamic registration and a loopback
redirect. TikTok released it on 2026-11-06.

## Login Kit (Desktop)

- Authorize: `https://www.tiktok.com/v2/auth/authorize/` with `client_key`
  (not `client_id`), `response_type=code`, `scope` **comma-separated**,
  `redirect_uri`, `state`, `code_challenge`, `code_challenge_method=S256`.
- **PKCE for Desktop is hex**: the challenge is the lowercase hex SHA-256
  of the verifier, not base64url. `src/oauth.rs` has the test vector.
- Redirect URIs: `http://localhost` or `http://127.0.0.1` with a port (or
  `*`), at most 10. TikTok's examples end in `/`. cli-common's listener
  answers `/callback` exactly, so the registered URI is
  `http://127.0.0.1:53690/callback` with no trailing slash.
- Token: `POST /v2/oauth/token/`, form-encoded, with `client_key`,
  `client_secret`, `code`, `grant_type`, `redirect_uri`, `code_verifier`.
  **`client_secret` goes on every token, refresh and revoke call**. TikTok's
  guidelines forbid embedding it in open-source code, so each install brings
  its own (`auth set-client --stdin`).
- The answer is flat: `access_token`, `expires_in` (7,200 s), `refresh_token`,
  `refresh_expires_in` (180 days), `open_id`, `scope`, `token_type`.
  Refresh tokens **rotate**: every refresh answers a new one, which is
  stored at once under the refresh lock.
- Errors are `{error, error_description, log_id}`, sometimes with HTTP 200.
- Revoke: `POST /v2/oauth/revoke/` with `client_key`, `client_secret`,
  `token`.

## The `{data, error}` envelope

Every open.tiktokapis.com API answer is `{data, error: {code, message,
log_id}}`. **`error.code` decides, not the HTTP status**: `ok` is success,
and posting caps arrive as HTTP 200 with an error code. `src/client.rs`
maps codes to exit codes:

| Code | Exit |
|---|---|
| `access_token_invalid` | 3, renewed once first |
| `scope_not_authorized`, `scope_permission_missed` | 3 `scope_missing` |
| `spam_risk_too_many_posts`, `spam_risk_too_many_pending_share`, `spam_risk_user_banned_from_posting`, `reached_active_user_cap`, `unaudited_client_can_only_post_to_private_accounts` | 5 `posting_refused` |
| `privacy_level_option_mismatch` | 2 |
| `invalid_publish_id`, `token_not_authorized_for_specified_publish_id` | 4 |
| `invalid_param` and `invalid_params` (both spellings occur), `invalid_file_upload` | 5 `bad_request` |

## Display API

- `GET /v2/user/info/?fields=…`. The fields a scope reaches: `user.info.basic`
  gives open_id, union_id, avatar_url, display_name; `user.info.profile` gives
  username, bio_description, profile_deep_link, is_verified;
  `user.info.stats` gives follower_count, following_count, likes_count,
  video_count. Asking for a field outside the granted scopes is an error,
  so tiktok asks only for the granted ones.
- `POST /v2/video/list/?fields=…` with `{max_count ≤ 20, cursor}`. The
  answer is `{videos, cursor, has_more}`, newest first; `cursor` is a
  millisecond timestamp.
- `POST /v2/video/query/?fields=…` with `{filters: {video_ids: [≤ 20]}}`.
- **Public posts only.** Private (only-me) posts and drafts are never
  listed, so `post-list/v1` always carries the `public-only` warning.
- `share_url` carries tracking parameters; tiktok drops the query.
- 600 requests per minute per endpoint.

## Content Posting API

- `POST /v2/post/publish/creator_info/query/` (20/min): the nickname,
  username, `privacy_level_options`, `comment_disabled`, `duet_disabled`,
  `stitch_disabled`, `max_video_post_duration_sec`. TikTok's guidelines
  require a client to read it before each direct post, show the account,
  offer only its privacy levels, and stop when it answers a cap.
- Direct post: `POST /v2/post/publish/video/init/` (6/min, scope
  `video.publish`). It takes `post_info`: `privacy_level`, `title` (the
  caption, at most 2,200 **UTF-16 units**), `disable_duet`, `disable_stitch`,
  `disable_comment`, `video_cover_timestamp_ms`, `brand_content_toggle`,
  `brand_organic_toggle`, `is_aigc`. It also takes `source_info: {source:
  FILE_UPLOAD, video_size, chunk_size, total_chunk_count}`. The answer is
  `publish_id` and `upload_url`, which is valid for an hour.
- Draft: `POST /v2/post/publish/inbox/video/init/` (scope `video.upload`),
  `source_info` only. **A draft takes no caption, privacy or settings**.
  At most 5 pending drafts per account per 24 hours.
- Upload: `PUT upload_url` with `Content-Type` (video/mp4, video/quicktime,
  video/webm), `Content-Length` and `Content-Range: bytes a-b/total`. Each
  chunk answers 206 and the last 201. Chunks are 5 to 64 MB. The last chunk
  takes the remainder, up to 128 MB. `total_chunk_count` is
  `floor(size / chunk_size)`. A file of 64 MB or less goes as one chunk
  (`src/media.rs`). No `Authorization` header goes to `upload_url`, and the
  address is used as given.
- `POST /v2/post/publish/status/fetch/` (30/min) with `{publish_id}`. The
  `status` is `PROCESSING_UPLOAD`, `PROCESSING_DOWNLOAD`,
  `SEND_TO_USER_INBOX`, `PUBLISH_COMPLETE` or `FAILED` (with
  `fail_reason`). **`publicaly_available_post_id`** is spelled that way and
  is a list of int64s. It is set only for a public post that passed
  moderation, so an only-me post never gets an id.
- The post's address is `https://www.tiktok.com/@{username}/video/{id}`.
  This is inferred from share URLs, not a documented template.
- **No scheduling field exists** in any init request.
- Unaudited apps: Direct Post is `SELF_ONLY` only, the account must be
  private when posting (else 403
  `unaudited_client_can_only_post_to_private_accounts`), and at most 5
  posting users per 24 hours. A direct post is capped at about 15 per
  account per day across all apps.
- The audit excludes this tool's use. Its rules list "A utility tool to
  help upload contents to the account(s) you or your team manages" as not
  acceptable. App review says "Apps must not be for private or personal
  use."

## Social MCP server (comments)

- Discovery: `…/oauth/.well-known/openid-configuration`. The endpoints are
  `…/oauth/tiktok/{authorize,token,register,revoke}` under the server's
  path; `src/social.rs` builds them from it.
- Registration (RFC 7591): `POST …/register` with
  `token_endpoint_auth_method: none`, the authorization-code and refresh
  grants, and the loopback redirect. tiktok registers once and keeps the
  `client_id` in the config with the redirect it was registered for. A
  sign-in on another port registers again.
- Authorize: standard OAuth 2.1, plus `resource=<the server URL>` (RFC
  8707). **PKCE here is base64url**, unlike Login Kit's hex. `http`
  loopback redirects are allowed "for local testing".
- Token: form-encoded, public client (`client_id`, no secret), `resource`
  again. Access tokens last a day and refresh tokens a year. The answer
  names `refresh_token_expires_in`, where Login Kit names
  `refresh_expires_in`.
- Calls: JSON-RPC 2.0 over Streamable HTTP, with `Authorization: Bearer`.
  `initialize` comes first (its `Mcp-Session-Id` header goes on every later
  request), then `notifications/initialized`, `tools/list` and `tools/call`.
  An answer may be JSON or a `text/event-stream`; tiktok reads both. A 404
  with a session means the session is gone, and tiktok starts another once.
- A tool's result is the Accounts API envelope **as text**:
  `result.content[0].text` is `{"code":0,"message":"OK","request_id":…,
  "data":{…}}`. `code` decides: 0 is success; 40100 is throttled (wait five
  minutes); 40102, 40104 and 40105 are a refused token, renewed once;
  40001, 40002 and 40006 are bad arguments.
- Tools tiktok calls, and the endpoints they wrap:

| Tool | Endpoint | tiktok uses it for |
|---|---|---|
| `account_user_post_list_get` | `/business/video/list/` | the newest posts, for `comments unanswered` |
| `account_user_comment_list_get` | `/business/comment/list/` | a post's comments, each with up to 3 replies |
| `account_user_comment_reply_list_get` | `/business/comment/reply/list/` | the rest of a thread |
| `account_user_comment_reply_create` | `/business/comment/reply/create/` | `comments reply` |

- **Arguments follow each tool's `inputSchema`**. tiktok sends only the
  arguments a tool names. It adds `business_id` (the `open_id` the token
  answered) where the schema asks for it. A required argument it cannot
  fill is an error before the call. `tiktok --profile <NAME> social tools --json` shows the
  schemas.
- Comments: `comment_id` is a string at the top level and a **number** inside
  `reply_list`; tiktok reads both. `owner` marks the account's own comments
  and `liked` whether the account liked one. `create_time` is epoch seconds
  as a string. `status` is `PUBLIC` or `HIDDEN`. `max_count` is at most 30,
  and the API may answer fewer with `has_more` still set. Past 500 comments a
  page may repeat one, so tiktok drops repeats.
- `sort_order` is the parameter's name (one SDK sends `sort_type`). Replies
  take up to 1,200 characters since 2026-08-07; the limit was 150 before that.
- The reply endpoint accepts other accounts' videos too. tiktok replies only
  after finding the comment through `comment_list`, which lists comments
  only on the account's own videos.
- "Tool availability may vary by region and account configuration." `auth
  login --comments` reports the tools it needs that the server does not offer.
- 6 requests per second per tool per user.
- Not confirmed against the live server: whether every account type gets
  the comment tools, whether the tools take `business_id` or read it from
  the token, and whether the token answer carries `open_id`. The first
  `auth login --comments` answers all three.

## Sources

- Login Kit for Desktop: https://developers.tiktok.com/doc/login-kit-desktop
- Token management: https://developers.tiktok.com/doc/oauth-user-access-token-management
- Scopes: https://developers.tiktok.com/doc/tiktok-api-scopes
- Display API: https://developers.tiktok.com/doc/display-api-overview
- Content Posting API: https://developers.tiktok.com/doc/content-posting-api-get-started
- Direct Post reference: https://developers.tiktok.com/doc/content-posting-api-reference-direct-post
- Upload reference: https://developers.tiktok.com/doc/content-posting-api-reference-upload-video
- Media transfer: https://developers.tiktok.com/doc/content-posting-api-media-transfer-guide
- Status: https://developers.tiktok.com/doc/content-posting-api-reference-get-video-status
- Content Sharing Guidelines: https://developers.tiktok.com/doc/content-sharing-guidelines
- Rate limits: https://developers.tiktok.com/doc/tiktok-api-v2-rate-limit
- Social MCP server: https://business-api.tiktok.com/portal/docs/tiktok-social-mcp-server/v1.3
- Custom-agent OAuth: https://business-api.tiktok.com/portal/docs/how-to-connect-a-custom-agent-to-tiktok-social-mcp-server-as-a-developer/v1.3
- Comments: https://business-api.tiktok.com/portal/docs/get-comments-on-an-owned-video/v1.3
- Replies: https://business-api.tiktok.com/portal/docs/reply-to-an-existing-comment-on-an-owned-video/v1.3
