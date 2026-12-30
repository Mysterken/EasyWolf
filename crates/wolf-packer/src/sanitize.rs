//! What belongs in a release, and what a game's title becomes as a folder name, a slug or an
//! application identifier. The rules are those of `tools/package_desktop.py` and
//! `tools/package_apk.py`.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::sign::CREATOR_KEY_FILE;

/// The extension (lower case, without the dot) of a save file.
const SAVE_EXTENSION: &str = "sav";

/// Files `EasyWolf` itself writes into a game's folder, or keeps beside one, by name (lower
/// case): the key that signs a creator's apps, the player's key file, a saves export and the
/// copies of the diagnostics.
const OWN_NAMES: [&str; 5] = [
    CREATOR_KEY_FILE,
    "keys.toml",
    "easywolf-saves.txt",
    "easywolf-hud.txt",
    "easywolf-hud-report.txt",
];

/// The first line of the player's settings file as `EasyWolf` writes it.
const SETTINGS_HEADER: &[u8] = b"# EasyWolf Player Settings";

/// The most of a `.pem` file read to tell a private key from a certificate.
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

/// Documents copied from the game's folder, by extension (lower case, without the dot).
pub const DOC_EXTENSIONS: [&str; 4] = ["txt", "html", "htm", "md"];

/// Names (without extension, lower case) of files that look like documents but are what a test
/// run leaves behind.
pub const DEBUG_STEMS: [&str; 8] = [
    "log", "logs", "debug", "crash", "error", "errors", "output", "trace",
];

/// Operating-system junk, by file name (lower case).
pub const JUNK_NAMES: [&str; 4] = [".ds_store", "thumbs.db", "desktop.ini", "__macosx"];

/// Extensions (lower case, without the dot) that never belong in a release.
pub const FORBIDDEN_EXTENSIONS: [&str; 7] = ["bat", "cmd", "ps1", "sh", "log", "csv", "pdb"];

/// The extension of `name` in lower case, without the dot; empty without one.
fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

/// The part of `name` before its last dot, in lower case.
fn stem(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_lowercase(),
        _ => name.to_lowercase(),
    }
}

/// Whether `name` is a file the operating system leaves behind (`.DS_Store`, `Thumbs.db` ...).
#[must_use]
pub fn is_junk_name(name: &str) -> bool {
    JUNK_NAMES.contains(&name.to_lowercase().as_str())
}

/// Whether `name` has an extension that never belongs in a release (`.bat`, `.log` ...).
#[must_use]
pub fn has_forbidden_extension(name: &str) -> bool {
    FORBIDDEN_EXTENSIONS.contains(&extension(name).as_str())
}

/// Whether `name` is a document by its extension (`.txt`, `.md`, `.html`, `.htm`).
#[must_use]
pub fn has_doc_extension(name: &str) -> bool {
    DOC_EXTENSIONS.contains(&extension(name).as_str())
}

/// Whether `name` is called like the leftovers of a test run (`Log.txt`, `debug`, `Crash.txt`,
/// `trace.html` ...): a debug stem with a document extension or none. A picture called
/// `error.png` is the game's own.
#[must_use]
pub fn is_debug_name(name: &str) -> bool {
    let ext = extension(name);
    (ext.is_empty() || DOC_EXTENSIONS.contains(&ext.as_str()) || ext == "log")
        && DEBUG_STEMS.contains(&stem(name).as_str())
}

/// Whether the file called `name` beside a game's `Game.exe` is a document to ship with it.
#[must_use]
pub fn is_doc(name: &str) -> bool {
    has_doc_extension(name)
        && !is_debug_name(name)
        && !is_junk_name(name)
        // The engine's record of the game's build, which a release places itself.
        && !name.eq_ignore_ascii_case(wolf_parsers::pe_version::EXE_VERSION_RECORD)
}

/// Whether the file called `name` is a save file. A release leaves these out unless the creator
/// asks for them: the saves in a game's folder are usually the creator's own.
#[must_use]
pub fn is_save_file(name: &str) -> bool {
    extension(name) == SAVE_EXTENSION
}

/// Whether the file at `source`, with the relative path `path` (`/`-separated), is one of
/// `EasyWolf`'s own or a secret, which never goes into a release: signing keys (any `.pem` that
/// holds a private key), the key file, the player's settings, savestates, bug bundles, save
/// backups, earlier copies of saves, saved moments and half-written files.
#[must_use]
pub fn is_private_file(path: &str, source: &Path) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let backup = |part: &str| {
        part == "SavesBackup"
            || part == "Save.backup"
            || part.ends_with(".easywolf-history")
            || part.ends_with(".easywolf-moments")
            || part.starts_with(".replaced-")
    };
    if path.split('/').any(backup)
        || OWN_NAMES.contains(&name.as_str())
        || [".ewstate", ".ewmoment", ".ewbug.zip", ".ew-tmp"]
            .iter()
            .any(|end| name.ends_with(end))
    {
        return true;
    }
    if name == "settings.ini" {
        return starts_with(source, SETTINGS_HEADER.len() as u64, |head| {
            head == SETTINGS_HEADER
        });
    }
    extension(&name) == "pem"
        && starts_with(source, MAX_KEY_FILE_BYTES, |head| {
            head.windows(11).any(|window| window == b"PRIVATE KEY")
        })
}

/// Whether the first `length` bytes of the file at `source` are what `test` looks for. A file
/// that cannot be read counts as such: it could not be packed either.
fn starts_with(source: &Path, length: u64, test: impl Fn(&[u8]) -> bool) -> bool {
    let mut head = Vec::new();
    File::open(source)
        .and_then(|file| file.take(length).read_to_end(&mut head))
        .map_or(true, |_| test(&head))
}

/// Whether a file with the relative path `path` (`/`-separated) goes into a release: no
/// component is junk, and the file is neither a script, a log, a debug dump nor a debug-named
/// text.
#[must_use]
pub fn is_release_file(path: &str) -> bool {
    let mut parts = path.split('/').filter(|part| !part.is_empty()).peekable();
    while let Some(part) = parts.next() {
        if is_junk_name(part) {
            return false;
        }
        if parts.peek().is_none() && (has_forbidden_extension(part) || is_debug_name(part)) {
            return false;
        }
    }
    true
}

/// One line: runs of ASCII whitespace and control characters become one space, trimmed.
#[must_use]
pub fn normalize_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch <= ' ' || ch == '\x7f' {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        }
    }
    out
}

/// `title` as a folder name any file system takes: forbidden characters and runs of whitespace
/// become one space, trailing dots and spaces go; reserved device names get a `_`; `fallback`
/// when nothing is left. At most 120 characters.
#[must_use]
pub fn safe_folder_name(title: &str, fallback: &str) -> String {
    let mut name = String::new();
    let mut pending_space = false;
    for ch in title.chars() {
        let forbidden = ch.is_control() && ch <= '\u{1f}'
            || ch == '\x7f'
            || "<>:\"/\\|?*".contains(ch)
            || ch.is_whitespace();
        if forbidden {
            pending_space = true;
        } else {
            if pending_space {
                name.push(' ');
            }
            pending_space = false;
            name.push(ch);
        }
    }
    // A leading run of forbidden characters leaves a leading space: trim as Python's strip.
    let mut name = name.trim_matches(|c| c == ' ' || c == '.').to_string();
    let upper = name.to_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0');
    if reserved {
        name.push('_');
    }
    let cut: String = name.chars().take(120).collect();
    let cut = cut.trim_end_matches([' ', '.']);
    if cut.is_empty() {
        fallback.to_string()
    } else {
        cut.to_string()
    }
}

/// `title` as a lower case ASCII slug (words joined by hyphens), `game` when none is left. It
/// names the Linux launcher entry and ends the macOS bundle identifier.
#[must_use]
pub fn slug_of(title: &str) -> String {
    let mut slug = String::new();
    let mut pending = false;
    for ch in title.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if pending && !slug.is_empty() {
                slug.push('-');
            }
            pending = false;
            slug.push(ch);
        } else {
            pending = true;
        }
    }
    if slug.is_empty() {
        "game".to_string()
    } else {
        slug
    }
}

/// The folder name as a Java package segment: lower-case ASCII letters and digits, every other
/// run of characters one `_`, trimmed, `g` in front of a start that is not a letter, at most 24
/// characters, `game` for nothing.
#[must_use]
pub fn package_slug(folder_name: &str) -> String {
    let mut slug = String::new();
    let mut pending = false;
    for ch in folder_name.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if pending && !slug.is_empty() {
                slug.push('_');
            }
            pending = false;
            slug.push(ch);
        } else {
            pending = true;
        }
    }
    if slug.chars().next().is_some_and(|c| !c.is_ascii_lowercase()) {
        slug.insert(0, 'g');
    }
    slug.truncate(24);
    let slug = slug.trim_end_matches('_');
    if slug.is_empty() {
        "game".to_string()
    } else {
        slug.to_string()
    }
}

/// `com.easywolf.game.<slug>_<hash6>`; `hash6` is the first six hex digits of the SHA-256 of
/// the label (UTF-8), so the id is the same on every build of a game, differs between games and
/// carries no title.
#[must_use]
pub fn package_id(folder_name: &str, label: &str) -> String {
    let digest = Sha256::digest(label.as_bytes());
    let hash6: String = digest
        .iter()
        .take(3)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("com.easywolf.game.{}_{hash6}", package_slug(folder_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table `tools/release_files.py` is tested with too, so that both rules agree.
    #[test]
    fn saves_and_private_files_are_those_of_the_shared_table() {
        let dir = tempfile::tempdir().unwrap();
        for line in include_str!("../testdata/release_files.txt").lines() {
            let Some((kind, path)) = line.split_once(' ').filter(|_| !line.starts_with('#')) else {
                continue;
            };
            let source = dir.path().join(path);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            let name = path.rsplit('/').next().unwrap();
            let content: &[u8] = match (kind, extension(name).as_str()) {
                ("private", "ini") => b"# EasyWolf Player Settings\npad_layout=0\n",
                ("private", "pem") => b"-----BEGIN PRIVATE\x20KEY-----\nAA\n",
                _ => b"x",
            };
            std::fs::write(&source, content).unwrap();
            let found = if is_private_file(path, &source) {
                "private"
            } else if is_save_file(name) {
                "save"
            } else {
                "kept"
            };
            assert_eq!(found, kind, "{path}");
        }
    }

    #[test]
    fn junk_and_forbidden_files_are_rejected() {
        for bad in [
            "Data/.DS_Store",
            "Data/sub/Thumbs.db",
            "desktop.ini",
            "run.bat",
            "Run.CMD",
            "setup.ps1",
            "x.sh",
            "Data/out.log",
            "table.csv",
            "game.pdb",
            "Log.txt",
            "DEBUG.md",
            "crash.html",
            "Error.txt",
            "trace",
            "__MACOSX/Data/a.png",
        ] {
            assert!(!is_release_file(bad), "{bad} must be rejected");
        }
        for good in [
            "Data/BasicData/Game.dat",
            "Data/Pic/error.png",
            "Data/Sound/log.ogg",
            "Game.ini",
            "Readme.txt",
            "Data/日本語/画像.png",
        ] {
            assert!(is_release_file(good), "{good} must be kept");
        }
    }

    #[test]
    fn documents_are_the_readme_family_without_test_run_leftovers() {
        assert!(is_doc("Readme.txt"));
        assert!(is_doc("説明書.HTM"));
        assert!(is_doc("manual.md"));
        assert!(!is_doc("Log.txt"));
        assert!(!is_doc("notes.pdf"));
        assert!(!is_doc("Game.ini"));
    }

    #[test]
    fn titles_become_safe_folder_names() {
        assert_eq!(safe_folder_name("A: B/C?  D", "Game"), "A B C D");
        assert_eq!(safe_folder_name("  ..Title.. ", "Game"), "Title");
        assert_eq!(safe_folder_name("???", "Game"), "Game");
        assert_eq!(safe_folder_name("con", "Game"), "con_");
        assert_eq!(safe_folder_name("LPT1", "Game"), "LPT1_");
        assert_eq!(safe_folder_name("COM0", "Game"), "COM0");
        assert_eq!(safe_folder_name("魔女の家", "Game"), "魔女の家");
        assert_eq!(
            safe_folder_name(&"x".repeat(300), "Game").chars().count(),
            120
        );
    }

    #[test]
    fn slugs_follow_the_python_packagers() {
        assert_eq!(slug_of("My Game: Part 2!"), "my-game-part-2");
        assert_eq!(slug_of("魔女の家"), "game");
        assert_eq!(package_slug("2 Fast Game"), "g2_fast_game");
        assert_eq!(package_slug("魔女"), "game");
        assert_eq!(
            package_slug("A very long game name that goes on and on"),
            "a_very_long_game_name_th"
        );
        assert_eq!(normalize_title("  a \t\n b\u{0}c  "), "a b c");
    }

    #[test]
    fn package_id_is_stable_and_valid() {
        let id = package_id("My Game", "My Game");
        assert_eq!(id, package_id("My Game", "My Game"));
        assert_ne!(id, package_id("My Game", "Other"));
        let (head, tail) = id.rsplit_once('_').unwrap();
        assert_eq!(head, "com.easywolf.game.my_game");
        assert_eq!(tail.len(), 6);
        assert!(tail.bytes().all(|b| b.is_ascii_hexdigit()));
        // The SHA-256 of "My Game" starts with the hash in the id.
        let full = Sha256::digest(b"My Game");
        assert_eq!(
            tail,
            format!("{:02x}{:02x}{:02x}", full[0], full[1], full[2])
        );
    }
}
