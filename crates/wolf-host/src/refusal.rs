//! Games the player does not play, and why.
//!
//! A game is refused when its data is locked in a way the player does not
//! read: the Pro protection, an archive version it does not know, or an
//! package locked by its creator when the player has no game passphrase to open it with.
//! The refusal is recognised from the outcome of the plain reading, never by
//! decoding what is locked.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wolf_parsers::protection::{
    PROTECTED_MESSAGE, WolfxKind, dat_is_protected, is_wolfx, is_wolfx_font_name, wolfx_kind,
};

use crate::containers::ArchiveNames;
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
    /// The developer of the game asked that it not be played with `EasyWolf`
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

/// Files that remember what was read of the data files the Pro protection can lock
/// ([`is_protect_target`]), so that loading a game, which checks them for protection
/// ([`refusal_of`]) and then parses them, reads each once: from an archive a read decodes the
/// whole file. Everything else is passed on as it is, and what is remembered lasts as long as
/// this value.
#[derive(Debug)]
pub(crate) struct ProtectTargetMemo<'a> {
    inner: &'a dyn GameFiles,
    reads: std::sync::Mutex<std::collections::HashMap<String, Option<Arc<Vec<u8>>>>>,
}

impl<'a> ProtectTargetMemo<'a> {
    /// The files `inner`, with nothing read yet.
    pub(crate) fn new(inner: &'a dyn GameFiles) -> Self {
        Self {
            inner,
            reads: std::sync::Mutex::default(),
        }
    }
}

impl GameFiles for ProtectTargetMemo<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if !is_protect_target(path.rsplit('/').next().unwrap_or(path)) {
            return self.inner.read(path);
        }
        let reads = || {
            self.reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let memo = reads().get(path).cloned();
        let bytes = memo.unwrap_or_else(|| {
            let bytes = self.inner.read(path).map(Arc::new);
            reads().insert(path.to_owned(), bytes.clone());
            bytes
        });
        bytes.map(|bytes| bytes.as_ref().clone())
    }

    fn list(&self, dir: &str) -> Vec<String> {
        self.inner.list(dir)
    }

    fn is_pending(&self, path: &str) -> bool {
        self.inner.is_pending(path)
    }

    fn refusal(&self) -> Option<Refusal> {
        self.inner.refusal()
    }

    fn has_protected_name(&self) -> Option<bool> {
        self.inner.has_protected_name()
    }

    fn open_source(&self, path: &str) -> Option<Arc<dyn wolf_parsers::ByteSource>> {
        self.inner.open_source(path)
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.inner.held_bytes()
    }
}

/// How many folders [`has_wolfx_file`] lists at most.
pub(crate) const WOLFX_WALK_MAX_FOLDERS: usize = 100_000;

/// How many entries [`has_wolfx_file`] looks at most.
pub(crate) const WOLFX_WALK_MAX_ENTRIES: usize = 1_000_000;

/// Whether the last part of `path` (`/` or `\\` separated) is a per-file
/// protected (`.wolfx`) name that does not wrap a font. Nothing is read.
pub(crate) fn is_wrapped_non_font(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    is_wolfx(name, &[]) && !is_wolfx_font_name(name)
}

/// Whether the file called `name` holding `bytes` is protected data that is
/// not a font: it begins with the `WOLFX` magic or is named `.wolfx`, and its
/// name is not a font's (a wrapped font is not refused: it is decoded only in memory for text).
pub(crate) fn is_protected_payload(name: &str, bytes: &[u8]) -> bool {
    let head = bytes.get(..WOLFX_HEAD_LEN).unwrap_or(bytes);
    wolfx_kind(name, head) == Some(WolfxKind::Other)
}

/// How many leading bytes tell a protected file by its magic.
const WOLFX_HEAD_LEN: usize = 5;

/// Whether any file of `files`, in any folder, is a per-file protected
/// (`.wolfx`) file that does not wrap a font. By name only: no file is read.
///
/// A layer that knows its names ([`GameFiles::has_protected_name`]: a table, a folder on disk,
/// an archive checked as it was opened, and the layers stacked of those) answers without being
/// listed; any other is walked by its listings ([`has_wolfx_by_listing`]).
fn has_wolfx_file(files: &dyn GameFiles) -> bool {
    files
        .has_protected_name()
        .unwrap_or_else(|| has_wolfx_by_listing(files))
}

/// [`has_wolfx_file`] by walking the listings of `files`. Every folder is listed once,
/// by name only: no file is read. The walk stops after
/// [`WOLFX_WALK_MAX_FOLDERS`] folders or [`WOLFX_WALK_MAX_ENTRIES`] entries; a
/// file past those limits is caught when the game reads it.
pub(crate) fn has_wolfx_by_listing(files: &dyn GameFiles) -> bool {
    let mut seen: HashSet<String> = HashSet::new();
    let mut pending = vec![String::new()];
    let mut folders = 0usize;
    let mut entries = 0usize;
    while let Some(dir) = pending.pop() {
        if folders >= WOLFX_WALK_MAX_FOLDERS {
            return false;
        }
        folders += 1;
        for path in files.list(&dir) {
            entries += 1;
            if entries > WOLFX_WALK_MAX_ENTRIES {
                return false;
            }
            if is_wrapped_non_font(&path) {
                return true;
            }
            if path != dir && seen.insert(path.clone()) {
                pending.push(path);
            }
        }
    }
    false
}

/// Whether a protect target among `files` carries an indicator the free
/// editor never writes. Only the head of each file is looked at.
fn has_protected_dat(files: &dyn GameFiles) -> bool {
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

/// The files of a running game, with a guard on what it reads: a file that is
/// not a font and holds protected data (the `WOLFX` magic, whatever its name)
/// is never handed on. The read answers nothing, and the guard remembers that
/// the game met protected data ([`Self::tripped`]); the engine then halts with
/// [`Refusal::Protected`] instead of playing on without the file.
///
/// Whole-file reads are checked. A range source ([`GameFiles::open_source`]) is
/// handed on as it is: those are the archives of a game, whose entries were
/// checked when they were opened.
#[derive(Debug)]
pub struct ProtectionGuard {
    inner: Arc<dyn GameFiles>,
    tripped: AtomicBool,
}

impl ProtectionGuard {
    /// Creates a guard over `inner` that has not tripped.
    pub fn new(inner: Arc<dyn GameFiles>) -> Self {
        Self {
            inner,
            tripped: AtomicBool::new(false),
        }
    }

    /// Whether a read met protected data.
    pub fn tripped(&self) -> bool {
        self.tripped.load(Ordering::Relaxed)
    }
}

impl GameFiles for ProtectionGuard {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let bytes = self.inner.read(path)?;
        if is_protected_payload(path.rsplit(['/', '\\']).next().unwrap_or(path), &bytes) {
            self.tripped.store(true, Ordering::Relaxed);
            return None;
        }
        Some(bytes)
    }

    fn list(&self, dir: &str) -> Vec<String> {
        self.inner.list(dir)
    }

    fn is_pending(&self, path: &str) -> bool {
        self.inner.is_pending(path)
    }

    fn refusal(&self) -> Option<Refusal> {
        self.tripped()
            .then_some(Refusal::Protected)
            .or_else(|| self.inner.refusal())
    }

    fn has_protected_name(&self) -> Option<bool> {
        self.inner.has_protected_name()
    }

    fn open_source(&self, path: &str) -> Option<Arc<dyn wolf_parsers::ByteSource>> {
        self.inner.open_source(path)
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.inner.held_bytes()
    }
}

/// Whether `files` holds protected data: a protect target with an indicator
/// the free editor never writes, or a per-file protected (`.wolfx`) file that
/// does not wrap a font. Wrapped fonts (`.ttf.wolfx`, `.otf.wolfx`,
/// `.ttc.wolfx`) do not refuse a game; they are decoded only in volatile memory for text
/// rendering and never written to disk.
fn has_protected_data(files: &dyn GameFiles) -> bool {
    has_protected_dat(files) || has_wolfx_file(files)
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
    renamed_data_beside_gamepro_reading(paths, ArchiveNames::BUILTIN)
}

/// [`renamed_data_beside_gamepro`] where an archive `names` reads is no renamed one but a
/// playable archive: a registry that reads the format has the game found, not refused.
pub fn renamed_data_beside_gamepro_reading<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    names: ArchiveNames<'_>,
) -> bool {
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
                    .is_some_and(|extension| !extension.is_empty() && !names.reads(&name))
            });
            let has_data = paths.iter().any(|path| {
                let lower = path.to_ascii_lowercase();
                let prefix = if folder.is_empty() {
                    "data/".to_owned()
                } else {
                    format!("{}/data/", folder.to_ascii_lowercase())
                };
                lower.starts_with(&prefix)
                    || (folder_of(path) == folder
                        && name_of(path).starts_with("data.")
                        && names.reads(path))
            });
            (renamed && !has_data) || renamed_archives_in_data_folder(&paths, &folder, names)
        })
}

/// The stems of the archives a game's `Data` folder holds, whatever extension
/// a protection renamed them to.
const ARCHIVE_STEMS: [&str; 17] = [
    "basicdata",
    "mapdata",
    "systemfile",
    "game",
    "mapchip",
    "charachip",
    "picture",
    "bgm",
    "se",
    "animation",
    "background",
    "thumbnail",
    "fog_background",
    "battlepic",
    "battleeffect",
    "fog",
    "back",
];

/// Whether the `Data` folder of `folder` holds renamed archives and nothing
/// playable: some `<stem>.<extension>` of [`ARCHIVE_STEMS`] that is not
/// `.wolf` (an archive `names` reads), with no such archive and no loose `BasicData` or `MapData`
/// folder.
fn renamed_archives_in_data_folder(paths: &[&str], folder: &str, names: ArchiveNames<'_>) -> bool {
    let prefix = if folder.is_empty() {
        "data/".to_owned()
    } else {
        format!("{}/data/", folder.to_ascii_lowercase())
    };
    let mut renamed = false;
    for path in paths {
        let lower = path.to_ascii_lowercase();
        let Some(inside) = lower.strip_prefix(&prefix) else {
            continue;
        };
        match inside.split_once('/') {
            Some((subfolder, _)) if subfolder == "basicdata" || subfolder == "mapdata" => {
                return false;
            }
            Some(_) => {}
            None if names.reads(inside) => return false,
            None => match inside.rsplit_once('.') {
                Some((stem, extension)) if !extension.is_empty() => {
                    renamed |= ARCHIVE_STEMS.contains(&stem);
                }
                _ => {}
            },
        }
    }
    renamed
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
            "This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support."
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
        let print: &'static str = Box::leak(crate::opt_out::sha256_hex(&bytes).into_boxed_str());
        let listed = [OptOut {
            title_sha256: "",
            game_dat_sha256: print,
        }];

        assert_eq!(refusal_of_with(&files, &[]), None);
        assert_eq!(refusal_of(&files), None, "the shipped list is empty");
        let refusal = refusal_of_with(&files, &listed);
        assert_eq!(refusal, Some(Refusal::OptedOut));
        assert_eq!(refusal.unwrap().to_string(), OPT_OUT_MESSAGE);
        assert!(OPT_OUT_MESSAGE.contains("EasyWolf"));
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
    fn renamed_archives_inside_the_data_folder_are_refused() {
        let renamed = |paths: &[&str]| renamed_data_beside_gamepro(paths.iter().copied());
        assert!(renamed(&[
            "GamePro.exe",
            "Data/BasicData.data",
            "Data/MapData.data"
        ]));
        assert!(renamed(&["Game/gamepro.exe", "Game/Data/SystemFile.bin"]));
        assert!(!renamed(&[
            "GamePro.exe",
            "Data/Font.ttf",
            "Data/BasicData.wolf"
        ]));
        assert!(!renamed(&["GamePro.exe", "Data/BasicData/Game.dat"]));
        assert!(!renamed(&[
            "GamePro.exe",
            "Data/BasicData.data",
            "Data/MapData/Map.mps"
        ]));
        assert!(!renamed(&["GamePro.exe", "Data/Font.ttf"]));
        assert!(!renamed(&["Game.exe", "Data/BasicData.data"]));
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

    #[test]
    fn the_guard_withholds_protected_data_and_remembers_it() {
        let mut inner = MemoryFiles::new();
        inner.insert("Pic/a.png", b"\x89PNG".to_vec());
        inner.insert("Pic/b.png", b"WOLFX\x00\x01\x02".to_vec());
        inner.insert("Fonts/c.ttf", b"WOLFX\x00\x01\x02".to_vec());
        let guard = ProtectionGuard::new(Arc::new(inner));

        assert_eq!(guard.read("Pic/a.png"), Some(b"\x89PNG".to_vec()));
        assert_eq!(guard.read("Missing.png"), None);
        // A font does not trip the guard: a wrapped font is decoded only in memory for text.
        assert!(guard.read("Fonts/c.ttf").is_some());
        assert!(!guard.tripped());
        assert_eq!(guard.refusal(), None);

        assert_eq!(guard.read("Pic/b.png"), None);
        assert!(guard.tripped());
        assert_eq!(guard.refusal(), Some(Refusal::Protected));
        assert_eq!(guard.list("Pic"), ["Pic/a.png", "Pic/b.png"]);
    }

    fn files_of(paths: &[&str]) -> MemoryFiles {
        let mut files = MemoryFiles::new();
        for path in paths {
            files.insert(path, b"WOLFX\x00\x01\x02".to_vec());
        }
        files
    }

    #[test]
    fn a_protected_file_deep_in_a_folder_refuses_the_game() {
        let files = files_of(&["BasicData/Game.dat", "Pic/Hero/Faces/Deep/face.png.wolfx"]);
        assert_eq!(refusal_of(&files), Some(Refusal::Protected));
        let at_the_top = files_of(&["script.txt.wolfx"]);
        assert_eq!(refusal_of(&at_the_top), Some(Refusal::Protected));
        let in_a_font_folder = files_of(&["Fonts/a.ttf.wolfx", "Fonts/notes.wolfx"]);
        assert_eq!(refusal_of(&in_a_font_folder), Some(Refusal::Protected));
    }

    #[test]
    fn wrapped_fonts_alone_do_not_refuse_the_game() {
        let files = files_of(&[
            "Fonts/a.ttf.wolfx",
            "Fonts/b.OTF.WOLFX",
            "Data/Fonts/c.ttc.wolfx",
            "Fonts/plain.ttf",
        ]);
        assert_eq!(refusal_of(&files), None);
    }

    #[test]
    fn a_game_without_protected_files_is_not_refused() {
        let files = files_of(&[
            "BasicData/Game.dat",
            "Pic/a.png",
            "wolfx.txt",
            "Notes/wolfx",
        ]);
        assert_eq!(refusal_of(&files), None);
        assert_eq!(refusal_of(&MemoryFiles::new()), None);
    }

    #[test]
    fn the_protected_suffix_is_matched_in_any_letter_case() {
        for path in ["Pic/a.PNG.WOLFX", "Pic/a.png.WolfX", "a.Wolfx"] {
            assert_eq!(
                refusal_of(&files_of(&[path])),
                Some(Refusal::Protected),
                "{path}"
            );
        }
        // Only the name decides: a folder called `x.wolfx` is not a protected file.
        assert_eq!(refusal_of(&files_of(&["x.wolfx.d/a.png"])), None);
    }

    /// Files that give their names only by listing, as a custom `GameFiles` does.
    #[derive(Debug)]
    struct ListedOnly(MemoryFiles);

    impl GameFiles for ListedOnly {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.read(path)
        }

        fn list(&self, dir: &str) -> Vec<String> {
            self.0.list(dir)
        }
    }

    #[test]
    fn files_that_only_list_are_walked_and_agree_with_files_that_know_their_names() {
        let cases: [(&[&str], bool); 5] = [
            (&["BasicData/Game.dat", "Pic/a.png"], false),
            (&["Fonts/a.ttf.wolfx", "Fonts/b.OTF.WOLFX"], false),
            (&["Pic/Hero/Faces/Deep/face.png.wolfx"], true),
            (&["script.txt.wolfx"], true),
            (&["x.wolfx.d/a.png"], false),
        ];
        for (paths, protected) in cases {
            let known = files_of(paths);
            let mut listed = MemoryFiles::new();
            for path in paths {
                listed.insert(path, b"WOLFX\x00\x01\x02".to_vec());
            }
            let listed = ListedOnly(listed);
            assert_eq!(known.has_protected_name(), Some(protected), "{paths:?}");
            assert_eq!(listed.has_protected_name(), None, "{paths:?}");
            assert_eq!(has_wolfx_by_listing(&listed), protected, "{paths:?}");
            assert_eq!(has_wolfx_file(&listed), protected, "{paths:?}");
            assert_eq!(has_wolfx_file(&known), protected, "{paths:?}");
        }
    }

    /// Lists a fresh set of folders under every folder, forever.
    #[derive(Debug, Default)]
    struct EndlessFiles {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl GameFiles for EndlessFiles {
        fn read(&self, _path: &str) -> Option<Vec<u8>> {
            None
        }

        fn list(&self, _dir: &str) -> Vec<String> {
            let call = self
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (0..20).map(|index| format!("{call}_{index}")).collect()
        }
    }

    #[test]
    fn the_walk_for_protected_files_is_bounded() {
        let files = EndlessFiles::default();
        assert_eq!(refusal_of(&files), None);
        let calls = files.calls.load(std::sync::atomic::Ordering::Relaxed);
        assert!(calls <= WOLFX_WALK_MAX_FOLDERS + 1);
        assert!(calls > 1_000, "it did walk");
    }
}
