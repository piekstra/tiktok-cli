//! The binary the black-box tests run: this build's, or with
//! `TIKTOK_TEST_BIN` (a path to the binary) an installed one, so a release is
//! checked through the same commands and error paths.

#![allow(dead_code)]

use assert_cmd::Command;

pub fn path() -> std::path::PathBuf {
    match std::env::var_os("TIKTOK_TEST_BIN").filter(|v| !v.is_empty()) {
        // Absolute, so a test that runs in another directory still finds it.
        Some(bin) => std::path::absolute(&bin).expect("TIKTOK_TEST_BIN is a path to the binary"),
        None => assert_cmd::cargo::cargo_bin("tiktok"),
    }
}

pub fn command() -> Command {
    Command::new(path())
}
