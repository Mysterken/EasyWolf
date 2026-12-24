//! What the player changed about how a game is listed: its title, its version label and its
//! icon. The library lists the game by what the game says ([`GameDescriptor`]); the overrides are
//! laid over that each time the library is scanned ([`GameMetadata::apply`]).
//!
//! They are kept apart from the game, beside the per-game settings, as the game may be a `.zip`
//! or lie where the app cannot write, and like the saves they stay when the game is removed.
//! A game's overrides are two files in one folder, named by the game's slug: `<slug>.ini` holds
//! `title=` and `version=` lines, `<slug>.icon` the bytes of the picked image. A field that is
//! not set is not written, and a game with nothing set has no file at all.

use std::io;
use std::path::{Path, PathBuf};

use crate::settings::{is_plain_file_name, write_atomically};
use crate::sideload::GameDescriptor;

/// The most characters a title override keeps.
pub const MAX_TITLE_CHARS: usize = 120;
/// The most characters a version label override keeps.
pub const MAX_VERSION_CHARS: usize = 40;
/// The largest icon image kept: far more than any icon needs, and a bound on what a picked file
/// can cost in memory (every card holds its decoded icon).
pub const MAX_ICON_BYTES: usize = 4 * 1024 * 1024;

const TITLE_KEY: &str = "title";
const VERSION_KEY: &str = "version";
const INI_EXTENSION: &str = "ini";
const ICON_EXTENSION: &str = "icon";

/// The overrides of one game; `None` is a field left as the game says it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameMetadata {
    /// Replaces [`GameDescriptor::title`].
    pub title: Option<String>,
    /// Replaces [`GameDescriptor::game_version`]; the engine version is detected and never replaced.
    pub version: Option<String>,
    /// Replaces [`GameDescriptor::icon`]: an encoded PNG, JPEG or ICO image.
    pub icon: Option<Vec<u8>>,
}

/// `text` as one line of at most `max` characters, with the control characters out; `None` when
/// nothing is left.
fn clean_line(text: &str, max: usize) -> Option<String> {
    let single: String = text.chars().filter(|c| !c.is_control()).collect();
    let line: String = single.trim().chars().take(max).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Whether `bytes` begin like a PNG, a JPEG or an ICO image: the formats the library can show.
pub fn is_icon_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(&[0, 0, 1, 0])
}

impl GameMetadata {
    /// The overrides with the text cleaned the way they are kept: one line each, trimmed, cut at
    /// its limit, and a blank field not set. An icon that is no image, or is too large, is dropped.
    #[must_use]
    pub fn cleaned(self) -> Self {
        Self {
            title: self
                .title
                .and_then(|title| clean_line(&title, MAX_TITLE_CHARS)),
            version: self
                .version
                .and_then(|version| clean_line(&version, MAX_VERSION_CHARS)),
            icon: self
                .icon
                .filter(|icon| icon.len() <= MAX_ICON_BYTES && is_icon_image(icon)),
        }
    }

    /// Whether nothing is overridden.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.version.is_none() && self.icon.is_none()
    }

    /// The overrides in the text of an `.ini` file (the icon is a file of its own).
    fn to_text(&self) -> String {
        let mut text = String::from("# EasyWolf Game Details (overrides how the game is listed)\n");
        if let Some(title) = &self.title {
            text.push_str(&format!("{TITLE_KEY}={title}\n"));
        }
        if let Some(version) = &self.version {
            text.push_str(&format!("{VERSION_KEY}={version}\n"));
        }
        text
    }

    /// The overrides in `text`; a line that is no `key=value`, and a key not known, are skipped.
    fn from_text(text: &str) -> Self {
        let mut metadata = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                TITLE_KEY => metadata.title = clean_line(value, MAX_TITLE_CHARS),
                VERSION_KEY => metadata.version = clean_line(value, MAX_VERSION_CHARS),
                _ => {}
            }
        }
        metadata
    }

    /// Lays the overrides over `game`: the title and game version replace the game's, and the icon
    /// replaces its icon.
    pub fn apply(&self, game: &mut GameDescriptor) {
        if let Some(title) = &self.title {
            game.title.clone_from(title);
        }
        if let Some(version) = &self.version {
            game.game_version = Some(version.clone());
        }
        if let Some(icon) = &self.icon {
            game.icon = Some(icon.clone());
        }
    }
}

/// The folder the overrides of the games are kept in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataStore {
    root: PathBuf,
}

impl MetadataStore {
    /// The store in the folder `root`, which need not exist yet.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The folder the files are in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn file(&self, slug: &str, extension: &str) -> Option<PathBuf> {
        is_plain_file_name(slug).then(|| self.root.join(format!("{slug}.{extension}")))
    }

    /// The overrides of the game `slug`; none when it has no files, and what can be read of a
    /// damaged one.
    pub fn load(&self, slug: &str) -> GameMetadata {
        let text = self
            .file(slug, INI_EXTENSION)
            .and_then(|path| std::fs::read_to_string(path).ok());
        let icon = self
            .file(slug, ICON_EXTENSION)
            .and_then(|path| std::fs::read(path).ok());
        GameMetadata {
            icon,
            ..text
                .as_deref()
                .map(GameMetadata::from_text)
                .unwrap_or_default()
        }
        .cleaned()
    }

    /// Keeps `metadata` (cleaned, see [`GameMetadata::cleaned`]) as the overrides of the game
    /// `slug`. A field it leaves unset is cleared, and when nothing is set the game's files are
    /// deleted.
    ///
    /// # Errors
    ///
    /// `slug` is no plain file name, or the files cannot be written.
    pub fn save(&self, slug: &str, metadata: GameMetadata) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "not a game's name");
        let ini = self.file(slug, INI_EXTENSION).ok_or_else(invalid)?;
        let icon = self.file(slug, ICON_EXTENSION).ok_or_else(invalid)?;
        let metadata = metadata.cleaned();
        let has_text = metadata.title.is_some() || metadata.version.is_some();
        if has_text {
            write_atomically(&ini, metadata.to_text().as_bytes())?;
        } else {
            remove_if_present(&ini)?;
        }
        match &metadata.icon {
            Some(bytes) => write_atomically(&icon, bytes),
            None => remove_if_present(&icon),
        }
    }

    /// Lays the overrides of each of `games` over it.
    pub fn apply_all(&self, games: &mut [GameDescriptor]) {
        for game in games {
            if game.is_installable {
                continue;
            }
            self.load(&game.slug).apply(game);
        }
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-metadata-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn game(slug: &str) -> GameDescriptor {
        GameDescriptor {
            title: "Original".to_owned(),
            slug: slug.to_owned(),
            icon: Some(b"original icon".to_vec()),
            source_path: PathBuf::from("/games/original"),
            is_archive: false,
            engine_version: "WOLF RPG v3.31".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    fn all_three() -> GameMetadata {
        GameMetadata {
            title: Some("Quiet Orchard Keeper (Director's Cut)".to_owned()),
            version: Some("v1.05".to_owned()),
            icon: Some(PNG.to_vec()),
        }
    }

    #[test]
    fn the_overrides_replace_the_title_version_and_icon_of_the_descriptor() {
        let mut listed = game("orchard");
        all_three().apply(&mut listed);
        assert_eq!(listed.title, "Quiet Orchard Keeper (Director's Cut)");
        assert_eq!(listed.game_version.as_deref(), Some("v1.05"));
        assert_eq!(
            listed.engine_version, "WOLF RPG v3.31",
            "a typed version never replaces the detected engine"
        );
        assert_eq!(listed.icon, Some(PNG.to_vec()));
        // What the overrides do not name stays as the game says it.
        assert_eq!(listed.slug, "orchard", "the saves must stay where they are");
        assert_eq!(listed.source_path, PathBuf::from("/games/original"));
    }

    #[test]
    fn a_field_left_unset_keeps_what_the_game_says() {
        let mut listed = game("orchard");
        GameMetadata {
            version: Some("v2".to_owned()),
            ..GameMetadata::default()
        }
        .apply(&mut listed);
        assert_eq!(listed.title, "Original");
        assert_eq!(listed.game_version.as_deref(), Some("v2"));
        assert_eq!(listed.engine_version, "WOLF RPG v3.31");
        assert_eq!(listed.icon, Some(b"original icon".to_vec()));
    }

    #[test]
    fn the_overrides_survive_the_disk_and_a_scan_applies_them() {
        let temp = TempDir::new();
        let store = MetadataStore::new(temp.0.join("GameMetadata"));
        assert!(store.load("orchard").is_empty());
        store.save("orchard", all_three()).unwrap();
        assert_eq!(store.load("orchard"), all_three());

        let mut scanned = vec![game("orchard"), game("other")];
        store.apply_all(&mut scanned);
        assert_eq!(scanned[0].title, "Quiet Orchard Keeper (Director's Cut)");
        assert_eq!(scanned[0].icon, Some(PNG.to_vec()));
        assert_eq!(scanned[1], game("other"), "another game is not touched");
    }

    #[test]
    fn saving_nothing_deletes_the_files_and_a_cleared_field_goes() {
        let temp = TempDir::new();
        let store = MetadataStore::new(&temp.0);
        store.save("orchard", all_three()).unwrap();
        store
            .save(
                "orchard",
                GameMetadata {
                    title: Some("Only title".to_owned()),
                    ..GameMetadata::default()
                },
            )
            .unwrap();
        let kept = store.load("orchard");
        assert_eq!(kept.title.as_deref(), Some("Only title"));
        assert_eq!((kept.version, kept.icon), (None, None));
        assert!(!temp.0.join("orchard.icon").exists(), "Reset Icon");

        store.save("orchard", GameMetadata::default()).unwrap();
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
        // Clearing what was never set is no error.
        store.save("never", GameMetadata::default()).unwrap();
    }

    #[test]
    fn a_blank_title_or_version_is_no_override() {
        let temp = TempDir::new();
        let store = MetadataStore::new(&temp.0);
        store
            .save(
                "orchard",
                GameMetadata {
                    title: Some("   ".to_owned()),
                    version: Some(String::new()),
                    icon: None,
                },
            )
            .unwrap();
        assert!(store.load("orchard").is_empty());
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
    }

    #[test]
    fn text_is_one_trimmed_bounded_line() {
        let cleaned = GameMetadata {
            title: Some(format!("  A\nB\t{}  ", "x".repeat(300))),
            version: Some("v\u{7}1".repeat(40)),
            icon: None,
        }
        .cleaned();
        let title = cleaned.title.unwrap();
        assert!(!title.contains('\n') && !title.contains('\t'));
        assert!(title.starts_with("AB"));
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(cleaned.version.unwrap().chars().count(), MAX_VERSION_CHARS);
    }

    #[test]
    fn an_icon_that_is_no_image_or_too_large_is_refused() {
        let cleaned = |icon: Vec<u8>| {
            GameMetadata {
                icon: Some(icon),
                ..GameMetadata::default()
            }
            .cleaned()
            .icon
        };
        assert_eq!(cleaned(PNG.to_vec()), Some(PNG.to_vec()));
        assert_eq!(
            cleaned(vec![0xFF, 0xD8, 0xFF, 0xE0]),
            Some(vec![0xFF, 0xD8, 0xFF, 0xE0])
        );
        assert_eq!(
            cleaned(vec![0, 0, 1, 0, 1, 0]),
            Some(vec![0, 0, 1, 0, 1, 0])
        );
        assert_eq!(cleaned(b"#!/bin/sh".to_vec()), None);
        assert_eq!(cleaned(Vec::new()), None);
        let mut huge = PNG.to_vec();
        huge.resize(MAX_ICON_BYTES + 1, 0);
        assert_eq!(cleaned(huge), None);
    }

    #[test]
    fn a_slug_that_could_leave_the_folder_is_refused() {
        let temp = TempDir::new();
        let store = MetadataStore::new(temp.0.join("inner"));
        for slug in ["../escape", "a/b", "", ".hidden"] {
            assert!(store.save(slug, all_three()).is_err(), "{slug:?}");
            assert!(store.load(slug).is_empty(), "{slug:?}");
        }
        assert!(!temp.0.join("escape.ini").exists());
    }

    #[test]
    fn a_damaged_file_gives_what_can_be_read() {
        let temp = TempDir::new();
        std::fs::write(
            temp.0.join("orchard.ini"),
            "garbage\nmystery=1\ntitle=Kept\nversion=\n",
        )
        .unwrap();
        std::fs::write(temp.0.join("orchard.icon"), b"not an image").unwrap();
        let loaded = MetadataStore::new(&temp.0).load("orchard");
        assert_eq!(loaded.title.as_deref(), Some("Kept"));
        assert_eq!((loaded.version, loaded.icon), (None, None));
    }

    #[test]
    fn an_installable_card_is_not_customized() {
        let temp = TempDir::new();
        let store = MetadataStore::new(&temp.0);
        store.save("orchard", all_three()).unwrap();
        let mut card = game("orchard");
        card.is_installable = true;
        let mut cards = [card.clone()];
        store.apply_all(&mut cards);
        assert_eq!(cards[0], card);
    }
}
