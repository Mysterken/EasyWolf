// crates/wolf-host/src/opt_out.rs
//! Games whose developer asked that they not be played with `EASYWolf`.
//!
//! A request from a game's developer is honoured for that game: the game is
//! refused, by the title its `Game.dat` gives or by a fingerprint of that
//! file. The list ships with the player and is empty until someone asks
//! (`LEGAL.md` says whom to write to).

use crate::files::GameFiles;

/// What a player is told when the developer of the game asked not to be played.
pub const OPT_OUT_MESSAGE: &str =
    "The developer of this game has asked that it not be played with EASYWolf.";

/// A game that is not played. It matches by its title, or by the fingerprint
/// of its `Game.dat` ([`fingerprint`]) when that is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptOut {
    /// The title the game's `Game.dat` gives; empty to match by fingerprint only.
    pub title: &'static str,
    /// The fingerprint of the game's `Game.dat`, 16 lower-case hexadecimal
    /// digits; empty to match by title only.
    pub fingerprint: &'static str,
}

/// The games that are not played: empty until a developer asks.
pub const OPT_OUT: &[OptOut] = &[];

/// A fingerprint of `bytes` (FNV-1a, 64 bits) as 16 lower-case hexadecimal
/// digits. It tells two `Game.dat` files apart; it is no security measure.
pub fn fingerprint(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Whether `list` holds the game with `title` and a `Game.dat` of `game_dat`.
pub fn is_opted_out(list: &[OptOut], title: Option<&str>, game_dat: Option<&[u8]>) -> bool {
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    let print = game_dat.map(fingerprint);
    list.iter().any(|entry| {
        let by_title = !entry.title.is_empty() && title == Some(entry.title);
        let by_print = !entry.fingerprint.is_empty() && print.as_deref() == Some(entry.fingerprint);
        by_title || by_print
    })
}

/// [`is_opted_out`] for the game in `files`, against `list`.
pub fn files_opted_out(list: &[OptOut], files: &dyn GameFiles) -> bool {
    if list.is_empty() {
        return false;
    }
    let game_dat = ["BasicData/Game.dat", "Game.dat"]
        .into_iter()
        .find_map(|path| files.read(path));
    let title = crate::game_title(files);
    is_opted_out(list, title.as_deref(), game_dat.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    fn blank_project() -> (MemoryFiles, Vec<u8>) {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap();
        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", bytes.clone());
        (files, bytes)
    }

    #[test]
    fn the_shipped_list_is_empty_until_a_developer_asks() {
        assert_eq!(OPT_OUT, &[]);
        let (files, _) = blank_project();
        assert!(!files_opted_out(OPT_OUT, &files));
    }

    #[test]
    fn the_message_is_the_one_players_read() {
        assert_eq!(
            OPT_OUT_MESSAGE,
            "The developer of this game has asked that it not be played with EASYWolf."
        );
    }

    #[test]
    fn a_game_on_the_list_is_found_by_its_title_or_its_fingerprint() {
        let (files, bytes) = blank_project();
        let title = crate::game_title(&files).expect("the fixture has a title");
        // Synthetic entries: leaked so that they can be `'static` in the test.
        let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        let by_title = [OptOut {
            title: leak(title.clone()),
            fingerprint: "",
        }];
        let by_print = [OptOut {
            title: "",
            fingerprint: leak(fingerprint(&bytes)),
        }];
        let other = [
            OptOut {
                title: "Some Other Game",
                fingerprint: "",
            },
            OptOut {
                title: "",
                fingerprint: "0000000000000000",
            },
        ];
        assert!(files_opted_out(&by_title, &files));
        assert!(files_opted_out(&by_print, &files));
        assert!(!files_opted_out(&other, &files));
        // An empty entry matches nothing, not everything.
        let blank = [OptOut {
            title: "",
            fingerprint: "",
        }];
        assert!(!files_opted_out(&blank, &files));
        assert!(!is_opted_out(&blank, None, None));
    }

    #[test]
    fn fingerprints_tell_files_apart() {
        assert_eq!(fingerprint(b""), "cbf29ce484222325");
        assert_ne!(fingerprint(b"a"), fingerprint(b"b"));
        assert_eq!(fingerprint(b"abc").len(), 16);
    }
}
