//! Telling whether a release newer than the running app exists: what a front end asks
//! GitHub, what it does with the answer, and what the About section of the settings says of it.
//!
//! The host does no networking. A front end that can reach the network gives [`UpdateCheck`] the
//! way to fetch [`LATEST_RELEASE_API`] (sending [`USER_AGENT`], nothing else about the player),
//! and shows the [`UpdateStatus`] it gets back. The link the player is sent
//! to is built here from the tag, never taken from the answer, so a changed or forged answer
//! cannot send the player anywhere but to a page of this repository.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;
use wolf_text::tr;

use crate::PlayerSettings;

/// The repository the About section links to.
pub const REPOSITORY_URL: &str = "https://github.com/mysterken/EasyWolf";

/// Where the menus' "Send a correction" leads: the form for a translation, with nothing of the
/// player's in it.
pub const TRANSLATION_FORM_URL: &str =
    "https://github.com/mysterken/EasyWolf/issues/new?template=translation.yml";
/// Where the newest release is described, as JSON.
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/mysterken/EasyWolf/releases/latest";
/// What the request calls itself (GitHub's API refuses a request with no `User-Agent`).
pub const USER_AGENT: &str = "EasyWolf-App";
/// The most bytes an answer may be; a longer one is refused.
pub const MAX_ANSWER_BYTES: usize = 262_144;
/// How long a front end waits for the answer.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The version of the running app.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether `url` is a page of this project's repository, the only links a front end opens: the
/// repository's address followed by nothing or by a path, so a longer repository name does not
/// pass.
pub fn is_project_link(url: &str) -> bool {
    url.strip_prefix(REPOSITORY_URL)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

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
        tr::messages_update_available(self.version())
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

/// The status the text of GitHub's answer `json` makes for the app running `current`. A
/// pre-release never counts; a tag that names no version, a text that is not one whole object or
/// is over [`MAX_ANSWER_BYTES`] is a failure.
pub fn status_for(json: &str, current: &str) -> UpdateStatus {
    let text = json.trim();
    let whole = json.len() <= MAX_ANSWER_BYTES && text.starts_with('{') && text.ends_with('}');
    match whole.then(|| parse_release(text)).flatten() {
        Some(release) if parse_version(&release.tag).is_none() => UpdateStatus::Failed,
        Some(release) if is_release_tag(&release.tag) && is_newer(&release.tag, current) => {
            UpdateStatus::Available(release)
        }
        Some(_) => UpdateStatus::UpToDate,
        None => UpdateStatus::Failed,
    }
}

/// Whether `tag` is a version with no pre-release part.
fn is_release_tag(tag: &str) -> bool {
    parse_version(tag).is_some_and(|version| version.stable)
}

/// Whether a link can be built from `tag`: letters, digits and `. - _ +`, not too long.
fn is_plain_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// The release the answer `json` describes: the string of its `tag_name`, when that is a tag this
/// app can build a link from (letters, digits and `. - _ +`, not too long).
pub fn parse_release(json: &str) -> Option<Release> {
    let tag = string_value(json, "tag_name")?;
    is_plain_tag(&tag).then_some(Release { tag })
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

/// The release of the stored tag `tag`, when it is a release (no pre-release) newer than
/// `current`.
pub fn known_release(tag: &str, current: &str) -> Option<Release> {
    let release = Release {
        tag: tag.to_owned(),
    };
    (is_release_tag(tag) && is_plain_tag(tag) && is_newer(tag, current)).then_some(release)
}

/// The release the line of the library names, with the check standing at `status`: the newer one
/// an answer of this run named, else the one remembered from an earlier run while automatic
/// checks are on; never one the player dismissed, or an older one than it.
pub fn line_release(
    status: &UpdateStatus,
    settings: &PlayerSettings,
    current: &str,
) -> Option<Release> {
    let release = match status {
        UpdateStatus::Available(release) => Some(release.clone()),
        UpdateStatus::UpToDate => None,
        _ if settings.auto_check_updates => known_release(&settings.known_update_tag, current),
        _ => None,
    };
    release.filter(|release| {
        let dismissed = &settings.dismissed_update_tag;
        dismissed.is_empty() || is_newer(&release.tag, dismissed)
    })
}

/// A check that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// What to show. An automatic check that failed leaves what was shown before it.
    pub status: UpdateStatus,
    /// What to remember as the newer release, when an answer came: its tag, or empty when there
    /// is none. `None` leaves what is remembered.
    pub learned: Option<String>,
}

#[derive(Debug)]
struct Pending {
    answer: Receiver<Option<String>>,
    /// The player pressed the button, so a failure is said.
    asked: bool,
    before: UpdateStatus,
}

/// The check a front end runs, one at a time, on a thread of its own, so a slow or blocked
/// network delays nothing.
#[derive(Debug, Default)]
pub struct UpdateCheck {
    pending: Option<Pending>,
}

impl UpdateCheck {
    /// Whether a check runs.
    pub fn is_running(&self) -> bool {
        self.pending.is_some()
    }

    /// Runs `fetch` (the text of GitHub's answer) beside the caller. `asked` is a press of the
    /// button; `before` is what was shown when the check began. While a check runs nothing new
    /// starts (false), but a press is noted, as the player now waits for the answer.
    pub fn start(
        &mut self,
        asked: bool,
        before: &UpdateStatus,
        fetch: impl FnOnce() -> Option<String> + Send + 'static,
    ) -> bool {
        if let Some(pending) = &mut self.pending {
            pending.asked |= asked;
            return false;
        }
        let (sender, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The front end may be gone when the answer comes: nobody to tell.
            let _ = sender.send(fetch());
        });
        self.pending = Some(Pending {
            answer,
            asked,
            before: before.clone(),
        });
        true
    }

    /// The outcome of the check for the app running `current`, once, when it has come.
    pub fn poll(&mut self, current: &str) -> Option<Finished> {
        let answer = match self.pending.as_ref()?.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        let pending = self.pending.take()?;
        let status = answer.map_or(UpdateStatus::Failed, |json| status_for(&json, current));
        let learned = match &status {
            UpdateStatus::Available(release) => Some(release.tag.clone()),
            UpdateStatus::UpToDate => Some(String::new()),
            _ => None,
        };
        let status = if status == UpdateStatus::Failed && !pending.asked {
            pending.before
        } else {
            status
        };
        Some(Finished { status, learned })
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

    fn answer(tag: &str) -> String {
        format!("{{\"tag_name\": \"{tag}\"}}")
    }

    #[test]
    fn a_pre_release_never_counts() {
        for tag in ["v0.2.0-beta", "v1.0.0-rc.1", "0.1.1-alpha"] {
            assert_eq!(
                status_for(&answer(tag), "0.1.0"),
                UpdateStatus::UpToDate,
                "{tag}"
            );
            assert_eq!(known_release(tag, "0.1.0"), None, "{tag}");
        }
    }

    #[test]
    fn a_cut_off_or_oversized_answer_is_a_failure() {
        for bad in [
            r#"{"tag_name":"v9.9.9""#,
            r#"<html>"tag_name":"v9.9.9"</html>"#,
        ] {
            assert_eq!(status_for(bad, "0.1.0"), UpdateStatus::Failed, "{bad}");
        }
        let huge = format!(
            "{{\"body\":\"{}\",\"tag_name\":\"v9.9.9\"}}",
            "x".repeat(MAX_ANSWER_BYTES)
        );
        assert_eq!(status_for(&huge, "0.1.0"), UpdateStatus::Failed);
    }

    #[test]
    fn a_tag_that_is_no_version_is_a_failure() {
        for tag in ["nightly", "v1.2.3.4"] {
            assert_eq!(
                status_for(&answer(tag), "0.1.0"),
                UpdateStatus::Failed,
                "{tag}"
            );
        }
    }

    fn newer(tag: &str) -> UpdateStatus {
        UpdateStatus::Available(Release {
            tag: tag.to_owned(),
        })
    }

    #[test]
    fn the_library_line_shows_a_newer_version_until_it_is_dismissed() {
        let shown = |status: &UpdateStatus, known: &str, dismissed: &str, automatic: bool| {
            let settings = PlayerSettings {
                auto_check_updates: automatic,
                known_update_tag: known.to_owned(),
                dismissed_update_tag: dismissed.to_owned(),
                ..PlayerSettings::default()
            };
            line_release(status, &settings, "0.1.0").map(|release| release.tag)
        };
        let v2 = Some("v0.2.0".to_owned());
        let unknown = UpdateStatus::Unknown;
        assert_eq!(shown(&unknown, "", "", true), None);
        assert_eq!(shown(&newer("v0.2.0"), "", "", true), v2);
        assert_eq!(
            shown(&newer("v0.2.0"), "", "", false),
            v2,
            "a pressed check"
        );
        assert_eq!(shown(&unknown, "v0.2.0", "", true), v2, "remembered");
        assert_eq!(shown(&unknown, "v0.2.0", "", false), None, "turned off");
        assert_eq!(shown(&UpdateStatus::Failed, "v0.2.0", "", true), v2);
        assert_eq!(shown(&UpdateStatus::UpToDate, "v0.2.0", "", true), None);
        assert_eq!(shown(&unknown, "v0.1.0", "", true), None, "the running one");
        assert_eq!(shown(&unknown, "v0.0.9", "", true), None, "an older one");
        assert_eq!(shown(&unknown, "v0.2.0", "v0.2.0", true), None);
        assert_eq!(shown(&newer("v0.2.0"), "", "v0.2.0", true), None);
        assert_eq!(
            shown(&newer("v0.3.0"), "", "v0.2.0", true),
            Some("v0.3.0".to_owned())
        );
        assert_eq!(
            shown(&newer("v0.2.0"), "", "v0.3.0", true),
            None,
            "older than dismissed"
        );
    }

    fn finish(check: &mut UpdateCheck) -> Finished {
        for _ in 0..2000 {
            if let Some(finished) = check.poll("0.1.0") {
                return finished;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the check never finished");
    }

    #[test]
    fn a_slow_network_is_waited_for_beside_the_caller() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let mut check = UpdateCheck::default();
        let started = check.start(false, &UpdateStatus::Unknown, move || {
            wait.recv().ok()?;
            Some(r#"{"tag_name":"v9.0.0"}"#.to_owned())
        });
        assert!(started);
        assert!(check.is_running());
        assert_eq!(check.poll("0.1.0"), None);
        assert!(
            !check.start(false, &UpdateStatus::Unknown, || None),
            "one at a time"
        );
        go.send(()).unwrap();
        let finished = finish(&mut check);
        assert_eq!(finished.status, newer("v9.0.0"));
        assert_eq!(finished.learned.as_deref(), Some("v9.0.0"));
        assert!(!check.is_running());
    }

    #[test]
    fn only_a_pressed_check_says_it_failed() {
        let mut check = UpdateCheck::default();
        let before = UpdateStatus::Unknown;
        check.start(false, &before, || None);
        let finished = finish(&mut check);
        assert_eq!((finished.status, finished.learned), (before.clone(), None));

        check.start(true, &before, || Some("garbage".to_owned()));
        assert_eq!(finish(&mut check).status, UpdateStatus::Failed);

        // Pressed while the automatic check runs: the player is waiting for it.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        check.start(false, &before, move || {
            wait.recv().ok()?;
            None
        });
        check.start(true, &before, || None);
        go.send(()).unwrap();
        assert_eq!(finish(&mut check).status, UpdateStatus::Failed);
    }

    #[test]
    fn an_up_to_date_answer_forgets_the_version_remembered() {
        let mut check = UpdateCheck::default();
        check.start(false, &UpdateStatus::Unknown, || {
            Some(r#"{"tag_name":"v0.1.0"}"#.to_owned())
        });
        let finished = finish(&mut check);
        assert_eq!(finished.status, UpdateStatus::UpToDate);
        assert_eq!(finished.learned.as_deref(), Some(""));
    }
}
