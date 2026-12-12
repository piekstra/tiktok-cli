//! `tiktok auth login|status|logout|set-client|key`.

use std::io::Read;
use std::time::Duration;

use pk_cli_auth::oauth::{
    self as shared, AuthorizationCodeFlow, ClientAuth, ClientMetadata, LoopbackListener,
    OAuthClient, TokenSet,
};
use pk_cli_core::transport::{HttpRequest, Transport};
use pk_cli_core::{block_on, output, CliError, Reason};
use pk_cli_secrets::Secret;
use serde_json::{json, Value};

use super::{same_profile, Ctx};
use crate::cli::{AuthCmd, LoginArgs, LogoutArgs, SetClientArgs, StatusArgs};
use crate::config::check_client_key;
use crate::oauth::{self, Pkce};
use crate::social::{self, Endpoints, Social};
use crate::{client, now, tiktok, BIN};

pub fn run(ctx: &Ctx, cmd: &AuthCmd) -> Result<(), CliError> {
    match cmd {
        AuthCmd::Login(a) => login(ctx, a),
        AuthCmd::Status(a) => status(ctx, a),
        AuthCmd::Logout(a) => logout(ctx, a),
        AuthCmd::SetClient(a) => set_client(ctx, a),
        AuthCmd::Key(a) => {
            let store = ctx.store()?;
            let code = store.vault().check_key(a)?.emit(ctx.json());
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
}

fn login(ctx: &Ctx, a: &LoginArgs) -> Result<(), CliError> {
    if a.timeout == 0 {
        return Err(CliError::Usage(
            "--timeout must be at least 1 minute".into(),
        ));
    }
    if a.comments {
        return login_comments(ctx, a);
    }
    let cfg = ctx.config()?;
    let (profile, entries) = (ctx.profile()?, ctx.entries()?);
    let scopes = match &a.scopes {
        Some(s) => tiktok::parse_scopes(s)?,
        None => cfg.scopes()?,
    };
    ctx.client_key(&cfg)?;
    let lock = ctx.lock()?;
    lock.before_signin()?;
    let store = ctx.profile_store()?;
    let app = ctx.app(&cfg, &store)?;
    let hosts = ctx.hosts();

    let listener = LoopbackListener::bind_port(BIN, cfg.port())?;
    let redirect_uri = listener.redirect_uri();
    let pkce = Pkce::generate()?;
    let url = oauth::authorize_url(
        &hosts.authorize_url,
        &app.client_key,
        &scopes,
        &redirect_uri,
        &pkce,
    );
    let opened = !a.no_browser && shared::open_browser(&url);
    if opened {
        ctx.note(format!(
            "Sign in to TikTok in the browser and allow tiktok. Waiting up to {} minutes.",
            a.timeout
        ));
    } else {
        // The address carries no secret: PKCE keeps the code useless to
        // anyone but this process.
        eprintln!("Open this address to sign in:\n{url}");
    }
    let code = listener.wait_for_code_with(
        pkce.state.expose(),
        None,
        Duration::from_secs(a.timeout * 60),
        |reason| eprintln!("{reason}. Still waiting; press Ctrl-C to start again."),
    )?;

    let transport = pk_cli_http::BlockingTransport::new()?;
    let token_url = format!("{}{}", hosts.api, tiktok::TOKEN_PATH);
    let answer = oauth::exchange_code(&transport, &token_url, &app, &code, &redirect_uri, &pkce)?;
    let tokens = TokenSet::from_response(answer, now(), None);
    if tokens.refresh_token.is_none() {
        return Err(CliError::Upstream(
            "TikTok gave no refresh token, so the sign-in would last two hours".into(),
        )
        .with_remedy(format!("`{}` again", crate::cmd("auth login"))));
    }
    let granted = tokens.scope.clone().unwrap_or_default();

    // Read the account with the new token before storing it, so a sign-in
    // that cannot read even the basics is not kept.
    let user = user_info(&transport, &hosts.api, &tokens.access_token, &granted)?;
    lock.store_signin(|| {
        // The sign-in waited on a person: store it only for a profile that
        // is still there.
        same_profile(&ctx.config()?, &profile, &entries)?;
        store.set_session(&tokens)
    })?;

    let acct = ctx.update_account(&profile, &entries, |acct| {
        acct.open_id = str_field(&user, "open_id").or_else(|| {
            tokens
                .extra
                .get("open_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        acct.username = str_field(&user, "username");
        acct.display_name = str_field(&user, "display_name");
        acct.granted_scopes = Some(granted.clone());
        Ok(())
    })?;

    let asked: Vec<&str> = scopes.split(',').collect();
    let not_granted: Vec<&str> = asked
        .iter()
        .copied()
        .filter(|s| !tiktok::granted(&granted, s))
        .collect();
    output::emit(
        ctx.json(),
        "auth-login",
        json!({
            "stored": true,
            "verified": true,
            "profile": profile.as_str(),
            "open_id": acct.open_id,
            "username": acct.username,
            "display_name": acct.display_name,
            "scope": granted,
            "not_granted": not_granted,
            "expires_at": tokens.expires_at_rfc3339(),
            "refresh_expires_at": refresh_expires_at(&tokens),
        }),
        |v| {
            println!(
                "Signed in as {} ({}).",
                v["display_name"].as_str().unwrap_or("-"),
                v["username"]
                    .as_str()
                    .map(|u| format!("@{u}"))
                    .unwrap_or_else(|| "username not granted".into())
            );
            if let Some(m) = v["not_granted"].as_array().filter(|m| !m.is_empty()) {
                let names: Vec<&str> = m.iter().filter_map(Value::as_str).collect();
                println!(
                    "Not granted: {}. Sign in again and allow them, or add them to the app.",
                    names.join(", ")
                );
            }
        },
    );
    Ok(())
}

/// The comments sign-in: TikTok's Social MCP server, as a public client it
/// registers once (RFC 7591), PKCE and the loopback redirect.
fn login_comments(ctx: &Ctx, a: &LoginArgs) -> Result<(), CliError> {
    let port = ctx.config()?.port();
    let (profile, acct) = ctx.account()?;
    let entries = ctx.entries()?;
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let lock = ctx.lock()?;
    lock.before_signin()?;
    let store = ctx.profile_store()?;
    let endpoints = Endpoints::at(&ctx.hosts().social);
    let transport = pk_cli_http::BlockingTransport::new()?;
    let oauth_client = OAuthClient::new(&transport, BIN, env!("CARGO_PKG_VERSION"));

    let registered = acct
        .social_client_id
        .clone()
        .filter(|_| acct.social_redirect_uri.as_deref() == Some(redirect.as_str()));
    let client_id = match registered {
        Some(id) => id,
        None => {
            let metadata = ClientMetadata::native_public("tiktok-cli", vec![redirect.clone()])
                .software("tiktok-cli", env!("CARGO_PKG_VERSION"));
            let client = block_on(oauth_client.register(&endpoints.register, &metadata, None))?;
            let id = client.client_id.clone();
            // Kept at once: a sign-in that stops here reuses it next time.
            ctx.update_account(&profile, &entries, |acct| {
                acct.social_client_id = Some(id.clone());
                acct.social_redirect_uri = Some(redirect.clone());
                Ok(())
            })?;
            id
        }
    };

    let pending = AuthorizationCodeFlow::new(BIN, &endpoints.authorize, &client_id)
        .port(port)
        .param("resource", &endpoints.mcp)
        .start()?;
    if pending.redirect_uri() != redirect {
        return Err(CliError::Other(format!(
            "the listener's redirect {} is not the registered {redirect}",
            pending.redirect_uri()
        )));
    }
    let opened = !a.no_browser && shared::open_browser(pending.url());
    if opened {
        ctx.note(format!(
            "Sign in to TikTok in the browser and allow tiktok to read and answer comments. \
             Waiting up to {} minutes.",
            a.timeout
        ));
    } else {
        eprintln!("Open this address to sign in:\n{}", pending.url());
    }
    let code = pending.wait_for_code_with(Duration::from_secs(a.timeout * 60), |reason| {
        eprintln!("{reason}. Still waiting; press Ctrl-C to start again.")
    })?;
    let request = pending
        .token_request(&code)
        .param("resource", &endpoints.mcp);
    let answer = block_on(oauth_client.token(
        &endpoints.token,
        &ClientAuth::public(client_id.clone()),
        &request,
    ))?;
    let tokens = TokenSet::from_response(answer, now(), None);

    // Read the tools with the new token before storing it: a sign-in that
    // cannot even list them is not kept.
    let offered: Vec<String> = {
        let check = Social::new(
            &transport,
            &store,
            &lock,
            endpoints.clone(),
            client_id.clone(),
            tokens.clone(),
        );
        check
            .tools()?
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect()
    };
    lock.store_signin(|| {
        same_profile(&ctx.config()?, &profile, &entries)?;
        store.set_social_session(&tokens)
    })?;
    // The client with the scopes: the stored sign-in renews only with the
    // client it was issued to, and another sign-in may have registered one
    // while this waited on a person.
    ctx.update_account(&profile, &entries, |acct| {
        acct.social_client_id = Some(client_id.clone());
        acct.social_redirect_uri = Some(redirect.clone());
        acct.social_scopes = tokens.scope.clone();
        Ok(())
    })?;

    let needed = [
        social::TOOL_POSTS,
        social::TOOL_COMMENTS,
        social::TOOL_REPLIES,
        social::TOOL_REPLY,
    ];
    let missing: Vec<&str> = needed
        .iter()
        .copied()
        .filter(|n| !offered.iter().any(|o| o == n))
        .collect();
    let granted = tokens.scope.clone().unwrap_or_default();
    let not_granted: Vec<&str> = [social::COMMENT_READ, social::COMMENT_MANAGE]
        .into_iter()
        .filter(|s| !granted.is_empty() && !tiktok::granted(&granted, s))
        .collect();
    output::emit(
        ctx.json(),
        "auth-login",
        json!({
            "stored": true,
            "verified": true,
            "profile": profile.as_str(),
            "for": "comments",
            "scope": tokens.scope,
            "not_granted": not_granted,
            "tools_offered": offered.len(),
            "missing_tools": missing,
            "renewable": tokens.refresh_token.is_some(),
            "expires_at": tokens.expires_at_rfc3339(),
            "refresh_expires_at": refresh_expires_at(&tokens),
        }),
        |v| {
            println!("Signed in for comments.");
            if let Some(m) = v["missing_tools"].as_array().filter(|m| !m.is_empty()) {
                let names: Vec<&str> = m.iter().filter_map(Value::as_str).collect();
                println!(
                    "TikTok does not offer this account {}: comments may not work. A free \
                     TikTok for Business account, linked in the TikTok app, may add them.",
                    names.join(", ")
                );
            }
            if let Some(m) = v["not_granted"].as_array().filter(|m| !m.is_empty()) {
                let names: Vec<&str> = m.iter().filter_map(Value::as_str).collect();
                println!("Not granted: {}.", names.join(", "));
            }
            if v["renewable"] != true {
                println!("TikTok gave no refresh token: sign in again when it lapses.");
            }
        },
    );
    Ok(())
}

/// When the refresh token runs out, RFC 3339, from the sign-in's
/// `refresh_expires_in` (Login Kit) or `refresh_token_expires_in` (the
/// Social MCP server), kept in the token set's extra members.
fn refresh_expires_at(tokens: &TokenSet) -> Option<String> {
    let secs = ["refresh_expires_in", "refresh_token_expires_in"]
        .iter()
        .find_map(|k| tokens.extra.get(*k).and_then(Value::as_u64))?;
    Some(pk_cli_core::dates::fmt_rfc3339(
        tokens.obtained_at.saturating_add(secs) as i64,
    ))
}

fn str_field(v: &Value, name: &str) -> Option<String> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The fields of `/v2/user/info/` the granted scopes reach.
pub fn user_fields(granted: &str) -> String {
    let mut fields = vec!["open_id", "union_id", "avatar_url", "display_name"];
    if tiktok::granted(granted, "user.info.profile") {
        fields.extend([
            "username",
            "bio_description",
            "profile_deep_link",
            "is_verified",
        ]);
    }
    if tiktok::granted(granted, "user.info.stats") {
        fields.extend([
            "follower_count",
            "following_count",
            "likes_count",
            "video_count",
        ]);
    }
    fields.join(",")
}

/// `GET /v2/user/info/` with a token that is not stored yet.
fn user_info(
    transport: &impl Transport,
    api: &str,
    token: &str,
    granted: &str,
) -> Result<Value, CliError> {
    let req = HttpRequest::get(format!("{api}{}", tiktok::USER_INFO_PATH))
        .query(&[("fields", user_fields(granted))])
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .user_agent(BIN, env!("CARGO_PKG_VERSION"));
    let resp = block_on(transport.send(req))?;
    if !resp.is_success() {
        return Err(client::api_error(&resp));
    }
    let data = client::data(&resp)?;
    Ok(data.get("user").cloned().unwrap_or(Value::Null))
}

fn status(ctx: &Ctx, a: &StatusArgs) -> Result<(), CliError> {
    let cfg = ctx.config()?;
    let (profile, acct) = ctx.account()?;
    let store = ctx.profile_store()?;
    let stored = store.has_session()?;
    let social_stored = store.has_social_session()?;
    let mut v = json!({
        "required": true,
        "authenticated": stored || social_stored,
        "method": "browser-session",
        "profile": profile.as_str(),
        "username": acct.username,
        "account": acct.open_id,
        "display_name": acct.display_name,
        "credential_in_keychain": stored || social_stored,
        "client_configured": cfg.client_key.is_some(),
        "client_secret_stored": store.has_client_secret()?,
        "scope": acct.granted_scopes,
        "posting": {"signed_in": stored, "scope": acct.granted_scopes},
        "comments": {
            "signed_in": social_stored,
            "client_registered": acct.social_client_id.is_some(),
            "scope": acct.social_scopes,
        },
    });
    let mut code = 0;
    if a.check {
        // The posting sign-in is checked unless only comments are signed
        // in; then nothing stored is an error, as for any check.
        if stored || !social_stored {
            match check(ctx) {
                Ok(expires) => {
                    v["posting"]["session_valid"] = true.into();
                    v["posting"]["expires_at"] = expires.into();
                }
                Err(e) => {
                    v["posting"]["session_valid"] = false.into();
                    v["posting"]["error"] = e.to_json()["error"].clone();
                    code = e.exit_code();
                }
            }
        }
        if social_stored {
            match check_comments(ctx) {
                Ok(expires) => {
                    v["comments"]["session_valid"] = true.into();
                    v["comments"]["expires_at"] = expires.into();
                }
                Err(e) => {
                    v["comments"]["session_valid"] = false.into();
                    v["comments"]["error"] = e.to_json()["error"].clone();
                    if code == 0 {
                        code = e.exit_code();
                    }
                }
            }
        }
        let any_valid =
            v["posting"]["session_valid"] == true || v["comments"]["session_valid"] == true;
        let first_error = [&v["posting"]["error"], &v["comments"]["error"]]
            .into_iter()
            .find(|e| !e.is_null())
            .cloned();
        v["session_valid"] = (code == 0).into();
        v["verified"] = (code == 0).into();
        v["authenticated"] = any_valid.into();
        if let Some(e) = first_error {
            v["error"] = e;
        }
    }
    output::emit(ctx.json(), "auth-status", v, |v| {
        if v["posting"]["signed_in"] == true && v["posting"]["error"].is_null() {
            println!(
                "Posting: signed in as {} ({}).",
                v["display_name"].as_str().unwrap_or("-"),
                v["username"]
                    .as_str()
                    .map(|u| format!("@{u}"))
                    .unwrap_or_else(|| "-".into())
            );
        } else if let Some(m) = v["posting"]["error"]["message"].as_str() {
            println!("Posting: not usable: {m}");
        } else {
            println!("Posting: not signed in (`{}`).", crate::cmd("auth login"));
        }
        if v["comments"]["signed_in"] == true && v["comments"]["error"].is_null() {
            println!("Comments: signed in.");
        } else if let Some(m) = v["comments"]["error"]["message"].as_str() {
            println!("Comments: not usable: {m}");
        } else {
            println!(
                "Comments: not signed in (`{}`).",
                crate::cmd("auth login --comments")
            );
        }
        if v["client_configured"] != true || v["client_secret_stored"] != true {
            println!("The TikTok app for posting is not fully set (`{BIN} registration`).");
        }
    });
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Renew if due and read the account: proof the sign-in works.
fn check(ctx: &Ctx) -> Result<Option<String>, CliError> {
    let parts = ctx.parts()?;
    let session = ctx.session(&parts)?;
    let granted = session.scopes().unwrap_or_default();
    session.get(tiktok::USER_INFO_PATH, &[("fields", user_fields(&granted))])?;
    Ok(session.expires_at())
}

/// Renew if due and list the server's tools: proof the comments sign-in
/// works.
fn check_comments(ctx: &Ctx) -> Result<Option<String>, CliError> {
    let parts = ctx.parts()?;
    let social = ctx.social(&parts)?;
    social.tools()?;
    Ok(social.expires_at())
}

fn logout(ctx: &Ctx, a: &LogoutArgs) -> Result<(), CliError> {
    let cfg = ctx.config()?;
    let (profile, acct) = ctx.account()?;
    let entries = ctx.entries()?;
    let store = ctx.profile_store()?;
    let lock = ctx.lock()?;
    let mut revoked = Vec::new();
    if a.revoke {
        let transport = pk_cli_http::BlockingTransport::new()?;
        if !a.comments && store.has_session()? {
            if let Some(tokens) = store.session()? {
                let app = ctx.app(&cfg, &store)?;
                let url = format!("{}{}", ctx.hosts().api, tiktok::REVOKE_PATH);
                let token = Secret::new(tokens.access_token.clone());
                if oauth::revoke(&transport, &url, &app, &token)? {
                    revoked.push("posting");
                }
            }
        }
        if let (true, Some(client_id)) = (store.has_social_session()?, &acct.social_client_id) {
            if let Some(rt) = store.social_session()?.and_then(|t| t.refresh_token()) {
                let url = Endpoints::at(&ctx.hosts().social).revoke;
                if oauth::revoke_public(&transport, &url, client_id, &rt)? {
                    revoked.push("comments");
                }
            }
        }
    }
    let mut removed = Vec::new();
    if !a.comments && lock.forget(|| store.delete_session())? {
        removed.push("posting");
    }
    if lock.forget(|| store.delete_social_session())? {
        removed.push("comments");
    }
    // --forget: this profile's settings go, and the vault is cleared (the
    // client secret and its key) only when no other account has a sign-in
    // in it: another profile's, or one from before profiles that no profile
    // has adopted yet. The check and the clear are one critical section,
    // under the lock every sign-in is stored under, with the config read
    // inside it, so a profile added or signed in meanwhile is seen.
    let mut cleared = 0;
    let mut kept_for = Vec::new();
    let mut unadopted_kept = false;
    if a.forget {
        (cleared, kept_for, unadopted_kept) = lock.hold(|| {
            let cfg = ctx.config()?;
            let mut kept = Vec::new();
            for other in cfg.profiles.names().filter(|n| **n != profile) {
                let e = crate::store::Entries::of(&cfg.profiles, other);
                if store.vault().contains(&e.session)? || store.vault().contains(&e.social)? {
                    kept.push(other.to_string());
                }
            }
            let unadopted = cfg.profiles.legacy_owner().is_none() && store.has_legacy_sign_in()?;
            if kept.is_empty() && !unadopted {
                Ok((store.clear()?, kept, false))
            } else {
                Ok((0, kept, unadopted))
            }
        })?;
    }
    // The settings of a sign-in stored since the deletes (the revoke and the
    // lock may have waited) are that sign-in's: kept. Looking for one reads
    // no keychain item.
    ctx.update_account(&profile, &entries, |acct| {
        let (posting, comments) = (store.has_session()?, store.has_social_session()?);
        if a.forget && !posting && !comments {
            *acct = crate::config::Account::default();
            return Ok(());
        }
        if !a.comments && !posting {
            acct.clear_posting();
        }
        if !comments {
            acct.clear_social();
        }
        Ok(())
    })?;
    output::emit(
        ctx.json(),
        "auth-logout",
        json!({
            "deleted": !removed.is_empty(),
            "removed": removed,
            "revoked": revoked,
            "profile": profile.as_str(),
            "forgot": a.forget,
            "entries_cleared": cleared,
            "vault_kept_for": kept_for,
            "unadopted_sign_in_kept": unadopted_kept,
        }),
        |v| {
            let list = |k: &str| -> Vec<String> {
                v[k].as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            };
            let removed = list("removed");
            if removed.is_empty() {
                println!("No sign-in was stored.");
            } else {
                println!("Signed out: {}.", removed.join(" and "));
            }
            let revoked = list("revoked");
            if !revoked.is_empty() {
                println!("Revoked at TikTok: {}.", revoked.join(" and "));
            }
            let kept = list("vault_kept_for");
            let unadopted = v["unadopted_sign_in_kept"] == true;
            if a.forget && kept.is_empty() && !unadopted {
                println!("The client secret and the vault's key are removed too.");
            } else if a.forget {
                let mut holders = Vec::new();
                if !kept.is_empty() {
                    holders.push(format!("profile(s) {}", kept.join(", ")));
                }
                if unadopted {
                    holders.push(format!(
                        "the sign-in from before profiles (`{BIN} profiles adopt <NAME>` names \
                         it)"
                    ));
                }
                println!(
                    "The client secret and the vault's key are kept for {}.",
                    holders.join(" and ")
                );
            }
        },
    );
    Ok(())
}

fn set_client(ctx: &Ctx, a: &SetClientArgs) -> Result<(), CliError> {
    if a.client_key.is_none() && !a.stdin {
        return Err(CliError::Usage(
            "give --client-key, --stdin (the client secret), or both".into(),
        ));
    }
    if let Some(k) = &a.client_key {
        check_client_key(k)?;
    }
    let secret = if a.stdin {
        Some(read_stdin_secret("client secret")?)
    } else {
        None
    };
    // The keychain first, outside the config's lock: it can prompt.
    if let Some(s) = &secret {
        ctx.store()?.set_client_secret(s)?;
    }
    let client_key = ctx.update_config(|cfg| {
        if let Some(k) = &a.client_key {
            cfg.client_key = Some(k.clone());
        }
        Ok(cfg.client_key.clone())
    })?;
    output::emit(
        ctx.json(),
        "auth-set-client",
        json!({"client_key": client_key, "secret_stored": secret.is_some(), "shared": true}),
        |v| {
            println!(
                "TikTok app {} set for every profile{}",
                v["client_key"].as_str().unwrap_or("-"),
                if secret.is_some() {
                    "; its client secret is in the Keychain vault"
                } else {
                    ""
                }
            )
        },
    );
    Ok(())
}

/// One secret from standard input, trimmed. Never echoed, never logged.
fn read_stdin_secret(what: &str) -> Result<Secret, CliError> {
    let mut s = String::new();
    std::io::stdin()
        .take(64 * 1024)
        .read_to_string(&mut s)
        .map_err(|e| CliError::Usage(format!("reading standard input: {e}")))?;
    let s = s.trim().to_string();
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(
            CliError::Usage(format!("no {what} on standard input (one line, no spaces)"))
                .because(Reason::BadRequest),
        );
    }
    Ok(Secret::new(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_fields_follow_the_granted_scopes() {
        let basic = user_fields("user.info.basic");
        assert!(basic.contains("display_name") && !basic.contains("username"));
        let all = user_fields("user.info.basic,user.info.profile,user.info.stats");
        assert!(all.contains("username") && all.contains("follower_count"));
    }

    #[test]
    fn the_refresh_lifetime_is_read_from_the_extra_members() {
        let t: TokenSet = serde_json::from_value(json!({
            "access_token": "act.synthetic",
            "token_type": "Bearer",
            "refresh_token": "rft.synthetic",
            "obtained_at": 1_800_000_000u64,
            "extra": {"refresh_expires_in": 86400, "open_id": "_000001"}
        }))
        .unwrap();
        assert_eq!(refresh_expires_at(&t).unwrap(), "2027-01-16T08:00:00Z");
    }
}
