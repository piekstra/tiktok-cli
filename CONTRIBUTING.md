# Contributing

- `make verify` before every push: fmt, clippy with warnings denied, the
  offline tests, and the smoke run. CI runs the same.
- Tests never reach TikTok or the Keychain (AGENTS.md, "Tests are
  offline"). A new endpoint or tool gets an invented fixture in
  `tests/fixtures/tiktok` or `tests/fixtures/social`, and a route in the mock
  (`tests/support/mod.rs`).
- A change to a request updates `docs/api.md` in the same commit.
- Pull requests are squash-merged after review and green checks.
