// crates/wolf-host/src/sideload.rs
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
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
use crate::game_source::GameSource;
#[cfg(feature = "archive-rar")]
use crate::rar_source::RarSource;
use crate::refusal::{Refusal, renamed_data_beside_gamepro};
#[cfg(feature = "archive-7z")]
use crate::sevenz_source::SevenZSource;
use wolf_parsers::extract_pe_icon;

/// A dropped game that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideloadError(String);

impl SideloadError {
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
/// candidates the one beside a `Game.exe` wins (see [`rank`]), then the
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
/// folder or `Data.wolf`, is the Pro protection's own packaging.
pub fn refusal_for_paths(paths: &[String]) -> Option<Refusal> {
    let normalized: Vec<String> = paths
        .iter()
        .filter_map(|path| normalize_path(path))
        .collect();
    renamed_data_beside_gamepro(normalized.iter().map(String::as_str)).then_some(Refusal::Protected)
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
    if renamed_data_beside_gamepro(entries.iter().map(|entry| entry.path.as_str())) {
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
                    png_icons.push((dir, read(item)?));
                }
            }
            Some(Role::IconIco(dir)) => {
                if let Some(item) = entry.item.take() {
                    ico_icons.push((dir, file_name(&entry.path).to_owned(), read(item)?));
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
    Zip,
    SevenZ,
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
/// carries none. A version run ([`version_run`]: `v1-05`, `Ver.1.05`) is taken first; a bare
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
mod tests {
    use super::test_support::zip;
    use super::*;
    use crate::files::GameFiles;
    use pretty_assertions::assert_eq;

    fn deflated<'a>(files: &[(&'a str, &'a [u8])]) -> Vec<u8> {
        let entries: Vec<(&[u8], &[u8], bool)> = files
            .iter()
            .map(|(name, content)| (name.as_bytes(), *content, true))
            .collect();
        zip(&entries)
    }

    fn root_of(paths: &[&str]) -> DataRoot {
        find_data_root(paths.iter().copied())
    }

    fn files_of(sideloaded: &Sideloaded) -> Vec<String> {
        let mut names = sideloaded.files.list("");
        names.sort();
        names
    }

    #[test]
    fn the_five_topologies_find_their_data_root() {
        let cases = [
            (
                vec!["MyGame/Game.exe", "MyGame/Data/BasicData/Game.dat"],
                "MyGame/Data/",
                RootKind::Loose,
            ),
            (
                vec!["Data/BasicData/Game.dat", "Data/MapData/a.mps"],
                "Data/",
                RootKind::Loose,
            ),
            (
                vec!["BasicData/Game.dat", "MapData/a.mps"],
                "",
                RootKind::Loose,
            ),
            (
                vec!["MyGame/Game.exe", "MyGame/Data.wolf"],
                "MyGame/",
                RootKind::Archive,
            ),
            (
                vec!["Release_v1.0/Game/Data/BasicData/Game.dat"],
                "Release_v1.0/Game/Data/",
                RootKind::Loose,
            ),
        ];
        for (paths, prefix, kind) in cases {
            assert_eq!(
                root_of(&paths),
                DataRoot {
                    prefix: prefix.to_owned(),
                    kind
                },
                "{paths:?}"
            );
        }
    }

    #[test]
    fn root_discovery_ignores_case_and_partial_names() {
        assert_eq!(root_of(&["g/DATA/basicdata/GAME.DAT"]).prefix, "g/DATA/");
        assert_eq!(root_of(&["g/data.WOLF"]).prefix, "g/");
        // `MyBasicData/Game.dat` and `NotData.wolf` are other names.
        assert_eq!(root_of(&["a/MyBasicData/Game.dat"]).kind, RootKind::Unknown);
        assert_eq!(root_of(&["a/NotData.wolf"]).kind, RootKind::Unknown);
        assert_eq!(root_of(&[]).prefix, "");
    }

    #[test]
    fn the_shallowest_game_dat_and_loose_data_over_an_archive_win() {
        let paths = [
            "G/Data/AutoBackup1/BasicData/Game.dat",
            "G/Data/BasicData/Game.dat",
            "G/Data.wolf",
        ];
        assert_eq!(root_of(&paths).prefix, "G/Data/");
        assert_eq!(root_of(&paths).kind, RootKind::Loose);
        // Equal depth: the folder named Data, else the first in sorted order.
        assert_eq!(
            root_of(&["b/BasicData/Game.dat", "a/BasicData/Game.dat"]).prefix,
            "a/"
        );
        assert_eq!(
            root_of(&[
                "Editor/Data-empty/BasicData/Game.dat",
                "Editor/Data/BasicData/Game.dat",
            ])
            .prefix,
            "Editor/Data/"
        );
    }

    #[test]
    fn wrapper_folders_of_any_depth_are_stripped() {
        let cases = [
            ("A/B/Data/BasicData/Game.dat", "A/B/Data/", RootKind::Loose),
            (
                "A/B/C/Data/BasicData/Game.dat",
                "A/B/C/Data/",
                RootKind::Loose,
            ),
            ("A/B/Game/Data.wolf", "A/B/Game/", RootKind::Archive),
            (
                "Release/Bundle/MyGame/Data.wolf",
                "Release/Bundle/MyGame/",
                RootKind::Archive,
            ),
            (
                "mygame/DATA/basicdata/game.dat",
                "mygame/DATA/",
                RootKind::Loose,
            ),
            (
                "1/2/3/4/5/6/7/8/Data/BasicData/Game.dat",
                "1/2/3/4/5/6/7/8/Data/",
                RootKind::Loose,
            ),
        ];
        for (marker, prefix, kind) in cases {
            // Beside other files of the game, as in a real archive.
            let beside = format!("{}Game.exe", parent_dir(prefix));
            let paths = [beside.as_str(), marker, "Z/readme.txt"];
            assert_eq!(
                root_of(&paths),
                DataRoot {
                    prefix: prefix.to_owned(),
                    kind
                },
                "{marker}"
            );
        }
    }

    #[test]
    fn the_folder_beside_game_exe_wins_over_a_shallower_stray_copy() {
        // A stray copy one folder down is shallower than the game's own
        // `Data`, but the game is the one `Game.exe` sits beside.
        assert_eq!(
            root_of(&[
                "Backup/BasicData/Game.dat",
                "Game/Game.exe",
                "Game/Data/BasicData/Game.dat",
            ])
            .prefix,
            "Game/Data/"
        );
        assert_eq!(
            root_of(&["Other/Data.wolf", "A/B/Game/game.EXE", "A/B/Game/Data.wolf"]).prefix,
            "A/B/Game/"
        );
        // An executable inside the data folder's own parent or the root.
        assert_eq!(
            root_of(&["x/BasicData/Game.dat", "Game.exe", "BasicData/Game.dat"]).prefix,
            ""
        );
        // Without an executable the shallowest still wins, an editor's
        // `AutoBackup` copy being deeper.
        assert_eq!(
            root_of(&[
                "G/Data/AutoBackup1/BasicData/Game.dat",
                "G/Data/BasicData/Game.dat",
            ])
            .prefix,
            "G/Data/"
        );
        // With one, an `Editor.exe` is not a `Game.exe`.
        assert_eq!(
            root_of(&[
                "b/Editor.exe",
                "b/BasicData/Game.dat",
                "a/BasicData/Game.dat"
            ])
            .prefix,
            "a/"
        );
    }

    #[test]
    fn a_game_zipped_under_wrapper_folders_loads() {
        for (marker, layout) in [
            ("A/B/Data/BasicData/Game.dat", "A/B/Data/"),
            ("A/B/C/Game/Data/BasicData/Game.dat", "A/B/C/Game/Data/"),
        ] {
            let map = format!("{layout}MapData/Map001.mps");
            let bytes = deflated(&[("A/readme.txt", b"hi"), (marker, &[1, 2, 3]), (&map, &[4])]);
            let loaded = load_zip(&bytes).unwrap();
            assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![1, 2, 3]));
            assert_eq!(loaded.files.read("MapData/Map001.mps"), Some(vec![4]));
            assert_eq!(
                files_of(&loaded),
                ["BasicData", "MapData"].map(String::from)
            );
        }
        let bytes = deflated(&[
            ("Release/Bundle/MyGame/Game.exe", b"MZ"),
            ("Release/Bundle/MyGame/Data.wolf", b"wolf"),
            ("Release/Bundle/MyGame/SE.wolf", b"se"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["Data.wolf", "SE.wolf"].map(String::from)
        );
    }

    #[test]
    fn paths_normalize_and_non_data_entries_are_skipped() {
        assert_eq!(normalize_path(r"a\b/c.png").as_deref(), Some("a/b/c.png"));
        assert_eq!(normalize_path("./a.png").as_deref(), Some("a.png"));
        assert_eq!(normalize_path("/a.png").as_deref(), Some("a.png"));
        for skipped in [
            "",
            "dir/",
            "../a.png",
            "a/../b.png",
            "__MACOSX/a/._b.png",
            r"..\a.png",
            "a//b.png",
            "a/./b.png",
            "/./a.png",
            "C:/a.png",
            r"C:\a.png",
            "Data/C:a.png",
            "a.png:stream",
            "a\0.png",
        ] {
            assert_eq!(normalize_path(skipped), None, "{skipped:?}");
        }
    }

    #[test]
    fn a_nested_archive_is_stripped_to_its_data_folder() {
        let bytes = deflated(&[
            ("Release/readme.txt", b"hi"),
            ("Release/Game/Game.exe", b"MZ junk"),
            ("Release/Game/Data/BasicData/Game.dat", &[1, 2, 3]),
            ("Release/Game/Data/MapData/Map001.mps", &[4]),
            ("Release/Game/Data/Fonts.ttf", b"in-data"),
            ("Release/Game/Beside.TTF", b"beside"),
            ("Release/Game/notes.txt", b"not data"),
            ("Release/Other.otf", b"elsewhere"),
            ("Release/Game/Data/", b""),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "Fonts.ttf", "MapData"].map(String::from)
        );
        assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![1, 2, 3]));
        assert_eq!(loaded.files.read("MapData/Map001.mps"), Some(vec![4]));
        // Only the font beside the Data folder is collected; the one in it is
        // already a file of the folder.
        assert_eq!(loaded.fonts, vec![b"beside".to_vec()]);
        assert_eq!(loaded.icon, None);
    }

    #[test]
    fn stored_and_deflated_entries_read_alike() {
        let content: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        let bytes = zip(&[
            (b"BasicData/Game.dat", &content, true),
            (b"MapData/stored.mps", &content, false),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            loaded.files.read("BasicData/Game.dat"),
            Some(content.clone())
        );
        assert_eq!(loaded.files.read("MapData/stored.mps"), Some(content));
        assert_eq!(loaded.files.len(), 2);
    }

    #[test]
    fn archive_roots_keep_the_wolf_files_for_mounting() {
        let bytes = deflated(&[
            ("Game/Game.exe", b"MZ"),
            ("Game/Data.wolf", b"wolf"),
            ("Game/SE.wolf", b"se"),
            ("Game/Extra/other.bin", b"x"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["Data.wolf", "Extra", "SE.wolf"].map(String::from)
        );
    }

    #[test]
    fn a_container_with_no_game_is_taken_whole() {
        let loaded = load_zip(&deflated(&[("a.txt", b"1"), ("dir/b.txt", b"2")])).unwrap();
        assert_eq!(files_of(&loaded), ["a.txt", "dir"].map(String::from));
    }

    #[test]
    fn shift_jis_and_utf8_names_decode() {
        // 画像/a.png in Shift-JIS without the UTF-8 flag, and in UTF-8.
        let sjis = encoding_rs::SHIFT_JIS
            .encode("BasicData/Game.dat")
            .0
            .into_owned();
        let (picture, _, _) = encoding_rs::SHIFT_JIS.encode("Graphic/画像.png");
        let bytes = zip(&[
            (&sjis, b"dat", true),
            (&picture, b"sjis", true),
            ("Graphic/絵.png".as_bytes(), b"utf8", true),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(
            loaded.files.read("Graphic/画像.png"),
            Some(b"sjis".to_vec())
        );
        assert_eq!(loaded.files.read("Graphic/絵.png"), Some(b"utf8".to_vec()));
    }

    #[test]
    fn icon_png_beside_the_data_folder_beats_the_executable() {
        let bytes = deflated(&[
            ("G/Game.exe", b"MZ not a real image"),
            ("G/icon.png", b"\x89PNG icon"),
            ("G/Data/BasicData/Game.dat", b"dat"),
            ("G/Data/icon.png", b"\x89PNG inner"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(loaded.icon, Some(b"\x89PNG icon".to_vec()));
        // The Data folder's own icon.png stays a file of the folder.
        assert_eq!(
            loaded.files.read("icon.png"),
            Some(b"\x89PNG inner".to_vec())
        );
        // Without the outer one the inner is the game's.
        let bytes = deflated(&[
            ("G/Data/BasicData/Game.dat", b"dat"),
            ("G/Data/icon.png", b"\x89PNG inner"),
        ]);
        assert_eq!(
            load_zip(&bytes).unwrap().icon,
            Some(b"\x89PNG inner".to_vec())
        );
    }

    /// The icons of the plan, as the paths of the listing, best first.
    fn plan_icons(listing: &[String]) -> Vec<(&str, bool)> {
        import_plan(listing)
            .unwrap()
            .icons
            .iter()
            .map(|icon| (listing[icon.index].as_str(), icon.executable))
            .collect()
    }

    #[test]
    fn a_loose_game_ico_beats_the_executable_in_the_plan_and_icon_png_beats_both() {
        // An unpacked `Data` folder: the icon files lie beside it.
        let listing = paths(&["G/Game.exe", "G/game.ICO", "G/Data/BasicData/Game.dat"]);
        assert_eq!(
            plan_icons(&listing),
            [("G/game.ICO", false), ("G/Game.exe", true)]
        );
        // The `Game.ico` is not a game file to copy.
        assert!(
            import_plan(&listing)
                .unwrap()
                .copies
                .iter()
                .all(|(_, to)| !to.to_ascii_lowercase().ends_with(".ico"))
        );
        let listing = paths(&[
            "G/Game.exe",
            "G/Game.ico",
            "G/icon.png",
            "G/Data/BasicData/Game.dat",
        ]);
        assert_eq!(
            plan_icons(&listing),
            [
                ("G/icon.png", false),
                ("G/Game.ico", false),
                ("G/Game.exe", true)
            ]
        );
    }

    #[test]
    fn a_game_ico_beside_a_data_wolf_is_found_though_it_is_not_copied() {
        // The shape of an archive: `Game.exe`, `Game.ico` and `Data.wolf` in one folder.
        let listing = paths(&["G/Game.exe", "G/Game.ico", "G/Data.wolf"]);
        assert_eq!(
            plan_icons(&listing),
            [("G/Game.ico", false), ("G/Game.exe", true)]
        );
        assert_eq!(destinations(&listing), ["Data.wolf"]);
        // `Game.ico` before `icon.ico`.
        let listing = paths(&["G/icon.ico", "G/Game.ico", "G/Data.wolf"]);
        assert_eq!(
            plan_icons(&listing),
            [("G/Game.ico", false), ("G/icon.ico", false)]
        );
    }

    #[test]
    fn ingest_prefers_a_loose_game_ico_to_the_executable_icon() {
        let ico = b"\x00\x00\x01\x00 the authors icon".to_vec();
        for files in [
            // Beside an unpacked `Data` folder, and beside a `Data.wolf`.
            [
                ("G/Game.exe", &b"MZ not a real image"[..]),
                ("G/Game.ico", &ico[..]),
                ("G/Data/BasicData/Game.dat", &b"dat"[..]),
            ],
            [
                ("G/Game.exe", &b"MZ not a real image"[..]),
                ("G/Game.ico", &ico[..]),
                ("G/Data.wolf", &b"archive"[..]),
            ],
        ] {
            let loaded = ingest(
                files
                    .iter()
                    .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec())),
                Ok,
            )
            .unwrap();
            assert_eq!(loaded.icon, Some(ico.clone()));
        }
    }

    #[test]
    fn executables_are_never_data_files() {
        let bytes = deflated(&[
            ("Data/BasicData/Game.dat", b"dat"),
            ("Data/Tool.exe", b"MZ"),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(files_of(&loaded), ["BasicData"].map(String::from));
    }

    /// The Sample Game's `Game.exe` holds an icon (`.targets`, not checked in).
    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn the_icon_of_a_real_game_exe_is_harvested() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game");
        let (Ok(exe), Ok(dat)) = (
            std::fs::read(root.join("Game.exe")),
            std::fs::read(root.join("Data/BasicData/Game.dat")),
        ) else {
            eprintln!("skipped: {} not found", root.display());
            return;
        };
        let bytes = zip(&[
            (b"Sample/Game.exe", &exe, true),
            (b"Sample/Data/BasicData/Game.dat", &dat, true),
        ]);
        let loaded = load_zip(&bytes).unwrap();
        let ico = loaded.icon.expect("an icon");
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
        let files = crate::open_memory_files(loaded.files);
        assert_eq!(files.read("BasicData/Game.dat"), Some(dat));
        assert!(crate::game_title(files.as_ref()).is_some());
    }

    /// The same small game packed as every archive format the sideloader reads.
    fn packed_games() -> Vec<(&'static str, Vec<u8>)> {
        use crate::archive_fixtures::{rar, sevenz};
        let files = [
            ("A/readme.txt", vec![9; 40]),
            ("A/Data/BasicData/Game.dat", vec![1, 2, 3]),
            ("A/Data/MapData/Map001.mps", vec![4]),
            (
                "A/Data/CommonEvent.dat",
                crate::archive_fixtures::patterned(1, 9000),
            ),
        ];
        vec![
            ("7z solid", sevenz(&files, true)),
            ("7z", sevenz(&files, false)),
            ("rar5 solid", rar(&files, rars::ArchiveVersion::Rar50, true)),
            ("rar5", rar(&files, rars::ArchiveVersion::Rar50, false)),
            ("rar4 solid", rar(&files, rars::ArchiveVersion::Rar29, true)),
        ]
    }

    #[test]
    fn a_game_in_a_7z_or_rar_archive_loads_like_a_zipped_one() {
        for (kind, bytes) in packed_games() {
            let loaded = if kind.starts_with("7z") {
                load_7z(bytes.clone())
            } else {
                load_rar(bytes.clone())
            }
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
            assert_eq!(
                loaded.files.read("BasicData/Game.dat"),
                Some(vec![1, 2, 3]),
                "{kind}"
            );
            assert_eq!(
                loaded.files.read("MapData/Map001.mps"),
                Some(vec![4]),
                "{kind}"
            );
            assert_eq!(
                loaded.files.read("CommonEvent.dat"),
                Some(crate::archive_fixtures::patterned(1, 9000)),
                "{kind}"
            );
            assert_eq!(
                files_of(&loaded),
                ["BasicData", "CommonEvent.dat", "MapData"].map(String::from),
                "{kind}"
            );
            // The format is told from the bytes, not from a name.
            let sniffed = load_archive(&bytes).unwrap();
            assert_eq!(files_of(&sniffed), files_of(&loaded), "{kind}");
        }
    }

    #[test]
    fn load_archive_tells_the_formats_apart_by_their_signatures() {
        let zipped = deflated(&[("BasicData/Game.dat", &[7])]);
        let loaded = load_archive(&zipped).unwrap();
        assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![7]));
        assert!(load_archive(&[]).is_err());
        assert!(load_archive(b"not an archive at all").is_err());
    }

    #[test]
    fn a_cut_7z_or_rar_is_an_error_not_a_panic() {
        for (kind, bytes) in packed_games() {
            for len in (0..bytes.len()).step_by(37).chain([bytes.len() - 1]) {
                let loaded = load_archive(&bytes[..len]);
                assert!(loaded.is_err(), "{kind} cut at {len}");
            }
        }
    }

    #[test]
    fn broken_archives_are_errors_not_panics() {
        assert!(load_zip(b"").is_err());
        assert!(load_zip(b"not a zip at all").is_err());
        let bytes = deflated(&[
            ("BasicData/Game.dat", b"0123456789".repeat(50).as_slice()),
            ("MapData/a.mps", b"abc"),
        ]);
        assert!(load_zip(&bytes).is_ok());
        for len in 0..bytes.len() {
            assert!(load_zip(&bytes[..len]).is_err(), "cut at {len}");
        }
        // A directory pointing outside the file.
        let mut wild = bytes.clone();
        let eocd = wild.len() - EOCD_LEN;
        wild[eocd + 16..eocd + 20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(load_zip(&wild).is_err());
    }

    #[test]
    fn unsupported_entries_are_named_in_the_error() {
        let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
        // Encrypted: bit 0 of the central directory's flags.
        let central = bytes
            .windows(4)
            .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
            .unwrap();
        bytes[central + 8] |= 1;
        let error = load_zip(&bytes).unwrap_err();
        assert!(
            error.to_string().starts_with("BasicData/Game.dat:"),
            "{error}"
        );
        // An unknown method (bzip2).
        let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
        bytes[central + 10] = 12;
        assert!(load_zip(&bytes).unwrap_err().to_string().contains("method"));
    }

    #[test]
    fn a_size_that_lies_is_an_error() {
        let mut bytes = deflated(&[("BasicData/Game.dat", b"0123456789".repeat(10).as_slice())]);
        let central = bytes
            .windows(4)
            .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
            .unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&5u32.to_le_bytes());
        assert!(load_zip(&bytes).is_err());
    }

    #[test]
    fn a_renamed_data_file_beside_gamepro_is_refused_without_reading_anything() {
        let items = |names: &[&str]| -> Vec<(String, ())> {
            names.iter().map(|name| ((*name).to_owned(), ())).collect()
        };
        let read = |()| -> Result<Vec<u8>, SideloadError> { panic!("nothing is read") };
        let error = ingest(items(&["Game/GamePro.exe", "Game/Data.assets"]), read).unwrap_err();
        assert_eq!(error.to_string(), Refusal::Protected.to_string());

        let names = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            refusal_for_paths(&names(&["G\\GamePro.exe", "G\\Data.bin"])),
            Some(Refusal::Protected)
        );
        assert_eq!(
            refusal_for_paths(&names(&["G/GamePro.exe", "G/Data.bin", "G/Data.wolf"])),
            None
        );
        assert_eq!(
            refusal_for_paths(&names(&["G/Game.exe", "G/Data.bin"])),
            None
        );
    }

    #[test]
    fn a_folder_of_a_renamed_protected_archive_is_refused_by_its_names() {
        let root = std::env::temp_dir().join(format!("easywolf-pro-{}", std::process::id()));
        let game = root.join("MyGame");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("GamePro.exe"), b"MZ").unwrap();
        std::fs::write(game.join("Data.assets"), b"opaque").unwrap();
        assert_eq!(disk_refusal(&root), Some(Refusal::Protected));
        assert!(locate_game_dir(&root).is_none());

        std::fs::write(game.join("Data.wolf"), b"x").unwrap();
        assert_eq!(disk_refusal(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_what_the_game_uses_of_a_folder_is_needed() {
        let paths: Vec<String> = [
            "Dist/Editor.exe",                   // 0: not the game's
            "Dist/Game/Game.exe",                // 1: may hold the icon
            "Dist/Game/Other.exe",               // 2: may hold it too
            "Dist/Game/Font.ttf",                // 3: beside the Data folder
            "Dist/Game/Extras/big.bin",          // 4: not data
            "Dist/Game/Data/BasicData/Game.dat", // 5
            "Dist/Game/Data/Extra/tool.exe",     // 6: an executable below
            "Dist/Game/Data/MapData/a.mps",      // 7
            "Dist/Game/icon.png",                // 8
            "__MACOSX/x",                        // 9
            "Dist/Game/Data/",                   // 10: a folder
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(needed_entries(&paths), vec![1, 2, 3, 5, 7, 8]);
        // Without a game nothing is worth reading.
        let none: Vec<String> = ["a/b.txt", "a/Game.exe"].map(String::from).to_vec();
        assert_eq!(needed_entries(&none), Vec::<usize>::new());
        assert_eq!(needed_entries(&[]), Vec::<usize>::new());
    }

    #[test]
    fn folder_entries_go_through_the_same_discovery() {
        let items = vec![
            ("Game/Data/BasicData/Game.dat".to_owned(), vec![1u8]),
            (r"Game\Data\MapData\a.mps".to_owned(), vec![2]),
            ("Game/Game.exe".to_owned(), vec![3]),
            ("Game/icon.png".to_owned(), vec![4]),
        ];
        let loaded = ingest(items, Ok).unwrap();
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "MapData"].map(String::from)
        );
        assert_eq!(loaded.icon, Some(vec![4]));
        assert!(ingest(Vec::<(String, Vec<u8>)>::new(), Ok).is_err());
    }

    /// The blank project's `Game.dat`, titled "New Game" (checked in).
    fn fixture_game_dat() -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat");
        std::fs::read(path).unwrap()
    }

    /// A fresh empty directory under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-sideload-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn slugs_are_lower_case_ascii_runs() {
        assert_eq!(slugify("Fixture Game"), "fixture-game");
        assert_eq!(slugify("  Sample_Game (v1.2)! "), "sample-game-v1-2");
        assert_eq!(slugify("魔女の家"), "");
        assert_eq!(slugify("---"), "");
    }

    #[test]
    fn a_folder_is_described_by_its_game_dat() {
        let temp = TempDir::new();
        temp.write("Fixture Game/Data/BasicData/Game.dat", &fixture_game_dat());
        temp.write("Fixture Game/Data/MapData/a.mps", b"map");
        temp.write("Fixture Game/icon.png", b"png");
        let path = temp.0.join("Fixture Game");
        assert_eq!(
            GameDescriptor::from_dir(&path),
            Some(GameDescriptor {
                title: "New Game".to_owned(),
                slug: "fixture-game".to_owned(),
                icon: Some(b"png".to_vec()),
                source_path: path,
                is_archive: false,
                engine_version: "WOLF RPG v3.50".to_owned(),
                game_version: None,
                is_installable: false,
                is_favorite: false,
            })
        );
    }

    #[test]
    fn an_unextracted_7z_or_rar_is_an_installable_card() {
        let temp = TempDir::new();
        let seven = temp.write("Fixture Game.7z", b"7z");
        let rar = temp.write("Other v1.2.RAR", b"rar");
        assert_eq!(
            GameDescriptor::from_unextracted_archive(&seven),
            Some(GameDescriptor {
                title: "Fixture Game".to_owned(),
                slug: "fixture-game".to_owned(),
                icon: None,
                source_path: seven,
                is_archive: true,
                engine_version: "Archive (.7z)".to_owned(),
                game_version: None,
                is_installable: true,
                is_favorite: false,
            })
        );
        let card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
        assert_eq!(
            (
                card.title.as_str(),
                card.slug.as_str(),
                card.engine_version.as_str()
            ),
            ("Other (v1.2)", "other-v1-2", "Archive (.rar)")
        );
    }

    #[test]
    fn humanize_slug_title_cases_kebab_and_snake_slugs() {
        for (raw, want) in [
            (
                "niplheims-hunter-branded-azel",
                "Niplheims Hunter Branded Azel",
            ),
            ("some_snake_case_game", "Some Snake Case Game"),
            (
                "warrior-maiden-lecia-and-the-lost",
                "a Wolf game and the Lost",
            ),
            ("the-last-stand", "The Last Stand"),
        ] {
            assert_eq!(humanize_slug(raw), want, "{raw}");
        }
    }

    #[test]
    fn humanize_slug_formats_version_tokens() {
        for (raw, want) in [
            (
                "brave-alchemist-colette-v1-05",
                "a Wolf game (v1.05)",
            ),
            (
                "brave_alchemist_colette_v1_05",
                "a Wolf game (v1.05)",
            ),
            ("yado-kasegi-v0-85t", "a Wolf game (v0.85t)"),
            (
                "rignettas-adventure-ver1-4-002",
                "Rignettas Adventure (v1.4)",
            ),
            ("Other v1.2", "Other (v1.2)"),
            ("tiny-quest-v2", "Tiny Quest (v2)"),
            ("tiny-quest-Ver.1.05", "Tiny Quest (v1.05)"),
            ("tiny-quest-version-3-1", "Tiny Quest (v3.1)"),
            ("tiny-quest-v1-2-3", "Tiny Quest (v1.2.3)"),
        ] {
            assert_eq!(humanize_slug(raw), want, "{raw}");
        }
    }

    #[test]
    fn humanize_slug_does_not_mistake_words_for_versions() {
        assert_eq!(humanize_slug("vampire-vault-2"), "Vampire Vault 2");
        assert_eq!(humanize_slug("very-good-game"), "Very Good Game");
    }

    #[test]
    fn humanize_slug_keeps_existing_capitals_cjk_and_authored_titles() {
        for (raw, want) in [
            ("Fixture Game", "Fixture Game"),
            ("Wolfarl's Sample Game", "Wolfarl's Sample Game"),
            ("WOLF-rpg-demo", "WOLF Rpg Demo"),
            ("魔女の旅-v1-02", "魔女の旅 (v1.02)"),
            ("ゲーム_体験版", "ゲーム 体験版"),
            ("Game (Final)", "Game (Final)"),
            ("Game (v1.2)", "Game (v1.2)"),
            ("", ""),
            ("---", "---"),
        ] {
            assert_eq!(humanize_slug(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn the_game_version_is_deduced_from_the_name_of_the_folder_or_archive() {
        for (stem, want) in [
            ("Explorer_of_Yggdrasil_1.01_FKGI", Some("v1.01")),
            ("Mad_Father_v2.0", Some("v2.0")),
            ("brave-alchemist-colette-v1-05", Some("v1.05")),
            ("Game Ver.1.4.2", Some("v1.4.2")),
            ("ゲーム (v1.2)", Some("v1.2")),
            ("yado-kasegi-v0-85t", Some("v0.85t")),
            ("SampleGame", None),
            ("Ib", None),
            ("very-good-game", None),
            ("vampire-vault-2", None),
            ("Report_2024.11.05", None),
            ("", None),
        ] {
            assert_eq!(deduce_game_version(stem).as_deref(), want, "{stem:?}");
        }
    }

    #[test]
    fn a_card_starts_with_the_version_of_its_name_and_the_player_may_replace_it() {
        let temp = TempDir::new();
        let rar = temp.write("Mad_Father_v2.0.rar", b"rar");
        let mut card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
        assert_eq!(card.game_version.as_deref(), Some("v2.0"));
        let plain = temp.write("Ib.7z", b"7z");
        let plain = GameDescriptor::from_unextracted_archive(&plain).unwrap();
        assert_eq!(plain.game_version, None);

        let folder = GameDescriptor::new(
            Path::new("games/Explorer_of_Yggdrasil_1.01_FKGI"),
            None,
            None,
            false,
            "WOLF RPG".to_owned(),
        );
        assert_eq!(folder.game_version.as_deref(), Some("v1.01"));
        let zip = GameDescriptor::new(
            Path::new("games/Explorer_v1.01.zip"),
            None,
            None,
            true,
            "WOLF RPG".to_owned(),
        );
        assert_eq!(zip.game_version.as_deref(), Some("v1.01"));

        let metadata = crate::game_metadata::GameMetadata {
            version: Some("v9".to_owned()),
            ..Default::default()
        };
        metadata.apply(&mut card);
        assert_eq!(card.game_version.as_deref(), Some("v9"));
    }

    #[test]
    fn a_game_without_a_title_is_titled_by_its_humanized_name_but_keeps_the_raw_slug() {
        let temp = TempDir::new();
        let rar = temp.write("brave-alchemist-colette-v1-05.rar", b"rar");
        let card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
        assert_eq!(card.title, "a Wolf game (v1.05)");
        assert_eq!(card.slug, "brave-alchemist-colette-v1-05");

        let untitled = GameDescriptor::new(
            Path::new("yado-kasegi-v0-85t"),
            None,
            None,
            false,
            String::new(),
        );
        assert_eq!(untitled.title, "a Wolf game (v0.85t)");
        assert_eq!(untitled.slug, "yado-kasegi-v0-85t");
        let titled = GameDescriptor::new(
            Path::new("yado-kasegi-v0-85t"),
            Some("my-title".to_owned()),
            None,
            false,
            String::new(),
        );
        assert_eq!(titled.title, "my-title");
    }

    #[test]
    fn only_7z_and_rar_files_become_installable_cards() {
        let temp = TempDir::new();
        let zip = temp.write("a.zip", b"zip");
        let text = temp.write("b.txt", b"txt");
        let bare = temp.write("7z", b"x");
        assert_eq!(GameDescriptor::from_unextracted_archive(&zip), None);
        assert_eq!(GameDescriptor::from_unextracted_archive(&text), None);
        assert_eq!(GameDescriptor::from_unextracted_archive(&bare), None);
        assert_eq!(
            GameDescriptor::from_unextracted_archive(&temp.0.join("missing.7z")),
            None
        );
    }

    #[test]
    fn a_game_dat_titled_by_its_suffix_field_names_the_folder() {
        let bytes = wolf_parsers::game_dat::game_dat_with_titles("", " 箱庭ドールメーカー ");
        assert_eq!(
            game_dat_title(&bytes).as_deref(),
            Some("箱庭ドールメーカー")
        );
        let bytes = wolf_parsers::game_dat::game_dat_with_titles("", "");
        assert_eq!(game_dat_title(&bytes), None);
    }

    #[test]
    fn the_settings_of_a_game_dat_name_the_engine_version() {
        use wolf_parsers::game_dat::game_dat_with_era;
        // (settings length, UTF-8, footer byte) -> the editor generation.
        for (len, utf8, footer, label) in [
            (0x14, false, 0xC2, "WOLF RPG v2.00"),
            (0x15, false, 0xC3, "WOLF RPG v2.10"),
            (0x16, false, 0xC4, "WOLF RPG v2.24"),
            (0x26, true, 0xC4, "WOLF RPG v3.00"),
            (0x20, true, 0xC4, "WOLF RPG v3.00"),
            (0x23, true, 0xC4, "WOLF RPG v3.31"),
            (0x29, true, 0xC4, "WOLF RPG v3.50"),
            (0x2B, true, 0xC4, "WOLF RPG v3.70"),
            // A Shift-JIS v3 game is still v3: the length decides before the encoding.
            (0x23, false, 0xC4, "WOLF RPG v3.31"),
            // Any other UTF-8 file is the v3.00 family.
            (0x24, true, 0xC4, "WOLF RPG v3.00"),
        ] {
            let bytes = game_dat_with_era(len, utf8, footer);
            assert_eq!(
                detect_engine_version(Some(&bytes), None),
                label,
                "settings {len:#x}"
            );
        }
    }

    #[test]
    fn the_header_of_a_packed_archive_names_the_engine_version() {
        let mut header = vec![0u8; 64];
        header[..4].copy_from_slice(b"DX\x08\x00");
        for (crypt_version, label) in [
            (0x15E_u32, "WOLF RPG v3.50"),
            (0x14B, "WOLF RPG v3.31"),
            (0x12C, "WOLF RPG v3.00"),
            (0x000, "WOLF RPG v2.24"),
        ] {
            header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
            assert_eq!(detect_engine_version(None, Some(&header)), label);
        }
    }

    #[test]
    fn an_unreadable_game_keeps_the_generic_engine_label() {
        assert_eq!(detect_engine_version(None, None), "WOLF RPG");
        assert_eq!(
            detect_engine_version(Some(b"not a game dat"), Some(b"nor an archive")),
            "WOLF RPG"
        );
    }

    #[test]
    fn a_described_folder_carries_its_engine_version() {
        use wolf_parsers::game_dat::game_dat_with_era;
        let temp = TempDir::new();
        temp.write(
            "Loose/BasicData/Game.dat",
            &game_dat_with_era(0x29, true, 0xC4),
        );
        let loose = GameDescriptor::from_dir(&temp.0.join("Loose")).unwrap();
        assert_eq!(loose.engine_version, "WOLF RPG v3.50");

        let mut header = vec![0u8; 64];
        header[..4].copy_from_slice(b"DX\x08\x00");
        header[44..48].copy_from_slice(&(0x14B_u32 << 16).to_le_bytes());
        temp.write("Packed/Data.wolf", &header);
        let packed = GameDescriptor::from_dir(&temp.0.join("Packed")).unwrap();
        assert_eq!(packed.engine_version, "WOLF RPG v3.31");

        temp.write("Split/BasicData.wolf", &header);
        let split = GameDescriptor::from_dir(&temp.0.join("Split")).unwrap();
        assert_eq!(split.engine_version, "WOLF RPG v3.31");

        temp.write("Broken/Data.wolf", b"x");
        let broken = GameDescriptor::from_dir(&temp.0.join("Broken")).unwrap();
        assert_eq!(broken.engine_version, "WOLF RPG");
    }

    #[test]
    fn a_folder_without_a_title_is_named_by_its_stem() {
        let temp = TempDir::new();
        // A game packed in `Data.wolf`, or whose `Game.dat` does not parse.
        temp.write("Packed/Data.wolf", b"x");
        temp.write("Broken/BasicData/Game.dat", b"not a game dat");
        for (name, slug) in [("Packed", "packed"), ("Broken", "broken")] {
            let described = GameDescriptor::from_dir(&temp.0.join(name)).unwrap();
            assert_eq!(
                (described.title.as_str(), described.slug.as_str()),
                (name, slug)
            );
            assert_eq!(described.icon, None);
        }
        // No game at all.
        temp.write("Docs/readme.txt", b"x");
        assert_eq!(GameDescriptor::from_dir(&temp.0.join("Docs")), None);
        assert_eq!(GameDescriptor::from_dir(&temp.0.join("Missing")), None);
    }

    #[test]
    fn a_folder_of_a_title_with_no_latin_letters_keeps_a_slug() {
        let temp = TempDir::new();
        temp.write("魔女の家/BasicData/Game.dat", &fixture_game_dat());
        let described = GameDescriptor::from_dir(&temp.0.join("魔女の家")).unwrap();
        // The folder's name has none, the title's do.
        assert_eq!(described.slug, "new-game");
        temp.write("ゲーム/Data.wolf", b"x");
        let described = GameDescriptor::from_dir(&temp.0.join("ゲーム")).unwrap();
        assert_eq!(described.slug, "game");
    }

    #[test]
    fn the_five_topologies_are_found_on_disk() {
        let cases = [
            ("a/MyGame/Game.exe", "a/MyGame/Data/BasicData/Game.dat"),
            ("b/Data/x.txt", "b/Data/BasicData/Game.dat"),
            ("c/x.txt", "c/BasicData/Game.dat"),
            ("d/MyGame/Game.exe", "d/MyGame/Data.wolf"),
            (
                "e/Release_v1.0/Game/Game.exe",
                "e/Release_v1.0/Game/Data/BasicData/Game.dat",
            ),
        ];
        let temp = TempDir::new();
        for (other, marker) in cases {
            temp.write(other, b"x");
            temp.write(marker, b"x");
        }
        let found = |top: &str| locate_game_dir(&temp.0.join(top)).unwrap();
        let (a, b, c) = (found("a"), found("b"), found("c"));
        assert_eq!(a.data_dir, temp.0.join("a/MyGame/Data"));
        assert_eq!(
            a.game_dirs,
            [temp.0.join("a/MyGame"), temp.0.join("a/MyGame/Data")]
        );
        assert_eq!(
            (a.kind, b.kind, c.kind),
            (RootKind::Loose, RootKind::Loose, RootKind::Loose)
        );
        assert_eq!(b.data_dir, temp.0.join("b/Data"));
        assert_eq!(c.data_dir, temp.0.join("c"));
        assert_eq!(c.game_dirs, [temp.0.join("c")]);
        let d = found("d");
        assert_eq!(
            (d.data_dir, d.kind),
            (temp.0.join("d/MyGame"), RootKind::Archive)
        );
        assert_eq!(found("e").data_dir, temp.0.join("e/Release_v1.0/Game/Data"));
    }

    #[test]
    fn the_search_is_case_blind_shallowest_first_and_bounded() {
        let temp = TempDir::new();
        // An editor's backup copy is deeper than the game.
        temp.write("g/DATA/basicdata/GAME.DAT", b"x");
        temp.write("g/DATA/AutoBackup/Data/BasicData/Game.dat", b"x");
        assert_eq!(
            locate_game_dir(&temp.0.join("g")).unwrap().data_dir,
            temp.0.join("g/DATA")
        );
        // Too deep: more than MAX_SEARCH_DEPTH folders down.
        temp.write("deep/1/2/3/4/5/6/7/8/9/BasicData/Game.dat", b"x");
        assert_eq!(locate_game_dir(&temp.0.join("deep")), None);
        temp.write("ok/1/2/3/4/5/6/7/8/BasicData/Game.dat", b"x");
        assert!(locate_game_dir(&temp.0.join("ok")).is_some());
        // A release folder wrapped in a few more folders is found.
        temp.write("wrapped/Release/Bundle/MyGame/Game.exe", b"x");
        temp.write("wrapped/Release/Bundle/MyGame/Data.wolf", b"x");
        let wrapped = locate_game_dir(&temp.0.join("wrapped")).unwrap();
        assert_eq!(
            (wrapped.data_dir, wrapped.kind),
            (
                temp.0.join("wrapped/Release/Bundle/MyGame"),
                RootKind::Archive
            )
        );
    }

    #[test]
    fn the_icon_comes_from_the_png_else_the_executable() {
        let temp = TempDir::new();
        temp.write("Game/Data/BasicData/Game.dat", b"x");
        assert_eq!(dir_icon(&temp.0.join("Game")), None);
        temp.write("Game/Game.exe", b"MZ not a pe");
        assert_eq!(dir_icon(&temp.0.join("Game")), None);
        temp.write("Game/Icon.PNG", b"png");
        assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"png".to_vec()));
        let described = GameDescriptor::from_dir(&temp.0.join("Game")).unwrap();
        assert_eq!(described.icon, Some(b"png".to_vec()));
    }

    #[test]
    fn a_loose_game_ico_beside_the_exe_is_the_icon() {
        let temp = TempDir::new();
        temp.write("Game/Data/BasicData/Game.dat", b"x");
        temp.write("Game/Game.exe", b"MZ not a pe");
        temp.write("Game/Game.ico", b"ico");
        assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"ico".to_vec()));
        let described = GameDescriptor::from_dir(&temp.0.join("Game")).unwrap();
        assert_eq!(described.icon, Some(b"ico".to_vec()));
        // The name is matched whatever its case.
        temp.write("Other/Data/BasicData/Game.dat", b"x");
        temp.write("Other/GAME.ICO", b"upper");
        assert_eq!(dir_icon(&temp.0.join("Other")), Some(b"upper".to_vec()));
    }

    #[test]
    fn an_icon_png_beats_a_game_ico_and_a_game_ico_beats_an_import_sidecar() {
        let temp = TempDir::new();
        temp.write("Game/Data/BasicData/Game.dat", b"x");
        temp.write("Game/icon.ico", b"sidecar");
        assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"sidecar".to_vec()));
        temp.write("Game/Game.ico", b"loose");
        assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"loose".to_vec()));
        temp.write("Game/icon.png", b"png");
        assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"png".to_vec()));
    }

    #[test]
    fn a_loose_game_ico_in_a_zip_is_the_icon_before_the_exe() {
        let temp = TempDir::new();
        let dat = fixture_game_dat();
        let path = temp.write(
            "Ico Game.zip",
            &zip(&[
                (b"Ico/Data/BasicData/Game.dat", &dat, true),
                (b"Ico/Game.exe", b"MZ not a pe", false),
                (b"Ico/Game.ico", b"ico", false),
            ]),
        );
        assert_eq!(
            GameDescriptor::from_zip(&path).and_then(|game| game.icon),
            Some(b"ico".to_vec())
        );
        let with_png = temp.write(
            "Png Game.zip",
            &zip(&[
                (b"Png/Data/BasicData/Game.dat", &dat, true),
                (b"Png/Game.ico", b"ico", false),
                (b"Png/icon.png", b"png", false),
            ]),
        );
        assert_eq!(
            GameDescriptor::from_zip(&with_png).and_then(|game| game.icon),
            Some(b"png".to_vec())
        );
    }

    #[test]
    fn the_icon_of_a_real_folder_is_the_games_exe() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game");
        if !root.join("Game.exe").is_file() {
            eprintln!("skipped: {} not found", root.display());
            return;
        }
        let described = GameDescriptor::from_dir(&root).unwrap();
        assert_eq!(&described.icon.expect("an icon")[..6], &[0, 0, 1, 0, 1, 0]);
        assert!(!described.title.is_empty());
    }

    #[test]
    fn a_zip_is_described_from_its_directory_and_two_entries() {
        let temp = TempDir::new();
        let dat = fixture_game_dat();
        let path = temp.write(
            "Sample Game.zip",
            &zip(&[
                (b"Sample/Data/BasicData/Game.dat", &dat, true),
                (b"Sample/Data/MapData/big.mps", &[7; 4096], false),
                (b"Sample/icon.png", b"png", false),
            ]),
        );
        assert_eq!(
            GameDescriptor::from_zip(&path),
            Some(GameDescriptor {
                title: "New Game".to_owned(),
                slug: "sample-game".to_owned(),
                icon: Some(b"png".to_vec()),
                source_path: path.clone(),
                is_archive: true,
                engine_version: "WOLF RPG v3.50".to_owned(),
                game_version: None,
                is_installable: false,
                is_favorite: false,
            })
        );
        // A damaged entry that is not read does not matter.
        let mut bytes = std::fs::read(&path).unwrap();
        let at = bytes.windows(4).position(|w| w == [7, 7, 7, 7]).unwrap();
        bytes[at..at + 4].fill(0);
        let damaged = temp.write("Other.zip", &bytes);
        assert_eq!(
            GameDescriptor::from_zip(&damaged).map(|game| game.title),
            Some("New Game".to_owned())
        );
    }

    #[test]
    fn a_zip_without_a_game_or_a_title_falls_back() {
        let temp = TempDir::new();
        let none = temp.write("none.zip", &zip(&[(b"readme.txt", b"hi", true)]));
        assert_eq!(GameDescriptor::from_zip(&none), None);
        assert_eq!(GameDescriptor::from_zip(&temp.0.join("missing.zip")), None);
        let junk = temp.write("junk.zip", b"not a zip");
        assert_eq!(GameDescriptor::from_zip(&junk), None);
        let packed = temp.write("Packed Game.zip", &zip(&[(b"Data.wolf", b"x", false)]));
        let described = GameDescriptor::from_zip(&packed).unwrap();
        assert_eq!(
            (
                described.title.as_str(),
                described.slug.as_str(),
                described.icon
            ),
            ("Packed Game", "packed-game", None)
        );
    }

    #[test]
    fn a_zips_directory_is_read_from_its_end_alone() {
        let bytes = deflated(&[
            ("BasicData/Game.dat", b"0123456789".repeat(50).as_slice()),
            ("MapData/a.mps", b"abc"),
        ]);
        let from_bytes = read_zip_directory(&bytes).unwrap();
        let mut cursor = std::io::Cursor::new(&bytes);
        let from_reader = read_zip_directory_from(&mut cursor).unwrap();
        assert_eq!(from_reader, from_bytes);
        for entry in &from_reader {
            assert_eq!(
                read_zip_entry_from(&mut cursor, entry).unwrap(),
                read_zip_entry(&bytes, entry).unwrap()
            );
        }
        for len in 0..bytes.len() {
            let mut cut = std::io::Cursor::new(&bytes[..len]);
            let outcome = read_zip_directory_from(&mut cut).and_then(|entries| {
                entries
                    .iter()
                    .try_for_each(|entry| read_zip_entry_from(&mut cut, entry).map(drop))
            });
            assert!(outcome.is_err(), "cut at {len}");
        }
    }

    #[test]
    fn a_zip_file_on_disk_is_loaded_like_its_bytes() {
        let temp = TempDir::new();
        let bytes = deflated(&[
            ("Data/BasicData/Game.dat", b"dat"),
            ("Data/MapData/a.mps", b"m"),
        ]);
        let path = temp.write("game.zip", &bytes);
        let loaded = open_zip_file(&path).unwrap();
        assert_eq!(files_of(&loaded), files_of(&load_zip(&bytes).unwrap()));
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "MapData"].map(String::from)
        );
        let missing = open_zip_file(&temp.0.join("missing.zip")).unwrap_err();
        assert!(missing.to_string().contains("missing.zip"), "{missing}");
        let junk = temp.write("junk.zip", b"nope");
        assert!(open_zip_file(&junk).is_err());
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| (*path).to_owned()).collect()
    }

    /// The WOLF editor package: the game, a sample game in `Extras/`, and
    /// blank project templates that hold `Data` folders only.
    const EDITOR_PACKAGE: [&str; 11] = [
        "wolf_game_v224z_en/Game.exe",
        "wolf_game_v224z_en/Data/BasicData/Game.dat",
        "wolf_game_v224z_en/Data/MapData/a.mps",
        "wolf_game_v224z_en/Data/AutoBackup1/BasicData/Game.dat",
        "wolf_game_v224z_en/Extras/SaveMapEvPos(Dev)/Game.exe",
        "wolf_game_v224z_en/Extras/SaveMapEvPos(Dev)/Data/BasicData/Game.dat",
        "wolf_game_v224z_en/Extras/SaveMapEvPos(Dev)/Data/MapData/b.mps",
        "wolf_game_v224z_en/Extras/SaveMapEvPos(Dev)/Data/AutoBackup1/BasicData/Game.dat",
        "wolf_game_v224z_en/Other Data Collection/(Blank Data [With Base System])/Data/BasicData/Game.dat",
        "wolf_game_v224z_en/Other Data Collection/(Completely Blank Data)/Data/BasicData/Game.dat",
        "wolf_game_v224z_en/Other Data Collection/(Completely Blank Data)/Data/AutoBackup1/BasicData/Game.dat",
    ];

    #[test]
    fn a_game_bundling_other_games_inside_its_folder_is_one_game() {
        assert_eq!(game_count(&paths(&EDITOR_PACKAGE)), 1);
    }

    #[test]
    fn the_outer_game_is_found_whatever_the_case_and_separators() {
        let listing = paths(&[
            "Pack\\Game.exe",
            "Pack\\Data\\BasicData\\Game.dat",
            "pack\\extras\\Sample\\Game.exe",
            "pack\\extras\\Sample\\Data\\BasicData\\Game.dat",
        ]);
        assert_eq!(game_count(&listing), 1);
    }

    #[test]
    fn two_sibling_games_are_still_two() {
        let listing = paths(&[
            "Games/One/Game.exe",
            "Games/One/Data/BasicData/Game.dat",
            "Games/Two/Game.exe",
            "Games/Two/Data/BasicData/Game.dat",
        ]);
        assert_eq!(game_count(&listing), 2);
    }

    #[test]
    fn a_bundling_game_beside_an_unrelated_game_is_still_two() {
        let mut listing = paths(&EDITOR_PACKAGE);
        listing.extend(paths(&[
            "other_game/Game.exe",
            "other_game/Data/BasicData/Game.dat",
        ]));
        assert_eq!(game_count(&listing), 3);
        // Even when the third game sits in no folder of the first.
        let listing = paths(&[
            "a/Game.exe",
            "a/Data/BasicData/Game.dat",
            "a/Extras/Game.exe",
            "a/Extras/Data/BasicData/Game.dat",
            "b/Game.exe",
            "b/Data/BasicData/Game.dat",
        ]);
        assert_eq!(game_count(&listing), 3);
    }

    #[test]
    fn a_folder_that_only_starts_with_the_others_name_is_not_inside_it() {
        let listing = paths(&[
            "game/Game.exe",
            "game/Data/BasicData/Game.dat",
            "game2/Game.exe",
            "game2/Data/BasicData/Game.dat",
        ]);
        assert_eq!(game_count(&listing), 2);
    }

    #[test]
    fn a_bundled_game_without_an_executable_changes_nothing() {
        let listing = paths(&[
            "Game/Game.exe",
            "Game/Data/BasicData/Game.dat",
            "Game/Other Data Collection/Blank/Data/BasicData/Game.dat",
        ]);
        assert_eq!(game_count(&listing), 1);
        let siblings = paths(&[
            "Games/One/Game.exe",
            "Games/One/Data/BasicData/Game.dat",
            "Games/Two/Game.exe",
            "Games/Two/Data/BasicData/Game.dat",
            "Games/Two/Blank/Data/BasicData/Game.dat",
        ]);
        assert_eq!(game_count(&siblings), 2);
    }

    /// The destinations `import_plan` gives the files of `listing`, by listing order.
    fn destinations(listing: &[String]) -> Vec<String> {
        import_plan(listing)
            .unwrap()
            .copies
            .into_iter()
            .map(|(_, destination)| destination)
            .collect()
    }

    #[test]
    fn a_soundfont_in_the_data_folder_is_copied_with_it_and_one_beside_it_is_too() {
        let loose = paths(&[
            "Dist/Game/Game.exe",
            "Dist/Game/Data/BasicData/Game.dat",
            "Dist/Game/Data/Piano.SF2",
            "Dist/Game/Data/Music/Organ.sf2",
            "Dist/Game/GM.sf2",
            "Dist/Game/Extras/Other.sf2",
            "Dist/Other.sf2",
            "Dist/Game/readme.txt",
        ]);
        assert_eq!(
            destinations(&loose),
            [
                "Data/BasicData/Game.dat",
                "Data/Piano.SF2",
                "Data/Music/Organ.sf2",
                "GM.sf2"
            ]
        );
    }

    #[test]
    fn a_basic_data_archive_names_the_data_root_like_a_data_wolf() {
        let root = |list: &[&str]| find_data_root(list.iter().copied());
        assert_eq!(
            root(&["Data/BasicData.wolf", "Data/MapData.wolf"]),
            DataRoot {
                prefix: "Data/".to_owned(),
                kind: RootKind::Archive
            }
        );
        assert_eq!(
            root(&["MyGame/Game.exe", "MyGame/Data/BasicData.wolf"]),
            DataRoot {
                prefix: "MyGame/Data/".to_owned(),
                kind: RootKind::Archive
            }
        );
        assert_eq!(
            root(&["BasicData.wolf"]),
            DataRoot {
                prefix: String::new(),
                kind: RootKind::Archive
            }
        );
    }

    #[test]
    fn a_basic_data_archive_makes_a_game_that_is_needed_and_counted() {
        let listing = paths(&[
            "Game/Game.exe",
            "Game/Data/BasicData.wolf",
            "Game/Data/MapData.wolf",
        ]);
        assert_eq!(needed_entries(&listing), [0, 1, 2]);
        assert_eq!(game_count(&listing), 1);
        let two = paths(&["a/Data/BasicData.wolf", "b/Data/BasicData.wolf"]);
        assert_eq!(game_count(&two), 2);
    }

    #[test]
    fn locate_game_dir_finds_a_folder_holding_a_basic_data_archive() {
        let temp = TempDir::new();
        temp.write("g/MyGame/Game.exe", b"x");
        temp.write("g/MyGame/Data/BasicData.wolf", b"x");
        temp.write("g/MyGame/Data/MapData.wolf", b"x");
        let found = locate_game_dir(&temp.0.join("g")).expect("a game");
        assert_eq!(found.kind, RootKind::Archive);
        assert_eq!(found.data_dir, temp.0.join("g/MyGame/Data"));
    }

    #[test]
    fn fonts_beside_a_basic_data_archive_are_not_stray() {
        let archive = paths(&[
            "Game/Game.exe",
            "Game/Data/BasicData.wolf",
            "Game/Data/keifont.ttf",
            "Game/Data/Other.OTF",
            "Game/Data/readme.txt",
        ]);
        assert_eq!(
            destinations(&archive),
            ["BasicData.wolf", "keifont.ttf", "Other.OTF"]
        );
    }

    #[test]
    fn fonts_in_a_container_root_are_fonts_not_data() {
        let layout = Layout::new(find_data_root([
            "fukutsu/Game.exe",
            "fukutsu/Data.wolf",
            "fukutsu/Bold.ttf",
        ]));
        assert!(matches!(layout.role("fukutsu/Bold.ttf"), Some(Role::Font)));
        assert!(matches!(
            layout.role("fukutsu/Data.wolf"),
            Some(Role::Data("Data.wolf"))
        ));
    }

    #[test]
    fn a_soundfont_beside_a_data_wolf_is_kept_and_the_other_files_there_are_not() {
        let archive = paths(&[
            "Game/Game.exe",
            "Game/Data.wolf",
            "Game/GM.sf2",
            "Game/readme.txt",
        ]);
        assert_eq!(destinations(&archive), ["Data.wolf", "GM.sf2"]);
    }

    #[test]
    fn needed_entries_leaves_a_soundfont_beside_the_data_folder_to_the_importer() {
        // The page that reads a dropped folder into memory takes what is in `Data`; the
        // importer alone copies a SoundFont beside it.
        let listing = paths(&[
            "Game/Game.exe",
            "Game/Data/BasicData/Game.dat",
            "Game/Data/Piano.sf2",
            "Game/GM.sf2",
        ]);
        let needed: Vec<&str> = needed_entries(&listing)
            .into_iter()
            .map(|index| listing[index].as_str())
            .collect();
        assert_eq!(
            needed,
            [
                "Game/Game.exe",
                "Game/Data/BasicData/Game.dat",
                "Game/Data/Piano.sf2"
            ]
        );
    }

    #[test]
    fn the_plan_of_a_bundling_game_copies_only_the_outer_game() {
        let listing = paths(&EDITOR_PACKAGE);
        let plan = import_plan(&listing).unwrap();
        let copied: Vec<&str> = plan
            .copies
            .iter()
            .map(|(index, _)| listing[*index].as_str())
            .collect();
        assert_eq!(
            copied,
            [
                "wolf_game_v224z_en/Data/BasicData/Game.dat",
                "wolf_game_v224z_en/Data/MapData/a.mps",
                "wolf_game_v224z_en/Data/AutoBackup1/BasicData/Game.dat",
            ]
        );
        let outer = ["wolf_game_v224z_en/Game.exe"];
        assert_eq!(
            plan.icons
                .iter()
                .map(|icon| listing[icon.index].as_str())
                .collect::<Vec<_>>(),
            outer
        );
        let needed: Vec<&str> = needed_entries(&listing)
            .into_iter()
            .map(|index| listing[index].as_str())
            .collect();
        assert!(
            needed
                .iter()
                .all(|path| !path.contains("Extras") && !path.contains("Other Data Collection")),
            "{needed:?}"
        );
    }
}
