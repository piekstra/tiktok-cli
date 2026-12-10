//! The fields tiktok reads from each answer are where the fixtures say,
//! so a renamed field fails here rather than emptying a column.

use serde_json::Value;

fn fixture(dir: &str, name: &str) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{dir}/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn has(v: &Value, fields: &[&str], what: &str) {
    for f in fields {
        assert!(v.get(*f).is_some(), "{what} has no `{f}`: {v}");
    }
}

/// The Accounts API envelope inside an MCP tool result.
fn envelope(call: &Value) -> Value {
    serde_json::from_str(call["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn every_open_api_answer_has_the_error_envelope() {
    for name in [
        "creator-info.json",
        "creator-info-capped.json",
        "error-access-token-invalid.json",
        "error-scope-not-authorized.json",
        "error-unaudited.json",
        "error-privacy-mismatch.json",
        "init-direct.json",
        "init-draft.json",
        "status-complete.json",
        "status-failed.json",
        "status-inbox.json",
        "status-processing.json",
        "user-info.json",
        "video-list.json",
    ] {
        let v = fixture("tiktok", name);
        has(&v["error"], &["code", "message", "log_id"], name);
        assert!(v.get("data").is_some(), "{name}");
    }
}

#[test]
fn the_fields_tiktok_reads() {
    has(
        &fixture("tiktok", "creator-info.json")["data"],
        &[
            "creator_username",
            "creator_nickname",
            "privacy_level_options",
            "comment_disabled",
            "duet_disabled",
            "stitch_disabled",
            "max_video_post_duration_sec",
        ],
        "creator_info",
    );
    has(
        &fixture("tiktok", "init-direct.json")["data"],
        &["publish_id", "upload_url"],
        "init",
    );
    has(
        &fixture("tiktok", "status-complete.json")["data"],
        &["status", "publicaly_available_post_id"],
        "status",
    );
    has(
        &fixture("tiktok", "status-failed.json")["data"],
        &["status", "fail_reason"],
        "failed",
    );
    has(
        &fixture("tiktok", "user-info.json")["data"]["user"],
        &[
            "open_id",
            "display_name",
            "username",
            "follower_count",
            "video_count",
        ],
        "user",
    );
    let list = fixture("tiktok", "video-list.json");
    has(
        &list["data"],
        &["videos", "cursor", "has_more"],
        "video list",
    );
    has(
        &list["data"]["videos"][0],
        &[
            "id",
            "create_time",
            "video_description",
            "share_url",
            "like_count",
            "comment_count",
            "share_count",
            "view_count",
        ],
        "video",
    );
    has(
        &fixture("tiktok", "token.json"),
        &[
            "access_token",
            "expires_in",
            "refresh_token",
            "refresh_expires_in",
            "open_id",
            "scope",
        ],
        "token",
    );
}

#[test]
fn the_social_answers_tiktok_reads() {
    let tools = fixture("social", "tools-list.json");
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for needed in [
        "account_user_post_list_get",
        "account_user_comment_list_get",
        "account_user_comment_reply_list_get",
        "account_user_comment_reply_create",
    ] {
        assert!(names.contains(&needed), "{needed}");
    }
    let comments = envelope(&fixture("social", "call-comment-list.json"));
    assert_eq!(comments["code"], 0);
    let c = &comments["data"]["comments"][0];
    has(
        c,
        &[
            "comment_id",
            "video_id",
            "create_time",
            "text",
            "likes",
            "replies",
            "owner",
            "liked",
            "status",
            "username",
            "display_name",
            "unique_identifier",
            "reply_list",
        ],
        "comment",
    );
    assert!(c["comment_id"].is_string());
    assert!(c["reply_list"][0]["comment_id"].is_number());
    has(
        &envelope(&fixture("social", "call-post-list.json"))["data"]["videos"][0],
        &["item_id", "caption", "share_url", "comments"],
        "post",
    );
    has(
        &envelope(&fixture("social", "call-reply-create.json"))["data"],
        &["comment_id", "parent_comment_id", "video_id", "text"],
        "reply",
    );
    has(
        &fixture("social", "token.json"),
        &[
            "access_token",
            "refresh_token",
            "expires_in",
            "refresh_token_expires_in",
            "scope",
        ],
        "token",
    );
}
