// crates/wolf-host/src/settings.rs
//! The player's settings, kept between runs as a plain `key=value` text file, one setting per
//! line. The type knows no platform: [`Settings::parse`] and [`Settings::to_text`] are pure, and
//! [`Settings::load`] and [`Settings::save`] take the path the front end gives them.
//!
//! The file is forgiving in both directions. A missing, empty or corrupt file gives the defaults
//! and never stops the app from starting, and a key this version does not know is kept and written
//! back as it was, so a file written by a newer app survives a run of an older one.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The key of the soundfont choice.
const SOUNDFONT_KEY: &str = "soundfont";
/// The key that is written once the player has answered the question about the shared folder.
const SHARED_ASKED_KEY: &str = "shared_folder_asked";
/// The value of [`SoundFontChoice::Builtin`].
const BUILTIN_VALUE: &str = "builtin";
/// What precedes the file name in the value of [`SoundFontChoice::File`].
const FILE_PREFIX: &str = "file:";
/// The longest file name the file systems this runs on hold.
const MAX_NAME_BYTES: usize = 255;

/// Which soundfont plays MIDI music.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SoundFontChoice {
    /// The one the app carries.
    #[default]
    Builtin,
    /// A copy in the app's Soundfonts folder, by file name.
    File(String),
}

/// What the player has set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    pub soundfont: SoundFontChoice,
    /// The player has been asked once whether the games may live in the shared folder (Android's
    /// "storage" build), whatever the answer was: the question is not asked again. Written only
    /// when set, so a file of a player who never met the question reads as it always did.
    pub shared_folder_asked: bool,
    /// The `key=value` lines of keys this version does not know, in file order.
    unknown: Vec<(String, String)>,
}

/// Whether `name` is one plain file name: not empty, not hidden, and with no path separator, `..`,
/// control character or more bytes than a file system holds. A settings file is the player's to
/// edit, and a name from it must never reach outside the folder it is looked up in.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

impl Settings {
    /// The settings in `text`. A line that is no `key=value` is skipped, and a known key with a
    /// value that makes no sense gives that setting's default.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || key.starts_with('#') {
                continue;
            }
            if key == SOUNDFONT_KEY {
                settings.soundfont = parse_soundfont(value);
            } else if key == SHARED_ASKED_KEY {
                settings.shared_folder_asked = value.trim() == "1";
            } else {
                settings.unknown.push((key.to_owned(), value.to_owned()));
            }
        }
        settings
    }

    /// The settings as the text of the file.
    pub fn to_text(&self) -> String {
        let value = match &self.soundfont {
            SoundFontChoice::Builtin => BUILTIN_VALUE.to_owned(),
            SoundFontChoice::File(name) => format!("{FILE_PREFIX}{name}"),
        };
        let mut text = format!("{SOUNDFONT_KEY}={value}\n");
        if self.shared_folder_asked {
            text.push_str(&format!("{SHARED_ASKED_KEY}=1\n"));
        }
        for (key, value) in &self.unknown {
            text.push_str(&format!("{key}={value}\n"));
        }
        text
    }

    /// The settings in the file at `path`; the defaults when it is missing, unreadable or corrupt.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "cannot read {}: {error}; using the defaults",
                        path.display()
                    );
                }
                Self::default()
            }
        }
    }

    /// Writes the settings to `path` in one step: a temporary file beside it is written and
    /// renamed over it, so a crash leaves the old file or the new one, never half of either.
    ///
    /// # Errors
    ///
    /// The folder cannot be made or written to; the temporary file is deleted.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomically(path, self.to_text().as_bytes())
    }
}

/// Writes `bytes` to `path` in one step: a temporary file beside it is written and renamed over
/// it, so a crash leaves the old file or the new one, never half of either. The folder is made
/// when it is missing. The settings and the patch lists ([`crate::patches`]) are kept this way.
///
/// # Errors
///
/// The folder cannot be made or written to; the temporary file is deleted.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    if let Some(folder) = folder {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(".tmp");
    let temporary: PathBuf = folder.map_or_else(
        || PathBuf::from(&temporary_name),
        |folder| folder.join(&temporary_name),
    );
    let written = write_file(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// The choice a `soundfont=` value names; the built-in one for a value that names none.
fn parse_soundfont(value: &str) -> SoundFontChoice {
    match value.strip_prefix(FILE_PREFIX) {
        Some(name) if is_plain_file_name(name) => SoundFontChoice::File(name.to_owned()),
        _ => SoundFontChoice::Builtin,
    }
}

/// `bytes` in a new file at `path`, on disk before it returns.
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh empty folder under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-host-settings-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn chosen(name: &str) -> Settings {
        Settings {
            soundfont: SoundFontChoice::File(name.to_owned()),
            ..Settings::default()
        }
    }

    #[test]
    fn the_defaults_use_the_built_in_soundfont() {
        assert_eq!(Settings::default().soundfont, SoundFontChoice::Builtin);
        assert_eq!(Settings::default().to_text(), "soundfont=builtin\n");
    }

    #[test]
    fn the_answered_question_is_written_only_once_asked_and_survives_the_round_trip() {
        let asked = Settings {
            shared_folder_asked: true,
            ..chosen("Piano.sf2")
        };
        assert_eq!(
            asked.to_text(),
            "soundfont=file:Piano.sf2\nshared_folder_asked=1\n"
        );
        assert_eq!(Settings::parse(&asked.to_text()), asked);
        assert!(!Settings::parse("soundfont=builtin\n").shared_folder_asked);
        assert!(!Settings::parse("shared_folder_asked=maybe\n").shared_folder_asked);
        // It is a key this version owns, not one kept as unknown.
        assert_eq!(
            Settings::parse("shared_folder_asked=1\n").to_text(),
            "soundfont=builtin\nshared_folder_asked=1\n"
        );
    }

    #[test]
    fn a_choice_survives_a_round_trip_through_the_text() {
        for settings in [
            Settings::default(),
            chosen("Piano.sf2"),
            chosen("My Piano (2).sf2"),
            chosen("日本語.sf2"),
        ] {
            assert_eq!(Settings::parse(&settings.to_text()), settings);
        }
        assert_eq!(chosen("a b.sf2").to_text(), "soundfont=file:a b.sf2\n");
    }

    #[test]
    fn a_choice_survives_a_round_trip_through_the_disk() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.txt");
        chosen("Piano.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("Piano.sf2"));
    }

    #[test]
    fn line_endings_and_blank_lines_do_not_matter() {
        let text = "\r\n\r\nsoundfont=file:Piano.sf2\r\n\r\n";
        assert_eq!(Settings::parse(text), chosen("Piano.sf2"));
    }

    #[test]
    fn keys_this_version_does_not_know_are_kept_and_written_back() {
        let text = "tap_walk=on\nsoundfont=file:Piano.sf2\nfuture_key=a=b c\n";
        let settings = Settings::parse(text);
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("Piano.sf2".into())
        );
        assert_eq!(
            settings.to_text(),
            "soundfont=file:Piano.sf2\ntap_walk=on\nfuture_key=a=b c\n"
        );
        // They are kept across a change of what this version owns, and across the disk.
        let temp = TempDir::new();
        let path = temp.0.join("settings.txt");
        let changed = Settings {
            soundfont: SoundFontChoice::Builtin,
            ..settings
        };
        changed.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "soundfont=builtin\ntap_walk=on\nfuture_key=a=b c\n"
        );
    }

    #[test]
    fn a_missing_or_empty_file_gives_the_defaults() {
        let temp = TempDir::new();
        assert_eq!(
            Settings::load(&temp.0.join("settings.txt")),
            Settings::default()
        );
        std::fs::write(temp.0.join("settings.txt"), b"").unwrap();
        assert_eq!(
            Settings::load(&temp.0.join("settings.txt")),
            Settings::default()
        );
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults_and_never_panics() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.txt");
        // Not text at all.
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x9f, b'=', 0x80]).unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        // Text that is no settings.
        for junk in [
            "no equals sign here\n",
            "=\n",
            "===\n",
            "soundfont\n",
            "soundfont=\n",
            "soundfont=file:\n",
            "soundfont=sideways\n",
            "\0\0\0\n",
            "# a comment\n",
            &"x".repeat(100_000),
        ] {
            assert_eq!(
                Settings::parse(junk).soundfont,
                SoundFontChoice::Builtin,
                "{junk:.40?}"
            );
        }
        // A folder where the file should be.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn a_file_name_with_a_path_in_it_is_rejected() {
        for hostile in [
            "../evil.sf2",
            "..",
            "...",
            "a/../b.sf2",
            "sub/piano.sf2",
            "/etc/passwd",
            r"..\evil.sf2",
            r"sub\piano.sf2",
            "C:\\piano.sf2",
            ".hidden.sf2",
            ".",
            "tab\there.sf2",
            "nul\0.sf2",
            "line\nbreak.sf2",
            "",
        ] {
            assert!(!is_plain_file_name(hostile), "{hostile:?}");
            // A line break would end the line: what follows it is another line.
            if !hostile.contains('\n') {
                let settings = Settings::parse(&format!("soundfont=file:{hostile}\n"));
                assert_eq!(settings.soundfont, SoundFontChoice::Builtin, "{hostile:?}");
            }
        }
        assert!(!is_plain_file_name(&"a".repeat(256)));
        assert!(is_plain_file_name(&"a".repeat(255)));
        for fine in [
            "Piano.sf2",
            "a b.sf2",
            "日本語.sf2",
            "x-1.sf2",
            "GM (2).sf2",
        ] {
            assert!(is_plain_file_name(fine), "{fine:?}");
        }
    }

    #[test]
    fn a_hostile_name_is_dropped_when_the_file_is_saved_again() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.txt");
        std::fs::write(&path, "soundfont=file:../evil.sf2\nkeep=me\n").unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
        settings.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "soundfont=builtin\nkeep=me\n"
        );
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_no_temporary_file() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.txt");
        chosen("One.sf2").save(&path).unwrap();
        chosen("Two.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("Two.sf2"));
        assert_eq!(temp.names(), ["settings.txt"]);
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file_and_no_temporary_file() {
        let temp = TempDir::new();
        // Renaming a file over a folder fails.
        let path = temp.0.join("settings.txt");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), b"x").unwrap();
        assert!(chosen("One.sf2").save(&path).is_err());
        assert_eq!(temp.names(), ["settings.txt"]);
        assert!(path.join("inside").is_file());
    }

    #[test]
    fn saving_makes_the_folder_it_is_missing() {
        let temp = TempDir::new();
        let path = temp.0.join("files/settings.txt");
        chosen("One.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("One.sf2"));
    }
}
