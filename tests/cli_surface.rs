//! Black-box tests of the binary's surface. None reaches TikTok: each
//! renders help or info, or is refused by argument checks that run before
//! the vault or the network is read, or reads an empty test vault. The
//! config directory is a temp dir, never the developer's.
//! `TIKTOK_KEYCHAIN_SERVICE` is set, so the vault's key is a test file,
//! never a keychain item, and `TIKTOK_TEST_ROOT` points every host at a
//! closed port.

mod support_bin;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;

fn tmp() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tiktok-surface-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tt() -> Command {
    let mut cmd = support_bin::command();
    cmd.env("TIKTOK_KEYCHAIN_SERVICE", "piekstra.tiktok.hermetic-tests")
        .env("XDG_CONFIG_HOME", tmp())
        .env("TIKTOK_TEST_ROOT", "http://127.0.0.1:9")
        .env_remove("TIKTOK_CONFIG")
        .env_remove("NO_COLOR");
    cmd
}

fn error_of(out: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&out.get_output().stdout).expect("one JSON error document on stdout")
}

const COMMANDS: &[&str] = &[
    "auth login",
    "auth status",
    "auth logout",
    "auth set-client",
    "auth key",
    "registration",
    "account",
    "accounts list",
    "posts create",
    "posts status",
    "posts list",
    "posts get",
    "comments list",
    "comments unanswered",
    "comments reply",
    "social tools",
    "social call",
    "api",
    "config path",
    "config show",
    "config set",
    "config unset",
    "self-update",
    "completions",
    "info",
];

#[test]
fn every_command_renders_help() {
    for c in COMMANDS {
        let args: Vec<&str> = c.split(' ').chain(["--help"]).collect();
        tt().args(&args).assert().success();
    }
}

#[test]
fn help_says_unofficial() {
    let out = tt().arg("--help").assert().success();
    let help = String::from_utf8_lossy(&out.get_output().stdout).to_lowercase();
    assert!(help.contains("unofficial"), "{help}");
}

#[test]
fn info_is_cli_info_v1_with_the_social_profile() {
    let out = tt().arg("info").assert().success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["schema"], "cli-info/v1");
    assert_eq!(v["name"], "tiktok");
    assert_eq!(v["spec"], "piekstra-cli/1");
    assert_eq!(v["profiles"], serde_json::json!(["social/v1"]));
    assert_eq!(v["client_configured"], false);
}

#[test]
fn version_names_the_build() {
    tt().arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("tiktok "));
}

#[test]
fn completions_render() {
    for shell in ["bash", "zsh", "fish"] {
        tt().args(["completions", shell]).assert().success();
    }
}

#[test]
fn no_color_env_is_accepted() {
    tt().env("NO_COLOR", "1").arg("info").assert().success();
}

#[test]
fn status_logged_out_reads_nothing() {
    let out = tt().args(["auth", "status", "--json"]).assert().success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["schema"], "auth-status/v1");
    assert_eq!(v["authenticated"], false);
    assert_eq!(v["posting"]["signed_in"], false);
    assert_eq!(v["comments"]["signed_in"], false);
}

#[test]
fn a_read_without_an_app_or_sign_in_is_exit_2_or_3() {
    let out = tt().args(["posts", "list", "--json"]).assert().code(2);
    assert_eq!(error_of(&out)["error"]["code"], "usage");
    let cfg = tmp();
    tt().env("XDG_CONFIG_HOME", &cfg)
        .args(["config", "set", "client_key", "awexamplekey0001"])
        .assert()
        .success();
    let out = tt()
        .env("XDG_CONFIG_HOME", &cfg)
        .args(["posts", "list", "--json"])
        .assert()
        .code(3);
    assert_eq!(error_of(&out)["error"]["reason"], "no_credential");
    let out = tt()
        .args(["comments", "unanswered", "--json"])
        .assert()
        .code(3);
    assert!(error_of(&out)["error"]["remedy"]
        .as_str()
        .unwrap()
        .contains("--comments"));
}

#[test]
fn bad_arguments_fail_before_anything_is_read() {
    for args in [
        vec!["posts", "list", "--limit", "0"],
        vec!["posts", "list", "--since", "soon"],
        vec![
            "posts",
            "list",
            "--since",
            "2027-02-01",
            "--until",
            "2027-01-01",
        ],
        vec!["posts", "list", "--cursor", "next"],
        vec!["posts", "get", "not-an-id"],
        vec!["posts", "status", "a b"],
        vec!["posts", "create", "Cargo.toml", "--draft", "--force"],
        vec![
            "posts",
            "create",
            "missing.mp4",
            "--privacy",
            "only-me",
            "--force",
        ],
        vec!["posts", "create", "x.mp4", "--privacy", "nobody"],
        vec![
            "posts",
            "create",
            "x.mp4",
            "--privacy",
            "everyone",
            "--publish-at",
            "2027-01-01T20:00:00Z",
        ],
        vec!["comments", "list", "abc"],
        vec!["comments", "unanswered", "--posts", "0"],
        vec!["comments", "reply", "7000000000000000001", "x", "hi"],
        vec!["comments", "reply", "7100000000000000001", "hi"],
        vec![
            "comments",
            "reply",
            "7000000000000000001",
            "7100000000000000001",
            " ",
        ],
        vec![
            "comments",
            "reply",
            "7100000000000000001",
            "hi",
            "--post",
            "x",
        ],
        vec!["social", "call", "account_user_comment_reply_create"],
        vec!["config", "set", "client_key", "no"],
        vec!["config", "set", "port", "http"],
        vec!["config", "set", "scopes", "video.everything"],
        vec!["auth", "set-client"],
        vec!["auth", "login", "--scopes", "nope"],
        vec!["api", "GET", "v2/user/info/"],
    ] {
        let out = tt().args(&args).arg("--json").assert();
        let code = out.get_output().status.code();
        assert!(
            matches!(code, Some(2) | Some(4)),
            "{args:?} exited {code:?}: {}",
            String::from_utf8_lossy(&out.get_output().stdout)
        );
    }
}

#[test]
fn a_long_caption_is_refused_in_utf16_units() {
    let dir = tmp();
    let video = dir.join("clip.mp4");
    std::fs::write(&video, b"not really a video").unwrap();
    // 1,101 emoji are 2,202 UTF-16 units: over TikTok's 2,200.
    let caption = "🎄".repeat(1101);
    let out = tt()
        .args([
            "posts",
            "create",
            video.to_str().unwrap(),
            "--privacy",
            "only-me",
        ])
        .args(["--caption", &caption, "--dry-run", "--json"])
        .assert()
        .code(2);
    assert!(error_of(&out)["error"]["message"]
        .as_str()
        .unwrap()
        .contains("2200"));
}

#[test]
fn writes_need_force_without_a_terminal() {
    let dir = tmp();
    let video = dir.join("clip.mp4");
    std::fs::write(&video, b"not really a video").unwrap();
    for args in [
        vec![
            "posts",
            "create",
            video.to_str().unwrap(),
            "--privacy",
            "only-me",
        ],
        vec!["posts", "create", video.to_str().unwrap(), "--draft"],
        vec![
            "comments",
            "reply",
            "7000000000000000001",
            "7100000000000000001",
            "thanks",
        ],
        vec!["api", "POST", "/v2/video/list/"],
    ] {
        let out = tt().args(&args).arg("--json").assert().code(6);
        assert_eq!(
            error_of(&out)["error"]["code"],
            "confirmation_required",
            "{args:?}"
        );
    }
}

#[test]
fn registration_names_the_redirect_and_the_scopes() {
    let out = tt().args(["registration", "--json"]).assert().success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["redirect_uri"], "http://127.0.0.1:53690/callback");
    assert_eq!(v["platform"], "Desktop");
    assert_eq!(v["scopes"].as_array().unwrap().len(), 6);
}

#[test]
fn config_round_trips() {
    let cfg = tmp();
    tt().env("XDG_CONFIG_HOME", &cfg)
        .args(["config", "set", "port", "53700"])
        .assert()
        .success();
    let out = tt()
        .env("XDG_CONFIG_HOME", &cfg)
        .args(["config", "show", "--json"])
        .assert()
        .success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["port"], 53700);
    let out = tt()
        .env("XDG_CONFIG_HOME", &cfg)
        .args(["registration", "--json"])
        .assert()
        .success();
    let r: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(r["redirect_uri"], "http://127.0.0.1:53700/callback");
}
