//! tiktok: one TikTok account from the command line, through TikTok's
//! official APIs. `main` parses the command tree and dispatches; the modules
//! hold the rest so the tests can reach them.

pub mod cli;
pub mod client;
pub mod commands;
pub mod config;
pub mod history;
pub mod media;
pub mod oauth;
pub mod social;
pub mod store;
pub mod tiktok;

pub const BIN: &str = "tiktok";
pub const REPO: &str = "piekstra/tiktok-cli";

/// Unix seconds now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
