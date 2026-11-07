// crates/wolf-host/src/update_check.rs
//! Telling whether a release newer than the running app exists: what a front end asks
//! GitHub, what it does with the answer, and what the About section of the settings says of it.
//!
//! The host does no networking. A front end that can reach the network fetches
//! [`LATEST_RELEASE_API`] (sending [`USER_AGENT`]) on a thread of its own, hands the text of the
//! answer to [`status_for`], and shows the [`UpdateStatus`] it gets. The link the player is sent
//! to is built here from the tag, never taken from the answer, so a changed or forged answer
//! cannot send the player anywhere but to a page of this repository.

/// The repository the About section links to.
pub const REPOSITORY_URL: &str = "https://github.com/mysterken/EasyWolf";
/// Where the newest release is described, as JSON.
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/mysterken/EasyWolf/releases/latest";
/// What the request calls itself (GitHub's API refuses a request with no `User-Agent`).
pub const USER_AGENT: &str = "EasyWolf-App";
/// The version of the running app.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The tag as published: `v0.2.0`.
    pub tag: String,
}

impl Release {
    /// The version the tag names, without the `v`: `0.2.0`.
    pub fn version(&self) -> &str {
        self.tag.strip_prefix(['v', 'V']).unwrap_or(&self.tag)
    }

    /// The page of the release on GitHub.
    pub fn url(&self) -> String {
        format!("{REPOSITORY_URL}/releases/tag/{}", self.tag)
    }

    /// The line the update banner shows.
    pub fn banner(&self) -> String {
        format!("EasyWolf v{} is available!", self.version())
    }
}

/// Where the check stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    /// No check has been made (or this front end cannot make one).
    #[default]
    Unknown,
    /// A check is under way.
    Checking,
    /// The newest release is not newer than the running app.
    UpToDate,
    /// A newer release exists.
    Available(Release),
    /// The answer did not come or could not be read.
    Failed,
}

/// The status the text of GitHub's answer `json` makes for the app running `current`.
pub fn status_for(json: &str, current: &str) -> UpdateStatus {
    match parse_release(json) {
        Some(release) if is_newer(&release.tag, current) => UpdateStatus::Available(release),
        Some(_) => UpdateStatus::UpToDate,
        None => UpdateStatus::Failed,
    }
}

/// The release the answer `json` describes: the string of its `tag_name`, when that is a tag this
/// app can build a link from (letters, digits and `. - _ +`, not too long).
pub fn parse_release(json: &str) -> Option<Release> {
    let tag = string_value(json, "tag_name")?;
    let plain = !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    plain.then_some(Release { tag })
}

/// The first string value of the key `key` in `json`, with its escapes read. A tolerant scan, not
/// a parser: the answer is one object whose `tag_name` is at the top, and nothing before it is a
/// key of that name.
fn string_value(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(found) = json[from..].find(&needle) {
        let after = from + found + needle.len();
        let rest = json[after..].trim_start();
        if let Some(value) = rest.strip_prefix(':') {
            let value = value.trim_start();
            if let Some(text) = value.strip_prefix('"') {
                return read_string(text);
            }
        }
        from = after;
    }
    None
}

/// The text of a JSON string whose opening quote has been read, up to the closing one.
fn read_string(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                escaped @ ('"' | '\\' | '/') => out.push(escaped),
                // `\u` and the rest: nothing a tag has; the answer is not one we know.
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// A version as numbers, and whether it is a pre-release (`0.1.0-alpha` is before `0.1.0`).
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version<'a> {
    numbers: [u64; 3],
    /// `true` for a release; a pre-release sorts before it.
    stable: bool,
    pre: &'a str,
}

fn parse_version(text: &str) -> Option<Version<'_>> {
    let text = text.trim();
    let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
    let text = text.split('+').next().unwrap_or(text);
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let mut numbers = [0u64; 3];
    let mut parts = core.split('.');
    for slot in &mut numbers {
        match parts.next() {
            Some(part) => *slot = part.parse().ok()?,
            None => break,
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Version {
        numbers,
        stable: pre.is_none(),
        pre: pre.unwrap_or(""),
    })
}

/// Whether the tag `tag` names a version after `current`. A tag or a version that is no version
/// is never newer: a banner that is wrong is worse than none.
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (parse_version(tag), parse_version(current)) {
        (Some(tag), Some(current)) => tag > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The shape of GitHub's answer, cut down: nested objects before and after the tag.
    const ANSWER: &str = r#"{
        "url": "https://api.github.com/repos/mysterken/EasyWolf/releases/1",
        "html_url": "https://github.com/mysterken/EasyWolf/releases/tag/v0.2.0",
        "author": { "login": "mysterken", "type": "User" },
        "tag_name": "v0.2.0",
        "name": "EasyWolf 0.2",
        "assets": [ { "name": "easywolf.apk", "tag_name": "decoy" } ]
    }"#;

    #[test]
    fn the_answer_names_its_tag() {
        let release = parse_release(ANSWER).unwrap();
        assert_eq!(release.tag, "v0.2.0");
        assert_eq!(release.version(), "0.2.0");
        assert_eq!(
            release.url(),
            "https://github.com/mysterken/EasyWolf/releases/tag/v0.2.0"
        );
        assert_eq!(release.banner(), "EasyWolf v0.2.0 is available!");
    }

    #[test]
    fn an_answer_with_no_usable_tag_is_a_failure() {
        for bad in [
            "",
            "{}",
            "not json",
            r#"{"message":"Not Found"}"#,
            r#"{"tag_name": 5}"#,
            r#"{"tag_name": ""}"#,
            r#"{"tag_name": "v1.0 <script>"}"#,
            r#"{"tag_name": "../../evil"}"#,
            "{\"tag_name\": \"v1.0\\u0041\"}",
            r#"{"tag_name": "unterminated"#,
        ] {
            assert_eq!(parse_release(bad), None, "{bad:?}");
            assert_eq!(status_for(bad, "0.1.0"), UpdateStatus::Failed, "{bad:?}");
        }
    }

    #[test]
    fn the_link_is_made_from_the_tag_and_never_taken_from_the_answer() {
        let hostile = r#"{"html_url":"https://evil.example/x","tag_name":"v9.9.9"}"#;
        assert_eq!(
            parse_release(hostile).unwrap().url(),
            "https://github.com/mysterken/EasyWolf/releases/tag/v9.9.9"
        );
    }

    #[test]
    fn only_a_later_version_is_newer() {
        for (tag, current, newer) in [
            ("v0.2.0", "0.1.0", true),
            ("0.2.0", "0.1.0", true),
            ("v0.1.1", "0.1.0", true),
            ("v1.0.0", "0.9.9", true),
            ("v0.10.0", "0.9.0", true),
            ("v0.1.0", "0.1.0", false),
            ("v0.1.0", "0.2.0", false),
            ("v0.9.0", "0.10.0", false),
            ("v1", "0.9.9", true),
            ("v0.1", "0.1.0", false),
            // A pre-release is before its release, and after the release before it.
            ("v0.1.0", "0.1.0-alpha", true),
            ("v0.1.0-alpha", "0.1.0", false),
            ("v0.2.0-beta", "0.1.0", true),
            ("v0.1.0-beta", "0.1.0-alpha", true),
            // Build metadata is no difference.
            ("v0.1.0+7", "0.1.0", false),
            // What is no version is never newer.
            ("nightly", "0.1.0", false),
            ("v0.2.0", "dev", false),
            ("v1.2.3.4", "0.1.0", false),
            ("v-1.0.0", "0.1.0", false),
            ("", "0.1.0", false),
        ] {
            assert_eq!(is_newer(tag, current), newer, "{tag} over {current}");
        }
    }

    #[test]
    fn the_status_follows_the_answer_and_the_running_version() {
        assert_eq!(
            status_for(ANSWER, "0.1.0"),
            UpdateStatus::Available(Release {
                tag: "v0.2.0".to_owned()
            })
        );
        assert_eq!(status_for(ANSWER, "0.2.0"), UpdateStatus::UpToDate);
        assert_eq!(status_for(ANSWER, "0.3.0"), UpdateStatus::UpToDate);
        assert_eq!(UpdateStatus::default(), UpdateStatus::Unknown);
    }

    #[test]
    fn the_running_version_is_a_version() {
        assert!(parse_version(APP_VERSION).is_some(), "{APP_VERSION}");
        assert!(!is_newer(&format!("v{APP_VERSION}"), APP_VERSION));
    }

    #[test]
    fn a_tag_name_after_other_keys_and_escapes_is_found() {
        let json = r#"{ "name_tag_name": "x", "tag_name" :  "v1\/2" }"#;
        // `v1/2` is no tag we build a link from.
        assert_eq!(parse_release(json), None);
        let json = r#"{ "xtag_name": "no", "tag_name" :  "v1.0.0" }"#;
        assert_eq!(parse_release(json).unwrap().tag, "v1.0.0");
    }
}
