//! TikTok's OAuth, which differs from RFC 6749 and RFC 7636 in three points,
//! so the address and the token requests are built here on cli-common's
//! pieces (the loopback listener, `state`, `TokenResponse`, `TokenSet`,
//! the refusal table) rather than by `AuthorizationCodeFlow`:
//!
//! - the client is `client_key`, never `client_id`, in every request;
//! - the PKCE challenge is the SHA-256 of the verifier in lowercase hex, not
//!   base64url ("You must use hex encoding of SHA256", Login Kit for
//!   Desktop);
//! - scopes are comma-separated, and every token request carries the
//!   client secret, a desktop app's included.

use pk_cli_auth::oauth::{random_token, refusal, TokenResponse};
use pk_cli_core::transport::{percent_encode, HttpRequest, Transport};
use pk_cli_core::{block_on, CliError};
use pk_cli_secrets::Secret;
use sha2::{Digest, Sha256};

use crate::{now, BIN};

/// The app a sign-in uses: its key, from the config, and its secret, from
/// the vault.
pub struct App {
    pub client_key: String,
    pub client_secret: Secret,
}

/// One sign-in's PKCE verifier and `state`, drawn fresh each time.
pub struct Pkce {
    pub verifier: Secret,
    pub state: Secret,
}

impl Pkce {
    pub fn generate() -> Result<Pkce, CliError> {
        // 32 random bytes as base64url: 43 characters of TikTok's
        // unreserved set, the shortest verifier it takes.
        Ok(Pkce {
            verifier: Secret::new(random_token(32)?),
            state: Secret::new(random_token(32)?),
        })
    }

    pub fn challenge(&self) -> String {
        hex_sha256(self.verifier.expose())
    }
}

/// SHA-256 of `text` in lowercase hex: TikTok's desktop code challenge.
pub fn hex_sha256(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The authorization page's address.
pub fn authorize_url(
    endpoint: &str,
    client_key: &str,
    scopes: &str,
    redirect_uri: &str,
    pkce: &Pkce,
) -> String {
    let pairs = [
        ("client_key", client_key.to_string()),
        ("response_type", "code".to_string()),
        ("scope", scopes.to_string()),
        ("redirect_uri", redirect_uri.to_string()),
        ("state", pkce.state.expose().to_string()),
        ("code_challenge", pkce.challenge()),
        ("code_challenge_method", "S256".to_string()),
    ];
    let query = pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{endpoint}?{query}")
}

/// A form POST to TikTok's OAuth host. Every field is percent-encoded; the
/// caller's values never reach a log.
pub(crate) fn form_post(url: &str, fields: &[(&str, &str)]) -> HttpRequest {
    let body = fields
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    HttpRequest::new("POST", url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Cache-Control", "no-cache")
        .header("Accept", "application/json")
        .user_agent(BIN, env!("CARGO_PKG_VERSION"))
        .body(body)
}

/// Exchange the code from the redirect for tokens.
pub fn exchange_code(
    transport: &impl Transport,
    token_url: &str,
    app: &App,
    code: &Secret,
    redirect_uri: &str,
    pkce: &Pkce,
) -> Result<TokenResponse, CliError> {
    let req = form_post(
        token_url,
        &[
            ("client_key", &app.client_key),
            ("client_secret", app.client_secret.expose()),
            ("code", code.expose()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect_uri),
            ("code_verifier", pkce.verifier.expose()),
        ],
    );
    token_call(transport, req)
}

/// Trade the refresh token for a new pair. TikTok rotates the refresh
/// token: the one sent stops working once this answers.
pub fn refresh(
    transport: &impl Transport,
    token_url: &str,
    app: &App,
    refresh_token: &Secret,
) -> Result<TokenResponse, CliError> {
    let req = form_post(
        token_url,
        &[
            ("client_key", &app.client_key),
            ("client_secret", app.client_secret.expose()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
        ],
    );
    token_call(transport, req)
}

/// Revoke `token` at TikTok; whether TikTok accepted it.
pub fn revoke(
    transport: &impl Transport,
    revoke_url: &str,
    app: &App,
    token: &Secret,
) -> Result<bool, CliError> {
    pk_cli_core::transport::require_secure_url(revoke_url)?;
    let req = form_post(
        revoke_url,
        &[
            ("client_key", &app.client_key),
            ("client_secret", app.client_secret.expose()),
            ("token", token.expose()),
        ],
    );
    let resp = block_on(transport.send(req))?;
    // A token already revoked or expired leaves nothing to undo.
    Ok(resp.is_success() && !resp.body.contains("\"error\""))
}

fn token_call(transport: &impl Transport, req: HttpRequest) -> Result<TokenResponse, CliError> {
    pk_cli_core::transport::require_secure_url(&req.url)?;
    let origin = req.origin();
    let resp = block_on(transport.send(req))?;
    if !resp.is_success() {
        return Err(refusal("token", &origin, &resp, now() as i64));
    }
    // A 200 can carry `{error, error_description, log_id}` instead of a
    // token; `parse` classifies it as the refusal table does.
    TokenResponse::parse(&resp.body)
}

/// Revoke a public client's token (RFC 7009), as TikTok's Social MCP
/// server takes it: the token, its kind, and the client id.
pub fn revoke_public(
    transport: &impl Transport,
    revoke_url: &str,
    client_id: &str,
    refresh_token: &Secret,
) -> Result<bool, CliError> {
    pk_cli_core::transport::require_secure_url(revoke_url)?;
    let req = form_post(
        revoke_url,
        &[
            ("token", refresh_token.expose()),
            ("token_type_hint", "refresh_token"),
            ("client_id", client_id),
        ],
    );
    let resp = block_on(transport.send(req))?;
    Ok(resp.is_success() && !resp.body.contains("\"error\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_lowercase_hex_sha256() {
        // RFC 7636 appendix B's verifier, hashed as TikTok wants.
        let c = hex_sha256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(c.len(), 64);
        assert!(c
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(
            c,
            "13d31e961a1ad8ec2f16b10c4c982e0876a878ad6df144566ee1894acb70f9c3"
        );
    }

    #[test]
    fn the_address_names_the_client_key_and_a_hex_challenge() {
        let p = Pkce::generate().unwrap();
        assert!(p.verifier.expose().len() >= 43);
        let url = authorize_url(
            "https://www.tiktok.com/v2/auth/authorize/",
            "awexamplekey0001",
            "user.info.basic,video.upload",
            "http://127.0.0.1:53690/callback",
            &p,
        );
        assert!(url
            .starts_with("https://www.tiktok.com/v2/auth/authorize/?client_key=awexamplekey0001&"));
        assert!(!url.contains("client_id"));
        assert!(url.contains("scope=user.info.basic%2Cvideo.upload"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A53690%2Fcallback"));
        assert!(url.contains(&format!("code_challenge={}", p.challenge())));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(!url.contains(p.verifier.expose()));
    }
}
