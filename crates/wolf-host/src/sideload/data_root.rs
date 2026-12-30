//! Finding the data root of a dropped game: the root kinds and their ranking, the path
//! normalization, and the entries a root needs.

use super::*;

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

pub(super) const GAME_DAT: &str = "BasicData/Game.dat";

pub(super) const DATA_ARCHIVE: &str = "Data.wolf";

/// The archive of a game packed one archive per `Data` subfolder (the editor's
/// "encrypt split by folder"): it holds `BasicData/`, beside `MapData.wolf` and the rest.
pub(super) const BASIC_DATA_ARCHIVE: &str = "BasicData.wolf";

/// The image a game ships as its icon, beside its `Data` folder; an import
/// stores the icon it finds under this name too.
pub const ICON_PNG: &str = "icon.png";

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
    find_data_root_reading(paths, ArchiveNames::BUILTIN)
}

/// [`find_data_root`] with `Data.<ext>` and `BasicData.<ext>` naming the root for every archive
/// name in `names`, not only `.wolf`.
pub fn find_data_root_reading<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    names: ArchiveNames<'_>,
) -> DataRoot {
    let mut loose: Vec<&str> = Vec::new();
    let mut archive: Vec<&str> = Vec::new();
    // The folders holding a `Game.exe`.
    let mut executables: Vec<&str> = Vec::new();
    for path in paths {
        if let Some(prefix) = prefix_before(path, GAME_DAT) {
            loose.push(prefix);
        } else if let Some(prefix) = core_archive_prefix(path, names) {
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
/// The folder (`/`-terminated, or empty) of `path` when it is a `Data` or `BasicData` archive
/// `names` reads: the archive that holds a game's data, by its own folder.
pub(super) fn core_archive_prefix<'a>(path: &'a str, names: ArchiveNames<'_>) -> Option<&'a str> {
    let name = file_name(path);
    let stem = name.rsplit_once('.').map(|(stem, _)| stem)?;
    let core = stem.eq_ignore_ascii_case("Data") || stem.eq_ignore_ascii_case("BasicData");
    (core && names.reads(name)).then(|| dir_prefix(path))
}

/// The folder part of `path` with its trailing `/`, or empty at the top.
fn dir_prefix(path: &str) -> &str {
    path.rsplit_once('/')
        .map_or("", |(dir, _)| &path[..=dir.len()])
}

pub(super) fn prefix_before<'a>(path: &'a str, name: &str) -> Option<&'a str> {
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
pub(super) fn rank<'a>(prefix: &'a str, executables: &[&str]) -> (bool, usize, bool, &'a str) {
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
pub(super) fn strip_prefix_ci<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let head = path.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &path[prefix.len()..])
}

/// The folder `prefix` sits in: `Game/Data/` gives `Game/`.
pub(super) fn parent_dir(prefix: &str) -> &str {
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

pub(super) fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The folder of `path` with its trailing `/`; empty at the top.
pub(super) fn dir_of(path: &str) -> &str {
    &path[..path.len() - file_name(path).len()]
}

pub(super) fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(_, extension)| extension)
}

pub(super) fn has_extension(name: &str, wanted: &[&str]) -> bool {
    extension(name).is_some_and(|extension| {
        wanted
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// What the game takes a file of the container for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role<'a> {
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
pub(super) struct Layout {
    pub(super) prefix: String,
    /// The data root is a `Data.wolf`'s folder: the game's own folder, where
    /// its fonts lie, not an unpacked `Data` folder with the fonts beside it.
    pub(super) archive: bool,
    /// The folder beside the `Data` folder, when the data root is not the
    /// container's.
    pub(super) beside: Option<String>,
    /// The folders searched for the icon, in order: beside the `Data`
    /// folder, then the data root.
    pub(super) game_dirs: Vec<String>,
}

impl Layout {
    pub(super) fn new(root: DataRoot) -> Self {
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

    pub(super) fn game_dir(&self, dir: &str) -> Option<usize> {
        self.game_dirs.iter().position(|known| known == dir)
    }

    /// Whether `path` is a SoundFont lying directly in the game's folder, beside its `Data`
    /// folder and not in it: the game's own, which an import keeps like its fonts.
    pub(super) fn is_soundfont_beside_data(&self, path: &str) -> bool {
        self.beside.as_deref() == Some(dir_of(path)) && has_extension(file_name(path), &["sf2"])
    }

    /// `Save/...` for a `.sav` file below the `Save` folder beside the `Data` folder.
    pub(super) fn save_beside_data(&self, path: &str) -> Option<String> {
        let inside = strip_prefix_ci(path, self.beside.as_deref()?)?;
        let (folder, rest) = inside.split_once('/')?;
        (folder.eq_ignore_ascii_case("Save") && has_extension(rest, &["sav"]))
            .then(|| format!("Save/{rest}"))
    }

    /// The role of the file at the normalized `path`; `None` for a file the
    /// game has no use for.
    pub(super) fn role<'a>(&self, path: &'a str) -> Option<Role<'a>> {
        let name = file_name(path);
        let dir = self.game_dir(dir_of(path));
        let is_exe = has_extension(name, &["exe"]);
        let is_font = is_font_file_name(name);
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
    needed_entries_reading(paths, ArchiveNames::BUILTIN)
}

/// [`needed_entries`] where the archives `names` reads name a game too
/// ([`find_data_root_reading`]).
pub fn needed_entries_reading(paths: &[String], names: ArchiveNames<'_>) -> Vec<usize> {
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = find_data_root_reading(normalized.iter().flatten().map(String::as_str), names);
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
