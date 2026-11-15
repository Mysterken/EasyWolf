//! A game dropped on the page: a `.zip` archive or an unpacked folder of any
//! shape. The data root is found in the file list ([`find_data_root`]), the
//! files below it become the `Data` folder, and the fonts and the icon around
//! it are harvested, all in memory ([`ingest`]).
//!
//! The ZIP container is read here with `miniz_oxide`'s inflater: only the
//! entries the game needs are inflated ([`load_zip`]).

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
use std::sync::Arc;

use crate::files::MemoryFiles;
use crate::game_source::GameSource;
#[cfg(feature = "archive-rar")]
use crate::rar_source::RarSource;
use crate::refusal::{
    Refusal, is_protected_payload, is_wrapped_non_font, renamed_data_beside_gamepro,
};
#[cfg(feature = "archive-7z")]
use crate::sevenz_source::SevenZSource;
use wolf_parsers::extract_pe_icon;

/// A dropped game that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideloadError(String);

impl SideloadError {
    /// Creates an error with `message`.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SideloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SideloadError {}

/// What a dropped game holds, ready for the engine.
#[derive(Debug, Default)]
pub struct Sideloaded {
    /// The files below the data root, named relative to it.
    pub files: MemoryFiles,
    /// The font files beside the game's `Data` folder (`Game.exe` registers
    /// these too; the `Data` folder's own are in `files`).
    pub fonts: Vec<Vec<u8>>,
    /// The game's icon: an `icon.png`, else the one inside `Game.exe` as an
    /// `.ico` stream.
    pub icon: Option<Vec<u8>>,
}

/// How [`find_data_root`] recognised the data root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    /// `BasicData/Game.dat` of an unpacked `Data` folder.
    Loose,
    /// `Data.wolf`, mounted as the root with its sibling archives.
    Archive,
    /// Neither: every file is taken as it is.
    Unknown,
}

/// Where the `Data` folder is inside a dropped container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRoot {
    /// The path of the folder: empty, or `/`-terminated.
    pub prefix: String,
    /// What the folder is.
    pub kind: RootKind,
}

const GAME_DAT: &str = "BasicData/Game.dat";
const DATA_ARCHIVE: &str = "Data.wolf";
/// The archive of a game packed one archive per `Data` subfolder (the editor's
/// "encrypt split by folder"): it holds `BasicData/`, beside `MapData.wolf` and the rest.
const BASIC_DATA_ARCHIVE: &str = "BasicData.wolf";
/// The image a game ships as its icon, beside its `Data` folder; an import
/// stores the icon it finds under this name too.
pub const ICON_PNG: &str = "icon.png";
const FONT_EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// The data root of the container holding `paths` (normalized: `/`
/// separated, no leading `/`; see [`normalize_path`]). A `BasicData/Game.dat`
/// at any depth names it by the folder around `BasicData`; failing that a
/// `Data.wolf` or `BasicData.wolf` names it by its own folder; failing that the root is the
/// container's. Names are compared ignoring ASCII case, so wrapper folders
/// of any depth (`Release/Bundle/MyGame/Data/...`) are stripped. Of several
/// candidates the one beside a `Game.exe` wins (see `rank`), then the
/// shallowest (an editor's `AutoBackup` copy is deeper), then a folder named
/// `Data`, then the first in sorted order.
pub fn find_data_root<'a>(paths: impl IntoIterator<Item = &'a str>) -> DataRoot {
    let mut loose: Vec<&str> = Vec::new();
    let mut archive: Vec<&str> = Vec::new();
    // The folders holding a `Game.exe`.
    let mut executables: Vec<&str> = Vec::new();
    for path in paths {
        if let Some(prefix) = prefix_before(path, GAME_DAT) {
            loose.push(prefix);
        } else if let Some(prefix) =
            prefix_before(path, DATA_ARCHIVE).or_else(|| prefix_before(path, BASIC_DATA_ARCHIVE))
        {
            archive.push(prefix);
        } else if file_name(path).eq_ignore_ascii_case(GAME_EXE) {
            executables.push(dir_of(path));
        }
    }
    let best = |candidates: Vec<&'a str>| {
        candidates
            .into_iter()
            .min_by_key(|prefix| rank(prefix, &executables))
    };
    match (best(loose), best(archive)) {
        (Some(prefix), _) => DataRoot {
            prefix: prefix.to_owned(),
            kind: RootKind::Loose,
        },
        (None, Some(prefix)) => DataRoot {
            prefix: prefix.to_owned(),
            kind: RootKind::Archive,
        },
        (None, None) => DataRoot {
            prefix: String::new(),
            kind: RootKind::Unknown,
        },
    }
}

/// The folder part of `path` before `name` when `path` ends with `name` as
/// whole path components (ignoring ASCII case).
fn prefix_before<'a>(path: &'a str, name: &str) -> Option<&'a str> {
    let split = path.len().checked_sub(name.len())?;
    let (prefix, tail) = (path.get(..split)?, path.get(split..)?);
    (tail.eq_ignore_ascii_case(name) && (prefix.is_empty() || prefix.ends_with('/')))
        .then_some(prefix)
}

/// Orders the candidate folders `prefix`: the one with a `Game.exe` beside
/// it first (in its parent, as for `Game/Data/`, or in the folder itself, as
/// for the folder holding `Data.wolf`; `executables` are the folders holding
/// one), then the shallowest, then one named `Data` (where `Game.exe` looks;
/// an editor ships `Data-empty` beside it), then by path.
fn rank<'a>(prefix: &'a str, executables: &[&str]) -> (bool, usize, bool, &'a str) {
    let beside_executable = executables.iter().any(|dir| {
        dir.eq_ignore_ascii_case(prefix) || dir.eq_ignore_ascii_case(parent_dir(prefix))
    });
    let named_data = prefix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|folder| folder.eq_ignore_ascii_case("Data"));
    (
        !beside_executable,
        prefix.matches('/').count(),
        !named_data,
        prefix,
    )
}

/// `path` without the folder `prefix`, ignoring ASCII case.
fn strip_prefix_ci<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let head = path.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &path[prefix.len()..])
}

/// The folder `prefix` sits in: `Game/Data/` gives `Game/`.
fn parent_dir(prefix: &str) -> &str {
    let trimmed = prefix.trim_end_matches('/');
    trimmed.rfind('/').map_or("", |at| &trimmed[..=at])
}

/// `path` as the container's file list names it: `/` separated, without a
/// leading `./` or `/`. `None` for what is not game data: a folder entry, an
/// empty name, macOS's `__MACOSX` shadow files, and a name that could leave
/// the folder it is copied into or name another place: a `..`, `.` or empty
/// component, a component holding a `:` (a drive prefix, a stream name) or a
/// NUL. What is returned is always a plain relative path.
pub fn normalize_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_start_matches('/');
    let skipped = path.is_empty()
        || path.ends_with('/')
        || path
            .split('/')
            .any(|part| matches!(part, "" | "." | ".." | "__MACOSX") || part.contains([':', '\0']));
    (!skipped).then(|| path.to_owned())
}

/// Whether `name` is one of the loose icon files a game ships: `Game.ico` or `icon.ico`.
pub(crate) fn is_icon_ico(name: &str) -> bool {
    name.eq_ignore_ascii_case(GAME_ICO) || name.eq_ignore_ascii_case(ICON_ICO)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The folder of `path` with its trailing `/`; empty at the top.
fn dir_of(path: &str) -> &str {
    &path[..path.len() - file_name(path).len()]
}

fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(_, extension)| extension)
}

fn has_extension(name: &str, wanted: &[&str]) -> bool {
    extension(name).is_some_and(|extension| {
        wanted
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// What the game takes a file of the container for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role<'a> {
    /// A file of the `Data` folder, named relative to it.
    Data(&'a str),
    /// A font file beside the `Data` folder.
    Font,
    /// An `icon.png` in game folder `n` of [`Layout::game_dirs`].
    IconPng(usize),
    /// A loose `Game.ico` or `icon.ico` in game folder `n`.
    IconIco(usize),
    /// An executable in game folder `n`, which may hold the icon.
    Executable(usize),
}

/// Where the game is in a container: the data root, and the folders the game
/// keeps its own files in.
struct Layout {
    prefix: String,
    /// The data root is a `Data.wolf`'s folder: the game's own folder, where
    /// its fonts lie, not an unpacked `Data` folder with the fonts beside it.
    archive: bool,
    /// The folder beside the `Data` folder, when the data root is not the
    /// container's.
    beside: Option<String>,
    /// The folders searched for the icon, in order: beside the `Data`
    /// folder, then the data root.
    game_dirs: Vec<String>,
}

impl Layout {
    fn new(root: DataRoot) -> Self {
        let DataRoot { prefix, kind } = root;
        let parent = parent_dir(&prefix).to_owned();
        let mut game_dirs = vec![parent.clone()];
        if !prefix.is_empty() {
            game_dirs.push(prefix.clone());
        }
        Self {
            beside: (!prefix.is_empty()).then_some(parent),
            archive: kind == RootKind::Archive,
            prefix,
            game_dirs,
        }
    }

    fn game_dir(&self, dir: &str) -> Option<usize> {
        self.game_dirs.iter().position(|known| known == dir)
    }

    /// Whether `path` is a SoundFont lying directly in the game's folder, beside its `Data`
    /// folder and not in it: the game's own, which an import keeps like its fonts.
    fn is_soundfont_beside_data(&self, path: &str) -> bool {
        self.beside.as_deref() == Some(dir_of(path)) && has_extension(file_name(path), &["sf2"])
    }

    /// The role of the file at the normalized `path`; `None` for a file the
    /// game has no use for.
    fn role<'a>(&self, path: &'a str) -> Option<Role<'a>> {
        let name = file_name(path);
        let dir = self.game_dir(dir_of(path));
        let is_exe = has_extension(name, &["exe"]);
        let is_font = has_extension(name, &FONT_EXTENSIONS);
        let is_ico = is_icon_ico(name);
        match strip_prefix_ci(path, &self.prefix).filter(|relative| !relative.is_empty()) {
            Some(_) if is_exe => dir.map(Role::Executable),
            // Beside its `Data.wolf` a font is the game's own; in an
            // unpacked `Data` folder it is a file of the folder.
            Some(_) if is_font && self.archive && dir_of(path) == self.prefix => Some(Role::Font),
            Some(relative) => Some(Role::Data(relative)),
            None if self.beside.as_deref() == Some(dir_of(path)) && is_font => Some(Role::Font),
            None if name.eq_ignore_ascii_case(ICON_PNG) => dir.map(Role::IconPng),
            None if is_ico => dir.map(Role::IconIco),
            None if is_exe => dir.map(Role::Executable),
            None => None,
        }
    }
}

/// The files of a dropped folder worth reading: the indices into `paths` of
/// those the game uses. Empty when no WOLF game (`BasicData/Game.dat` or
/// `Data.wolf`) is among them, so that a page can refuse a drop without
/// reading it, and skip the rest of a large folder (an editor's, say) when it
/// holds one.
pub fn needed_entries(paths: &[String]) -> Vec<usize> {
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = find_data_root(normalized.iter().flatten().map(String::as_str));
    if root.kind == RootKind::Unknown {
        return Vec::new();
    }
    let layout = Layout::new(root);
    normalized
        .iter()
        .enumerate()
        .filter(|(_, path)| {
            path.as_deref()
                .is_some_and(|path| layout.role(path).is_some())
        })
        .map(|(index, _)| index)
        .collect()
}

/// Where the files of a game picked from a device go when they are copied
/// to a folder of their own, and where its icon comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    /// The files to copy: the index into the listing and the destination,
    /// relative to the new game folder, in a layout [`locate_game_dir`]
    /// reads: the `Data` folder's files below `Data/` (a `Data.wolf` and its
    /// siblings at the top), the fonts beside it at the top. No executable.
    pub copies: Vec<(usize, String)>,
    /// Where to look for the icon, best first: an `icon.png` is stored as it
    /// is, an executable only gives the icon inside it.
    pub icons: Vec<IconSource>,
}

/// A file that may hold the game's icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconSource {
    /// The index into the listing.
    pub index: usize,
    /// Whether the file is an executable holding the icon, not an image.
    pub executable: bool,
}

/// What of the game among `paths` to copy and where to ([`ImportPlan`]);
/// `None` when no WOLF game (`BasicData/Game.dat` or `Data.wolf`) is among
/// them. The files are those [`needed_entries`] names, but the executables,
/// which are read only for the icon.
pub fn import_plan(paths: &[String]) -> Option<ImportPlan> {
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = find_data_root(normalized.iter().flatten().map(String::as_str));
    let kind = root.kind;
    if kind == RootKind::Unknown {
        return None;
    }
    let layout = Layout::new(root);
    let data_folder = if kind == RootKind::Loose { "Data/" } else { "" };
    let mut copies = Vec::new();
    // Per game folder: the `icon.png`, the loose `.ico` files and the executables there.
    let mut pngs: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    let mut icos: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    let mut executables: Vec<Vec<usize>> = vec![Vec::new(); layout.game_dirs.len()];
    for (index, path) in normalized.iter().enumerate() {
        let Some(path) = path.as_deref() else {
            continue;
        };
        if layout.role(path).is_none() && layout.is_soundfont_beside_data(path) {
            copies.push((index, file_name(path).to_owned()));
            continue;
        }
        match layout.role(path) {
            Some(Role::Data(relative)) => {
                if let Some(dir) = layout.game_dir(dir_of(path)) {
                    if file_name(path).eq_ignore_ascii_case(ICON_PNG) {
                        pngs[dir].push(index);
                    } else if is_icon_ico(file_name(path)) {
                        icos[dir].push(index);
                    }
                }
                // Beside a `Data.wolf` the files at the top (readmes, an ini) are not the
                // game's: its archives, its SoundFont and the folders of loose files are.
                let stray = kind == RootKind::Archive
                    && !relative.contains('/')
                    && !has_extension(relative, &["wolf", "sf2"])
                    && !has_extension(relative, &FONT_EXTENSIONS);
                if !stray {
                    copies.push((index, format!("{data_folder}{relative}")));
                }
            }
            Some(Role::Font) => copies.push((index, file_name(path).to_owned())),
            Some(Role::IconPng(dir)) => pngs[dir].push(index),
            Some(Role::IconIco(dir)) => icos[dir].push(index),
            Some(Role::Executable(dir)) => executables[dir].push(index),
            None => {}
        }
    }
    let mut icons = Vec::new();
    for ((pngs, mut icos), mut executables) in pngs.into_iter().zip(icos).zip(executables) {
        icons.extend(pngs.into_iter().take(1).map(|index| IconSource {
            index,
            executable: false,
        }));
        // The author's own `.ico` beats the icon inside the executable (often the editor's
        // default): `Game.ico` first, then `icon.ico`.
        icos.sort_by_key(|&index| {
            let path = normalized[index].clone().unwrap_or_default();
            (!file_name(&path).eq_ignore_ascii_case(GAME_ICO), path)
        });
        icons.extend(icos.into_iter().map(|index| IconSource {
            index,
            executable: false,
        }));
        // `Game.exe` first, then the other executables in path order.
        let path_of = |index: usize| normalized[index].clone().unwrap_or_default();
        executables.sort_by_key(|&index| {
            let path = path_of(index);
            (!file_name(&path).eq_ignore_ascii_case(GAME_EXE), path)
        });
        icons.extend(executables.into_iter().map(|index| IconSource {
            index,
            executable: true,
        }));
    }
    Some(ImportPlan { copies, icons })
}

/// How many games `paths` hold: the folders with a `Game.exe` beside a data
/// root (a `Data` and a `Data-empty` of one game folder are one game), else
/// the data roots at the shallowest depth. A game whose folder holds all the
/// others (samples bundled inside it) is the one game. A listing of a whole
/// storage holds many; the player is to pick the game's own folder.
pub fn game_count(paths: &[String]) -> usize {
    let normalized: Vec<String> = paths
        .iter()
        .filter_map(|path| normalize_path(path))
        .collect();
    let mut candidates: Vec<&str> = Vec::new();
    let mut executables: Vec<&str> = Vec::new();
    for path in &normalized {
        if let Some(prefix) = prefix_before(path, GAME_DAT)
            .or_else(|| prefix_before(path, DATA_ARCHIVE))
            .or_else(|| prefix_before(path, BASIC_DATA_ARCHIVE))
        {
            candidates.push(prefix);
        } else if file_name(path).eq_ignore_ascii_case(GAME_EXE) {
            executables.push(dir_of(path));
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let mut owners: Vec<&str> = candidates
        .iter()
        .filter_map(|prefix| {
            executables.iter().copied().find(|dir| {
                dir.eq_ignore_ascii_case(prefix) || dir.eq_ignore_ascii_case(parent_dir(prefix))
            })
        })
        .collect();
    if owners.is_empty() {
        let shallowest = candidates
            .iter()
            .map(|prefix| prefix.matches('/').count())
            .min();
        return candidates
            .iter()
            .filter(|prefix| Some(prefix.matches('/').count()) == shallowest)
            .count();
    }
    owners.sort_unstable_by_key(|dir| dir.to_ascii_lowercase());
    owners.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    // Games bundled inside one game's folder (an editor package's samples) are
    // not more games; siblings, and unrelated folders, are.
    if owners.iter().any(|outer| {
        owners
            .iter()
            .all(|dir| strip_prefix_ci(dir, outer).is_some())
    }) {
        return 1;
    }
    owners.len()
}

/// Why the game among `paths` is not played, when its files say so without
/// being read: a `GamePro.exe` beside a renamed `Data.*` file, with no `Data`
/// folder or `Data.wolf`, is the Pro protection's own packaging, and a
/// per-file protected (`.wolfx`) file that does not wrap a font locks the data
/// of the game. A wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) does
/// not refuse the game.
pub fn refusal_for_paths(paths: &[String]) -> Option<Refusal> {
    let normalized: Vec<String> = paths
        .iter()
        .filter_map(|path| normalize_path(path))
        .collect();
    let protected = normalized.iter().any(|path| is_wrapped_non_font(path))
        || renamed_data_beside_gamepro(normalized.iter().map(String::as_str));
    protected.then_some(Refusal::Protected)
}

/// The refusal of a protected file read from the container, by its magic:
/// the `WOLFX` head of a file that is not a font.
fn refuse_protected_payload(name: &str, bytes: &[u8]) -> Result<(), SideloadError> {
    if is_protected_payload(name, bytes) {
        Err(SideloadError::new(Refusal::Protected.to_string()))
    } else {
        Ok(())
    }
}

/// A container entry: its normalized path and, until read, its content.
struct Entry<T> {
    path: String,
    item: Option<T>,
}

/// Builds the game from the container's `items` (path and a handle on the
/// content), reading a content only when the game needs it through `read`.
///
/// 1. Everything below the data root, but executables, becomes a file of
///    the `Data` folder, named relative to the root. Files outside it are
///    not game data.
/// 2. The font files directly beside the `Data` folder are collected, as
///    `Game.exe` registers those next to it.
/// 3. The icon is the first found in the game's folders (beside the `Data`
///    folder, then the root): their `icon.png`, else their loose `Game.ico` (or `icon.ico`),
///    else the icon inside their `Game.exe` (any other executable after it).
///
/// # Errors
///
/// A content that `read` cannot read, or a container without files.
pub fn ingest<T>(
    items: impl IntoIterator<Item = (String, T)>,
    read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
) -> Result<Sideloaded, SideloadError> {
    let mut files = MemoryFiles::new();
    let rest = ingest_with(items, read, |relative, item, want, read| {
        let bytes = read(item)?;
        refuse_protected_payload(relative, &bytes)?;
        let kept = want.then(|| bytes.clone());
        files.insert(relative, bytes);
        Ok(kept)
    })?;
    Ok(Sideloaded {
        files,
        fonts: rest.fonts,
        icon: rest.icon,
    })
}

/// What [`ingest_with`] reads besides the files of the `Data` folder.
#[derive(Debug, Default)]
pub(crate) struct IngestedRest {
    pub fonts: Vec<Vec<u8>>,
    pub icon: Option<Vec<u8>>,
}

/// What a data sink is given to read a content with.
type ReadItem<'a, T> = &'a mut dyn FnMut(T) -> Result<Vec<u8>, SideloadError>;

/// [`ingest`] with the files of the `Data` folder left to `store`: it is called with each file's
/// path relative to the data root, its content handle, whether the caller needs its bytes (the
/// folder's own `icon.png` stands for the game) and the reader; it returns the bytes when asked
/// for them. Fonts, icons and executables are read here.
pub(crate) fn ingest_with<T>(
    items: impl IntoIterator<Item = (String, T)>,
    mut read: impl FnMut(T) -> Result<Vec<u8>, SideloadError>,
    mut store: impl FnMut(&str, T, bool, ReadItem<'_, T>) -> Result<Option<Vec<u8>>, SideloadError>,
) -> Result<IngestedRest, SideloadError> {
    let mut entries: Vec<Entry<T>> = items
        .into_iter()
        .filter_map(|(path, item)| {
            Some(Entry {
                path: normalize_path(&path)?,
                item: Some(item),
            })
        })
        .collect();
    if entries.is_empty() {
        return Err(SideloadError::new("no files were found"));
    }
    // Decided from the names alone: nothing of the game is read.
    if entries.iter().any(|entry| is_wrapped_non_font(&entry.path))
        || renamed_data_beside_gamepro(entries.iter().map(|entry| entry.path.as_str()))
    {
        return Err(SideloadError::new(Refusal::Protected.to_string()));
    }
    let layout = Layout::new(find_data_root(
        entries.iter().map(|entry| entry.path.as_str()),
    ));

    let mut loaded = IngestedRest::default();
    let mut png_icons: Vec<(usize, Vec<u8>)> = Vec::new();
    // Per game folder: the loose `.ico` files, by name.
    let mut ico_icons: Vec<(usize, String, Vec<u8>)> = Vec::new();
    let mut executables: Vec<(usize, usize)> = Vec::new();
    for (index, entry) in entries.iter_mut().enumerate() {
        match layout.role(&entry.path) {
            Some(Role::Data(relative)) => {
                let Some(item) = entry.item.take() else {
                    continue;
                };
                // The folder's own `icon.png` also stands for the game.
                let name = file_name(&entry.path);
                let game_dir = layout.game_dir(dir_of(&entry.path));
                let png_dir = game_dir.filter(|_| name.eq_ignore_ascii_case(ICON_PNG));
                let ico_dir = game_dir.filter(|_| is_icon_ico(name));
                let wanted = png_dir.or(ico_dir);
                let bytes = store(relative, item, wanted.is_some(), &mut read)?;
                if let Some(bytes) = bytes {
                    if let Some(dir) = png_dir {
                        png_icons.push((dir, bytes));
                    } else if let Some(dir) = ico_dir {
                        ico_icons.push((dir, name.to_owned(), bytes));
                    }
                }
            }
            Some(Role::Font) => {
                if let Some(item) = entry.item.take() {
                    loaded.fonts.push(read(item)?);
                }
            }
            Some(Role::IconPng(dir)) => {
                if let Some(item) = entry.item.take() {
                    let bytes = read(item)?;
                    refuse_protected_payload(&entry.path, &bytes)?;
                    png_icons.push((dir, bytes));
                }
            }
            Some(Role::IconIco(dir)) => {
                if let Some(item) = entry.item.take() {
                    let bytes = read(item)?;
                    refuse_protected_payload(&entry.path, &bytes)?;
                    ico_icons.push((dir, file_name(&entry.path).to_owned(), bytes));
                }
            }
            Some(Role::Executable(dir)) => executables.push((dir, index)),
            None => {}
        }
    }

    for dir in 0..layout.game_dirs.len() {
        if let Some((_, png)) = png_icons.iter().find(|(at, _)| *at == dir) {
            loaded.icon = Some(png.clone());
            break;
        }
        // A loose `.ico` of the author beats the icon inside the executable: `Game.ico` first.
        let ico = ico_icons
            .iter()
            .filter(|(at, _, _)| *at == dir)
            .min_by_key(|(_, name, _)| !name.eq_ignore_ascii_case(GAME_ICO));
        if let Some((_, _, ico)) = ico {
            loaded.icon = Some(ico.clone());
            break;
        }
        // `Game.exe` first, then the other executables in path order.
        let mut here: Vec<usize> = executables
            .iter()
            .filter(|(at, _)| *at == dir)
            .map(|&(_, index)| index)
            .collect();
        here.sort_by_key(|&index| {
            let path = &entries[index].path;
            (
                !file_name(path).eq_ignore_ascii_case("Game.exe"),
                path.clone(),
            )
        });
        for index in here {
            if let Some(item) = entries[index].item.take() {
                loaded.icon = extract_pe_icon(&read(item)?);
            }
            if loaded.icon.is_some() {
                break;
            }
        }
        if loaded.icon.is_some() {
            break;
        }
    }
    Ok(loaded)
}

/// One entry of a ZIP central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// The entry's path in the archive.
    pub name: String,
    flags: u16,
    method: u16,
    compressed_size: u32,
    size: u32,
    crc32: u32,
    header_offset: u32,
}

impl ZipEntry {
    /// Where the entry's local header starts in the archive.
    pub fn offset(&self) -> u64 {
        u64::from(self.header_offset)
    }

    /// The length of the entry's data as the archive holds it.
    pub fn compressed_size(&self) -> u64 {
        u64::from(self.compressed_size)
    }

    /// The length of the entry's content, unpacked.
    pub fn size(&self) -> u64 {
        u64::from(self.size)
    }

    /// The CRC-32 of the entry's unpacked content, as the directory records it.
    pub fn crc32(&self) -> u32 {
        self.crc32
    }

    /// Whether the entry is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.flags & FLAG_ENCRYPTED != 0
    }

    /// Whether the entry's data is stored as it is.
    pub fn is_stored(&self) -> bool {
        self.method == METHOD_STORED
    }

    /// Whether the entry's data is deflated.
    pub fn is_deflated(&self) -> bool {
        self.method == METHOD_DEFLATED
    }
}

/// The length of an entry's local header before its name.
pub(crate) const LOCAL_HEADER_LEN: usize = 30;

/// Where an entry's data starts, relative to the start of its local header,
/// from the first [`LOCAL_HEADER_LEN`] bytes of that header; `None` when they
/// are no local header.
pub(crate) fn local_data_start(header: &[u8]) -> Option<u64> {
    if le32(header, 0) != Some(LOCAL_SIGNATURE) {
        return None;
    }
    Some(LOCAL_HEADER_LEN as u64 + u64::from(le16(header, 26)?) + u64::from(le16(header, 28)?))
}

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const EOCD_LEN: usize = 22;
/// The longest comment an end-of-directory record can carry.
const MAX_COMMENT: usize = 0xffff;
const FLAG_ENCRYPTED: u16 = 1;
const FLAG_UTF8: u16 = 1 << 11;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A name from the archive: UTF-8 when the archive says so or it is valid
/// UTF-8, else Shift-JIS, which Japanese Windows archivers write.
fn decode_name(raw: &[u8], flags: u16) -> String {
    if flags & FLAG_UTF8 != 0 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    match std::str::from_utf8(raw) {
        Ok(name) => name.to_owned(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(raw).0.into_owned(),
    }
}

/// Where the central directory is: the entry count, and its offset and size
/// in the file.
struct EndRecord {
    count: u16,
    directory: u32,
    size: u32,
}

/// The end-of-directory record in `tail`, the last bytes of an archive (at
/// most [`EOCD_LEN`] + [`MAX_COMMENT`] of them).
fn read_end_record(tail: &[u8]) -> Result<EndRecord, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let eocd = (0..=tail.len().saturating_sub(EOCD_LEN))
        .rev()
        .find(|&at| le32(tail, at) == Some(EOCD_SIGNATURE))
        .ok_or_else(|| SideloadError::new("this is not a ZIP archive"))?;
    let count = le16(tail, eocd + 10).ok_or_else(broken)?;
    let size = le32(tail, eocd + 12).ok_or_else(broken)?;
    let directory = le32(tail, eocd + 16).ok_or_else(broken)?;
    if count == u16::MAX || directory == u32::MAX {
        return Err(SideloadError::new("ZIP64 archives are not supported"));
    }
    Ok(EndRecord {
        count,
        directory,
        size,
    })
}

/// The `count` entries of the central directory `directory`, which starts at
/// the first entry.
fn parse_central_directory(directory: &[u8], count: u16) -> Result<Vec<ZipEntry>, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let mut at = 0;
    let mut entries = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        if le32(directory, at) != Some(CENTRAL_SIGNATURE) {
            return Err(broken());
        }
        let field16 = |offset: usize| le16(directory, at + offset).ok_or_else(broken);
        let field32 = |offset: usize| le32(directory, at + offset).ok_or_else(broken);
        let flags = field16(8)?;
        let name_len = usize::from(field16(28)?);
        let extra_len = usize::from(field16(30)?);
        let comment_len = usize::from(field16(32)?);
        let raw_name = directory
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(broken)?;
        entries.push(ZipEntry {
            name: decode_name(raw_name, flags),
            flags,
            method: field16(10)?,
            compressed_size: field32(20)?,
            size: field32(24)?,
            crc32: field32(16)?,
            header_offset: field32(42)?,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// The entries of the ZIP archive `bytes`, read from its central directory.
///
/// # Errors
///
/// `bytes` is not a ZIP archive, is cut short, or is a ZIP64 archive.
pub fn read_zip_directory(bytes: &[u8]) -> Result<Vec<ZipEntry>, SideloadError> {
    let earliest = bytes.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
    let end = read_end_record(&bytes[earliest..])?;
    let start = usize::try_from(end.directory)
        .map_err(|_| SideloadError::new("the ZIP archive is damaged or incomplete"))?;
    let directory = bytes
        .get(start..)
        .ok_or_else(|| SideloadError::new("the ZIP archive is damaged or incomplete"))?;
    parse_central_directory(directory, end.count)
}

/// Where the central directory of a ZIP archive is, as its end record says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryLocation {
    /// The directory's offset in the archive.
    pub offset: u64,
    /// The directory's length.
    pub size: u64,
    /// The number of entries.
    pub count: u16,
}

/// Where the central directory is, from `tail`, the last bytes of an archive
/// (at most 64 KiB + 22 are searched), for a reader that fetches the
/// directory itself.
///
/// # Errors
///
/// `tail` holds no end record, or the archive is a ZIP64 one.
pub fn locate_zip_directory(tail: &[u8]) -> Result<DirectoryLocation, SideloadError> {
    let earliest = tail.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
    let end = read_end_record(&tail[earliest..])?;
    Ok(DirectoryLocation {
        offset: u64::from(end.directory),
        size: u64::from(end.size),
        count: end.count,
    })
}

/// The `count` entries of `directory`, the bytes of a central directory
/// ([`locate_zip_directory`] says where they are and how many).
///
/// # Errors
///
/// `directory` is cut short or is not a central directory.
pub fn parse_zip_directory(directory: &[u8], count: u16) -> Result<Vec<ZipEntry>, SideloadError> {
    parse_central_directory(directory, count)
}

/// The entries of the ZIP archive in `source`, reading only its end: the
/// end-of-directory record and the central directory, so that a large
/// archive is listed without being read.
///
/// # Errors
///
/// As [`read_zip_directory`], and a `source` that cannot be read.
pub fn read_zip_directory_from(
    source: &mut (impl Read + Seek),
) -> Result<Vec<ZipEntry>, SideloadError> {
    let unreadable =
        |error: io::Error| SideloadError::new(format!("cannot read the archive: {error}"));
    let length = source.seek(SeekFrom::End(0)).map_err(unreadable)?;
    let tail_len = length.min((EOCD_LEN + MAX_COMMENT) as u64);
    source
        .seek(SeekFrom::Start(length - tail_len))
        .map_err(unreadable)?;
    let mut tail = vec![0; usize::try_from(tail_len).unwrap_or(0)];
    source.read_exact(&mut tail).map_err(unreadable)?;
    let end = read_end_record(&tail)?;
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    if u64::from(end.directory) + u64::from(end.size) > length {
        return Err(broken());
    }
    source
        .seek(SeekFrom::Start(u64::from(end.directory)))
        .map_err(unreadable)?;
    let mut directory = vec![0; usize::try_from(end.size).map_err(|_| broken())?];
    source.read_exact(&mut directory).map_err(unreadable)?;
    parse_central_directory(&directory, end.count)
}

/// Whether `entry` can be unpacked at all: it is not encrypted and is stored or deflated. The
/// errors are those of [`read_zip_entry`], so a game that would not open whole does not open lazily.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_entry(entry: &ZipEntry) -> Result<(), SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    if !matches!(entry.method, METHOD_STORED | METHOD_DEFLATED) {
        return Err(failed("unsupported compression method"));
    }
    Ok(())
}

/// The bytes of `entry` as the archive holds them, unpacked.
fn unpack_entry(entry: &ZipEntry, data: &[u8]) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    let size = usize::try_from(entry.size).map_err(|_| failed("bad size"))?;
    let content = match entry.method {
        METHOD_STORED => data.to_vec(),
        METHOD_DEFLATED => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size)
            .map_err(|_| failed("does not inflate"))?,
        _ => return Err(failed("unsupported compression method")),
    };
    if content.len() != size {
        return Err(failed("size differs from the directory's"));
    }
    Ok(content)
}

/// The content of `entry` of the ZIP archive `bytes`.
///
/// # Errors
///
/// The entry is encrypted, uses a method other than stored or deflate, is
/// cut short, or does not inflate to its declared size.
pub fn read_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    let local = usize::try_from(entry.header_offset)
        .map_err(|_| SideloadError::new(format!("{}: bad offset", entry.name)))?;
    unpack_at(bytes, local, entry)
}

/// The content of `entry` from `slice`, a part of its archive that starts at
/// the entry's local header (what an HTTP range request at
/// [`ZipEntry::offset`] returns) and reaches the end of its data.
///
/// # Errors
///
/// As [`read_zip_entry`].
pub fn read_zip_entry_slice(slice: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    unpack_at(slice, 0, entry)
}

/// The content of `entry`, whose local header is at `local` in `bytes`.
fn unpack_at(bytes: &[u8], local: usize, entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    if le32(bytes, local) != Some(LOCAL_SIGNATURE) {
        return Err(failed("bad local header"));
    }
    let name_len = usize::from(le16(bytes, local + 26).ok_or_else(|| failed("cut short"))?);
    let extra_len = usize::from(le16(bytes, local + 28).ok_or_else(|| failed("cut short"))?);
    let start = local + 30 + name_len + extra_len;
    let packed = usize::try_from(entry.compressed_size).map_err(|_| failed("bad size"))?;
    let data = bytes
        .get(
            start
                ..start
                    .checked_add(packed)
                    .ok_or_else(|| failed("bad size"))?,
        )
        .ok_or_else(|| failed("cut short"))?;
    unpack_entry(entry, data)
}

/// The content of `entry` of the ZIP archive in `source`, reading only the
/// entry's own bytes.
///
/// # Errors
///
/// As [`read_zip_entry`], and a `source` that cannot be read.
pub fn read_zip_entry_from(
    source: &mut (impl Read + Seek),
    entry: &ZipEntry,
) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    let unreadable = |_: io::Error| failed("cut short");
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    let local = u64::from(entry.header_offset);
    source.seek(SeekFrom::Start(local)).map_err(unreadable)?;
    let mut header = [0; 30];
    source.read_exact(&mut header).map_err(unreadable)?;
    if le32(&header, 0) != Some(LOCAL_SIGNATURE) {
        return Err(failed("bad local header"));
    }
    let variable = u64::from(le16(&header, 26).ok_or_else(|| failed("cut short"))?)
        + u64::from(le16(&header, 28).ok_or_else(|| failed("cut short"))?);
    source
        .seek(SeekFrom::Start(local + 30 + variable))
        .map_err(unreadable)?;
    let mut data = Vec::new();
    source
        .take(u64::from(entry.compressed_size))
        .read_to_end(&mut data)
        .map_err(unreadable)?;
    if data.len() as u64 != u64::from(entry.compressed_size) {
        return Err(failed("cut short"));
    }
    unpack_entry(entry, &data)
}

/// The game in the ZIP archive `bytes`.
///
/// # Errors
///
/// The archive cannot be read ([`read_zip_directory`]), or an entry the game
/// needs cannot ([`read_zip_entry`]).
pub fn load_zip(bytes: &[u8]) -> Result<Sideloaded, SideloadError> {
    let entries = read_zip_directory(bytes)?;
    ingest(
        entries.iter().map(|entry| (entry.name.clone(), entry)),
        |entry| read_zip_entry(bytes, entry),
    )
}

/// The archive formats that hold a game: what a player picks, drops or leaves in a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// A ZIP archive.
    Zip,
    /// A 7z archive.
    SevenZ,
    /// A RAR archive.
    Rar,
}

impl ArchiveKind {
    /// The format whose signature starts `head`; `None` for bytes that are none of them.
    pub fn from_magic(head: &[u8]) -> Option<Self> {
        if head.starts_with(b"PK\x03\x04") {
            Some(Self::Zip)
        } else if head.starts_with(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
            Some(Self::SevenZ)
        } else if head.starts_with(b"Rar!\x1a\x07") {
            Some(Self::Rar)
        } else {
            None
        }
    }

    /// The format a file called `name` has by its extension (`.zip`, `.7z`, `.rar`, any case).
    pub fn from_name(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        [("zip", Self::Zip), ("7z", Self::SevenZ), ("rar", Self::Rar)]
            .into_iter()
            .find_map(|(known, kind)| extension.eq_ignore_ascii_case(known).then_some(kind))
    }
}

/// The game in the `.7z` archive `bytes`: only the entries the game needs are decoded.
///
/// # Errors
///
/// The archive cannot be read, or an entry the game needs cannot.
pub fn load_7z(bytes: Vec<u8>) -> Result<Sideloaded, SideloadError> {
    #[cfg(feature = "archive-7z")]
    {
        let len = bytes.len() as u64;
        let source = SevenZSource::new(Arc::new(bytes), len).map_err(SideloadError::new)?;
        load_source(&source)
    }
    #[cfg(not(feature = "archive-7z"))]
    {
        drop(bytes);
        Err(SideloadError::new("this build does not read .7z archives"))
    }
}

/// The game in the `.rar` archive `bytes` (RAR 1.3 to 7).
///
/// # Errors
///
/// As [`load_7z`].
pub fn load_rar(bytes: Vec<u8>) -> Result<Sideloaded, SideloadError> {
    #[cfg(feature = "archive-rar")]
    {
        let len = bytes.len() as u64;
        let source = RarSource::new(Arc::new(bytes), len).map_err(SideloadError::new)?;
        load_source(&source)
    }
    #[cfg(not(feature = "archive-rar"))]
    {
        drop(bytes);
        Err(SideloadError::new("this build does not read .rar archives"))
    }
}

/// The game in the archive `bytes`, whichever of `.zip`, `.7z` and `.rar` it is, told from the
/// signature (what is none of them is read as a ZIP, which says it is not).
///
/// # Errors
///
/// As [`load_zip`], [`load_7z`] and [`load_rar`].
pub fn load_archive(bytes: &[u8]) -> Result<Sideloaded, SideloadError> {
    // A ZIP is read where it lies; the others are read through a source that owns its bytes.
    match ArchiveKind::from_magic(bytes) {
        Some(ArchiveKind::SevenZ) => load_7z(bytes.to_vec()),
        Some(ArchiveKind::Rar) => load_rar(bytes.to_vec()),
        Some(ArchiveKind::Zip) | None => load_zip(bytes),
    }
}

/// The game in `source`, every file of it read into memory.
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
fn load_source(source: &dyn GameSource) -> Result<Sideloaded, SideloadError> {
    let listing = source.list().map_err(SideloadError::new)?;
    ingest(
        listing
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.path.clone(), index)),
        |index| {
            let failed = |why: &dyn std::fmt::Display| {
                SideloadError::new(format!("{}: {why}", listing[index].path))
            };
            let mut bytes = Vec::with_capacity(usize::try_from(listing[index].size).unwrap_or(0));
            source
                .open(index)
                .and_then(|mut entry| entry.read_to_end(&mut bytes))
                .map_err(|error| failed(&error))?;
            Ok(bytes)
        },
    )
}

/// The game in the ZIP archive file at `path`, read whole into memory.
///
/// # Errors
///
/// The file cannot be read, or is not a game archive ([`load_zip`]).
pub fn open_zip_file(path: &Path) -> Result<Sideloaded, SideloadError> {
    let bytes = std::fs::read(path)
        .map_err(|error| SideloadError::new(format!("{}: {error}", path.display())))?;
    load_zip(&bytes)
}

/// A game found on a device, described without loading it: what a library
/// lists as a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameDescriptor {
    /// The title in `BasicData/Game.dat`, else the name of the source
    /// (a game packed in `Data.wolf` keeps its title inside the archive,
    /// which a listing does not open).
    pub title: String,
    /// A file-system-safe name for the game's saves: `fixture-game` for a source
    /// named `Fixture Game`. From the source's name, which stays put when a
    /// new version changes the title; from the title when that has no
    /// letters or digits of the Latin script, else `game`.
    pub slug: String,
    /// The icon as an encoded image of any size: the game's `icon.png`, else
    /// the `.ico` stream inside its `Game.exe`.
    pub icon: Option<Vec<u8>>,
    /// The folder or `.zip` file the game was found as.
    pub source_path: PathBuf,
    /// Whether the game is packed in a `.zip` archive.
    pub is_archive: bool,
    /// The editor generation that made the game, as a label (`WOLF RPG v3.31`);
    /// `WOLF RPG` when it cannot be told ([`detect_engine_version`]).
    pub engine_version: String,
    /// The author's release of the game (`v1.05`), as the player set it in the details sheet
    /// ([`crate::game_metadata::GameMetadata::version`]); `None` until then. Never the engine
    /// version, which the user cannot change.
    pub game_version: Option<String>,
    /// Whether the source is a `.7z` or `.rar` archive not yet unpacked: a card
    /// the player installs (unpacks into the library) before playing it.
    pub is_installable: bool,
    /// Whether the player starred the game. The game does not know: the library sets it from the
    /// player's settings after a scan ([`crate::settings::PlayerSettings::favorites`]).
    pub is_favorite: bool,
    /// Whether the game was added by an import and has not been played since: the card shows a
    /// "New" dot. The library sets it from its state after a scan; a game found on disk is never
    /// new by itself.
    pub is_new: bool,
    /// When the game was last started, in seconds since the Unix epoch; `None` for a game never
    /// played here. Set by the library from its state after a scan.
    pub last_played: Option<u64>,
}

impl GameDescriptor {
    /// The game in the folder `path`, which holds it at the top or up to
    /// [`MAX_SEARCH_DEPTH`] folders down ([`locate_game_dir`]). `None` when it
    /// holds no WOLF game.
    pub fn from_dir(path: &Path) -> Option<Self> {
        let game = locate_game_dir(path)?;
        let game_dat = (game.kind == RootKind::Loose)
            .then(|| read_ignoring_case(&game.data_dir, GAME_DAT))
            .flatten();
        let title = game_dat.as_deref().and_then(game_dat_title);
        let archive_head = (game.kind == RootKind::Archive)
            .then(|| {
                [DATA_ARCHIVE, BASIC_DATA_ARCHIVE]
                    .into_iter()
                    .find_map(|name| {
                        read_head_ignoring_case(&game.data_dir, name, ARCHIVE_HEAD_LEN)
                    })
            })
            .flatten();
        let icon = game
            .game_dirs
            .iter()
            .find_map(|dir| dir_icon(dir.as_path()));
        let engine = detect_engine_version(game_dat.as_deref(), archive_head.as_deref());
        Some(Self::new(path, title, icon, false, engine))
    }

    /// The game in the `.zip` archive `path`: its central directory is read,
    /// then only the entries naming the game (`BasicData/Game.dat`,
    /// `icon.png`, `Game.exe`) are inflated. `None` when the archive holds no
    /// WOLF game or cannot be read.
    pub fn from_zip(path: &Path) -> Option<Self> {
        let mut file = std::fs::File::open(path).ok()?;
        let entries = read_zip_directory_from(&mut file).ok()?;
        let names: Vec<Option<String>> = entries
            .iter()
            .map(|entry| normalize_path(&entry.name))
            .collect();
        let root = find_data_root(names.iter().flatten().map(String::as_str));
        if root.kind == RootKind::Unknown {
            return None;
        }
        let layout = Layout::new(root);
        let mut read = |entry: Option<&ZipEntry>| read_zip_entry_from(&mut file, entry?).ok();

        let game_dat = names.iter().zip(&entries).find_map(|(name, entry)| {
            let Some(Role::Data(relative)) = layout.role(name.as_deref()?) else {
                return None;
            };
            relative.eq_ignore_ascii_case(GAME_DAT).then_some(entry)
        });
        let game_dat = read(game_dat);
        let title = game_dat.as_deref().and_then(game_dat_title);
        let engine = detect_engine_version(game_dat.as_deref(), None);
        // In each game folder the `icon.png`, else the loose `Game.ico`, else `Game.exe`.
        let icon = (0..layout.game_dirs.len()).find_map(|dir| {
            let named = |wanted: &str| {
                names.iter().zip(&entries).find_map(|(name, entry)| {
                    let name = name.as_deref()?;
                    (layout.game_dirs.get(dir).map(String::as_str) == Some(dir_of(name))
                        && file_name(name).eq_ignore_ascii_case(wanted))
                    .then_some(entry)
                })
            };
            read(named(ICON_PNG))
                .or_else(|| read(named(GAME_ICO)))
                .or_else(|| read(named(GAME_EXE)).and_then(|exe| extract_pe_icon(&exe)))
        });
        Some(Self::new(path, title, icon, true, engine))
    }

    fn new(
        source: &Path,
        title: Option<String>,
        icon: Option<Vec<u8>>,
        is_archive: bool,
        engine_version: String,
    ) -> Self {
        Self {
            engine_version,
            game_version: deduce_game_version(&source_stem(source, is_archive)),
            slug: Self::slug_for(source, is_archive, title.as_deref()),
            title: title.unwrap_or_else(|| humanize_slug(&source_stem(source, is_archive))),
            icon,
            source_path: source.to_path_buf(),
            is_archive,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    /// The card of the `.7z` or `.rar` file `path` that has not been unpacked: it
    /// cannot be read in place (its files share compressed streams), so it
    /// is titled by its name and offered for installing. `None` for any other
    /// file.
    pub fn from_unextracted_archive(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        let engine_version = match extension.as_str() {
            "7z" => "Archive (.7z)",
            "rar" => "Archive (.rar)",
            _ => return None,
        };
        if !path.is_file() {
            return None;
        }
        Some(Self {
            title: humanize_slug(&source_stem(path, true)),
            slug: Self::slug_for(path, true, None),
            icon: None,
            source_path: path.to_path_buf(),
            is_archive: true,
            engine_version: engine_version.to_owned(),
            game_version: deduce_game_version(&source_stem(path, true)),
            is_installable: true,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
    }

    /// The slug of the game at `source` (a `.zip` file when `is_archive`) with
    /// the given `title`, as [`GameDescriptor::slug`] names it.
    pub fn slug_for(source: &Path, is_archive: bool, title: Option<&str>) -> String {
        let stem = source_stem(source, is_archive);
        [Some(stem.as_str()), title]
            .into_iter()
            .flatten()
            .map(slugify)
            .find(|slug| !slug.is_empty())
            .unwrap_or_else(|| "game".to_owned())
    }
}

/// The name of `source` without a `.zip` extension.
fn source_stem(source: &Path, is_archive: bool) -> String {
    if is_archive {
        source.file_stem()
    } else {
        source.file_name()
    }
    .map(|name| name.to_string_lossy().into_owned())
    .unwrap_or_default()
}

/// Lower-case words that stay lower-case inside a humanized title.
const MINOR_WORDS: [&str; 12] = [
    "a", "an", "and", "at", "by", "for", "in", "of", "on", "or", "the", "to",
];

/// A readable title from a folder or file name such as
/// `brave-alchemist-colette-v1-05`: words split on `-`, `_`, `.` and spaces,
/// all-lower-case words capitalized (minor words after the first stay lower
/// case), and a version run (`v1-05`, `ver1-4-002`, `Ver.1.05`) written as
/// `(v1.05)`. Words with a capital, CJK text and names that already carry
/// brackets are kept as written. Build numbers (`002`) after the version's
/// first two parts are dropped.
pub fn humanize_slug(raw: &str) -> String {
    let raw = raw.trim();
    if raw.contains(['(', ')', '[', ']', '{', '}']) {
        return raw.to_owned();
    }
    let tokens: Vec<&str> = raw
        .split(|c: char| matches!(c, '-' | '_' | '.') || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return raw.to_owned();
    }
    let mut words: Vec<String> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        if let Some((version, used)) = version_run(&tokens[index..]) {
            words.push(format!("({version})"));
            index += used;
            continue;
        }
        let word = tokens[index];
        let minor = !words.is_empty() && MINOR_WORDS.contains(&word);
        words.push(if minor {
            word.to_owned()
        } else {
            capitalize(word)
        });
        index += 1;
    }
    words.join(" ")
}

/// The author's release named in a folder or archive `stem`, as `v1.05`; `None` when the name
/// carries none. A version run (`version_run`: `v1-05`, `Ver.1.05`) is taken first; a bare
/// dotted number between separators (`Game_1.01_JP`) is taken as well. A name that already
/// carries brackets is read the same way, its brackets ignored. The player's own version in the
/// details sheet replaces this one ([`crate::game_metadata::GameMetadata::apply`]).
pub fn deduce_game_version(stem: &str) -> Option<String> {
    let tokens: Vec<&str> = stem
        .split(|c: char| {
            matches!(c, '-' | '_' | '.' | '(' | ')' | '[' | ']' | '{' | '}') || c.is_whitespace()
        })
        .filter(|token| !token.is_empty())
        .collect();
    (0..tokens.len())
        .find_map(|index| version_run(&tokens[index..]).map(|(version, _)| version))
        .or_else(|| {
            stem.split(|c: char| {
                matches!(c, '-' | '_' | '(' | ')' | '[' | ']' | '{' | '}') || c.is_whitespace()
            })
            .find_map(bare_dotted_version)
        })
}

/// `1.01` or `2.3.4` as `v1.01`: two or three dotted numbers, the first of one or two digits (so
/// a date such as `2024.11` is not a release).
fn bare_dotted_version(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    let widths = [(1, 2), (1, 3), (1, 2)];
    let fits = (2..=3).contains(&parts.len())
        && parts.iter().zip(widths).all(|(part, (least, most))| {
            (least..=most).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit())
        });
    fits.then(|| format!("v{token}"))
}

/// Upper-cases the first letter of an all-lower-case `word`; any other word
/// is returned as written.
fn capitalize(word: &str) -> String {
    if word.chars().any(char::is_uppercase) {
        return word.to_owned();
    }
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The version at the start of `tokens` as `v1.05` and how many tokens it
/// spans: `v`, `ver` or `version` joined to a number (`v1`, `ver1`) or standing
/// before one (`ver`, `1`), then the number's further parts (`05`, `85t`, ...).
fn version_run(tokens: &[&str]) -> Option<(String, usize)> {
    let head = tokens[0].to_ascii_lowercase();
    let prefix = ["version", "ver", "v"]
        .into_iter()
        .find(|prefix| head.starts_with(prefix))?;
    let rest = &head[prefix.len()..];
    let (first, mut used) = if rest.is_empty() {
        (tokens.get(1)?.to_ascii_lowercase(), 2)
    } else {
        (rest.to_owned(), 1)
    };
    if !first.starts_with(|c: char| c.is_ascii_digit()) || !is_version_part(&first) {
        return None;
    }
    let mut parts = vec![first];
    while !parts.last().is_some_and(|part| has_suffix(part)) {
        let Some(next) = tokens.get(used).map(|token| token.to_ascii_lowercase()) else {
            break;
        };
        if !next.starts_with(|c: char| c.is_ascii_digit()) || !is_version_part(&next) {
            break;
        }
        parts.push(next);
        used += 1;
    }
    // Major and minor are always kept; later parts only while they read as a
    // patch number (`3`), not as a zero-padded or long build number (`002`).
    let keep = 2 + parts[2.min(parts.len())..]
        .iter()
        .take_while(|part| part.len() < 3 && !part.starts_with('0') && !has_suffix(part))
        .count();
    parts.truncate(keep.min(parts.len()));
    Some((format!("v{}", parts.join(".")), used))
}

/// A run of digits with an optional letters tail (`05`, `85t`).
fn is_version_part(part: &str) -> bool {
    let digits = part.chars().take_while(char::is_ascii_digit).count();
    part[digits..].chars().all(|c| c.is_ascii_alphabetic())
}

/// Whether a version part ends in letters (`85t`), which ends the version.
fn has_suffix(part: &str) -> bool {
    part.ends_with(|c: char| c.is_ascii_alphabetic())
}

const GAME_EXE: &str = "Game.exe";

/// The label of a game whose engine generation cannot be told.
const GENERIC_ENGINE: &str = "WOLF RPG";
/// How much of a `.wolf` archive tells its generation: a v8 header.
const ARCHIVE_HEAD_LEN: usize = 64;

/// The editor generation of a game as a label (`WOLF RPG v3.31`), from the
/// bytes of its `BasicData/Game.dat` when it has one loose, else from the
/// first bytes of its `Data.wolf` / `BasicData.wolf`. `WOLF RPG` when neither
/// says.
///
/// The length of the settings in `Game.dat` is what the generations differ by
/// ([`wolf_core::save::NATIVE_MAGICS`] lists them): the lengths of the v3 era
/// are decided first, so a Shift-JIS v3 game is not taken for a v2.2x one by
/// its encoding. Of the older files the footer byte (`0xC2` v2.0x, `0xC3`
/// v2.1x) and the length agree.
pub fn detect_engine_version(game_dat: Option<&[u8]>, archive_head: Option<&[u8]>) -> String {
    game_dat
        .and_then(game_dat_era)
        .or_else(|| archive_head.and_then(wolf_parsers::probe_archive_version_label))
        .unwrap_or(GENERIC_ENGINE)
        .to_owned()
}

fn game_dat_era(bytes: &[u8]) -> Option<&'static str> {
    let game = wolf_parsers::WolfGameDat::from_bytes(bytes).ok()?;
    let len = game.settings_bytes.len();
    Some(match len {
        0x2B.. => "WOLF RPG v3.70",
        0x29 => "WOLF RPG v3.50",
        0x23 => "WOLF RPG v3.31",
        0x20 | 0x26 => "WOLF RPG v3.00",
        _ if game.footer_byte == 0xC2 || len <= 0x14 => "WOLF RPG v2.00",
        _ if game.footer_byte == 0xC3 || len == 0x15 => "WOLF RPG v2.10",
        _ if !game.is_utf8 => "WOLF RPG v2.24",
        _ => "WOLF RPG v3.00",
    })
}

/// The title in the bytes of a `Game.dat`; `None` when they do not parse or
/// both title fields are empty.
fn game_dat_title(bytes: &[u8]) -> Option<String> {
    let game = wolf_parsers::WolfGameDat::from_bytes(bytes).ok()?;
    crate::assets::title_from_game_dat(&game)
}

/// `name` as a file-system-safe slug: lower-case ASCII letters and digits,
/// the runs between them (and anything else) one `-`; empty when `name` has
/// none.
pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(slug.trim_end_matches('-').len());
    slug
}

/// The deepest folder below the one searched that [`locate_game_dir`] looks in.
pub const MAX_SEARCH_DEPTH: usize = 8;

/// Where a game is on a disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskGame {
    /// The `Data` folder, or the folder holding `Data.wolf`; what the engine
    /// opens ([`crate::open_dir_files`]).
    pub data_dir: PathBuf,
    /// What the folder is.
    pub kind: RootKind,
    /// The folders the game keeps its own files in, as for a dropped one:
    /// beside the `Data` folder, then the `Data` folder.
    pub game_dirs: Vec<PathBuf>,
}

/// The game below the folder `root`, wherever the distribution put it
/// ([`find_data_root`] over the folders up to [`MAX_SEARCH_DEPTH`] levels
/// down: `root` itself, `root/Data`, `root/MyGame/Data`, a folder holding
/// `Data.wolf`). The search does not enter a game's own folders. `None` when
/// there is no game.
pub fn locate_game_dir(root: &Path) -> Option<DiskGame> {
    let mut found: Vec<String> = Vec::new();
    // Folders to look in: the path relative to `root` (empty or
    // `/`-terminated), the folder, and its depth.
    let mut pending = vec![(String::new(), root.to_path_buf(), 0)];
    while let Some((prefix, dir, depth)) = pending.pop() {
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(name),
                Ok(kind) if kind.is_file() => files.push(name),
                _ => {}
            }
        }
        let basic_data = folders
            .iter()
            .find(|name| name.eq_ignore_ascii_case("BasicData"))
            .and_then(|folder| {
                let inside = std::fs::read_dir(dir.join(folder)).ok()?;
                let game_dat = inside.flatten().find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case("Game.dat")
                })?;
                Some(format!(
                    "{prefix}{folder}/{}",
                    game_dat.file_name().to_string_lossy()
                ))
            });
        let archive = files
            .iter()
            .find(|name| {
                name.eq_ignore_ascii_case(DATA_ARCHIVE)
                    || name.eq_ignore_ascii_case(BASIC_DATA_ARCHIVE)
            })
            .map(|name| format!("{prefix}{name}"));
        let is_game = basic_data.is_some() || archive.is_some();
        found.extend(basic_data.into_iter().chain(archive));
        if !is_game && depth < MAX_SEARCH_DEPTH {
            folders.sort();
            for folder in folders.into_iter().rev().filter(|name| name != "__MACOSX") {
                pending.push((format!("{prefix}{folder}/"), dir.join(&folder), depth + 1));
            }
        }
    }
    let data_root = find_data_root(found.iter().map(String::as_str));
    if data_root.kind == RootKind::Unknown {
        return None;
    }
    let kind = data_root.kind;
    let layout = Layout::new(data_root);
    let data_dir = root.join(layout.prefix.trim_end_matches('/'));
    Some(DiskGame {
        data_dir,
        kind,
        game_dirs: layout
            .game_dirs
            .iter()
            .map(|dir| root.join(dir.trim_end_matches('/')))
            .collect(),
    })
}

/// Why the folder `root` holds no playable game, when it is the Pro
/// protection's own packaging ([`refusal_for_paths`]): only names are looked
/// at, to [`MAX_SEARCH_DEPTH`] levels and a bounded number of files.
pub fn disk_refusal(root: &Path) -> Option<Refusal> {
    const MAX_FILES: usize = 20_000;
    let mut found: Vec<String> = Vec::new();
    let mut pending = vec![(String::new(), root.to_path_buf(), 0)];
    while let Some((prefix, dir, depth)) = pending.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && depth < MAX_SEARCH_DEPTH => {
                    pending.push((format!("{prefix}{name}/"), entry.path(), depth + 1));
                }
                Ok(kind) if kind.is_file() => found.push(format!("{prefix}{name}")),
                _ => {}
            }
        }
        if found.len() > MAX_FILES {
            break;
        }
    }
    refusal_for_paths(&found)
}

/// The first `len` bytes (fewer for a shorter file) of the file `relative` in
/// `dir`, ignoring case.
fn read_head_ignoring_case(dir: &Path, relative: &str, len: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(crate::resolve_ignoring_case(dir, relative)?).ok()?;
    let mut head = Vec::with_capacity(len);
    file.take(len as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

/// The file `relative` in `dir`, ignoring case.
fn read_ignoring_case(dir: &Path, relative: &str) -> Option<Vec<u8>> {
    std::fs::read(crate::resolve_ignoring_case(dir, relative)?).ok()
}

/// The sidecar an import stores an icon taken from an executable in: the
/// `.ico` stream [`extract_pe_icon`] gives.
pub const ICON_ICO: &str = "icon.ico";

/// The icon file many games ship loose beside their `Game.exe`, instead of (or besides) the one
/// inside it.
pub const GAME_ICO: &str = "Game.ico";

/// The icon of the game folder `dir`: its `icon.png`, else the `Game.ico` beside its `Game.exe`,
/// else the `icon.ico` an import left there, else the one inside its `Game.exe`.
pub fn dir_icon(dir: &Path) -> Option<Vec<u8>> {
    read_ignoring_case(dir, ICON_PNG)
        .or_else(|| read_ignoring_case(dir, GAME_ICO))
        .or_else(|| read_ignoring_case(dir, ICON_ICO))
        .or_else(|| extract_pe_icon(&read_ignoring_case(dir, GAME_EXE)?))
}

/// What tells one build of a game from another, read cheaply: the same game packed twice, or
/// renamed, has the same fingerprint, and a newer version of it the same title with another one.
/// See [`probe_game_identity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFingerprint {
    /// The slug of the title in `BasicData/Game.dat`; empty when the game has no readable title,
    /// or one with no Latin letters or digits (it then names no game in particular).
    pub title_slug: String,
    /// The title in `BasicData/Game.dat`, for the question the player is asked; empty when there
    /// is none.
    pub raw_title: String,
    /// A 64-bit FNV-1a hash over the bytes of `Game.dat` and the sizes of the core data files
    /// (`MapTree.dat`, `CommonEvent.dat`, `DataBase.dat`), or over the head and the size of a
    /// `Data.wolf`.
    pub content_hash: u64,
    /// The size of `Game.dat` and `DataBase.dat` (or of the `Data.wolf`) together, a quick check
    /// that two builds are the same.
    pub core_bytes: u64,
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// `bytes` folded into the FNV-1a hash `hash` (start from [`FNV_OFFSET`]).
fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

const MAP_TREE_DAT: &str = "BasicData/MapTree.dat";
const COMMON_EVENT_DAT: &str = "BasicData/CommonEvent.dat";
const DATABASE_DAT: &str = "BasicData/DataBase.dat";

/// How many bytes of a `Data.wolf` the fingerprint reads.
const ARCHIVE_PROBE_LEN: usize = 4096;
/// The most bytes of a `Game.dat` that are read (a real one is a few kilobytes).
const GAME_DAT_PROBE_LEN: usize = 1 << 20;

/// The files of a game's core a fingerprint is made of, as far as they were found. It reads
/// no file itself, so the browser can fill it from a dropped list.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoreFiles<'a> {
    /// The bytes of `BasicData/Game.dat`.
    pub game_dat: Option<&'a [u8]>,
    /// The size of `BasicData/MapTree.dat`.
    pub map_tree_len: Option<u64>,
    /// The size of `BasicData/CommonEvent.dat`.
    pub common_event_len: Option<u64>,
    /// The size of `BasicData/DataBase.dat`.
    pub database_len: Option<u64>,
    /// The first bytes of a `Data.wolf` (or `BasicData.wolf`).
    pub archive_head: Option<&'a [u8]>,
    /// The size of that archive.
    pub archive_len: Option<u64>,
}

/// The fingerprint of `core`; `None` when it holds neither a `Game.dat` nor an archive.
pub fn fingerprint_from_bytes(core: &CoreFiles<'_>) -> Option<GameFingerprint> {
    if core.game_dat.is_none() && core.archive_head.is_none() {
        return None;
    }
    let raw_title = core.game_dat.and_then(game_dat_title).unwrap_or_default();
    let title_slug = Some(slugify(&raw_title))
        .filter(|slug| slug != "game")
        .unwrap_or_default();
    let mut hash = FNV_OFFSET;
    let mut core_bytes = 0u64;
    if let Some(game_dat) = core.game_dat {
        hash = fnv1a(hash, b"Game.dat");
        hash = fnv1a(hash, game_dat);
        core_bytes = core_bytes.saturating_add(game_dat.len() as u64);
    }
    for (tag, len) in [
        (b"MapTree".as_slice(), core.map_tree_len),
        (b"CommonEvent".as_slice(), core.common_event_len),
        (b"DataBase".as_slice(), core.database_len),
    ] {
        if let Some(len) = len {
            hash = fnv1a(hash, tag);
            hash = fnv1a(hash, &len.to_le_bytes());
        }
    }
    core_bytes = core_bytes.saturating_add(core.database_len.unwrap_or(0));
    if let Some(head) = core.archive_head {
        let len = core.archive_len.unwrap_or(head.len() as u64);
        hash = fnv1a(hash, b"Data.wolf");
        hash = fnv1a(hash, head);
        hash = fnv1a(hash, &len.to_le_bytes());
        core_bytes = core_bytes.saturating_add(len);
    }
    Some(GameFingerprint {
        title_slug,
        raw_title,
        content_hash: hash,
        core_bytes,
    })
}

/// Reads at most `limit` bytes of entry `index` of `source`.
fn read_head(source: &dyn GameSource, index: usize, limit: usize) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    source
        .open(index)
        .ok()?
        .take(limit as u64)
        .read_to_end(&mut head)
        .ok()?;
    Some(head)
}

/// The fingerprint of the game in `source` (a picked folder, a `.zip`, `.7z` or `.rar`), read
/// without unpacking it: only `BasicData/Game.dat` (a few kilobytes) and the head of a
/// `Data.wolf` are opened, the sizes of the other core files come from the listing. `None` when
/// the source holds no game or cannot be read.
pub fn probe_game_identity(source: &dyn GameSource) -> Option<GameFingerprint> {
    let entries = source.list().ok()?;
    let names: Vec<Option<String>> = entries
        .iter()
        .map(|entry| normalize_path(&entry.path))
        .collect();
    let root = find_data_root(names.iter().flatten().map(String::as_str));
    if root.kind == RootKind::Unknown {
        return None;
    }
    let layout = Layout::new(root);
    let (mut game_dat, mut archive) = (None, None);
    let (mut map_tree, mut common_event, mut database) = (None, None, None);
    for (index, name) in names.iter().enumerate() {
        let Some(Role::Data(relative)) = name.as_deref().and_then(|name| layout.role(name)) else {
            continue;
        };
        let size = entries[index].size;
        let is = |wanted: &str| relative.eq_ignore_ascii_case(wanted);
        if is(GAME_DAT) {
            game_dat = Some(index);
        } else if is(MAP_TREE_DAT) {
            map_tree = Some(size);
        } else if is(COMMON_EVENT_DAT) {
            common_event = Some(size);
        } else if is(DATABASE_DAT) {
            database = Some(size);
        } else if archive.is_none() && (is(DATA_ARCHIVE) || is(BASIC_DATA_ARCHIVE)) {
            archive = Some(index);
        }
    }
    let game_dat = game_dat.and_then(|index| read_head(source, index, GAME_DAT_PROBE_LEN));
    let archive_head = archive.and_then(|index| read_head(source, index, ARCHIVE_PROBE_LEN));
    fingerprint_from_bytes(&CoreFiles {
        game_dat: game_dat.as_deref(),
        map_tree_len: map_tree,
        common_event_len: common_event,
        database_len: database,
        archive_head: archive_head.as_deref(),
        archive_len: archive.map(|index| entries[index].size),
    })
}

/// The size of the file `relative` in `dir`, ignoring case.
fn len_ignoring_case(dir: &Path, relative: &str) -> Option<u64> {
    std::fs::metadata(crate::resolve_ignoring_case(dir, relative)?)
        .ok()
        .map(|meta| meta.len())
}

/// The fingerprint of the game in the folder `root` (as [`locate_game_dir`] finds it), read as
/// [`probe_game_identity`] reads a source. `None` when `root` holds no game.
pub fn probe_disk_identity(root: &Path) -> Option<GameFingerprint> {
    let game = locate_game_dir(root)?;
    let dir = &game.data_dir;
    let game_dat = (game.kind == RootKind::Loose)
        .then(|| read_head_ignoring_case(dir, GAME_DAT, GAME_DAT_PROBE_LEN))
        .flatten();
    let archive = (game.kind == RootKind::Archive)
        .then(|| {
            [DATA_ARCHIVE, BASIC_DATA_ARCHIVE]
                .into_iter()
                .find_map(|name| {
                    Some((
                        read_head_ignoring_case(dir, name, ARCHIVE_PROBE_LEN)?,
                        len_ignoring_case(dir, name)?,
                    ))
                })
        })
        .flatten();
    fingerprint_from_bytes(&CoreFiles {
        game_dat: game_dat.as_deref(),
        map_tree_len: len_ignoring_case(dir, MAP_TREE_DAT),
        common_event_len: len_ignoring_case(dir, COMMON_EVENT_DAT),
        database_len: len_ignoring_case(dir, DATABASE_DAT),
        archive_head: archive.as_ref().map(|(head, _)| head.as_slice()),
        archive_len: archive.as_ref().map(|(_, len)| *len),
    })
}

/// The fingerprint of the game in the `.zip` file `path`, read from its central directory and
/// its `Game.dat` alone. `None` when the file holds no game or cannot be read.
pub fn probe_zip_identity(path: &Path) -> Option<GameFingerprint> {
    let source = crate::zip_source::ZipSource::from_file(std::fs::File::open(path).ok()?).ok()?;
    probe_game_identity(&source)
}

/// Builds ZIP archives for the tests here and the front ends'.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::{CENTRAL_SIGNATURE, EOCD_SIGNATURE, FLAG_ENCRYPTED, LOCAL_SIGNATURE};

    /// One entry of an archive to build; the defaults are a well-formed one.
    pub struct ZipFile<'a> {
        name: &'a [u8],
        content: &'a [u8],
        deflated: bool,
        flags: u16,
        crc: Option<u32>,
        method: Option<u16>,
    }

    impl<'a> ZipFile<'a> {
        /// An entry named `name` (raw bytes, as the archive holds them) of
        /// `content`, deflated or stored. A name ending in `/` is a folder.
        pub fn new(name: &'a [u8], content: &'a [u8], deflated: bool) -> Self {
            Self {
                name,
                content,
                deflated,
                flags: 0,
                crc: None,
                method: None,
            }
        }

        /// Marks the entry as encrypted (its data is not).
        #[must_use]
        pub fn encrypted(mut self) -> Self {
            self.flags |= FLAG_ENCRYPTED;
            self
        }

        /// Records `crc` in place of the content's.
        #[must_use]
        pub fn with_crc(mut self, crc: u32) -> Self {
            self.crc = Some(crc);
            self
        }

        /// Records the compression method `method` in place of the true one.
        #[must_use]
        pub fn with_method(mut self, method: u16) -> Self {
            self.method = Some(method);
            self
        }
    }

    /// The CRC-32 of `bytes`, bit by bit: slow, and a check of the table-driven one in use.
    pub fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    /// A ZIP archive of `(name bytes, content, deflated)` entries.
    pub fn zip(entries: &[(&[u8], &[u8], bool)]) -> Vec<u8> {
        let files: Vec<ZipFile> = entries
            .iter()
            .map(|(name, content, deflated)| ZipFile::new(name, content, *deflated))
            .collect();
        zip_files(&files)
    }

    /// A ZIP archive of `entries`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn zip_files(entries: &[ZipFile]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for entry in entries {
            let (name, content) = (entry.name, entry.content);
            let packed = if entry.deflated {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            let method = entry.method.unwrap_or(if entry.deflated { 8 } else { 0 });
            let crc = entry.crc.unwrap_or_else(|| crc32(content));
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
            out.extend_from_slice(&[20, 0]);
            out.extend_from_slice(&entry.flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name);
            out.extend_from_slice(&packed);

            central.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0]);
            central.extend_from_slice(&entry.flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let directory = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&directory.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }
}

#[cfg(test)]
mod tests;
