//! Games on disk and their identity: the folder search, the icons, and the fingerprint
//! of the core data files.

use super::*;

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
    locate_game_dir_reading(root, ArchiveNames::BUILTIN)
}

/// [`locate_game_dir`] for a front end whose registry reads the archive names `names`: a
/// `Data.<ext>` or `BasicData.<ext>` it reads names a game too ([`find_data_root_reading`]).
pub fn locate_game_dir_reading(root: &Path, names: ArchiveNames<'_>) -> Option<DiskGame> {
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
            .find(|name| core_archive_prefix(name, names).is_some())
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
    let data_root = find_data_root_reading(found.iter().map(String::as_str), names);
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
    disk_refusal_reading(root, ArchiveNames::BUILTIN)
}

/// [`disk_refusal`] where an archive `names` reads is no renamed one ([`refusal_for_paths_reading`]).
pub fn disk_refusal_reading(root: &Path, names: ArchiveNames<'_>) -> Option<Refusal> {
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
    refusal_for_paths_reading(&found, names)
}

/// The first `len` bytes (fewer for a shorter file) of the file `relative` in
/// `dir`, ignoring case.
pub(super) fn read_head_ignoring_case(dir: &Path, relative: &str, len: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(crate::resolve_ignoring_case(dir, relative)?).ok()?;
    let mut head = Vec::with_capacity(len);
    file.take(len as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

/// The file `relative` in `dir`, ignoring case.
pub(super) fn read_ignoring_case(dir: &Path, relative: &str) -> Option<Vec<u8>> {
    std::fs::read(crate::resolve_ignoring_case(dir, relative)?).ok()
}

/// The executables whose version resource names the game's build, best first.
pub(crate) const GAME_EXECUTABLES: [&str; 2] = ["Game.exe", "GamePro.exe"];

/// Whether an executable beside a game is a helper (the configuration tool, an editor, an
/// uninstaller) whose version resource must not be taken for the game's own, ignoring case.
pub(crate) fn is_excluded_executable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "config.exe"
        || lower.starts_with("editor")
        || lower.starts_with("uberwolf")
        || lower.starts_with("wolftl")
        || lower.starts_with("unins")
}

/// Where the executable `name` stands among those a game's icon is taken from, best first:
/// `Game.exe`, `GamePro.exe`, then any other but the helpers. `None` for a helper and for a file
/// that is no executable.
pub(super) fn icon_executable_rank(name: &str) -> Option<usize> {
    if let Some(at) = GAME_EXECUTABLES
        .iter()
        .position(|game| name.eq_ignore_ascii_case(game))
    {
        return Some(at);
    }
    let lower = name.to_ascii_lowercase();
    (lower.ends_with(".exe") && !is_excluded_executable_name(&lower))
        .then_some(GAME_EXECUTABLES.len())
}

/// The version of the executable `bytes`, if it names a v3 build, which is what decides the
/// number a game's saves carry, or a build before v2.20 (`1.0`), whose system variables read
/// differently ([`wolf_core::compat::CompatProfile::with_executable`]). The executable beside a
/// packaged game is the engine's own, and names none.
pub(crate) fn game_exe_version(bytes: &[u8]) -> Option<ExeVersion> {
    read_exe_version(bytes)
        .filter(|&version| executable_save_magic(version).is_some() || version.is_pre_v220_game())
}

/// The sidecar an import stores an icon taken from an executable in: the
/// `.ico` stream [`extract_pe_icon`] gives.
pub const ICON_ICO: &str = "icon.ico";

/// The icon file many games ship loose beside their `Game.exe`, instead of (or besides) the one
/// inside it.
pub const GAME_ICO: &str = "Game.ico";

/// The icon of the game folder `dir`: its `icon.png`, else the loose `Game.ico`, else the
/// `icon.ico` an import left there, else the one inside an executable: `Game.exe`, then
/// `GamePro.exe`, then any other but the helpers.
pub fn dir_icon(dir: &Path) -> Option<Vec<u8>> {
    // One listing answers for every name looked for.
    let listed: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, entry.path())
        })
        .collect();
    // The name as written wins over one that differs in case.
    let found = |wanted: &str| {
        listed
            .iter()
            .filter(|(name, _)| name.to_lowercase() == wanted.to_lowercase())
            .min_by_key(|(name, _)| (name != wanted, name.as_str()))
            .map(|(_, path)| path.as_path())
    };
    [ICON_PNG, GAME_ICO, ICON_ICO]
        .into_iter()
        .find_map(|name| std::fs::read(found(name)?).ok())
        .or_else(|| {
            let mut executables: Vec<(usize, String, &Path)> = listed
                .iter()
                .filter_map(|(name, path)| {
                    let rank = icon_executable_rank(name)?;
                    Some((rank, name.to_lowercase(), path.as_path()))
                })
                .collect();
            executables.sort();
            executables
                .into_iter()
                .find_map(|(_, _, path)| extract_pe_icon_from(&mut std::fs::File::open(path).ok()?))
        })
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

pub(super) const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

pub(super) const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// `bytes` folded into the FNV-1a hash `hash` (start from [`FNV_OFFSET`]).
pub(super) fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

pub(super) const MAP_TREE_DAT: &str = "BasicData/MapTree.dat";

pub(super) const COMMON_EVENT_DAT: &str = "BasicData/CommonEvent.dat";

pub(super) const DATABASE_DAT: &str = "BasicData/DataBase.dat";

/// How many bytes of a `Data.wolf` the fingerprint reads.
pub(super) const ARCHIVE_PROBE_LEN: usize = 4096;

/// The most bytes of a `Game.dat` that are read (a real one is a few kilobytes).
pub(super) const GAME_DAT_PROBE_LEN: usize = 1 << 20;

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
pub(super) fn read_head(source: &dyn GameSource, index: usize, limit: usize) -> Option<Vec<u8>> {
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
pub(super) fn len_ignoring_case(dir: &Path, relative: &str) -> Option<u64> {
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
