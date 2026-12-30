//! Finding what a game is: its folder, `Data/` tree, `.wolf` archives, `Game.ini`, SoundFont files,
//! documents, the creator's `easywolf.toml`, title and icon. Nothing is decoded or extracted from a `.wolf` archive: archives
//! travel as the files they are, and the title comes from a loose `Data/BasicData/Game.dat`.

use std::fs;
use std::path::{Path, PathBuf};

use wolf_parsers::pe_version::{EXE_VERSION_RECORD, read_exe_version};

use crate::error::{PackError, Result};
use crate::icon::{self, IcoEntry};
use crate::pe_rsrc;
use crate::sanitize::{
    self, is_doc, is_private_file, is_release_file, is_save_file, normalize_title, safe_folder_name,
};

/// `Game.ini` of a game that has none: the keys of the engine's own default.
pub const DEFAULT_GAME_INI: &str = "[DEFAULT]\r\nStart=0\r\nSoftModeFlag=0\r\nWindowModeFlag=1\r\n\
SEandBGM=3\r\nFrameSkip=0\r\nProxy=\r\nProxyPort=\r\nScreenShotFlag=1\r\nF12_Reset=1\r\n\
Display_Number=0\r\nOld_DirectX_Use=0\r\n";

/// The creator's manifest of a packaged game, at the top of the game's folder and of a release.
/// The packer carries its bytes as they are; the game reads them.
pub const PACK_CONFIG_FILE: &str = "easywolf.toml";

const MAX_DEPTH: usize = 48;

/// A file that goes into a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFile {
    /// Where the file is on disk.
    pub source: PathBuf,
    /// Its path inside the release, `/`-separated (`Data/BasicData/Game.dat`).
    pub path: String,
}

/// Where an icon came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    /// The game's own icon, from its `Game.exe`.
    Custom,
    /// The built-in `EasyWolf` icon: the game has no executable, no icon, the runtime's stock
    /// icon, or one that cannot be read.
    Generic,
}

/// A game's icon in the two forms the packagers need.
#[derive(Clone, Debug)]
pub struct GameIcon {
    /// Whether it is the game's own.
    pub kind: IconKind,
    /// What was found (for a log line).
    pub detail: String,
    /// An `.ico` file with every size (for Windows).
    pub ico: Vec<u8>,
    /// The largest image as PNG (for Linux, macOS, Android and the web).
    pub png: Vec<u8>,
}

/// A WOLF RPG game found on disk.
#[derive(Clone, Debug)]
pub struct Game {
    /// The game's folder (the one that holds `Data` or `*.wolf`, and `Game.exe`).
    pub root: PathBuf,
    /// Its `Data` folder, when it has one.
    pub data_dir: Option<PathBuf>,
    /// The `.wolf` archives in the game's folder, sorted.
    pub archives: Vec<PathBuf>,
    /// `Game.ini`, when the game has one.
    pub game_ini: Option<PathBuf>,
    /// The game's own `Game.exe`, when present.
    pub game_exe: Option<PathBuf>,
    /// `.sf2` SoundFont files in the game's folder, sorted.
    pub soundfonts: Vec<PathBuf>,
    /// Documents beside the game (`.txt`, `.md`, `.html`, `.htm`, no test-run leftovers).
    pub docs: Vec<PathBuf>,
    /// The title in `Game.dat`, one line, when it can be read.
    pub title: Option<String>,
    /// The `easywolf.toml` in the game's folder, when it has one.
    pub pack_config: Option<PathBuf>,
    /// The manifest a release gets instead of [`Self::pack_config`], when the caller has one of
    /// its own (`--config`, `--preset`, an edited one). `None` after [`Self::discover`].
    pub pack_config_override: Option<Vec<u8>>,
    /// Whether a release gets the game's save files too. `false` after [`Self::discover`].
    pub include_saves: bool,
}

/// The entry of `folder` called `name` in any letter case.
fn child(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.into_iter().next()
}

fn files_of(folder: &Path, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_str().is_some_and(&keep))
        .map(|entry| entry.path())
        .filter(|path| fs::metadata(path).is_ok_and(|meta| meta.is_file()))
        .collect();
    found.sort();
    found
}

fn lower_extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

impl Game {
    /// Finds the game at `path`: its folder, or its `Data` folder.
    ///
    /// # Errors
    /// [`PackError::NotAGame`] when `path` is no folder, or holds neither a `Data` folder nor a
    /// `.wolf` archive (and is not itself a `Data` folder).
    pub fn discover(path: &Path) -> Result<Self> {
        let folder = fs::canonicalize(path).map_err(|source| PackError::io(path, source))?;
        if !folder.is_dir() {
            return Err(PackError::NotAGame(format!(
                "{} is not a folder",
                folder.display()
            )));
        }
        let data = child(&folder, "Data").filter(|data| data.is_dir());
        let has_archives = !files_of(&folder, |name| lower_extension(name) == "wolf").is_empty();
        let (root, data_dir) = if data.is_some() || has_archives {
            (folder, data)
        } else if folder
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("data"))
            || child(&folder, "Game.dat").is_some()
        {
            match folder.parent() {
                Some(parent) => (parent.to_path_buf(), Some(folder)),
                None => {
                    return Err(PackError::NotAGame(
                        "a Data folder with no folder above it".into(),
                    ));
                }
            }
        } else {
            return Err(PackError::NotAGame(format!(
                "{} is not a game folder (no Data folder and no .wolf archive in it)",
                folder.display()
            )));
        };
        let archives = files_of(&root, |name| lower_extension(name) == "wolf");
        let soundfonts = files_of(&root, |name| lower_extension(name) == "sf2");
        let docs = files_of(&root, is_doc);
        let game_ini = child(&root, "Game.ini").filter(|ini| ini.is_file());
        let game_exe = child(&root, "Game.exe").filter(|exe| exe.is_file());
        let title = data_dir.as_deref().and_then(read_title);
        let pack_config = child(&root, PACK_CONFIG_FILE).filter(|file| file.is_file());
        Ok(Self {
            root,
            data_dir,
            archives,
            game_ini,
            game_exe,
            soundfonts,
            docs,
            title,
            pack_config,
            pack_config_override: None,
            include_saves: false,
        })
    }

    /// The name of the game's folder.
    #[must_use]
    pub fn folder_name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The label: the title of `Game.dat`, else the folder's name, else `Game`.
    #[must_use]
    pub fn label(&self) -> String {
        [self.title.clone().unwrap_or_default(), self.folder_name()]
            .into_iter()
            .map(|text| normalize_title(&text))
            .find(|text| !text.is_empty())
            .unwrap_or_else(|| "Game".to_string())
    }

    /// The label as a folder name any file system takes.
    #[must_use]
    pub fn safe_name(&self) -> String {
        safe_folder_name(
            &self.label(),
            &safe_folder_name(&self.folder_name(), "Game"),
        )
    }

    /// The Android package id of this game.
    #[must_use]
    pub fn package_id(&self) -> String {
        sanitize::package_id(&self.folder_name(), &self.label())
    }

    /// Every file of the `Data` folder that belongs in a release, as `Data/<relative path>`,
    /// sorted by path. Save files are among them only with [`Self::include_saves`].
    ///
    /// # Errors
    /// I/O errors, and [`PackError::Unsupported`] for a file name that is not valid Unicode.
    pub fn data_files(&self) -> Result<Vec<ReleaseFile>> {
        let Some(data) = &self.data_dir else {
            return Ok(Vec::new());
        };
        let mut files = Vec::new();
        walk(data, "Data", 0, &mut files)?;
        files.retain(|file| self.include_saves || !is_save_file(&file.path));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// The save files outside the `Data` folder (`Save/`, a folder the game names, or beside
    /// `Game.exe`), sorted by path: what the desktop releases get besides the rest with
    /// [`Self::include_saves`], and nothing without it.
    #[must_use]
    pub fn outside_saves(&self) -> Vec<ReleaseFile> {
        let mut files = Vec::new();
        if self.include_saves {
            find_saves(&self.root, "", self.data_dir.as_deref(), 0, &mut files);
            files.sort_by(|a, b| a.path.cmp(&b.path));
        }
        files
    }

    /// The relative paths of the save files a release does not get, sorted; none with
    /// [`Self::include_saves`].
    #[must_use]
    pub fn saves_left_out(&self) -> Vec<String> {
        let mut files = Vec::new();
        if !self.include_saves {
            find_saves(&self.root, "", None, 0, &mut files);
        }
        let mut paths: Vec<String> = files.into_iter().map(|file| file.path).collect();
        paths.sort();
        paths
    }

    /// The `.wolf` archives, each as a file at the top of the release.
    #[must_use]
    pub fn archive_files(&self) -> Vec<ReleaseFile> {
        self.top_level(&self.archives)
    }

    /// The documents, each as a file at the top of the release.
    #[must_use]
    pub fn doc_files(&self) -> Vec<ReleaseFile> {
        self.top_level(&self.docs)
    }

    /// The SoundFont files of the game's folder, each as a file at the top of the release.
    #[must_use]
    pub fn soundfont_files(&self) -> Vec<ReleaseFile> {
        self.top_level(&self.soundfonts)
    }

    fn top_level(&self, paths: &[PathBuf]) -> Vec<ReleaseFile> {
        paths
            .iter()
            .filter_map(|source| {
                let name = source.file_name()?.to_str()?.to_string();
                (is_release_file(&name) && !is_private_file(&name, source)).then(|| ReleaseFile {
                    source: source.clone(),
                    path: name,
                })
            })
            .collect()
    }

    /// The bytes of the game's `Game.ini`, or the engine's default one.
    ///
    /// # Errors
    /// I/O errors reading the game's file.
    pub fn game_ini_bytes(&self) -> Result<Vec<u8>> {
        match &self.game_ini {
            Some(path) => fs::read(path).map_err(|source| PackError::io(path, source)),
            None => Ok(DEFAULT_GAME_INI.as_bytes().to_vec()),
        }
    }

    /// The bytes of the manifest a release gets: the override, else the game's own file, else
    /// `None` (the release then has none).
    ///
    /// # Errors
    /// I/O errors reading the game's file.
    pub fn pack_config_bytes(&self) -> Result<Option<Vec<u8>>> {
        match (&self.pack_config_override, &self.pack_config) {
            (Some(bytes), _) => Ok(Some(bytes.clone())),
            (None, Some(path)) => fs::read(path)
                .map(Some)
                .map_err(|source| PackError::io(path, source)),
            (None, None) => Ok(None),
        }
    }

    /// The record of the game's build that has to be added to a release, as its path in the
    /// release and its bytes. A release has the engine's executable where the game's was, and
    /// the game's saves are numbered by the version of the game's. It is read from
    /// `Game.exe`, else `GamePro.exe`; a record beside the archives is used instead. `None`
    /// when neither names a v3 build or one before v2.20 (whose system variables read
    /// differently), or the `Data` folder holds a record already.
    ///
    /// # Errors
    /// I/O errors reading the record or an executable.
    pub fn version_record(&self) -> Result<Option<(String, Vec<u8>)>> {
        let read = |path: &Path| fs::read(path).map_err(|source| PackError::io(path, source));
        let (path, own) = match &self.data_dir {
            Some(data) => {
                if child(data, EXE_VERSION_RECORD).is_some() {
                    return Ok(None);
                }
                (format!("Data/{EXE_VERSION_RECORD}"), None)
            }
            None => (
                EXE_VERSION_RECORD.to_owned(),
                child(&self.root, EXE_VERSION_RECORD),
            ),
        };
        if let Some(own) = own {
            return Ok(Some((path, read(&own)?)));
        }
        for name in ["Game.exe", "GamePro.exe"] {
            let Some(exe) = child(&self.root, name).filter(|exe| exe.is_file()) else {
                continue;
            };
            // The engine's own executable, in a release packed again, is no game build.
            if let Some(version) =
                read_exe_version(&read(&exe)?).filter(|v| v.is_known_game_build())
            {
                return Ok(Some((path, version.to_record().into_bytes())));
            }
        }
        Ok(None)
    }

    /// The game's icon: its own from `Game.exe`, else the generic `EasyWolf` one. It never fails;
    /// [`GameIcon::detail`] says what happened.
    #[must_use]
    pub fn icon(&self) -> GameIcon {
        let found = match &self.game_exe {
            None => Err("no Game.exe beside the Data folder".to_string()),
            Some(path) => fs::read(path)
                .map_err(|error| format!("Game.exe not readable ({error})"))
                .and_then(|bytes| read_icon(&bytes)),
        };
        match found {
            Ok((ico, png, detail)) => GameIcon {
                kind: IconKind::Custom,
                detail,
                ico,
                png,
            },
            Err(why) => generic(&why),
        }
    }
}

fn generic(why: &str) -> GameIcon {
    // The generic icon is built from code that cannot fail on valid sizes; an encoder failure
    // would leave empty images, which the packagers report when they try to use them.
    GameIcon {
        kind: IconKind::Generic,
        detail: format!("generic EasyWolf icon ({why})"),
        ico: icon::generic_ico().unwrap_or_default(),
        png: icon::generic_icon_png().unwrap_or_default(),
    }
}

fn read_icon(exe: &[u8]) -> std::result::Result<(Vec<u8>, Vec<u8>, String), String> {
    let entries: Vec<IcoEntry> = match pe_rsrc::extract_icon_entries(exe) {
        Err(error) => return Err(format!("resources not readable ({error})")),
        Ok(None) => return Err("no icon in the executable".into()),
        Ok(Some(entries)) => entries,
    };
    if entries.iter().any(IcoEntry::is_stock) {
        return Err("the runtime's stock icon".into());
    }
    let png = icon::largest_png(&entries).map_err(|error| format!("no image decodes ({error})"))?;
    let ico = icon::build_ico(&entries).map_err(|error| error.to_string())?;
    let (width, height) = entries
        .iter()
        .map(IcoEntry::size)
        .max_by_key(|(w, h)| w * h)
        .unwrap_or((0, 0));
    Ok((
        ico,
        png,
        format!("the game's own, {width}x{height}, {} sizes", entries.len()),
    ))
}

/// The title in `Data/BasicData/Game.dat` of the game whose `Data` folder is `data`.
fn read_title(data: &Path) -> Option<String> {
    let dat = child(&child(data, "BasicData")?, "Game.dat")?;
    let bytes = fs::read(dat).ok()?;
    let parsed = wolf_parsers::WolfGameDat::from_bytes(&bytes).ok()?;
    let title = normalize_title(parsed.title.as_str());
    (!title.is_empty()).then_some(title)
}

fn walk(folder: &Path, prefix: &str, depth: usize, out: &mut Vec<ReleaseFile>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(PackError::Unsupported(format!(
            "{} is nested more than {MAX_DEPTH} folders deep",
            folder.display()
        )));
    }
    let entries = fs::read_dir(folder).map_err(|source| PackError::io(folder, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| PackError::io(folder, source))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(PackError::Unsupported(format!(
                "the file name {:?} in {} is not valid Unicode",
                name,
                folder.display()
            )));
        };
        let path = entry.path();
        let relative = format!("{prefix}/{name}");
        let Ok(meta) = fs::metadata(&path) else {
            continue; // a dangling link
        };
        if meta.is_dir() {
            if !sanitize::is_junk_name(name) {
                walk(&path, &relative, depth + 1, out)?;
            }
        } else if meta.is_file() && is_release_file(&relative) && !is_private_file(&relative, &path)
        {
            out.push(ReleaseFile {
                source: path,
                path: relative,
            });
        }
    }
    Ok(())
}

/// Adds the save files below `folder` (whose path in the release is `prefix`, empty for the
/// game's folder) to `out`, leaving `skip` alone. A folder or name that cannot be read holds no
/// save a release could have had.
fn find_saves(
    folder: &Path,
    prefix: &str,
    skip: Option<&Path>,
    depth: usize,
    out: &mut Vec<ReleaseFile>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let relative = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if !sanitize::is_junk_name(name) && skip != Some(path.as_path()) {
                find_saves(&path, &relative, skip, depth + 1, out);
            }
        } else if meta.is_file() && is_save_file(name) && !is_private_file(&relative, &path) {
            out.push(ReleaseFile {
                source: path,
                path: relative,
            });
        }
    }
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::fs;
    use std::path::Path;

    use crate::icon::{IcoEntry, build_ico, encode_png, generic_icon};
    use crate::pe_rsrc::{inject_icon, minimal_pe};

    /// A `Game.exe` whose own icon is the generic image at 48 pixels (as a 32-bit PNG entry).
    pub(crate) fn exe_with_icon() -> Vec<u8> {
        let entry = IcoEntry {
            width: 48,
            height: 48,
            colors: 0,
            planes: 1,
            bit_count: 32,
            data: encode_png(&generic_icon(48)).unwrap(),
        };
        inject_icon(&minimal_pe(false), &build_ico(&[entry]).unwrap()).unwrap()
    }

    /// A game of one `Data.wolf` and an executable of build 3.396.
    pub(crate) fn make_packed_game(root: &Path) {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("Data.wolf"), b"archive").unwrap();
        fs::write(
            root.join("GAMEPRO.EXE"),
            wolf_parsers::pe_version::fixture::synthetic_version_pe(3, 396),
        )
        .unwrap();
    }

    /// Gives the game of [`make_game`] an executable of build 3.346.
    pub(crate) fn add_versioned_exe(root: &Path) {
        fs::write(
            root.join("GAME.EXE"),
            wolf_parsers::pe_version::fixture::synthetic_version_pe(3, 346),
        )
        .unwrap();
    }

    /// A game folder with the files of a typical release and some junk.
    pub(crate) fn make_game(root: &Path, with_exe: bool) {
        let data = root.join("Data");
        for dir in ["BasicData", "MapData", "Sound/日本語"] {
            fs::create_dir_all(data.join(dir)).unwrap();
        }
        fs::write(
            data.join("BasicData/Game.dat"),
            wolf_parsers::game_dat::game_dat_with_titles("My Game: Part 2", ""),
        )
        .unwrap();
        fs::write(data.join("MapData/Map001.mps"), b"mps").unwrap();
        fs::write(data.join("Sound/日本語/ほげ.ogg"), b"ogg").unwrap();
        fs::write(data.join("Sound/.DS_Store"), b"junk").unwrap();
        fs::write(data.join("Thumbs.db"), b"junk").unwrap();
        fs::write(data.join("run.bat"), b"junk").unwrap();
        fs::write(root.join("Game.ini"), b"[DEFAULT]\r\nStart=7\r\n").unwrap();
        fs::write(root.join("Readme.txt"), b"hello").unwrap();
        fs::write(root.join("Log.txt"), b"leftover").unwrap();
        fs::write(root.join("setup.bat"), b"junk").unwrap();
        fs::write(root.join("extra.WOLF"), b"archive").unwrap();
        fs::write(root.join("font.sf2"), b"sf2").unwrap();
        if with_exe {
            fs::write(root.join("GAME.EXE"), exe_with_icon()).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::make_game;
    use super::*;

    #[test]
    fn a_game_folder_is_found_with_everything_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("my game");
        make_game(&root, true);
        let game = Game::discover(&root).unwrap();
        assert_eq!(game.title.as_deref(), Some("My Game: Part 2"));
        assert_eq!(game.label(), "My Game: Part 2");
        assert_eq!(game.safe_name(), "My Game Part 2");
        assert!(game.game_exe.is_some() && game.game_ini.is_some());
        assert_eq!(
            game.archive_files()
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["extra.WOLF"]
        );
        assert_eq!(
            game.doc_files()
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["Readme.txt"]
        );
        assert_eq!(game.soundfont_files().len(), 1);
        let data: Vec<String> = game
            .data_files()
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(
            data,
            [
                "Data/BasicData/Game.dat",
                "Data/MapData/Map001.mps",
                "Data/Sound/日本語/ほげ.ogg"
            ]
        );
        assert!(
            game.package_id()
                .starts_with("com.easywolf.game.my_game_part_2_")
                || game.package_id().starts_with("com.easywolf.game.my_game_")
        );
        assert_eq!(game.game_ini_bytes().unwrap(), b"[DEFAULT]\r\nStart=7\r\n");
    }

    #[test]
    fn the_manifest_is_found_and_an_override_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, false);
        let none = Game::discover(&root).unwrap();
        assert_eq!(none.pack_config, None);
        assert_eq!(none.pack_config_bytes().unwrap(), None);

        // In any letter case, and also when the `Data` folder is what was named.
        fs::write(root.join("EasyWolf.TOML"), b"preset = \"kiosk\"\n").unwrap();
        let mut game = Game::discover(&root.join("Data")).unwrap();
        assert!(game.pack_config.is_some());
        assert!(game.doc_files().iter().all(|f| f.path == "Readme.txt"));
        assert_eq!(
            game.pack_config_bytes().unwrap().unwrap(),
            b"preset = \"kiosk\"\n"
        );
        game.pack_config_override = Some(b"preset = \"full\"\n".to_vec());
        assert_eq!(
            game.pack_config_bytes().unwrap().unwrap(),
            b"preset = \"full\"\n"
        );
    }

    #[test]
    fn the_data_folder_alone_resolves_to_its_game() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, false);
        let from_data = Game::discover(&root.join("Data")).unwrap();
        assert_eq!(from_data.root, fs::canonicalize(&root).unwrap());
        assert_eq!(from_data.title.as_deref(), Some("My Game: Part 2"));
    }

    #[test]
    fn a_folder_with_only_archives_is_a_game_without_a_title() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Data.wolf"), b"x").unwrap();
        let game = Game::discover(dir.path()).unwrap();
        assert!(game.data_dir.is_none() && game.title.is_none());
        assert_eq!(game.game_ini_bytes().unwrap(), DEFAULT_GAME_INI.as_bytes());
        assert_eq!(game.label(), game.folder_name());
        assert!(game.data_files().unwrap().is_empty());
    }

    #[test]
    fn other_folders_are_not_games() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            Game::discover(dir.path()),
            Err(PackError::NotAGame(_))
        ));
        assert!(matches!(
            Game::discover(&dir.path().join("missing")),
            Err(PackError::Io { .. })
        ));
        let file = dir.path().join("f");
        fs::write(&file, b"x").unwrap();
        assert!(Game::discover(&file).is_err());
    }

    #[test]
    fn the_icon_is_the_games_own_or_the_generic_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, true);
        let own = Game::discover(&root).unwrap().icon();
        assert_eq!(own.kind, IconKind::Custom, "{}", own.detail);
        assert!(icon::parse_ico(&own.ico).is_ok());
        assert_eq!(icon::decode_png(&own.png).unwrap().dimensions(), (48, 48));

        fs::remove_file(root.join("GAME.EXE")).unwrap();
        let none = Game::discover(&root).unwrap().icon();
        assert_eq!(none.kind, IconKind::Generic);
        assert!(none.detail.contains("no Game.exe"));
        assert!(!none.ico.is_empty() && !none.png.is_empty());

        fs::write(root.join("Game.exe"), b"MZ not really").unwrap();
        let broken = Game::discover(&root).unwrap().icon();
        assert_eq!(broken.kind, IconKind::Generic);
        assert!(broken.detail.contains("not readable"), "{}", broken.detail);
    }

    #[test]
    fn a_release_records_the_build_of_the_executable_it_leaves_behind() {
        use super::fixture::{add_versioned_exe, make_packed_game};
        let dir = tempfile::tempdir().unwrap();
        let record = |root: &Path| Game::discover(root).unwrap().version_record().unwrap();
        let in_data = "Data/easywolf-exe-version.txt".to_owned();
        let at_top = "easywolf-exe-version.txt".to_owned();

        let root = dir.path().join("loose");
        make_game(&root, true);
        // An executable with no version resource leaves no record.
        assert_eq!(record(&root), None);
        add_versioned_exe(&root);
        assert_eq!(record(&root), Some((in_data, b"3.346\n".to_vec())));
        // A game that has a record already keeps it: it is one of its data files.
        fs::write(root.join("Data").join(&at_top), b"3.303\n").unwrap();
        assert_eq!(record(&root), None);
        let shipped = Game::discover(&root).unwrap().data_files().unwrap();
        assert!(
            shipped
                .iter()
                .any(|file| file.path == format!("Data/{at_top}"))
        );

        let root = dir.path().join("packed");
        make_packed_game(&root);
        assert_eq!(record(&root), Some((at_top.clone(), b"3.396\n".to_vec())));
        // A record beside the archives goes with the release instead of the executable's, once.
        fs::write(root.join(&at_top), b"3.303\n").unwrap();
        assert_eq!(record(&root), Some((at_top, b"3.303\n".to_vec())));
        assert!(Game::discover(&root).unwrap().doc_files().is_empty());
    }

    /// The v2.02a and v2.10 `Game.exe` (file version `1.0`) are recorded too; a v2.20+ v2
    /// executable and the engine's own (0.x) are not.
    #[test]
    fn a_release_records_a_pre_v220_executable_but_no_other_v2_or_engine_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("old");
        make_game(&root, false);
        let record = || Game::discover(&root).unwrap().version_record().unwrap();
        for (major, minor) in [(2, 24), (0, 1)] {
            fs::write(
                root.join("Game.exe"),
                wolf_parsers::pe_version::fixture::synthetic_version_pe(major, minor),
            )
            .unwrap();
            assert_eq!(record(), None, "{major}.{minor}");
        }
        fs::write(
            root.join("Game.exe"),
            wolf_parsers::pe_version::fixture::synthetic_version_pe(1, 0),
        )
        .unwrap();
        assert_eq!(
            record(),
            Some((
                "Data/easywolf-exe-version.txt".to_owned(),
                b"1.0\n".to_vec()
            ))
        );
    }

    /// A game whose maker has played it: saves and `EasyWolf`'s own files where each can end up,
    /// beside files of the game that only look alike.
    fn played_game(dir: &Path) -> (PathBuf, Vec<&'static str>, Vec<&'static str>) {
        let root = dir.join("Played");
        let left_out_saves = vec![
            "Data/Save/SaveData01.sav",
            "Data/Save/System.SAV",
            "Data/MySaves/deep/auto.sav",
            "Data/starter.sav",
            "Save/SaveData02.sav",
            "UserData/System.sav",
            "System.sav",
        ];
        let never = vec![
            "Data/signing-key/easywolf/creator-signing.pem",
            "Data/mine.pem",
            "Data/keys.toml",
            "Data/settings.ini",
            "Data/quicksave.ewstate",
            "Data/easywolf-bug-x.ewbug.zip",
            "Data/easywolf-saves.txt",
            "Data/easywolf-hud.txt",
            "Data/easywolf-hud-report.txt",
            "Data/Save/.SaveData03.sav.ew-tmp",
            "Data/SavesBackup/slot/SaveData01.sav",
            "Data/.replaced-slot/SaveData01.sav",
            "Data/Save.backup/SaveData01.sav",
            "Save.easywolf-history/Save/SaveData01.sav/000000000000001.bak",
            "Data/Save.easywolf-history/Save/System.sav/000000000000001.bak",
            "Save.easywolf-moments/000000000000001-m.ewmoment",
            "Data/000000000000002-a.ewmoment",
            "easywolf-saves.txt",
            "easywolf-hud.txt",
            "signing-key/easywolf/creator-signing.pem",
        ];
        let kept = [
            "Data/BasicData/Game.dat",
            "Data/Save/face.png",
            "Data/MySaves/list.csv.png",
            "Data/cert.pem",
            "Data/Other/settings.ini",
        ];
        for path in left_out_saves.iter().chain(&never).chain(&kept) {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let content: &[u8] = match path.file_name().unwrap().to_str().unwrap() {
                "mine.pem" => b"-----BEGIN PRIVATE\x20KEY-----\nAA\n",
                "cert.pem" => b"-----BEGIN CERTIFICATE-----\nAA\n",
                "settings.ini" if path.ends_with("Data/settings.ini") => {
                    b"# EasyWolf Player Settings\npad_layout=0\n"
                }
                _ => b"x",
            };
            fs::write(path, content).unwrap();
        }
        (root, left_out_saves, never)
    }

    fn paths(files: &[ReleaseFile]) -> Vec<&str> {
        files.iter().map(|file| file.path.as_str()).collect()
    }

    #[test]
    fn saves_and_easywolfs_own_files_are_never_part_of_a_release() {
        let dir = tempfile::tempdir().unwrap();
        let (root, saves, never) = played_game(dir.path());
        let game = Game::discover(&root).unwrap();
        let data = game.data_files().unwrap();
        assert_eq!(
            paths(&data),
            [
                "Data/BasicData/Game.dat",
                "Data/MySaves/list.csv.png",
                "Data/Other/settings.ini",
                "Data/Save/face.png",
                "Data/cert.pem",
            ]
        );
        assert!(game.doc_files().is_empty(), "{:?}", game.doc_files());
        assert!(game.outside_saves().is_empty());
        let left = game.saves_left_out();
        let mut wanted: Vec<String> = saves.iter().map(ToString::to_string).collect();
        wanted.sort();
        assert_eq!(left, wanted);
        assert!(never.iter().all(|path| !left.iter().any(|l| l == path)));
    }

    #[test]
    fn asked_for_saves_are_included_but_easywolfs_own_files_still_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let (root, saves, never) = played_game(dir.path());
        let mut game = Game::discover(&root).unwrap();
        game.include_saves = true;
        let data = game.data_files().unwrap();
        let outside = game.outside_saves();
        let mut shipped: Vec<&str> = paths(&data);
        shipped.extend(paths(&outside));
        for save in &saves {
            assert!(shipped.contains(save), "{save} is missing");
        }
        for path in &never {
            assert!(!shipped.contains(path), "{path} must never ship");
        }
        assert!(game.saves_left_out().is_empty());
    }

    /// The relative paths of every file below `folder`.
    fn files_below(folder: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.path().is_dir() {
                files_below(&entry.path(), &format!("{name}/"), out);
            } else {
                out.push(name);
            }
        }
    }

    /// What each platform's release of `game` holds, as the file names it has them under.
    fn releases(game: &Game, out: &Path) -> Vec<(&'static str, Vec<String>)> {
        use crate::{apk::ApkSpec, desktop, pe_rsrc::minimal_pe, web, zip::ZipArchive};
        let folder = |path: PathBuf| {
            let mut names = Vec::new();
            files_below(&path, "", &mut names);
            names
        };
        let windows = desktop::assemble_windows(game, &minimal_pe(true), &out.join("w")).unwrap();
        let linux = desktop::assemble_linux(game, b"\x7fELF", &out.join("l")).unwrap();
        let macos = desktop::assemble_macos(game, b"\xcf\xfa\xed\xfe", &out.join("m")).unwrap();
        let apk = ApkSpec::for_game(game).unwrap();
        let android = apk.assets.iter().map(|asset| asset.name.clone()).collect();
        let zip = web::write_game_zip(game, Vec::new()).unwrap();
        let web = ZipArchive::parse(&zip)
            .unwrap()
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        vec![
            ("windows", folder(windows)),
            ("linux", folder(linux)),
            ("macos", folder(macos)),
            ("android", android),
            ("web", web),
        ]
    }

    #[test]
    fn no_platforms_release_holds_saves_or_easywolfs_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let (root, saves, never) = played_game(dir.path());
        let game = Game::discover(&root).unwrap();
        for (platform, names) in releases(&game, &dir.path().join("out")) {
            let has = |path: &str| names.iter().any(|name| name.ends_with(path));
            assert!(has("Data/Save/face.png"), "{platform}: {names:?}");
            for path in saves.iter().chain(&never) {
                // A platform's own prefix goes in front, so a root file is matched as a whole.
                let found = if path.starts_with("Data/") {
                    has(path)
                } else {
                    names
                        .iter()
                        .any(|name| name == path || name.ends_with(&format!("Resources/{path}")))
                };
                assert!(!found, "{platform} ships {path}");
            }
        }
    }
}
