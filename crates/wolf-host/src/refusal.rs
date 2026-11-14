//! Games the player does not play, and why.
//!
//! A game is refused when its data is locked in a way the player does not
//! read: the Pro protection, an archive version it does not know, or an
//! package locked by its creator when the player has no game passphrase to open it with.
//! The refusal is recognised from the outcome of the plain reading, never by
//! decoding what is locked.

use std::fmt;

use wolf_parsers::protection::{PROTECTED_MESSAGE, dat_is_protected};

use crate::files::GameFiles;
use crate::opt_out::{OPT_OUT, OPT_OUT_MESSAGE, OptOut, files_opted_out};

/// Why a game is not played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The game uses the Pro protection.
    Protected,
    /// An archive of a version the player does not know.
    UnsupportedVersion,
    /// A package locked by its creator; the player has no game passphrase.
    NeedsKey,
    /// The game passphrase the player gave does not open the package.
    WrongKey,
    /// The developer of the game asked that it not be played with `EASYWolf`
    /// ([`crate::opt_out`]).
    OptedOut,
}

impl Refusal {
    /// Whether giving a (different) game passphrase could let the game play.
    pub fn wants_key(self) -> bool {
        matches!(self, Self::NeedsKey | Self::WrongKey)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Protected => PROTECTED_MESSAGE,
            Self::UnsupportedVersion => "unsupported archive version",
            Self::NeedsKey => "This game is locked with a passphrase chosen by its creator. Give the game passphrase to play it.",
            Self::WrongKey => "The game passphrase given does not open this game.",
            Self::OptedOut => OPT_OUT_MESSAGE,
        })
    }
}

impl std::error::Error for Refusal {}

/// The game passphrase as the player writes it: hexadecimal bytes (`4a6f6e`), spaces and
/// a leading `0x` allowed.
///
/// # Errors
///
/// The text is empty, has an odd number of digits, or has a character that is
/// no hexadecimal digit.
pub fn parse_game_passphrase(text: &str) -> Result<Vec<u8>, String> {
    let text = text.trim();
    let text = text.strip_prefix("0x").unwrap_or(text);
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if digits.is_empty() {
        return Err("the game passphrase is empty".to_owned());
    }
    if !digits.len().is_multiple_of(2) {
        return Err("the game passphrase needs an even number of hexadecimal digits".to_owned());
    }
    digits
        .chunks(2)
        .map(|pair| {
            let digit = |byte: u8| char::from(byte).to_digit(16);
            match (digit(pair[0]), digit(pair[1])) {
                (Some(high), Some(low)) => u8::try_from(high * 16 + low)
                    .map_err(|_| "the game passphrase has a bad digit".to_owned()),
                _ => Err(
                    "the game passphrase has a character that is no hexadecimal digit".to_owned(),
                ),
            }
        })
        .collect()
}

/// The data files of a game that the Pro protection can lock (the databases,
/// `Game.dat`, `CommonEvent.dat`, `TileSetData.dat`, `MapTree*.dat`), by name.
fn is_protect_target(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dat")
        && (matches!(
            lower.as_str(),
            "game.dat" | "commonevent.dat" | "tilesetdata.dat"
        ) || lower.ends_with("database.dat")
            || lower.starts_with("maptree"))
}

/// Whether a protect target among `files` carries an indicator the free
/// editor never writes. Only the head of each file is looked at.
fn has_protected_data(files: &dyn GameFiles) -> bool {
    files
        .list("BasicData")
        .iter()
        .filter(|path| is_protect_target(path.rsplit('/').next().unwrap_or(path)))
        .any(|path| {
            files
                .read(path)
                .is_some_and(|bytes| dat_is_protected(&bytes))
        })
}

/// Why the game in `files` is not played, if it is not: a container that was
/// refused when it was mounted, else protected data files, else a game its
/// developer asked not to be played ([`OPT_OUT`]).
pub fn refusal_of(files: &dyn GameFiles) -> Option<Refusal> {
    refusal_of_with(files, OPT_OUT)
}

/// [`refusal_of`] with the games the developers asked not to be played given.
pub fn refusal_of_with(files: &dyn GameFiles, opt_out: &[OptOut]) -> Option<Refusal> {
    files
        .refusal()
        .or_else(|| has_protected_data(files).then_some(Refusal::Protected))
        .or_else(|| files_opted_out(opt_out, files).then_some(Refusal::OptedOut))
}

/// Whether a game folder holds nothing but a renamed archive of the Pro
/// protection: a `GamePro.exe` beside a `Data.<extension>` file that is not
/// `.wolf`, with no `Data` folder to play from. `paths` are the files of the
/// folder and below it, `/`-separated; nothing is read.
pub fn renamed_data_beside_gamepro<'a>(paths: impl IntoIterator<Item = &'a str>) -> bool {
    let paths: Vec<&str> = paths.into_iter().collect();
    let folder_of = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
    let name_of = |path: &str| path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    paths
        .iter()
        .filter(|path| name_of(path) == "gamepro.exe")
        .map(|path| folder_of(path))
        .any(|folder| {
            let beside = |path: &&&str| folder_of(path) == folder;
            let renamed = paths.iter().filter(beside).any(|path| {
                let name = name_of(path);
                name.strip_prefix("data.")
                    .is_some_and(|extension| !extension.is_empty() && extension != "wolf")
            });
            let has_data = paths.iter().any(|path| {
                let lower = path.to_ascii_lowercase();
                let prefix = if folder.is_empty() {
                    "data/".to_owned()
                } else {
                    format!("{}/data/", folder.to_ascii_lowercase())
                };
                lower.starts_with(&prefix)
                    || (folder_of(path) == folder && name_of(path) == "data.wolf")
            });
            renamed && !has_data
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_messages_are_the_ones_players_read() {
        assert_eq!(
            Refusal::Protected.to_string(),
            "This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support."
        );
        assert_eq!(
            Refusal::UnsupportedVersion.to_string(),
            "unsupported archive version"
        );
        assert!(Refusal::NeedsKey.wants_key() && Refusal::WrongKey.wants_key());
        assert!(!Refusal::Protected.wants_key() && !Refusal::UnsupportedVersion.wants_key());
    }

    #[test]
    fn a_listed_game_is_refused_with_the_developers_message() {
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap();
        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", bytes.clone());
        let print: &'static str = Box::leak(crate::opt_out::fingerprint(&bytes).into_boxed_str());
        let listed = [OptOut {
            title: "",
            fingerprint: print,
        }];

        assert_eq!(refusal_of_with(&files, &[]), None);
        assert_eq!(refusal_of(&files), None, "the shipped list is empty");
        let refusal = refusal_of_with(&files, &listed);
        assert_eq!(refusal, Some(Refusal::OptedOut));
        assert_eq!(
            refusal.unwrap().to_string(),
            "The developer of this game has asked that it not be played with EASYWolf."
        );
        assert!(!Refusal::OptedOut.wants_key());
    }

    #[test]
    fn keys_are_hexadecimal_bytes() {
        assert_eq!(parse_game_passphrase("4a6F"), Ok(vec![0x4A, 0x6F]));
        assert_eq!(
            parse_game_passphrase(" 0x00 ff 10 "),
            Ok(vec![0, 0xFF, 0x10])
        );
        for bad in ["", "  ", "abc", "zz", "0x", "12 3"] {
            assert!(parse_game_passphrase(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_renamed_archive_beside_gamepro_is_found_by_name() {
        let renamed = |paths: &[&str]| renamed_data_beside_gamepro(paths.iter().copied());
        assert!(renamed(&[
            "Game/GamePro.exe",
            "Game/Data.assets",
            "Game/Game.ini"
        ]));
        assert!(renamed(&["gamepro.exe", "DATA.BIN"]));
        // A normal game keeps its Data folder or its Data.wolf.
        assert!(!renamed(&[
            "Game/GamePro.exe",
            "Game/Data.assets",
            "Game/Data/BasicData/Game.dat"
        ]));
        assert!(!renamed(&[
            "Game/GamePro.exe",
            "Game/Data.assets",
            "Game/Data.wolf"
        ]));
        assert!(!renamed(&["Game/GamePro.exe", "Game/Data.wolf"]));
        // It has to stand beside the executable, and the executable is GamePro's.
        assert!(!renamed(&["Game/Game.exe", "Game/Data.assets"]));
        assert!(!renamed(&["Game/GamePro.exe", "Other/Data.assets"]));
        assert!(!renamed(&["Game/GamePro.exe", "Game/Database.bin"]));
    }

    #[test]
    fn protected_data_files_are_found_by_their_indicator_in_any_container() {
        let mut flagged = vec![1, b'W', 0, 0, b'O'];
        flagged.extend_from_slice(&[0; 8]);
        let mut plain = flagged.clone();
        plain[0] = 0;

        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", plain.clone());
        files.insert("BasicData/CDataBase.dat", plain.clone());
        assert_eq!(refusal_of(&files), None);

        files.insert("BasicData/SysDatabase.dat", flagged.clone());
        assert_eq!(refusal_of(&files), Some(Refusal::Protected));

        // Other files are not protect targets, whatever their bytes.
        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", plain);
        files.insert("BasicData/Notes.dat", flagged);
        assert_eq!(refusal_of(&files), None);
    }
}
