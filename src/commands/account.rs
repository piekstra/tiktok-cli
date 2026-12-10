//! `tiktok account` and `tiktok accounts list`: the signed-in account in
//! social/v1's `account/v1` shape, with what it may post now.

use pk_cli_core::{output, CliError};
use serde_json::{json, Map, Value};

use super::auth::user_fields;
use super::posts::PLATFORM;
use super::Ctx;
use crate::{client, tiktok};

/// TikTok's user info as an `account/v1` item. The three counts are always
/// there, null when the sign-in has no `user.info.stats`.
pub fn account_item(user: &Value) -> Value {
    let s = |k: &str| user[k].as_str().filter(|s| !s.is_empty());
    let mut a = Map::new();
    a.insert("platform".into(), json!(PLATFORM));
    a.insert("id".into(), json!(s("open_id").unwrap_or_default()));
    a.insert("name".into(), json!(s("display_name").unwrap_or_default()));
    if let Some(h) = s("username") {
        a.insert("handle".into(), json!(h));
        a.insert("url".into(), json!(format!("https://www.tiktok.com/@{h}")));
    }
    for (field, name) in [
        ("follower_count", "followers"),
        ("following_count", "following"),
        ("video_count", "posts"),
    ] {
        a.insert(name.into(), json!(user.get(field).and_then(Value::as_u64)));
    }
    if let Some(n) = user["likes_count"].as_u64() {
        a.insert("likes".into(), json!(n));
    }
    if let Some(v) = user["is_verified"].as_bool() {
        a.insert("verified".into(), json!(v));
    }
    if let Some(b) = s("bio_description") {
        a.insert("bio".into(), json!(b));
    }
    if let Some(u) = s("avatar_url") {
        a.insert("avatar_url".into(), json!(u));
    }
    Value::Object(a)
}

/// What creator_info says about posting now, for `account`.
pub fn posting(info: &Value) -> Value {
    let options: Vec<&str> = info["privacy_level_options"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    json!({
        "can_post": true,
        "nickname": info["creator_nickname"],
        "privacy_options": options.iter().map(|o| tiktok::privacy_short(o)).collect::<Vec<_>>(),
        "max_video_secs": info["max_video_post_duration_sec"],
        "comments_off": info["comment_disabled"],
        "duets_off": info["duet_disabled"],
        "stitches_off": info["stitch_disabled"],
    })
}

fn read(ctx: &Ctx) -> Result<Value, CliError> {
    let parts = ctx.parts()?;
    let session = ctx.session(&parts)?;
    let granted = session.scopes().unwrap_or_default();
    let d = session.get(tiktok::USER_INFO_PATH, &[("fields", user_fields(&granted))])?;
    let mut item = account_item(&d["user"]);
    if tiktok::granted(&granted, "video.publish") {
        item["posting"] = match session.post_json(tiktok::CREATOR_INFO_PATH, &[], None) {
            Ok(info) => posting(&info),
            // A posting cap answers with a 200 and an error: the account
            // cannot post now, which is what this field reports.
            Err(e) if e.reason() == Some(client::POSTING_REFUSED) => {
                json!({"can_post": false, "reason": e.message()})
            }
            Err(e) => return Err(e),
        };
    }
    Ok(item)
}

pub fn run(ctx: &Ctx) -> Result<(), CliError> {
    let item = read(ctx)?;
    output::emit(ctx.json(), "account", item, |v| {
        output::kv(v, 0);
    });
    Ok(())
}

pub fn list(ctx: &Ctx) -> Result<(), CliError> {
    let item = read(ctx)?;
    output::emit_list(
        ctx.json(),
        "account",
        vec![item],
        &["platform", "id", "name", "handle", "followers", "posts"],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let text = std::fs::read_to_string(format!(
            "{}/tests/fixtures/tiktok/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn user_info_maps_onto_account_v1() {
        let a = account_item(&fixture("user-info.json")["data"]["user"]);
        assert_eq!(a["platform"], "tiktok");
        assert!(a["id"].as_str().unwrap().starts_with('_'));
        assert_eq!(a["handle"], "pixel.example");
        assert_eq!(a["url"], "https://www.tiktok.com/@pixel.example");
        assert_eq!(a["followers"], 120);
        assert_eq!(a["posts"], 12);
        let basic = account_item(&json!({"open_id": "_000001", "display_name": "Pixel"}));
        assert!(basic["followers"].is_null());
        assert!(basic.as_object().unwrap().contains_key("followers"));
        assert!(basic.get("handle").is_none());
    }

    #[test]
    fn creator_info_becomes_posting() {
        let p = posting(&fixture("creator-info.json")["data"]);
        assert_eq!(p["can_post"], true);
        assert_eq!(
            p["privacy_options"],
            json!(["everyone", "friends", "only-me"])
        );
        assert_eq!(p["max_video_secs"], 600);
    }
}
