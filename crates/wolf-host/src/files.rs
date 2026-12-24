//! The game's `Data` folder as the engine reads it: a virtual file system,
//! so hosts without a disk (the browser) serve the same files from memory.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use wolf_parsers::ByteSource;
#[cfg(not(target_arch = "wasm32"))]
use wolf_parsers::WolfArchive;
#[cfg(not(target_arch = "wasm32"))]
use wolf_parsers::pe_version::EXE_VERSION_RECORD;

mod case_index;
pub(crate) use case_index::{CaseIndex, list_keys, list_table};
mod memory;
#[cfg(not(target_arch = "wasm32"))]
mod save_write;
pub use memory::MemoryFiles;
#[cfg(not(target_arch = "wasm32"))]
use save_write::write_save;
#[cfg(all(test, not(target_arch = "wasm32")))]
use save_write::write_save_with;

use crate::container_keys::{ContainerContext, ContainerOrigin};
#[cfg(not(target_arch = "wasm32"))]
use crate::container_keys::{FolderExecutables, FolderSiblings, GameExecutables};
use crate::containers::{ContainerError, ContainerRegistry};
#[cfg(not(target_arch = "wasm32"))]
use crate::containers::{WolfArchiveFiles, prefix_of_container};
#[cfg(not(target_arch = "wasm32"))]
use crate::file_source::FileSource;
#[cfg(not(target_arch = "wasm32"))]
use crate::refusal::is_wrapped_non_font;
use crate::refusal::{Refusal, has_wolfx_by_listing};
#[cfg(not(target_arch = "wasm32"))]
use crate::settings::is_temporary_name;
#[cfg(not(target_arch = "wasm32"))]
use crate::sideload::{GAME_EXECUTABLES, game_exe_version, is_excluded_executable_name};

/// Read-only access to a WOLF `Data` folder. Paths are relative to it and
/// `/`-separated (`MapData/SampleMapA.mps`); callers normalize the `\` of
/// WOLF paths first ([`data_path`]).
///
/// The files are `Send + Sync` and shared as an `Arc<dyn GameFiles>`: a batch of textures or
/// sounds is read (an archive entry decrypted and unpacked) and decoded on worker threads at
/// once, each read going through `&self`. A layer that remembers what it found (a folder's
/// spellings, the files an event wrote) keeps that behind a lock.
pub trait GameFiles: fmt::Debug + Send + Sync {
    /// The bytes of the file at `path`; `None` when there is none.
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    /// The name of the folder read as `BasicData` ([`use_basic_folder`]).
    fn basic_folder(&self) -> &str {
        BASIC_DATA
    }

    /// The files as they were before [`use_basic_folder`] swapped their base data folder;
    /// `None` when it did not.
    fn without_basic_folder(&self) -> Option<Arc<dyn GameFiles>> {
        None
    }

    /// The paths (each starting with `dir/`) of the entries directly inside
    /// `dir`, sorted; empty when `dir` does not exist. The empty `dir` is the
    /// folder itself, its entries named without a prefix.
    fn list(&self, dir: &str) -> Vec<String>;

    /// Whether the file at `path` exists but is not readable yet: a game
    /// streamed from a remote archive knows the file and has not fetched it.
    /// A transfer to a map in that state waits for it instead of failing.
    fn is_pending(&self, _path: &str) -> bool {
        false
    }

    /// Why the game is not played, when a container of it was refused
    /// ([`Refusal`]); the files that could be read still read.
    fn refusal(&self) -> Option<Refusal> {
        None
    }

    /// The file at `path` as a source of bytes read by range, for a file too big to hold
    /// (a `.wolf` archive of a game); `None` when the layer cannot offer one, and the file
    /// is then read whole by [`Self::read`]. A layer on disk offers one without reading the file.
    fn open_source(&self, _path: &str) -> Option<Arc<dyn ByteSource>> {
        None
    }

    /// The game's executable called `name` (`Game.exe`, `GamePro.exe`; matched ignoring case),
    /// which lies beside the `Data` folder rather than in it, opened when asked for: what a
    /// [`ContainerKeyResolver`](crate::ContainerKeyResolver) is shown of the game. `None`, the
    /// default, when this layer does not know the game's executables.
    fn open_executable(&self, _name: &str) -> Option<Arc<dyn ByteSource>> {
        None
    }

    /// Whether some entry of this layer, in any folder, is called like a per-file protected
    /// (`.wolfx`) file that does not wrap a font ([`crate::refusal_of`]). Names only: nothing is
    /// read. A layer that knows its names without being listed folder by folder (a table, a folder
    /// on disk, an archive that was checked as it was opened) answers; `None`, the default, has
    /// the caller walk the layer's listings, which lists every folder once and, as
    /// [`Self::list`] does not tell a file from a folder, every file too.
    fn has_protected_name(&self) -> Option<bool> {
        None
    }

    /// The bytes of file content this layer keeps in memory (zip bytes,
    /// loaded entries, archive bytes), for the memory report; a layer that
    /// reads from disk on demand holds none.
    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        0
    }
}

/// A WOLF path relative to the `Data` folder, which may use `\` separators,
/// in the `/` form [`GameFiles`] takes. A leading `./` or `/` (a game's `\\Material\\Title.png`) is
/// dropped: the path is relative to the `Data` folder, and a rooted one would make
/// [`std::path::Path::join`] discard the folder it is joined to.
pub fn data_path(relative: &str) -> String {
    let normalized = relative.replace('\\', "/");
    normalized
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_owned()
}

/// `file` (a WOLF path) inside folder `dir` of the `Data` folder.
pub fn join(dir: &str, file: &str) -> String {
    format!("{dir}/{}", data_path(file))
}

/// The files directly inside folder `dir` of the save folder `root`
/// ([`wolf_core::SaveFiles::list`]), each named `dir/name`, with the time it
/// was written. A `dir` that is absolute, names a drive (`:`) or steps up
/// (`..`), or is not a folder, lists nothing.
#[cfg(not(target_arch = "wasm32"))]
pub fn list_save_folder(root: &Path, dir: &str) -> Vec<wolf_core::save::SaveFileInfo> {
    let relative = PathBuf::from(dir.replace('\\', "/"));
    let inside = !dir.contains(':')
        && relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
    let Some(entries) = inside
        .then(|| std::fs::read_dir(root.join(&relative)).ok())
        .flatten()
    else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if is_temporary_name(&name) {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|age| age.as_secs());
            Some(wolf_core::save::SaveFileInfo {
                name: if dir.is_empty() {
                    name
                } else {
                    format!("{}/{name}", dir.trim_end_matches(['/', '\\']))
                },
                modified,
            })
        })
        .collect()
}

/// What `04ev_file` forbids in the name of a file an event writes (Ver 3.00
/// and later), "for security and because of the Windows file rules": a
/// doubled separator, a step up or a leading `./`, and the characters
/// Windows file names cannot hold. A lone backslash is the folder separator
/// and stays allowed.
const FORBIDDEN_WRITE_TOKENS: [&str; 13] = [
    "//", "\\\\", "..", "./", ".\\", "%", ":", "*", "?", "\"", "<", ">", "|",
];

/// True when `file` is rooted: it starts with a separator (the root of the
/// drive or a network share) or names a drive (`C:`). A path the file
/// commands read or write is relative to the game folder, so a rooted one
/// is refused whatever it names.
pub fn is_rooted_path(file: &str) -> bool {
    file.starts_with(['/', '\\'])
        || file
            .as_bytes()
            .get(..2)
            .is_some_and(|start| start[0].is_ascii_alphabetic() && start[1] == b':')
}

/// True when an event may not write `file`: it is rooted
/// ([`is_rooted_path`]) or holds one of the tokens `04ev_file` forbids
/// (`//`, a doubled backslash, `..`, `./`, `.\`, `%`, `:`, `*`, `?`, `"`,
/// `<`, `>`, `|`). Reads are more forgiving ([`safe_relative_path`]).
pub fn is_forbidden_write_path(file: &str) -> bool {
    is_rooted_path(file)
        || FORBIDDEN_WRITE_TOKENS
            .iter()
            .any(|token| file.contains(token))
}

/// `file` (a WOLF path, `\` or `/` separated) as a `/`-joined relative path
/// that stays inside the game folder; `None` when it is absolute (rooted by a
/// separator or a drive, [`is_rooted_path`]), names a drive (`:`) or steps up
/// (`..`). Empty and `.` parts are dropped.
pub fn safe_relative_path(file: &str) -> Option<String> {
    if file.contains(':') || is_rooted_path(file) {
        return None;
    }
    let mut parts = Vec::new();
    for part in file.replace('\\', "/").split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part.to_owned()),
        }
    }
    Some(parts.join("/"))
}

/// The part of `file` below its first folder when that folder is `Data`
/// (ignoring case) and something follows it: the path [`GameFiles`] takes
/// for a `Data/...` file an event reads. The game's `Data` folder may be
/// packed in archives, so it is not a folder of the game folder itself.
fn data_rest(file: &str) -> Option<String> {
    let path = safe_relative_path(file)?;
    let (top, rest) = path.split_once('/')?;
    (top.eq_ignore_ascii_case("Data") && !rest.is_empty()).then(|| rest.to_owned())
}

/// A filesystem-backed game folder: save files (commands 220..222) and the
/// text files of command 122, both under one root (the game folder, the parent
/// of `Data`). A name that is absolute, names a drive (`:`) or steps up (`..`)
/// is refused. A `Data/...` file missing on disk is read from the game's
/// files when [`Self::with_data`] gave them (the version files packed in
/// `Data/*.wolf` archives).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct DiskGameFolder {
    root: PathBuf,
    data: Option<Arc<dyn GameFiles>>,
}

/// Equal when both read the same root and the same files.
#[cfg(not(target_arch = "wasm32"))]
impl PartialEq for DiskGameFolder {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && match (&self.data, &other.data) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Eq for DiskGameFolder {}

#[cfg(not(target_arch = "wasm32"))]
impl DiskGameFolder {
    /// The folder at `root`, which saves land inside as `Save/SaveData01.sav`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_data(root, None)
    }

    /// The folder at `root` whose `Data/...` files, when not on disk, come
    /// from `data`.
    pub fn with_data(root: impl Into<PathBuf>, data: Option<Arc<dyn GameFiles>>) -> Self {
        Self {
            root: root.into(),
            data,
        }
    }

    /// The folder the game reads and writes below.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, file: &str) -> Option<PathBuf> {
        let relative = PathBuf::from(file.replace('\\', "/"));
        let inside = !file.contains(':')
            && !is_rooted_path(file)
            && relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        inside.then(|| self.root.join(relative))
    }

    /// Where `file` is, or would be written: each part that exists under another
    /// case keeps the spelling on disk ([`resolve_ignoring_case`]).
    fn resolved_path(&self, file: &str) -> Option<PathBuf> {
        let exact = self.path(file)?;
        if exact.exists() {
            return Some(exact);
        }
        let mut found = self.root.clone();
        for name in file.split(['/', '\\']).filter(|part| !part.is_empty()) {
            found = resolve_ignoring_case(&found, name).unwrap_or_else(|| found.join(name));
        }
        Some(found)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl wolf_core::SaveFiles for DiskGameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.resolved_path(file)?).ok()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        if is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = self.resolved_path(file) else {
            return false;
        };
        path.parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && write_save(&path, bytes).is_ok()
    }

    fn list(&self, dir: &str) -> Vec<wolf_core::save::SaveFileInfo> {
        list_save_folder(&self.root, dir)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl wolf_core::StringHost for DiskGameFolder {
    /// The file on disk (a loose file wins), else a `Data/...` file of the
    /// game's files.
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        <Self as wolf_core::SaveFiles>::read(self, file)
            .or_else(|| self.data.as_ref()?.read(&data_rest(file)?))
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        <Self as wolf_core::SaveFiles>::write(self, file, bytes)
    }

    fn game_title(&self) -> Option<(String, String)> {
        crate::assets::game_titles(self.data.as_deref()?)
    }

    fn sound_duration_ms(&self, file: &str) -> Option<u64> {
        crate::audio_length::duration_ms(&self.read_file(file)?)
    }

    /// The entry names of the folder (`FindFirstFileW`, minus `.` and `..`),
    /// sorted; `None` when it is no folder inside the game
    /// folder.
    fn list_folder(&self, folder: &str) -> Option<Vec<String>> {
        let mut names: Vec<String> = std::fs::read_dir(self.path(folder)?)
            .ok()?
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "." && name != ".." && !is_temporary_name(name))
            .collect();
        names.sort();
        Some(names)
    }
}

/// A game folder held in memory: the save files and text files an event
/// writes live and die with it, and a `Data/...` file it reads comes from the
/// game's files. For hosts without a disk and for headless runs.
#[derive(Debug, Default)]
pub struct MemoryGameFolder {
    written: RwLock<HashMap<String, Vec<u8>>>,
    data: Option<Arc<dyn GameFiles>>,
}

impl MemoryGameFolder {
    /// An empty folder whose `Data/...` files come from `data`.
    pub fn new(data: Option<Arc<dyn GameFiles>>) -> Self {
        Self {
            written: RwLock::default(),
            data,
        }
    }

    /// The names (without the folder) of the entries directly inside `dir`
    /// among the written files, and the first level of folders.
    fn written_names(&self, dir: &str) -> BTreeSet<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.written
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .map(str::to_owned)
            .collect()
    }
}

impl MemoryGameFolder {
    /// The spelling the file at `path` was written with, else `path` itself.
    fn stored_name(&self, path: String) -> String {
        let written = self.written.read().unwrap_or_else(PoisonError::into_inner);
        if written.contains_key(&path) {
            return path;
        }
        written
            .keys()
            .find(|name| name.eq_ignore_ascii_case(&path))
            .cloned()
            .unwrap_or(path)
    }
}

impl wolf_core::SaveFiles for MemoryGameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        let path = self.stored_name(safe_relative_path(file)?);
        self.written
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&path)
            .cloned()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        if is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = safe_relative_path(file).filter(|path| !path.is_empty()) else {
            return false;
        };
        let path = self.stored_name(path);
        self.written
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path, bytes.to_vec());
        true
    }

    fn list(&self, dir: &str) -> Vec<wolf_core::save::SaveFileInfo> {
        let Some(dir) = safe_relative_path(dir) else {
            return Vec::new();
        };
        let written = self.written.read().unwrap_or_else(PoisonError::into_inner);
        let mut files: Vec<_> = written
            .keys()
            .filter(|path| {
                path.rsplit_once('/')
                    .is_some_and(|(parent, _)| parent.eq_ignore_ascii_case(&dir))
            })
            .map(|path| wolf_core::save::SaveFileInfo {
                name: path.clone(),
                modified: None,
            })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files
    }
}

impl wolf_core::StringHost for MemoryGameFolder {
    /// A written file, else a `Data/...` file of the game's files.
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        <Self as wolf_core::SaveFiles>::read(self, file)
            .or_else(|| self.data.as_ref()?.read(&data_rest(file)?))
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        <Self as wolf_core::SaveFiles>::write(self, file, bytes)
    }

    fn game_title(&self) -> Option<(String, String)> {
        crate::assets::game_titles(self.data.as_deref()?)
    }

    fn sound_duration_ms(&self, file: &str) -> Option<u64> {
        crate::audio_length::duration_ms(&self.read_file(file)?)
    }

    /// The entry names inside `folder`, sorted: the written files' and, for
    /// a folder of `Data`, the game files' as `as_stored` names them.
    /// `None` when there are none.
    fn list_folder(&self, folder: &str) -> Option<Vec<String>> {
        let folder = safe_relative_path(folder)?;
        let mut names = self.written_names(&folder);
        if let Some(data) = &self.data {
            let listed = match folder.split_once('/') {
                Some((top, rest)) if top.eq_ignore_ascii_case("Data") => data.list(rest),
                None if folder.eq_ignore_ascii_case("Data") => data.list(""),
                _ => Vec::new(),
            };
            names.extend(as_stored(&listed));
        }
        (!names.is_empty()).then(|| names.into_iter().collect())
    }
}

/// The entry names of the `listed` paths as a disk would show them: a mounted
/// archive adds a folder of its name beside its file, and that folder is left
/// out. A real folder of that name beside the archive is left out with it.
fn as_stored(listed: &[String]) -> impl Iterator<Item = String> + '_ {
    let names = || {
        listed
            .iter()
            .filter_map(|path| path.trim_end_matches('/').rsplit('/').next())
    };
    let mounted: HashSet<String> = names()
        .filter(|name| is_archive_name(name))
        .map(|name| name[..name.len() - ARCHIVE_EXTENSION.len()].to_lowercase())
        .collect();
    names()
        .filter(move |name| !mounted.contains(&name.to_lowercase()))
        .map(str::to_owned)
}

/// The file at `relative` (`/`-separated) inside `root`, found by comparing
/// each name ignoring case when the exact spelling is missing: the game's
/// paths come from a case-insensitive Windows disk. `None` when nothing
/// matches or `relative` steps out of `root`. A name that matches several
/// ways takes the first in sorted order.
pub fn resolve_ignoring_case(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut found = root.to_path_buf();
    for name in relative.split('/').filter(|part| !part.is_empty()) {
        if name == ".." || name.contains(':') {
            return None;
        }
        let exact = found.join(name);
        if exact.exists() {
            found = exact;
            continue;
        }
        let lower = name.to_lowercase();
        let mut matches: Vec<PathBuf> = std::fs::read_dir(&found)
            .ok()?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().to_lowercase() == lower)
            .map(|entry| entry.path())
            .collect();
        matches.sort();
        found = matches.into_iter().next()?;
    }
    Some(found)
}

/// The asset that lists the `Data`-relative paths of a game packaged into an Android app (one
/// per line, sorted), beside the `Data` folder at the root of the app's assets: the platform's
/// asset lookup is case-sensitive and does not list subfolders, so the packaged game is found by
/// this list instead (`CaseIndex`).
pub const ASSET_INDEX_FILE: &str = "easywolf-asset-index.txt";

/// The base data folder of a game that names no other.
pub const BASIC_DATA: &str = "BasicData";

/// `files` with its base data folder swapped for the first of `candidates`
/// (`-basic`, then `-basic2`) that exists in it and holds something; `files`
/// itself when none does, so a game falls back to `BasicData` as Game.exe
/// does. The game keeps asking for `BasicData/...`; the answers come from the
/// chosen folder, and its listing names its entries as `BasicData/...`.
pub fn use_basic_folder(files: Arc<dyn GameFiles>, candidates: &[&str]) -> Arc<dyn GameFiles> {
    let chosen = candidates
        .iter()
        .copied()
        .filter(|name| !name.eq_ignore_ascii_case(BASIC_DATA))
        .find(|name| !files.list(&data_path(name)).is_empty());
    match chosen {
        Some(folder) => Arc::new(BasicFolderFiles {
            inner: files,
            folder: data_path(folder).trim_matches('/').to_owned(),
        }),
        None => files,
    }
}

/// [`GameFiles`] whose `BasicData` folder is another folder of the same
/// files ([`use_basic_folder`]).
#[derive(Debug)]
struct BasicFolderFiles {
    inner: Arc<dyn GameFiles>,
    folder: String,
}

impl BasicFolderFiles {
    /// `path` with a leading `BasicData` (any case) replaced by the chosen
    /// folder; other paths as they are.
    fn remap(&self, path: &str) -> String {
        let rest = path
            .get(..BASIC_DATA.len())
            .filter(|head| head.eq_ignore_ascii_case(BASIC_DATA))
            .and_then(|_| path.get(BASIC_DATA.len()..));
        match rest {
            Some("") => self.folder.clone(),
            Some(rest) if rest.starts_with('/') => format!("{}{rest}", self.folder),
            _ => path.to_owned(),
        }
    }
}

impl GameFiles for BasicFolderFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.inner.read(&self.remap(path))
    }

    fn basic_folder(&self) -> &str {
        &self.folder
    }

    fn without_basic_folder(&self) -> Option<Arc<dyn GameFiles>> {
        Some(Arc::clone(&self.inner))
    }

    fn list(&self, dir: &str) -> Vec<String> {
        let remapped = self.remap(dir);
        let entries = self.inner.list(&remapped);
        if remapped == dir {
            return entries;
        }
        // Named as the caller asked: `BasicData/...`.
        entries
            .into_iter()
            .map(|entry| match entry.strip_prefix(&remapped) {
                Some(rest) => format!("{dir}{rest}"),
                None => entry,
            })
            .collect()
    }

    fn is_pending(&self, path: &str) -> bool {
        self.inner.is_pending(&self.remap(path))
    }

    fn refusal(&self) -> Option<Refusal> {
        self.inner.refusal()
    }

    /// The names of the files below, which include those of the `BasicData` folder this one
    /// hides: a protected file there still refuses the game. When the files below cannot say,
    /// the listing as this one shows it is walked.
    fn has_protected_name(&self) -> Option<bool> {
        Some(
            self.inner
                .has_protected_name()
                .unwrap_or_else(|| has_wolfx_by_listing(self)),
        )
    }

    fn open_source(&self, path: &str) -> Option<Arc<dyn ByteSource>> {
        self.inner.open_source(&self.remap(path))
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        self.inner.open_executable(name)
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.inner.held_bytes()
    }
}

/// Several [`GameFiles`] layered: the first that has a file serves it, so a
/// loose file shadows the same file packed in an archive.
#[derive(Debug, Default, Clone)]
pub struct FallbackFiles {
    layers: Vec<Arc<dyn GameFiles>>,
    refusal: Option<Refusal>,
}

impl FallbackFiles {
    /// Creates a fallback with no layer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `layer` below the layers already pushed.
    pub fn push(&mut self, layer: Arc<dyn GameFiles>) {
        self.layers.push(layer);
    }

    /// Notes that a container of the game was refused; the first refusal
    /// stands.
    pub fn refuse(&mut self, refusal: Refusal) {
        self.refusal.get_or_insert(refusal);
    }

    /// Mounts the container file at `path` read by ranges, skipping it with a warning when it
    /// cannot be read.
    #[cfg(not(target_arch = "wasm32"))]
    fn mount_path(
        &mut self,
        path: &Path,
        registry: &ContainerRegistry,
        executables: &Arc<FolderExecutables>,
    ) {
        let name = path.to_string_lossy();
        let context = folder_context(&name, executables);
        // The archive stays on disk: its table is read now, a file's bytes when it is used.
        match FileSource::open(path) {
            Ok(source) => self.mounted(&name, registry.mount_source_in(&context, Arc::new(source))),
            Err(error) => eprintln!("skipped archive {}: {error}", path.display()),
        }
    }

    /// Notes what mounting a container did, warning of what could not be read.
    fn mounted(&mut self, name: &str, mounted: Result<Arc<dyn GameFiles>, ContainerError>) {
        match mounted {
            Ok(layer) => self.push(layer),
            Err(ContainerError::Refused(refusal)) => {
                eprintln!("refused archive {name}: {refusal}");
                self.refuse(refusal);
            }
            Err(error) => eprintln!("skipped archive {name}: {error}"),
        }
    }
}

impl GameFiles for FallbackFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.layers.iter().find_map(|layer| layer.read(path))
    }

    /// Whether a layer knows the file and has not got it yet.
    fn is_pending(&self, path: &str) -> bool {
        self.layers.iter().any(|layer| layer.is_pending(path))
    }

    fn refusal(&self) -> Option<Refusal> {
        self.refusal
            .or_else(|| self.layers.iter().find_map(|layer| layer.refusal()))
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.layers.iter().map(|layer| layer.held_bytes()).sum()
    }

    /// The layers' listings merged.
    fn list(&self, dir: &str) -> Vec<String> {
        let mut entries: Vec<String> = self.layers.iter().flat_map(|l| l.list(dir)).collect();
        entries.sort();
        entries.dedup();
        entries
    }

    fn has_protected_name(&self) -> Option<bool> {
        Some(layers_have_protected_name(&self.layers))
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        self.layers
            .iter()
            .find_map(|layer| layer.open_executable(name))
    }
}

/// Whether a layer of `layers` has a protected name ([`GameFiles::has_protected_name`]): each
/// layer is asked on its own, and only one that cannot say is walked by its listings, so that a
/// layer that knows its names is never listed folder by folder and file by file.
fn layers_have_protected_name(layers: &[Arc<dyn GameFiles>]) -> bool {
    layers.iter().any(|layer| {
        layer
            .has_protected_name()
            .unwrap_or_else(|| has_wolfx_by_listing(&**layer))
    })
}

/// `Data` folders stacked, the topmost first, as the patches of a game lie over it: a file is
/// served by the first layer that has it, and a name differing only by case from another is the
/// same file.
///
/// This is the layering for names that come from a case-insensitive Windows disk. It differs from
/// [`FallbackFiles`], which keeps the exact spelling the archives were written with:
///
/// - [`LayeredFiles::list`] merges the layers' entries and names each file once, in the spelling of
///   the highest layer that has it, however the lower layers spell it.
/// - [`LayeredFiles::read`] reaches the topmost layer that has the file under any spelling. A layer
///   that matches names ignoring case itself ([`DirFiles`]) finds it at once; for one that does not,
///   the spelling that layer listed is used, once a listing has shown it.
///
/// A layer below the top ones is asked exactly what it would be asked without the layers above it,
/// so a game with no layer holding a file reads that file as before.
#[derive(Debug)]
pub struct LayeredFiles {
    layers: Vec<Arc<dyn GameFiles>>,
    /// Per layer: the lower-case path of an entry its listings showed and the path as that layer
    /// spells it.
    spellings: Mutex<Vec<HashMap<String, String>>>,
}

impl LayeredFiles {
    /// The layers, topmost first.
    pub fn new(layers: Vec<Arc<dyn GameFiles>>) -> Self {
        let spellings = Mutex::new(vec![HashMap::new(); layers.len()]);
        Self { layers, spellings }
    }

    /// How layer `at` spells the path whose lower case is `lower`, when a listing of it showed
    /// that spelling.
    fn spelling(&self, at: usize, lower: &str) -> Option<String> {
        self.spellings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(at)?
            .get(lower)
            .cloned()
    }
}

impl GameFiles for LayeredFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        // Lowered once, at the first layer that misses the path as asked.
        let mut lower: Option<String> = None;
        self.layers.iter().enumerate().find_map(|(at, layer)| {
            layer.read(path).or_else(|| {
                let lower = lower.get_or_insert_with(|| path.to_lowercase());
                let own = self.spelling(at, lower).filter(|own| own != path)?;
                layer.read(&own)
            })
        })
    }

    /// Whether a layer knows the file and has not got it yet.
    fn is_pending(&self, path: &str) -> bool {
        self.layers.iter().any(|layer| layer.is_pending(path))
    }

    fn refusal(&self) -> Option<Refusal> {
        self.layers.iter().find_map(|layer| layer.refusal())
    }

    fn has_protected_name(&self) -> Option<bool> {
        Some(layers_have_protected_name(&self.layers))
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        self.layers
            .iter()
            .find_map(|layer| layer.open_executable(name))
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.layers.iter().map(|layer| layer.held_bytes()).sum()
    }

    /// The entries of `dir` in every layer, each named once, with the spelling of the highest
    /// layer that has it; a layer is asked for `dir` in the spelling it listed it with, when it
    /// listed it.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = dir.trim_end_matches('/');
        let mut seen: HashSet<String> = HashSet::new();
        let mut entries: Vec<String> = Vec::new();
        let mut spellings = self
            .spellings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (at, layer) in self.layers.iter().enumerate() {
            let own_dir = spellings[at]
                .get(&dir.to_lowercase())
                .map_or(dir, String::as_str)
                .to_owned();
            for own in layer.list(&own_dir) {
                let name = own.rsplit_once('/').map_or(own.as_str(), |(_, name)| name);
                let path = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                let key = path.to_lowercase();
                spellings[at].insert(key.clone(), own);
                if seen.insert(key) {
                    entries.push(path);
                }
            }
        }
        entries.sort();
        entries
    }
}

/// Whether `name` ends with `.wolf`, ignoring case: the editor's own
/// archives, which the built-in provider ([`crate::containers`]) claims.
pub fn is_archive_name(name: &str) -> bool {
    name.len() > ARCHIVE_EXTENSION.len()
        && name
            .get(name.len() - ARCHIVE_EXTENSION.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(ARCHIVE_EXTENSION))
}

pub(crate) const ARCHIVE_EXTENSION: &str = ".wolf";

/// The files of `memory` with each container among them that `registry`
/// claims (the `*.wolf` archives, for [`ContainerRegistry::builtin`]; sorted
/// by path) read as a folder below the loose files: a loose file shadows the
/// same file inside an archive. A container that cannot be read is skipped
/// with a warning. Without containers `memory` is served as it is.
pub fn open_memory_files_with(
    memory: MemoryFiles,
    registry: &ContainerRegistry,
) -> Arc<dyn GameFiles> {
    open_shared_memory_files_with(Arc::new(memory), registry)
}

/// [`open_memory_files_with`] for files that stay shared, so that the same
/// files can be opened again when the registry's game passphrase changes.
pub fn open_shared_memory_files_with(
    memory: Arc<MemoryFiles>,
    registry: &ContainerRegistry,
) -> Arc<dyn GameFiles> {
    let archives: Vec<String> = memory
        .paths()
        .filter(|path| registry.is_container_name(path))
        .cloned()
        .collect();
    if archives.is_empty() {
        return memory;
    }
    layer_archives(memory, &archives, registry)
}

/// [`open_memory_files_with`] for the built-in containers.
pub fn open_memory_files(memory: MemoryFiles) -> Arc<dyn GameFiles> {
    open_memory_files_with(memory, &ContainerRegistry::builtin())
}

/// `files` with each container directly in its root (sorted) that `registry`
/// claims read as a folder below it, as [`open_memory_files_with`] does: for
/// files that are listed but not held in a map, such as the APK's assets.
/// `files` itself when it has none.
pub fn mount_archives_with(
    files: Arc<dyn GameFiles>,
    registry: &ContainerRegistry,
) -> Arc<dyn GameFiles> {
    let archives: Vec<String> = files
        .list("")
        .into_iter()
        .filter(|name| registry.is_container_name(name))
        .collect();
    if archives.is_empty() {
        return files;
    }
    layer_archives(files, &archives, registry)
}

/// [`mount_archives_with`] for the built-in containers.
pub fn mount_archives(files: Arc<dyn GameFiles>) -> Arc<dyn GameFiles> {
    mount_archives_with(files, &ContainerRegistry::builtin())
}

/// `base` with the containers at `paths` of it mounted below.
pub(crate) fn layer_archives(
    base: Arc<dyn GameFiles>,
    paths: &[String],
    registry: &ContainerRegistry,
) -> Arc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(base.clone());
    for path in paths {
        let context = ContainerContext::new(path.as_str(), ContainerOrigin::Files)
            .with_executables_of(base.clone())
            .with_siblings_of(base.clone());
        // A base that offers the container as a source (a folder on disk) keeps it there.
        if let Some(source) = base.open_source(path) {
            files.mounted(path, registry.mount_source_in(&context, source));
            continue;
        }
        let Some(bytes) = base.read(path) else {
            continue;
        };
        files.mounted(path, registry.mount_in(&context, bytes));
    }
    Arc::new(files)
}

/// A `Data` directory on disk.
///
/// A name that is not there as asked is looked up ignoring case ([`resolve_ignoring_case`]). The
/// folders that took part in such a lookup are remembered by name, so that a game whose files
/// are in archives below this folder (every read of one misses here) does not list the folder
/// again for each of them; see `FolderIndex` for when a remembered folder is trusted.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct DirFiles {
    root: PathBuf,
    folders: Mutex<HashMap<PathBuf, FolderIndex>>,
    /// The paths [`Self::resolve`] found ignoring case, by the relative path asked for: while a
    /// found file is still there it is the answer, without the walk's look at every folder on
    /// the way.
    resolved: Mutex<HashMap<String, PathBuf>>,
}

/// A copy of the loose files has its own memory of the folders.
#[cfg(not(target_arch = "wasm32"))]
impl Clone for DirFiles {
    fn clone(&self) -> Self {
        Self::new(&self.root)
    }
}

/// Equal when both read the same folder.
#[cfg(not(target_arch = "wasm32"))]
impl PartialEq for DirFiles {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Eq for DirFiles {}

/// How many folders a [`DirFiles`] remembers.
#[cfg(not(target_arch = "wasm32"))]
const FOLDER_INDEX_MAX: usize = 64;

/// The most paths found ignoring case a [`DirFiles`] remembers; past it, it starts over.
#[cfg(not(target_arch = "wasm32"))]
const RESOLVED_MAX: usize = 4096;

/// How long a folder must have been left alone before its listing can be trusted: a change in
/// the same tick of the file system's clock as the listing (a FAT volume ticks every two
/// seconds) would leave the folder's time as it was.
#[cfg(not(target_arch = "wasm32"))]
const FOLDER_INDEX_SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// The entries of a folder by name ignoring case, as listed once.
///
/// It stands in for listing the folder again only while the folder's modification time is the
/// one it was listed at, and only when the folder had been left alone for
/// [`FOLDER_INDEX_SETTLE`] when it was listed. A folder that is being written to is therefore
/// always listed afresh: a file made after the listing, whatever the spelling of its name, is
/// found.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct FolderIndex {
    /// The folder's modification time when it was listed.
    modified: std::time::SystemTime,
    /// Whether the folder was settled when it was listed.
    settled: bool,
    /// The entries' names by lower-cased name, each list sorted.
    by_lower: HashMap<String, Vec<String>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FolderIndex {
    /// The entry `name` names: that spelling if the folder has it, else the first by sorted name
    /// that differs only in case ([`resolve_ignoring_case`]).
    fn pick(&self, name: &str) -> Option<&str> {
        let spellings = self.by_lower.get(&name.to_lowercase())?;
        spellings
            .iter()
            .find(|own| own.as_str() == name)
            .or_else(|| spellings.first())
            .map(String::as_str)
    }
}

/// What a remembered folder says of a name.
#[cfg(not(target_arch = "wasm32"))]
enum Remembered {
    /// The folder is not remembered, or not to be trusted any more.
    Unknown,
    /// The folder has no entry of that name, in any case.
    Absent,
    /// The folder's entry of that name.
    Entry(String),
}

#[cfg(not(target_arch = "wasm32"))]
impl DirFiles {
    /// Creates files that read from the folder `root`.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            folders: Mutex::new(HashMap::new()),
            resolved: Mutex::new(HashMap::new()),
        }
    }

    /// What the remembered listing of `folder` says of `name`, as long as `modified` (the
    /// folder's modification time now) is the one it was listed at.
    fn remembered(&self, folder: &Path, modified: std::time::SystemTime, name: &str) -> Remembered {
        let Ok(folders) = self.folders.lock() else {
            return Remembered::Unknown;
        };
        match folders
            .get(folder)
            .filter(|index| index.settled && index.modified == modified)
        {
            None => Remembered::Unknown,
            Some(index) => index
                .pick(name)
                .map_or(Remembered::Absent, |own| Remembered::Entry(own.to_owned())),
        }
    }

    /// Lists `folder` and remembers the listing. `None` when the folder cannot be listed.
    fn list_folder_index(&self, folder: &Path) -> Option<FolderIndex> {
        let modified = std::fs::metadata(folder)
            .and_then(|meta| meta.modified())
            .ok();
        let listed_at = std::time::SystemTime::now();
        let mut by_lower: HashMap<String, Vec<String>> = HashMap::new();
        for entry in std::fs::read_dir(folder).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            by_lower.entry(name.to_lowercase()).or_default().push(name);
        }
        by_lower.values_mut().for_each(|names| names.sort());
        // Without a time to compare there is nothing to trust the listing by.
        let modified = modified.unwrap_or(std::time::UNIX_EPOCH);
        let settled = modified != std::time::UNIX_EPOCH
            && modified
                .checked_add(FOLDER_INDEX_SETTLE)
                .is_some_and(|settled_at| settled_at <= listed_at);
        Some(FolderIndex {
            modified,
            settled,
            by_lower,
        })
    }

    /// The file at `relative` (`/`-separated) inside the folder, found as
    /// [`resolve_ignoring_case`] finds it, without listing a folder that was listed already and
    /// has not changed since.
    fn resolve(&self, relative: &str) -> Option<PathBuf> {
        let remembered = self
            .resolved
            .lock()
            .ok()
            .and_then(|resolved| resolved.get(relative).cloned());
        if let Some(found) = remembered.filter(|found| found.exists()) {
            return Some(found);
        }
        let found = self.walk(relative)?;
        if let Ok(mut resolved) = self.resolved.lock() {
            if resolved.len() >= RESOLVED_MAX {
                resolved.clear();
            }
            resolved.insert(relative.to_owned(), found.clone());
        }
        Some(found)
    }

    /// [`Self::resolve`] by walking the path a folder at a time.
    fn walk(&self, relative: &str) -> Option<PathBuf> {
        let mut found = self.root.clone();
        for name in relative.split('/').filter(|part| !part.is_empty()) {
            if name == ".." || name.contains(':') {
                return None;
            }
            let modified = std::fs::metadata(&found)
                .and_then(|meta| meta.modified())
                .ok();
            match modified.map(|modified| self.remembered(&found, modified, name)) {
                Some(Remembered::Absent) => return None,
                Some(Remembered::Entry(own)) => {
                    found = found.join(own);
                    continue;
                }
                Some(Remembered::Unknown) | None => {}
            }
            let exact = found.join(name);
            if exact.exists() {
                found = exact;
                continue;
            }
            let index = self.list_folder_index(&found)?;
            let own = index.pick(name).map(str::to_owned);
            if let Ok(mut folders) = self.folders.lock()
                && (folders.len() < FOLDER_INDEX_MAX || folders.contains_key(&found))
            {
                folders.insert(found.clone(), index);
            }
            found = found.join(own?);
        }
        Some(found)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl GameFiles for DirFiles {
    /// The file, or the one whose path differs only in case: the game's
    /// names come from a case-insensitive Windows disk.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        // A rooted path would make `join` drop `root` (and read from the host's own filesystem).
        let path = path.trim_start_matches('/');
        std::fs::read(self.root.join(path))
            .ok()
            .or_else(|| std::fs::read(self.resolve(path)?).ok())
    }

    /// The open file, found as [`DirFiles::read`] finds it; a path that steps out of the folder
    /// is not offered.
    fn open_source(&self, path: &str) -> Option<Arc<dyn ByteSource>> {
        let path = path.trim_start_matches('/');
        let inside = !path
            .split('/')
            .any(|part| part == ".." || part.contains(':'));
        let exact = inside
            .then(|| FileSource::open(&self.root.join(path)).ok())
            .flatten();
        let source = exact.or_else(|| FileSource::open(&self.resolve(path)?).ok())?;
        Some(Arc::new(source))
    }

    /// Sorted, so the choice among them is deterministic (`read_dir` order
    /// is not). Names that differ only in case are one entry, in the first
    /// spelling by sorted name: [`DirFiles::read`] finds either, and the game
    /// would otherwise see a file twice.
    fn list(&self, dir: &str) -> Vec<String> {
        let normal = data_path(dir);
        let dir = normal.trim_end_matches('/');
        let folder = Some(self.root.join(dir))
            .filter(|folder| folder.is_dir())
            .or_else(|| self.resolve(dir));
        let mut entries: Vec<String> = folder
            .and_then(|folder| std::fs::read_dir(folder).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                }
            })
            .collect();
        entries.sort();
        let mut seen = std::collections::HashSet::new();
        entries.retain(|entry| seen.insert(entry.to_lowercase()));
        entries
    }

    /// Walks the folders on disk by the names `read_dir` gives (which tell a folder from a file
    /// without asking the file system again), stopping at the limits of the walk by listing.
    fn has_protected_name(&self) -> Option<bool> {
        let mut pending = vec![self.root.clone()];
        let mut folders = 0usize;
        let mut entries = 0usize;
        while let Some(folder) = pending.pop() {
            if folders >= crate::refusal::WOLFX_WALK_MAX_FOLDERS {
                return Some(false);
            }
            folders += 1;
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                entries += 1;
                if entries > crate::refusal::WOLFX_WALK_MAX_ENTRIES {
                    return Some(false);
                }
                if is_wrapped_non_font(&entry.file_name().to_string_lossy()) {
                    return Some(true);
                }
                let is_folder = entry.file_type().is_ok_and(|kind| {
                    kind.is_dir() || (kind.is_symlink() && entry.path().is_dir())
                });
                if is_folder {
                    pending.push(entry.path());
                }
            }
        }
        Some(false)
    }
}

/// The files of `data_dir`: the loose files first, then each container in it
/// that `registry` claims (the `*.wolf` archives, sorted by name). `Data.wolf`
/// holds the `Data` folder itself; any other archive holds the folder of its
/// name, so `SE.wolf` is `SE/…`. A container that cannot be read is skipped
/// with a warning.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_dir_files_with(data_dir: &Path, registry: &ContainerRegistry) -> Arc<dyn GameFiles> {
    DirLayers::open(data_dir, registry).files(registry)
}

/// The containers directly in `dir` (sorted by path) that `registry` claims and `keep` accepts.
#[cfg(not(target_arch = "wasm32"))]
fn container_paths(
    dir: &Path,
    keep: impl Fn(&Path) -> bool,
    registry: &ContainerRegistry,
) -> Vec<PathBuf> {
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.to_str()
                .is_some_and(|name| registry.is_container_name(name))
                && keep(path)
        })
        .collect();
    archives.sort();
    archives
}

/// A container of a `Data` folder as [`DirLayers`] holds it.
#[cfg(not(target_arch = "wasm32"))]
enum DirContainer {
    /// A `.wolf` archive whose table was read.
    Wolf { path: PathBuf, archive: WolfArchive },
    /// A container of another format, opened when the layers are mounted.
    Other(PathBuf),
    /// A container that was refused when it was opened.
    Refused(Refusal),
}

/// The containers of a `Data` folder with their tables read: what mounting the folder
/// ([`open_dir_files_with`]) needs besides the loose files, as plain data. It needs no
/// [`ContainerRegistry`], so the tables can be read on a worker thread and mounted ([`Self::files`]) on the thread that
/// plays without reading them again; a mount opens each archive file again, which reads nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct DirLayers {
    data_dir: PathBuf,
    containers: Vec<DirContainer>,
    /// The game's executables, for the resolvers of the registry.
    executables: Arc<FolderExecutables>,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirLayers {
    /// Reads the table of each container directly in `data_dir` (sorted by path) that `registry`
    /// claims. A container that cannot be read is skipped with a warning.
    pub(crate) fn open(data_dir: &Path, registry: &ContainerRegistry) -> Self {
        let executables = Arc::new(FolderExecutables::new(executable_folders(data_dir)));
        let containers = container_paths(data_dir, |_| true, registry)
            .into_iter()
            .filter_map(|path| {
                let name = path.to_string_lossy().into_owned();
                // The archive stays on disk: its table is read now, a file's bytes when it is used.
                let source = match FileSource::open(&path) {
                    Ok(source) => source,
                    Err(error) => {
                        eprintln!("skipped archive {}: {error}", path.display());
                        return None;
                    }
                };
                match registry.open_wolf_table(&folder_context(&name, &executables), &source) {
                    Some(Ok(archive)) => Some(DirContainer::Wolf { path, archive }),
                    Some(Err(ContainerError::Refused(refusal))) => {
                        eprintln!("refused archive {name}: {refusal}");
                        Some(DirContainer::Refused(refusal))
                    }
                    Some(Err(error)) => {
                        eprintln!("skipped archive {name}: {error}");
                        None
                    }
                    None => Some(DirContainer::Other(path)),
                }
            })
            .collect();
        Self {
            data_dir: data_dir.to_path_buf(),
            containers,
            executables,
        }
    }

    /// The `Data` folder the layers are of.
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The files of the folder: the loose files first, then each container read as a folder.
    /// `registry` opens the containers that are not `.wolf` archives.
    pub(crate) fn files(&self, registry: &ContainerRegistry) -> Arc<dyn GameFiles> {
        let mut files = FallbackFiles::new();
        files.push(Arc::new(DirFiles::new(&self.data_dir)));
        for container in &self.containers {
            match container {
                DirContainer::Wolf { path, archive } => match FileSource::open(path) {
                    Ok(source) => files.push(Arc::new(WolfArchiveFiles::from_source(
                        archive.clone(),
                        Arc::new(source),
                        prefix_of_container(&path.to_string_lossy()),
                    ))),
                    Err(error) => eprintln!("skipped archive {}: {error}", path.display()),
                },
                DirContainer::Other(path) => files.mount_path(path, registry, &self.executables),
                DirContainer::Refused(refusal) => files.refuse(*refusal),
            }
        }
        // Last, so the record a copy or a package keeps among its files wins.
        files.push(Arc::new(ExeVersionFiles {
            folders: executable_folders(&self.data_dir),
        }));
        Arc::new(files)
    }
}

/// The folders the executable of the game whose data is `data_dir` is looked for in: beside
/// a `Data` folder, and `data_dir` itself when it is the game's folder, holding the
/// archives.
#[cfg(not(target_arch = "wasm32"))]
fn executable_folders(data_dir: &Path) -> Vec<PathBuf> {
    let beside = data_dir.parent().map(|parent| {
        if parent.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            parent.to_path_buf()
        }
    });
    let named_data = data_dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("data"));
    let holds_archives = !named_data
        && !data_dir.join("BasicData").is_dir()
        && ["Data.wolf", "BasicData.wolf", "basicdata.wolf"]
            .iter()
            .any(|archive| data_dir.join(archive).is_file());
    if holds_archives {
        return vec![data_dir.to_path_buf()];
    }
    beside.into_iter().chain([data_dir.to_path_buf()]).collect()
}

/// A layer that holds one file, [`EXE_VERSION_RECORD`], found when it is asked for: the
/// record in one of `folders`, else one made from the version resource of the game's
/// executable there. Nothing is run or written.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct ExeVersionFiles {
    folders: Vec<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl GameFiles for ExeVersionFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if path != EXE_VERSION_RECORD {
            return None;
        }
        let record = self
            .folders
            .iter()
            .find_map(|folder| std::fs::read(folder.join(EXE_VERSION_RECORD)).ok());
        record.or_else(|| {
            self.folders
                .iter()
                .flat_map(|folder| {
                    GAME_EXECUTABLES
                        .iter()
                        .filter_map(|name| resolve_ignoring_case(folder, name))
                        .chain(renamed_executables(folder))
                })
                .find_map(|exe| game_exe_version(&std::fs::read(exe).ok()?))
                .map(|version| version.to_record().into_bytes())
        })
    }

    fn list(&self, _dir: &str) -> Vec<String> {
        Vec::new()
    }

    fn has_protected_name(&self) -> Option<bool> {
        Some(false)
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        FolderExecutables::new(self.folders.clone()).open_executable(name)
    }
}

/// The root-level `.exe` files of `folder` that may be a game's own executable under another
/// name than `Game.exe`, in name order: helpers such as `Config.exe` are left out.
#[cfg(not(target_arch = "wasm32"))]
fn renamed_executables(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            name.to_ascii_lowercase().ends_with(".exe")
                && !GAME_EXECUTABLES
                    .iter()
                    .any(|game| name.eq_ignore_ascii_case(game))
                && !is_excluded_executable_name(name)
        })
        .collect();
    found.sort();
    found
}

/// The context of the container file `name` in a folder on disk, whose game has `executables`.
#[cfg(not(target_arch = "wasm32"))]
fn folder_context(name: &str, executables: &Arc<FolderExecutables>) -> ContainerContext {
    ContainerContext::new(name, ContainerOrigin::Folder)
        .with_executables(Arc::clone(executables) as Arc<dyn GameExecutables>)
        .with_siblings(Arc::new(FolderSiblings::of(Path::new(name))))
}

/// [`open_dir_files_with`] for the built-in containers.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_dir_files(data_dir: &Path) -> Arc<dyn GameFiles> {
    open_dir_files_with(data_dir, &ContainerRegistry::builtin())
}

/// Mounts onto `files` each container directly in `dir` (sorted by path) that
/// `registry` claims and `keep` accepts, skipping unreadable ones with a
/// warning.
#[cfg(not(target_arch = "wasm32"))]
fn push_dir_archives(
    files: &mut FallbackFiles,
    dir: &Path,
    keep: impl Fn(&Path) -> bool,
    registry: &ContainerRegistry,
) {
    let executables = Arc::new(FolderExecutables::new(executable_folders(dir)));
    for path in container_paths(dir, keep, registry) {
        files.mount_path(&path, registry, &executables);
    }
}

/// The container file `archive` as the `Data` tree. A file named `Data.<ext>`
/// (`Data.wolf`, ignoring case) is the root, with the containers beside it
/// mounted below as [`open_dir_files_with`] does (`SE.wolf` is `SE/…`), but no
/// loose files. Any other container is mounted alone as the root, whatever
/// its name. `None` if the container cannot be read.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_archive_files_with(
    archive: &Path,
    registry: &ContainerRegistry,
) -> Option<Arc<dyn GameFiles>> {
    // A container named `Data.<ext>` mounts as the root, so the file is
    // handed over under that name whatever it is called.
    let root_name = archive.extension().map_or_else(
        || "Data".to_owned(),
        |ext| format!("Data.{}", ext.to_string_lossy()),
    );
    let folder = archive
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let executables = Arc::new(FolderExecutables::new(executable_folders(folder)));
    let context = ContainerContext::new(root_name.as_str(), ContainerOrigin::Folder)
        .located_at(archive.to_string_lossy())
        .with_executables(executables)
        .with_siblings(Arc::new(FolderSiblings::of(archive)));
    let mounted = FileSource::open(archive)
        .map_err(|error| ContainerError::Unreadable(error.to_string()))
        .and_then(|source| registry.mount_source_in(&context, Arc::new(source)));
    let root = match mounted {
        Ok(files) => files,
        Err(ContainerError::Refused(refusal)) => {
            // Nothing to play, and the reason to tell the player.
            eprintln!("refused archive {}: {refusal}", archive.display());
            let mut refused = FallbackFiles::new();
            refused.refuse(refusal);
            return Some(Arc::new(refused));
        }
        Err(error) => {
            eprintln!("cannot read archive {}: {error}", archive.display());
            return None;
        }
    };
    let is_data = archive
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("Data.wolf"));
    let Some(dir) = archive.parent().filter(|_| is_data) else {
        return Some(root);
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    Some(beside_data_archive(root, archive, dir, registry))
}

/// The files of a `Data.wolf` given as the data: `root`, the archive mounted, then the other
/// containers in its folder `dir`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn beside_data_archive(
    root: Arc<dyn GameFiles>,
    archive: &Path,
    dir: &Path,
    registry: &ContainerRegistry,
) -> Arc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(root);
    push_dir_archives(
        &mut files,
        dir,
        |path| path.file_name() != archive.file_name(),
        registry,
    );
    files.push(Arc::new(ExeVersionFiles {
        folders: vec![dir.to_path_buf()],
    }));
    Arc::new(files)
}

/// [`open_archive_files_with`] for the built-in containers.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_archive_files(archive: &Path) -> Option<Arc<dyn GameFiles>> {
    open_archive_files_with(archive, &ContainerRegistry::builtin())
}

#[cfg(test)]
mod tests;
