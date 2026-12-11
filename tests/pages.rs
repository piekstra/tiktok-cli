//! The public pages (`docs/*.html`, served by GitHub Pages) say what the
//! program does: the privacy policy names every scope a sign-in uses,
//! and every link between the pages leads to a file.

use tiktok::social::{COMMENT_MANAGE, COMMENT_READ};
use tiktok::tiktok::SCOPES;

const PAGES: &[&str] = &["index.html", "privacy.html", "terms.html"];

fn docs(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs")
        .join(name)
}

fn read(name: &str) -> String {
    std::fs::read_to_string(docs(name)).unwrap_or_else(|e| panic!("docs/{name}: {e}"))
}

#[test]
fn the_privacy_policy_names_every_scope() {
    let page = read("privacy.html");
    let posting = SCOPES.iter().map(|s| s.name);
    for scope in posting.chain([COMMENT_READ, COMMENT_MANAGE]) {
        assert!(
            page.contains(&format!("<code>{scope}</code>")),
            "docs/privacy.html does not say what {scope} is for"
        );
    }
}

#[test]
fn links_between_the_pages_lead_to_files() {
    for name in PAGES {
        for href in read(name).split("href=\"").skip(1) {
            let target = href.split('"').next().unwrap();
            let file = target.split('#').next().unwrap();
            assert!(
                target.starts_with("https://") || docs(file).is_file(),
                "docs/{name} links to {target}, which is not there"
            );
        }
    }
}
