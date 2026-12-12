//! TikTok's hosts, scopes and fixed vocabulary (docs/api.md has the sources).

use pk_cli_core::CliError;

/// The authorization page. TikTok names the client `client_key`.
pub const AUTHORIZE_URL: &str = "https://www.tiktok.com/v2/auth/authorize/";

/// The API host: OAuth tokens, user info, video list, content posting.
pub const API_ROOT: &str = "https://open.tiktokapis.com";

pub const TOKEN_PATH: &str = "/v2/oauth/token/";
pub const REVOKE_PATH: &str = "/v2/oauth/revoke/";
pub const USER_INFO_PATH: &str = "/v2/user/info/";
pub const VIDEO_LIST_PATH: &str = "/v2/video/list/";
pub const VIDEO_QUERY_PATH: &str = "/v2/video/query/";
pub const CREATOR_INFO_PATH: &str = "/v2/post/publish/creator_info/query/";
pub const DIRECT_POST_PATH: &str = "/v2/post/publish/video/init/";
pub const DRAFT_PATH: &str = "/v2/post/publish/inbox/video/init/";
pub const STATUS_PATH: &str = "/v2/post/publish/status/fetch/";

/// Every scope tiktok can use, in the order the consent page lists them.
/// `user.info.basic` comes with Login Kit; the others need the app to have
/// them (a sandbox's target users get them without review).
pub const SCOPES: &[Scope] = &[
    Scope {
        name: "user.info.basic",
        for_what: "the account's open id and display name",
    },
    Scope {
        name: "user.info.profile",
        for_what: "the account's username, which post addresses are built from",
    },
    Scope {
        name: "user.info.stats",
        for_what: "follower, like and video counts (`tiktok --profile <NAME> account`)",
    },
    Scope {
        name: "video.list",
        for_what: "the public posts and their counts (`tiktok --profile <NAME> posts list`)",
    },
    Scope {
        name: "video.upload",
        for_what: "sending a video to the TikTok app's inbox as a draft (`tiktok --profile <NAME> posts create --draft`)",
    },
    Scope {
        name: "video.publish",
        for_what: "posting a video directly (`tiktok --profile <NAME> posts create --privacy …`)",
    },
];

pub struct Scope {
    pub name: &'static str,
    pub for_what: &'static str,
}

/// The default scope list, comma-separated as TikTok's authorize page wants.
pub fn default_scopes() -> String {
    SCOPES.iter().map(|s| s.name).collect::<Vec<_>>().join(",")
}

/// A scope list from the config or a flag: commas or spaces between names,
/// each a scope tiktok knows. Answers TikTok's comma-separated form.
pub fn parse_scopes(list: &str) -> Result<String, CliError> {
    let names: Vec<&str> = list
        .split([',', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        return Err(CliError::Usage("the scope list is empty".into()));
    }
    for n in &names {
        if !SCOPES.iter().any(|s| s.name == *n) {
            let known: Vec<&str> = SCOPES.iter().map(|s| s.name).collect();
            return Err(CliError::Usage(format!(
                "`{n}` is not a scope tiktok uses (known: {})",
                known.join(", ")
            )));
        }
    }
    Ok(names.join(","))
}

/// Whether a granted scope list (TikTok answers it comma-separated) holds
/// `scope`.
pub fn granted(scopes: &str, scope: &str) -> bool {
    scopes.split([',', ' ']).any(|s| s.trim() == scope)
}

/// The privacy levels TikTok's Direct Post takes. Which ones an account may
/// use now is creator_info's `privacy_level_options`.
pub const PRIVACY_LEVELS: &[(&str, &str)] = &[
    ("PUBLIC_TO_EVERYONE", "everyone"),
    ("MUTUAL_FOLLOW_FRIENDS", "friends"),
    ("FOLLOWER_OF_CREATOR", "followers"),
    ("SELF_ONLY", "only-me"),
];

/// A `--privacy` value, by TikTok's name or tiktok's short one, as TikTok's
/// name.
pub fn privacy_level(value: &str) -> Result<&'static str, CliError> {
    let v = value.trim();
    PRIVACY_LEVELS
        .iter()
        .find(|(api, short)| api.eq_ignore_ascii_case(v) || short.eq_ignore_ascii_case(v))
        .map(|(api, _)| *api)
        .ok_or_else(|| {
            let names: Vec<String> = PRIVACY_LEVELS
                .iter()
                .map(|(api, short)| format!("{short} ({api})"))
                .collect();
            CliError::Usage(format!(
                "`{v}` is not a privacy level; one of {}",
                names.join(", ")
            ))
        })
}

/// The short name of a TikTok privacy level, for people.
pub fn privacy_short(api: &str) -> &str {
    PRIVACY_LEVELS
        .iter()
        .find(|(a, _)| *a == api)
        .map_or(api, |(_, s)| s)
}

pub const MUSIC_USAGE_URL: &str =
    "https://www.tiktok.com/legal/page/global/music-usage-confirmation/en";
pub const BRANDED_CONTENT_URL: &str = "https://www.tiktok.com/legal/page/global/bc-policy/en";

/// The declaration TikTok's content sharing guidelines require before a
/// post is sent, worded as they give it.
pub fn declaration(branded_content: bool) -> String {
    if branded_content {
        format!(
            "By posting, you agree to TikTok's Branded Content Policy ({BRANDED_CONTENT_URL}) and \
             Music Usage Confirmation ({MUSIC_USAGE_URL})."
        )
    } else {
        format!("By posting, you agree to TikTok's Music Usage Confirmation ({MUSIC_USAGE_URL}).")
    }
}

/// The label TikTok puts on a post with commercial content, as the
/// guidelines word it.
pub fn commercial_label(your_brand: bool, branded_content: bool) -> Option<&'static str> {
    match (your_brand, branded_content) {
        (_, true) => Some("Your video will be labeled as 'Paid partnership'."),
        (true, false) => Some("Your video will be labeled as 'Promotional content'."),
        _ => None,
    }
}

/// The longest caption TikTok takes, in UTF-16 code units.
pub const MAX_CAPTION_UTF16: usize = 2200;

/// A post's web address. TikTok documents no template; this is the shape of
/// every address its own examples show, and `posts list` prefers the
/// `share_url` TikTok gives.
pub fn post_url(username: Option<&str>, id: &str) -> Option<String> {
    let u = username?.trim().trim_start_matches('@');
    (!u.is_empty()).then(|| format!("https://www.tiktok.com/@{u}/video/{id}"))
}

/// A TikTok video id: digits.
pub fn check_video_id(id: &str) -> Result<(), CliError> {
    if id.is_empty() || id.len() > 24 || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(CliError::Usage(format!(
            "`{id}` is not a TikTok video id (digits; `{}` shows them)",
            crate::cmd("posts list")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_parse_with_commas_or_spaces() {
        assert_eq!(
            parse_scopes("user.info.basic video.upload").unwrap(),
            "user.info.basic,video.upload"
        );
        assert_eq!(
            parse_scopes("user.info.basic,video.list").unwrap(),
            "user.info.basic,video.list"
        );
        assert_eq!(parse_scopes("video.delete").unwrap_err().exit_code(), 2);
        assert_eq!(parse_scopes(" , ").unwrap_err().exit_code(), 2);
        assert!(granted("user.info.basic,video.list", "video.list"));
        assert!(!granted("user.info.basic", "video.list"));
    }

    #[test]
    fn privacy_takes_either_name() {
        assert_eq!(privacy_level("only-me").unwrap(), "SELF_ONLY");
        assert_eq!(
            privacy_level("public_to_everyone").unwrap(),
            "PUBLIC_TO_EVERYONE"
        );
        assert_eq!(privacy_level("everyone").unwrap(), "PUBLIC_TO_EVERYONE");
        assert_eq!(privacy_level("world").unwrap_err().exit_code(), 2);
        assert_eq!(privacy_short("FOLLOWER_OF_CREATOR"), "followers");
    }

    #[test]
    fn the_declaration_names_the_branded_content_policy_only_when_branded() {
        assert!(declaration(false).starts_with("By posting, you agree to TikTok's Music Usage"));
        assert!(declaration(true).contains("Branded Content Policy"));
        assert_eq!(commercial_label(false, false), None);
        assert!(commercial_label(true, false)
            .unwrap()
            .contains("Promotional"));
        assert!(commercial_label(true, true)
            .unwrap()
            .contains("Paid partnership"));
    }

    #[test]
    fn addresses_and_ids() {
        assert_eq!(
            post_url(Some("@pixel.example"), "7000000000000000001").unwrap(),
            "https://www.tiktok.com/@pixel.example/video/7000000000000000001"
        );
        assert_eq!(post_url(None, "1"), None);
        assert!(check_video_id("7000000000000000001").is_ok());
        for bad in ["", "70a", "../1"] {
            assert_eq!(check_video_id(bad).unwrap_err().exit_code(), 2);
        }
    }
}
