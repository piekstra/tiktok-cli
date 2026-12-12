//! `registration` and `info`.

use pk_cli_core::info::{AuthInfo, CliInfo};
use pk_cli_core::{output, CliError};
use serde_json::{json, Value};

use super::{to_json, Ctx};
use crate::config::DEFAULT_PORT;
use crate::{tiktok, BIN, REPO};

pub const DEVELOPER_PORTAL: &str = "https://developers.tiktok.com/apps";

pub fn registration(ctx: &Ctx) -> Result<(), CliError> {
    let cfg = ctx.config()?;
    let port = cfg.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let scopes: Vec<Value> = tiktok::SCOPES
        .iter()
        .map(|s| json!({"scope": s.name, "for": s.for_what}))
        .collect();
    output::emit(
        ctx.json(),
        "registration",
        json!({
            "portal": DEVELOPER_PORTAL,
            "platform": "Desktop",
            "products": ["Login Kit", "Content Posting API", "TikTok API (Display API)"],
            "redirect_uri": redirect,
            "redirect_uri_any_port": "http://127.0.0.1:*/callback",
            "default_port": DEFAULT_PORT,
            "scopes": scopes,
            "client_configured": cfg.client_key.is_some(),
            "steps": [
                format!("Sign in at {DEVELOPER_PORTAL} and Connect an app; owner: yourself or your organization."),
                "Basic information: name, icon, category, description; Platforms: Desktop, with the project's website.".to_string(),
                "Add products: Login Kit, Content Posting API (switch Direct Post on), and TikTok API for the Display API.".to_string(),
                format!("Login Kit, Desktop redirect URI: {redirect} (or http://127.0.0.1:*/callback for any port)."),
                "Scopes: user.info.basic, user.info.profile, user.info.stats, video.list, video.upload, video.publish.".to_string(),
                "Switch the app to Sandbox, Create Sandbox, Apply changes, and under Target users add the TikTok account that posts.".to_string(),
                format!("Add a profile for the account: `{BIN} profiles add <NAME>`. One app serves every profile."),
                format!("Copy the Client key and Client secret from Credentials: `{BIN} auth set-client --client-key <KEY> --stdin` with the secret on standard input; one app serves every profile."),
                format!("`{BIN} --profile <NAME> auth login`, signed in to TikTok as the target user."),
            ],
            "comments": format!("Comments need no app: `{BIN} --profile <NAME> auth login --comments` signs in to TikTok's Social MCP server, which registers tiktok as a client the first time."),
            "limits": [
                "An app TikTok has not audited posts directly only as only-me, and only to an account set to private; TikTok's audit does not take a tool for posting to your own accounts.",
                "A draft (`tiktok --profile <NAME> posts create --draft`) lands in the TikTok app's inbox, where the post is finished with its caption and audience.",
            ],
        }),
        |v| {
            println!("Set tiktok up at {DEVELOPER_PORTAL}:");
            for (i, s) in v["steps"].as_array().into_iter().flatten().enumerate() {
                println!("{}. {}", i + 1, s.as_str().unwrap_or(""));
            }
            println!("\nScopes tiktok asks for at sign-in:");
            for s in tiktok::SCOPES {
                println!("  {}: {}", s.name, s.for_what);
            }
            println!("\n{}\n", v["comments"].as_str().unwrap_or(""));
            for l in v["limits"].as_array().into_iter().flatten() {
                println!("{}", l.as_str().unwrap_or(""));
            }
        },
    );
    Ok(())
}

pub fn info(ctx: &Ctx) -> Result<(), CliError> {
    let info = CliInfo::new(
        BIN,
        env!("CARGO_PKG_VERSION"),
        &format!("https://github.com/{REPO}"),
        AuthInfo {
            required: true,
            method: "browser-session".into(),
            login_hint: Some(format!(
                "{BIN} registration; {BIN} profiles add <NAME>; {BIN} auth set-client \
                 --client-key <KEY> --stdin; {BIN} --profile <NAME> auth login"
            )),
        },
        &[
            "auth", "account", "accounts", "posts", "comments", "social", "api", "config",
            "profiles",
        ],
    )
    .with_profiles(&[pk_cli_social::PROFILE])
    .with_build(pk_cli_core::build_info!());
    let mut v = to_json(&info)?;
    // Whether this install has its app. A config that does not read has
    // none: `info` still answers, and says why.
    let cfg = ctx.config().unwrap_or_else(|e| {
        eprintln!("warning: the config does not read: {}", e.message());
        crate::config::Config::default()
    });
    v["client_configured"] = cfg.client_key.is_some().into();
    output::json(&v);
    Ok(())
}
