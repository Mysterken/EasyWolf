//! The game's `Data` folder as the engine reads it: a virtual file system,
//! so hosts without a disk (the browser) serve the same files from memory.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_parsers::ByteSource;

use crate::containers::{ContainerError, ContainerRegistry};
#[cfg(not(target_arch = "wasm32"))]
use crate::file_source::FileSource;
use crate::refusal::Refusal;

/// Read-only access to a WOLF `Data` folder. Paths are relative to it and
/// `/`-separated (`MapData/SampleMapA.mps`); callers normalize the `\` of
/// WOLF paths first ([`data_path`]).
pub trait GameFiles: fmt::Debug {
    /// The bytes of the file at `path`; `None` when there is none.
    fn read(&self, path: &str) -> Option<Vec<u8>>;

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
    fn open_source(&self, _path: &str) -> Option<Rc<dyn ByteSource>> {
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
    data: Option<Rc<dyn GameFiles>>,
}

/// Equal when both read the same root and the same files.
#[cfg(not(target_arch = "wasm32"))]
impl PartialEq for DiskGameFolder {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && match (&self.data, &other.data) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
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
    pub fn with_data(root: impl Into<PathBuf>, data: Option<Rc<dyn GameFiles>>) -> Self {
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
}

#[cfg(not(target_arch = "wasm32"))]
impl wolf_core::SaveFiles for DiskGameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(file)?).ok()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        if is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = self.path(file) else {
            return false;
        };
        path.parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(path, bytes).is_ok()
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
            .filter(|name| name != "." && name != "..")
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
    written: RefCell<HashMap<String, Vec<u8>>>,
    data: Option<Rc<dyn GameFiles>>,
}

impl MemoryGameFolder {
    /// An empty folder whose `Data/...` files come from `data`.
    pub fn new(data: Option<Rc<dyn GameFiles>>) -> Self {
        Self {
            written: RefCell::default(),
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
            .borrow()
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .map(str::to_owned)
            .collect()
    }
}

impl wolf_core::SaveFiles for MemoryGameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.written
            .borrow()
            .get(&safe_relative_path(file)?)
            .cloned()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        if is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = safe_relative_path(file).filter(|path| !path.is_empty()) else {
            return false;
        };
        self.written.borrow_mut().insert(path, bytes.to_vec());
        true
    }

    fn list(&self, dir: &str) -> Vec<wolf_core::save::SaveFileInfo> {
        let Some(dir) = safe_relative_path(dir) else {
            return Vec::new();
        };
        let written = self.written.borrow();
        let mut files: Vec<_> = written
            .keys()
            .filter(|path| {
                path.rsplit_once('/')
                    .is_some_and(|(parent, _)| parent == dir)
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
    /// a folder of `Data`, the game files'. `None` when there are none.
    fn list_folder(&self, folder: &str) -> Option<Vec<String>> {
        let folder = safe_relative_path(folder)?;
        let mut names = self.written_names(&folder);
        if let Some(data) = &self.data {
            let listed = match folder.split_once('/') {
                Some((top, rest)) if top.eq_ignore_ascii_case("Data") => data.list(rest),
                None if folder.eq_ignore_ascii_case("Data") => data.list(""),
                _ => Vec::new(),
            };
            names.extend(
                listed
                    .iter()
                    .filter_map(|path| path.trim_end_matches('/').rsplit('/').next())
                    .map(str::to_owned),
            );
        }
        (!names.is_empty()).then(|| names.into_iter().collect())
    }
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

/// A `Data` folder held in memory, as the browser fetches it.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct MemoryFiles {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemoryFiles {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces the file at `path` (`\` or `/` separated; a leading
    /// `./` or `/` is dropped).
    pub fn insert(&mut self, path: &str, bytes: Vec<u8>) {
        let path = data_path(path);
        let path = path.trim_start_matches("./").trim_start_matches('/');
        self.files.insert(path.to_owned(), bytes);
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// The file names only: the bytes run to megabytes.
impl fmt::Debug for MemoryFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.files.keys()).finish()
    }
}

impl GameFiles for MemoryFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.files.values().map(Vec::capacity).sum()
    }

    /// Files directly inside `dir`, and the first level of its folders.
    fn list(&self, dir: &str) -> Vec<String> {
        list_in(&self.files, dir)
    }
}

/// [`GameFiles::list`] of a file table keyed by relative path: the files directly inside `dir`,
/// and the first level of its folders, sorted.
pub(crate) fn list_in<V>(files: &BTreeMap<String, V>, dir: &str) -> Vec<String> {
    let dir = dir.trim_end_matches('/');
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut entries: Vec<String> = files
        .range(prefix.clone()..)
        .map(|(path, _)| path)
        .take_while(|path| path.starts_with(&prefix))
        .map(|path| match path[prefix.len()..].split_once('/') {
            Some((folder, _)) => format!("{prefix}{folder}"),
            None => path.clone(),
        })
        .collect();
    entries.sort();
    entries.dedup();
    entries
}

/// The base data folder of a game that names no other.
pub const BASIC_DATA: &str = "BasicData";

/// `files` with its base data folder swapped for the first of `candidates`
/// (`-basic`, then `-basic2`) that exists in it and holds something; `files`
/// itself when none does, so a game falls back to `BasicData` as Game.exe
/// does. The game keeps asking for `BasicData/...`; the answers come from the
/// chosen folder, and its listing names its entries as `BasicData/...`.
pub fn use_basic_folder(files: Rc<dyn GameFiles>, candidates: &[&str]) -> Rc<dyn GameFiles> {
    let chosen = candidates
        .iter()
        .copied()
        .filter(|name| !name.eq_ignore_ascii_case(BASIC_DATA))
        .find(|name| !files.list(&data_path(name)).is_empty());
    match chosen {
        Some(folder) => Rc::new(BasicFolderFiles {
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
    inner: Rc<dyn GameFiles>,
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

    fn open_source(&self, path: &str) -> Option<Rc<dyn ByteSource>> {
        self.inner.open_source(&self.remap(path))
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
    layers: Vec<Rc<dyn GameFiles>>,
    refusal: Option<Refusal>,
}

impl FallbackFiles {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `layer` below the layers already pushed.
    pub fn push(&mut self, layer: Rc<dyn GameFiles>) {
        self.layers.push(layer);
    }

    /// Notes that a container of the game was refused; the first refusal
    /// stands.
    pub fn refuse(&mut self, refusal: Refusal) {
        self.refusal.get_or_insert(refusal);
    }

    /// Notes what mounting a container did, warning of what could not be read.
    fn mounted(&mut self, name: &str, mounted: Result<Rc<dyn GameFiles>, ContainerError>) {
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
    layers: Vec<Rc<dyn GameFiles>>,
    /// Per layer: the lower-case path of an entry its listings showed and the path as that layer
    /// spells it.
    spellings: RefCell<Vec<HashMap<String, String>>>,
}

impl LayeredFiles {
    /// The layers, topmost first.
    pub fn new(layers: Vec<Rc<dyn GameFiles>>) -> Self {
        let spellings = RefCell::new(vec![HashMap::new(); layers.len()]);
        Self { layers, spellings }
    }

    /// How layer `at` spells `path`, when a listing of it showed that spelling.
    fn spelling(&self, at: usize, path: &str) -> Option<String> {
        self.spellings
            .borrow()
            .get(at)?
            .get(&path.to_lowercase())
            .cloned()
    }
}

impl GameFiles for LayeredFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.layers.iter().enumerate().find_map(|(at, layer)| {
            layer.read(path).or_else(|| {
                let own = self.spelling(at, path).filter(|own| own != path)?;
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
        let mut spellings = self.spellings.borrow_mut();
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
) -> Rc<dyn GameFiles> {
    open_shared_memory_files_with(Rc::new(memory), registry)
}

/// [`open_memory_files_with`] for files that stay shared, so that the same
/// files can be opened again when the registry's archive key changes.
pub fn open_shared_memory_files_with(
    memory: Rc<MemoryFiles>,
    registry: &ContainerRegistry,
) -> Rc<dyn GameFiles> {
    let archives: Vec<String> = memory
        .files
        .keys()
        .filter(|path| registry.is_container_name(path))
        .cloned()
        .collect();
    if archives.is_empty() {
        return memory;
    }
    layer_archives(memory, &archives, registry)
}

/// [`open_memory_files_with`] for the built-in containers.
pub fn open_memory_files(memory: MemoryFiles) -> Rc<dyn GameFiles> {
    open_memory_files_with(memory, &ContainerRegistry::builtin())
}

/// `files` with each container directly in its root (sorted) that `registry`
/// claims read as a folder below it, as [`open_memory_files_with`] does: for
/// files that are listed but not held in a map, such as the APK's assets.
/// `files` itself when it has none.
pub fn mount_archives_with(
    files: Rc<dyn GameFiles>,
    registry: &ContainerRegistry,
) -> Rc<dyn GameFiles> {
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
pub fn mount_archives(files: Rc<dyn GameFiles>) -> Rc<dyn GameFiles> {
    mount_archives_with(files, &ContainerRegistry::builtin())
}

/// `base` with the containers at `paths` of it mounted below.
pub(crate) fn layer_archives(
    base: Rc<dyn GameFiles>,
    paths: &[String],
    registry: &ContainerRegistry,
) -> Rc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(base.clone());
    for path in paths {
        // A base that offers the container as a source (a folder on disk) keeps it there.
        if let Some(source) = base.open_source(path) {
            files.mounted(path, registry.mount_source(path, source));
            continue;
        }
        let Some(bytes) = base.read(path) else {
            continue;
        };
        files.mounted(path, registry.mount(path, bytes));
    }
    Rc::new(files)
}

/// A `Data` directory on disk.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirFiles {
    root: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirFiles {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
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
            .or_else(|| std::fs::read(resolve_ignoring_case(&self.root, path)?).ok())
    }

    /// The open file, found as [`DirFiles::read`] finds it; a path that steps out of the folder
    /// is not offered.
    fn open_source(&self, path: &str) -> Option<Rc<dyn ByteSource>> {
        let path = path.trim_start_matches('/');
        let inside = !path
            .split('/')
            .any(|part| part == ".." || part.contains(':'));
        let exact = inside
            .then(|| FileSource::open(&self.root.join(path)).ok())
            .flatten();
        let source =
            exact.or_else(|| FileSource::open(&resolve_ignoring_case(&self.root, path)?).ok())?;
        Some(Rc::new(source))
    }

    /// Sorted, so the choice among them is deterministic (`read_dir` order
    /// is not). Names that differ only in case are one entry, in the first
    /// spelling by sorted name: [`DirFiles::read`] finds either, and the game
    /// would otherwise see a file twice.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = dir.trim_start_matches('/');
        let folder = Some(self.root.join(dir))
            .filter(|folder| folder.is_dir())
            .or_else(|| resolve_ignoring_case(&self.root, dir));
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
}

/// The files of `data_dir`: the loose files first, then each container in it
/// that `registry` claims (the `*.wolf` archives, sorted by name). `Data.wolf`
/// holds the `Data` folder itself; any other archive holds the folder of its
/// name, so `SE.wolf` is `SE/…`. A container that cannot be read is skipped
/// with a warning.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_dir_files_with(data_dir: &Path, registry: &ContainerRegistry) -> Rc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(Rc::new(DirFiles::new(data_dir)));
    push_dir_archives(&mut files, data_dir, |_| true, registry);
    Rc::new(files)
}

/// [`open_dir_files_with`] for the built-in containers.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_dir_files(data_dir: &Path) -> Rc<dyn GameFiles> {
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
    for path in archives {
        let name = path.to_string_lossy();
        // The archive stays on disk: its table is read now, a file's bytes when it is used.
        match FileSource::open(&path) {
            Ok(source) => files.mounted(&name, registry.mount_source(&name, Rc::new(source))),
            Err(error) => eprintln!("skipped archive {}: {error}", path.display()),
        }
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
) -> Option<Rc<dyn GameFiles>> {
    // A container named `Data.<ext>` mounts as the root, so the file is
    // handed over under that name whatever it is called.
    let root_name = archive.extension().map_or_else(
        || "Data".to_owned(),
        |ext| format!("Data.{}", ext.to_string_lossy()),
    );
    let mounted = FileSource::open(archive)
        .map_err(|error| ContainerError::Unreadable(error.to_string()))
        .and_then(|source| registry.mount_source(&root_name, Rc::new(source)));
    let root = match mounted {
        Ok(files) => files,
        Err(ContainerError::Refused(refusal)) => {
            // Nothing to play, and the reason to tell the player.
            eprintln!("refused archive {}: {refusal}", archive.display());
            let mut refused = FallbackFiles::new();
            refused.refuse(refusal);
            return Some(Rc::new(refused));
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
    let mut files = FallbackFiles::new();
    files.push(root);
    push_dir_archives(
        &mut files,
        dir,
        |path| path.file_name() != archive.file_name(),
        registry,
    );
    Some(Rc::new(files))
}

/// [`open_archive_files_with`] for the built-in containers.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_archive_files(archive: &Path) -> Option<Rc<dyn GameFiles>> {
    open_archive_files_with(archive, &ContainerRegistry::builtin())
}

#[cfg(test)]
mod tests {
    #[test]
    fn data_path_drops_a_leading_separator() {
        assert_eq!(
            data_path(r"\Material\Disclaimer.png"),
            "Material/Disclaimer.png"
        );
        assert_eq!(data_path(r"\\Material\Title.png"), "Material/Title.png");
        assert_eq!(data_path("./Material/Title.png"), "Material/Title.png");
        assert_eq!(data_path(r"MapChip\a.png"), "MapChip/a.png");
        assert_eq!(data_path(""), "");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_rooted_path_reads_inside_the_data_folder() {
        let root = std::env::temp_dir().join(format!("easywolf-rooted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Material")).unwrap();
        std::fs::write(root.join("Material/Disclaimer.png"), b"png").unwrap();
        let files = DirFiles::new(&root);
        assert_eq!(
            files.read("/Material/Disclaimer.png"),
            Some(b"png".to_vec())
        );
        assert_eq!(
            files.read(&data_path(r"\Material\Disclaimer.png")),
            Some(b"png".to_vec())
        );
        assert!(files.open_source("/Material/Disclaimer.png").is_some());
        assert_eq!(files.list("/Material"), ["Material/Disclaimer.png"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    #[test]
    fn a_refused_archive_is_noted_and_the_rest_of_the_game_still_reads() {
        use wolf_parsers::archive_fixture::{stored_v3_archive, stored_v3_archive_with_password};
        let mut memory = MemoryFiles::new();
        memory.insert("BasicData/Game.dat", b"loose".to_vec());
        memory.insert("SE.wolf", stored_v3_archive(&[("Step.ogg", b"OggS")]));
        memory.insert(
            "BGM.wolf",
            stored_v3_archive_with_password(&[("Song.ogg", b"OggS")], b"synthetic"),
        );
        let files = open_memory_files(memory.clone());
        assert_eq!(files.refusal(), Some(Refusal::NeedsKey));
        assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
        assert_eq!(files.read("BGM/Song.ogg"), None);

        let registry = ContainerRegistry::builtin().with_game_passphrase(b"synthetic".to_vec());
        let files = open_memory_files_with(memory, &registry);
        assert_eq!(files.refusal(), None);
        assert_eq!(files.read("BGM/Song.ogg"), Some(b"OggS".to_vec()));
    }

    fn version_files() -> Rc<dyn GameFiles> {
        let mut memory = MemoryFiles::new();
        memory.insert("BGM/Version.txt", b"07569\r\n".to_vec());
        memory.insert("Items/Version.txt", b"07606\r\n".to_vec());
        Rc::new(memory)
    }

    #[test]
    fn safe_relative_paths_stay_inside_the_folder() {
        assert_eq!(
            safe_relative_path("Data\\BGM\\a.txt").unwrap(),
            "Data/BGM/a.txt"
        );
        assert_eq!(safe_relative_path("./Save//x.sav").unwrap(), "Save/x.sav");
        assert_eq!(safe_relative_path("../x"), None);
        assert_eq!(safe_relative_path("C:/x"), None);
        assert_eq!(
            data_rest("data/BGM/Version.txt").as_deref(),
            Some("BGM/Version.txt")
        );
        assert_eq!(data_rest("Data"), None);
        assert_eq!(data_rest("Data/"), None);
        assert_eq!(data_rest("Save/Data/x"), None);
    }

    #[test]
    fn rooted_paths_are_refused_whatever_they_name() {
        for rooted in [
            "/etc/passwd",
            "\\Save\\x.sav",
            "C:\\x.sav",
            "c:x",
            "\\\\host\\share\\x",
        ] {
            assert!(is_rooted_path(rooted), "{rooted}");
            assert_eq!(safe_relative_path(rooted), None, "{rooted}");
        }
        for relative in ["Save/x.sav", "Save\\x.sav", "x", "", "a"] {
            assert!(!is_rooted_path(relative), "{relative}");
        }
    }

    #[test]
    fn the_manuals_forbidden_tokens_stop_a_write() {
        for token in [
            "//", "\\\\", "..", "./", ".\\", "%", ":", "*", "?", "\"", "<", ">", "|",
        ] {
            assert!(
                is_forbidden_write_path(&format!("Save/a{token}b.sav")),
                "{token:?}"
            );
        }
        for path in ["/x.sav", "\\x.sav", "C:\\x.sav", "../x.sav", "Save/../x"] {
            assert!(is_forbidden_write_path(path), "{path}");
        }
        for path in ["Save/x.sav", "Save\\システム.sav", "system.sav", "a.b/c.d"] {
            assert!(!is_forbidden_write_path(path), "{path}");
        }
    }

    #[test]
    fn a_memory_folder_refuses_to_write_outside_or_with_forbidden_tokens() {
        use wolf_core::SaveFiles;
        let folder = MemoryGameFolder::new(None);
        for path in [
            "/x.sav",
            "C:\\x.sav",
            "../x.sav",
            "Save//x.sav",
            "a|b.sav",
            "Save/*.sav",
        ] {
            assert!(!folder.write(path, b"x"), "{path}");
        }
        assert!(folder.write("Save\\ok.sav", b"x"));
        assert_eq!(folder.read("Save/ok.sav").as_deref(), Some(&b"x"[..]));
        // A read stays forgiving about a leading ./ and doubled slashes.
        assert!(folder.write("Save/y.sav", b"y"));
        assert_eq!(folder.read("./Save//y.sav").as_deref(), Some(&b"y"[..]));
        assert_eq!(folder.read("/Save/y.sav"), None, "rooted");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_disk_folder_never_leaves_its_root() {
        use wolf_core::SaveFiles;
        let root = std::env::temp_dir().join(format!("easywolf-vfs-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("easywolf-vfs-out-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&outside, b"secret").unwrap();
        let folder = DiskGameFolder::new(&root);
        let absolute = outside.to_string_lossy().into_owned();
        for path in [
            absolute.as_str(),
            "../easywolf-escape.sav",
            "Save/../../x",
            "C:\\x",
        ] {
            assert!(!folder.write(path, b"pwned"), "{path}");
            assert_eq!(folder.read(path), None, "{path}");
        }
        assert_eq!(std::fs::read(&outside).unwrap(), b"secret");
        assert!(folder.write("Save/ok.sav", b"fine"));
        assert_eq!(folder.read("Save/ok.sav").as_deref(), Some(&b"fine"[..]));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn the_basic_folder_flags_swap_basic_data_for_the_first_folder_that_exists() {
        let mut memory = MemoryFiles::new();
        memory.insert("BasicData/Game.dat", b"original".to_vec());
        memory.insert("BasicData/Only.dat", b"only".to_vec());
        memory.insert("BasicD2/Game.dat", b"patched".to_vec());
        memory.insert("Other/Game.dat", b"other".to_vec());
        memory.insert("MapData/a.mps", b"map".to_vec());
        let files: Rc<dyn GameFiles> = Rc::new(memory);
        let read = |files: &Rc<dyn GameFiles>, path: &str| files.read(path);

        // `-basic` names a folder that exists: BasicData reads from it.
        let swapped = use_basic_folder(files.clone(), &["BasicD2", "Other", "BasicData"]);
        assert_eq!(
            read(&swapped, "BasicData/Game.dat").as_deref(),
            Some(&b"patched"[..])
        );
        assert_eq!(
            read(&swapped, "basicdata/Game.dat").as_deref(),
            Some(&b"patched"[..])
        );
        // A file only the original holds is not found: the folder replaces it.
        assert_eq!(read(&swapped, "BasicData/Only.dat"), None);
        // Other folders are untouched, and the listing keeps the name asked.
        assert_eq!(
            read(&swapped, "MapData/a.mps").as_deref(),
            Some(&b"map"[..])
        );
        assert_eq!(swapped.list("BasicData"), ["BasicData/Game.dat"]);
        // The folder spelled as itself still reads.
        assert_eq!(
            read(&swapped, "BasicD2/Game.dat").as_deref(),
            Some(&b"patched"[..])
        );

        // `-basic` is missing, `-basic2` exists.
        let second = use_basic_folder(files.clone(), &["Missing", "Other", "BasicData"]);
        assert_eq!(
            read(&second, "BasicData/Game.dat").as_deref(),
            Some(&b"other"[..])
        );

        // Both missing, or none given: BasicData itself.
        for candidates in [
            &["Missing", "AlsoMissing", "BasicData"][..],
            &["BasicData"][..],
            &[][..],
        ] {
            let same = use_basic_folder(files.clone(), candidates);
            assert_eq!(
                read(&same, "BasicData/Game.dat").as_deref(),
                Some(&b"original"[..])
            );
        }
    }

    #[test]
    fn a_disk_folder_reads_packed_data_files_unless_a_loose_one_exists() {
        use wolf_core::StringHost;
        let root = std::env::temp_dir().join(format!("easywolf-data-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Data/Items")).unwrap();
        std::fs::write(root.join("Data/Items/Version.txt"), b"loose").unwrap();
        let folder = DiskGameFolder::with_data(&root, Some(version_files()));
        assert_eq!(
            folder.read_file("Data/BGM/Version.txt"),
            Some(b"07569\r\n".to_vec()),
            "absent on disk: from the game's files"
        );
        assert_eq!(
            folder.read_file("data\\BGM\\Version.txt"),
            Some(b"07569\r\n".to_vec()),
            "WOLF spelling"
        );
        assert_eq!(
            folder.read_file("Data/Items/Version.txt"),
            Some(b"loose".to_vec()),
            "a loose file wins"
        );
        assert_eq!(folder.read_file("Data/Nope.txt"), None);
        assert_eq!(folder.read_file("Other/BGM/Version.txt"), None);
        assert_eq!(
            DiskGameFolder::new(&root).read_file("Data/BGM/Version.txt"),
            None
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_memory_folder_keeps_writes_and_reads_packed_data_files() {
        use wolf_core::{SaveFiles, StringHost};
        let folder = MemoryGameFolder::new(Some(version_files()));
        assert_eq!(
            folder.read_file("Data/Items/Version.txt"),
            Some(b"07606\r\n".to_vec())
        );
        assert!(folder.write_file("Save/SaveData01.sav", b"save"));
        assert!(folder.write_file("Data/Items/Version.txt", b"override"));
        assert_eq!(
            StringHost::read_file(&folder, "Save\\SaveData01.sav"),
            Some(b"save".to_vec())
        );
        assert_eq!(
            folder.read_file("Data/Items/Version.txt"),
            Some(b"override".to_vec()),
            "a written file wins"
        );
        assert!(!folder.write_file("../escape", b"x"));
        assert!(!folder.write_file("", b"x"));
        let listed: Vec<_> = SaveFiles::list(&folder, "Save")
            .into_iter()
            .map(|info| info.name)
            .collect();
        assert_eq!(listed, ["Save/SaveData01.sav"]);
        assert_eq!(
            folder.list_folder("Save"),
            Some(vec!["SaveData01.sav".to_owned()])
        );
        assert_eq!(
            folder.list_folder("Data"),
            Some(vec!["BGM".to_owned(), "Items".to_owned()])
        );
        assert_eq!(folder.list_folder("Missing"), None);
        assert_eq!(
            MemoryGameFolder::default().read_file("Data/BGM/Version.txt"),
            None
        );
    }

    #[test]
    fn paths_resolve_ignoring_case_on_a_case_sensitive_disk() {
        // The v2 game asks for `SystemFile/タイトル1.png` where the
        // disk has `Systemfile/タイトル1.PNG` (Windows never minded).
        let root = std::env::temp_dir().join(format!("easywolf-case-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Systemfile")).unwrap();
        std::fs::write(root.join("Systemfile/Title.PNG"), b"x").unwrap();
        std::fs::write(root.join("Exact.dat"), b"x").unwrap();
        let resolve = |path| resolve_ignoring_case(&root, path);
        assert_eq!(resolve("Exact.dat"), Some(root.join("Exact.dat")));
        assert_eq!(
            resolve("SystemFile/title.png"),
            Some(root.join("Systemfile/Title.PNG"))
        );
        assert_eq!(resolve("SystemFile/Missing.png"), None);
        assert_eq!(resolve("Nowhere/Title.png"), None);
        assert_eq!(resolve("../Exact.dat"), None, "stays inside the folder");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A player edits a shared folder by hand, on a case-sensitive disk: a patch copied beside the
    /// original with other casing makes two files whose names differ only in case.
    #[test]
    fn two_spellings_of_one_name_read_and_list_deterministically() {
        let root = std::env::temp_dir().join(format!("easywolf-twin-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::write(root.join("Data/CommonEvent.dat"), b"original").unwrap();
        std::fs::write(root.join("Data/commonevent.dat"), b"patch").unwrap();
        std::fs::write(root.join("Data/Other.dat"), b"x").unwrap();
        let files = DirFiles::new(&root);
        // The exact spelling wins, whichever it is.
        assert_eq!(
            files.read("Data/CommonEvent.dat"),
            Some(b"original".to_vec())
        );
        assert_eq!(files.read("Data/commonevent.dat"), Some(b"patch".to_vec()));
        // A third spelling takes the first by sorted name, the same every time.
        for _ in 0..3 {
            assert_eq!(
                files.read("Data/COMMONEVENT.DAT"),
                Some(b"original".to_vec())
            );
        }
        // The listing has one entry per name folded to lower case, in the first sorted spelling.
        assert_eq!(
            files.list("Data"),
            vec!["Data/CommonEvent.dat", "Data/Other.dat"]
        );
        // The folder itself in two spellings: the exact one lists its own files, and the root
        // lists the name once.
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/Extra.dat"), b"y").unwrap();
        assert_eq!(files.list(""), vec!["Data"]);
        assert_eq!(files.list("data"), vec!["data/Extra.dat"]);
        assert_eq!(
            files.list("DATA"),
            vec!["DATA/CommonEvent.dat", "DATA/Other.dat"]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn normalizes_wolf_paths() {
        assert_eq!(
            data_path(r"MapChip\[Base]Chip.png"),
            "MapChip/[Base]Chip.png"
        );
        assert_eq!(join("MapChip", r"Sub\A.png"), "MapChip/Sub/A.png");
    }

    #[test]
    fn memory_files_read_back_by_normalized_path() {
        let mut files = MemoryFiles::new();
        assert!(files.is_empty());
        files.insert(r"BasicData\Game.dat", vec![1, 2]);
        files.insert("./MapData/A.mps", vec![3]);
        files.insert("/MapData/A.mps", vec![4]);
        assert_eq!(files.len(), 2);
        assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1, 2]));
        assert_eq!(files.read("MapData/A.mps"), Some(vec![4]), "replaced");
        assert_eq!(files.read("MapData/B.mps"), None);
        assert_eq!(
            format!("{files:?}"),
            r#"{"BasicData/Game.dat", "MapData/A.mps"}"#
        );
    }

    #[test]
    fn memory_files_list_one_level() {
        let mut files = MemoryFiles::new();
        for path in [
            "MapData/B.mps",
            "MapData/A.mps",
            "MapData/Old/C.mps",
            "MapData/Old/D.mps",
            "MapDataX/E.mps",
            "Picture/F.png",
        ] {
            files.insert(path, Vec::new());
        }
        assert_eq!(
            files.list("MapData"),
            vec!["MapData/A.mps", "MapData/B.mps", "MapData/Old"]
        );
        assert_eq!(files.list("MapData/"), files.list("MapData"));
        assert!(files.list("CharaChip").is_empty());
    }

    #[test]
    fn memory_files_list_the_root() {
        let mut files = MemoryFiles::new();
        for path in ["B.ttf", "A.ttf", "MapData/C.mps", "MapData/D.mps"] {
            files.insert(path, Vec::new());
        }
        assert_eq!(files.list(""), vec!["A.ttf", "B.ttf", "MapData"]);
    }

    fn memory(paths: &[&str]) -> MemoryFiles {
        let mut files = MemoryFiles::new();
        for path in paths {
            files.insert(path, path.as_bytes().to_vec());
        }
        files
    }

    #[test]
    fn fallback_reads_the_first_layer_that_has_the_file() {
        let mut files = FallbackFiles::new();
        files.push(Rc::new(memory(&["Loose/a.txt"])));
        let mut shadow = memory(&["Loose/b.txt"]);
        shadow.insert("Loose/a.txt", b"shadowed".to_vec());
        files.push(Rc::new(shadow));
        assert_eq!(files.read("Loose/a.txt"), Some(b"Loose/a.txt".to_vec()));
        assert_eq!(files.read("Loose/b.txt"), Some(b"Loose/b.txt".to_vec()));
        assert_eq!(files.read("Loose/c.txt"), None);
        assert_eq!(FallbackFiles::new().read("Loose/a.txt"), None);
    }

    #[test]
    fn fallback_lists_merge_sorted_without_duplicates() {
        let mut files = FallbackFiles::new();
        files.push(Rc::new(memory(&["SE/b.ogg", "SE/a.ogg", "Font.ttf"])));
        files.push(Rc::new(memory(&["SE/c.ogg", "SE/a.ogg", "MapData/A.mps"])));
        assert_eq!(files.list("SE"), ["SE/a.ogg", "SE/b.ogg", "SE/c.ogg"]);
        assert_eq!(files.list(""), ["Font.ttf", "MapData", "SE"]);
        assert!(files.list("Picture").is_empty());
    }

    #[test]
    fn memory_without_archives_is_served_as_it_is() {
        let files = open_memory_files(memory(&["BasicData/Game.dat", "SE/a.ogg"]));
        assert_eq!(
            files.read("BasicData/Game.dat"),
            Some(b"BasicData/Game.dat".to_vec())
        );
        assert_eq!(files.list("SE"), ["SE/a.ogg"]);
    }

    #[test]
    fn unreadable_memory_archives_are_skipped_and_loose_files_still_read() {
        let mut files = memory(&["MapChip/Loose.png"]);
        files.insert("Broken.WOLF", b"not an archive".to_vec());
        files.insert("Sub/Data.wolf", b"nor this".to_vec());
        let files = open_memory_files(files);
        assert_eq!(
            files.read("MapChip/Loose.png"),
            Some(b"MapChip/Loose.png".to_vec())
        );
        assert_eq!(files.read("Broken/anything.ogg"), None);
    }

    /// The UTF-8 3.x game ships `Data/SE.wolf` (`.targets/v300_utf8`, not checked in).
    fn v300_utf8_se() -> Option<Vec<u8>> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v300_utf8/Data/SE.wolf");
        let bytes = std::fs::read(&path).ok();
        if bytes.is_none() {
            eprintln!("skipped: {} not found", path.display());
        }
        bytes
    }

    #[test]
    fn memory_archives_mount_by_file_stem_below_loose_files() {
        let Some(archive) = v300_utf8_se() else {
            return;
        };
        let sound = "SE/BGS_Amusementpark_Outside.ogg";
        for path in ["SE.wolf", "Data/se.WOLF"] {
            let mut files = memory(&["BasicData/Game.dat"]);
            files.insert(path, archive.clone());
            let files = open_memory_files(files);
            assert!(files.read(sound).unwrap().starts_with(b"OggS"), "{path}");
            assert!(files.list("SE").contains(&sound.to_owned()), "{path}");
            assert_eq!(
                files.read("BasicData/Game.dat"),
                Some(b"BasicData/Game.dat".to_vec())
            );
        }
        // A loose file shadows the same file inside the archive.
        let mut files = memory(&[]);
        files.insert("SE.wolf", archive);
        files.insert(sound, b"loose".to_vec());
        assert_eq!(
            open_memory_files(files).read(sound),
            Some(b"loose".to_vec())
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_folder_lists_its_files_with_their_times_and_stays_inside_the_root() {
        let dir = std::env::temp_dir().join(format!("easywolf-savelist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Save/Nested")).unwrap();
        std::fs::write(dir.join("Save/SaveData01.sav"), b"a").unwrap();
        std::fs::write(dir.join("Save/System.sav"), b"b").unwrap();
        let mut listed = list_save_folder(&dir, "Save");
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = listed.iter().map(|info| info.name.as_str()).collect();
        assert_eq!(names, ["Save/SaveData01.sav", "Save/System.sav"]);
        assert!(listed.iter().all(|info| info.modified.is_some()));
        // The root itself lists without a prefix; a folder that steps out, or
        // names a drive, lists nothing.
        assert!(list_save_folder(&dir, "").is_empty());
        assert!(list_save_folder(&dir, "../Save").is_empty());
        assert!(list_save_folder(&dir, "C:/Save").is_empty());
        assert!(list_save_folder(&dir, "Missing").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn saves_are_written_under_the_folder_and_read_back() {
        use wolf_core::SaveFiles;
        let dir = std::env::temp_dir().join(format!("easywolf-diskgame-{}", std::process::id()));
        let folder = DiskGameFolder::new(dir.clone());
        assert_eq!(folder.root(), dir);
        assert_eq!(SaveFiles::read(&folder, "Save/SaveData01.sav"), None);
        assert!(SaveFiles::write(&folder, "Save\\SaveData01.sav", b"slot"));
        assert_eq!(
            std::fs::read(dir.join("Save/SaveData01.sav")).unwrap(),
            b"slot"
        );
        assert_eq!(
            SaveFiles::read(&folder, "Save/SaveData01.sav"),
            Some(b"slot".to_vec())
        );
        let listed = SaveFiles::list(&folder, "Save");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Save/SaveData01.sav");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn names_outside_the_folder_are_refused() {
        use wolf_core::{SaveFiles, StringHost};
        let dir = std::env::temp_dir().join(format!("easywolf-diskjail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = DiskGameFolder::new(dir.join("game"));
        for name in [
            "../escape.sav",
            "Save/../../escape.sav",
            "..\\escape.sav",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            "C:evil",
        ] {
            assert!(!SaveFiles::write(&folder, name, b"x"), "{name}");
            assert_eq!(SaveFiles::read(&folder, name), None, "{name}");
            assert!(!folder.write_file(name, b"x"), "{name}");
            assert_eq!(folder.read_file(name), None, "{name}");
        }
        assert!(!dir.join("escape.sav").exists());
        assert!(!dir.join("game").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn text_files_share_the_folder() {
        use wolf_core::StringHost;
        let dir = std::env::temp_dir().join(format!("easywolf-disktext-{}", std::process::id()));
        let folder = DiskGameFolder::new(dir.clone());
        assert!(folder.write_file("Data\\note.txt", b"hello"));
        assert_eq!(folder.read_file("Data/note.txt"), Some(b"hello".to_vec()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_measures_the_sound_files_it_reads() {
        use wolf_core::StringHost;
        let folder = MemoryGameFolder::new(None);
        // 8-bit mono at 8 kHz: 8000 bytes a second, 12000 bytes of samples.
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes());
        wav.extend(8000u32.to_le_bytes());
        wav.extend([1, 0, 8, 0]);
        wav.extend(b"data");
        wav.extend(12_000u32.to_le_bytes());
        wav.extend(vec![0; 12_000]);
        assert!(folder.write_file("Sound/beep.wav", &wav));
        assert_eq!(folder.sound_duration_ms("Sound/beep.wav"), Some(1500));
        assert_eq!(folder.sound_duration_ms("Sound/none.wav"), None);
        // Without a `Game.dat` there is no title.
        assert_eq!(folder.game_title(), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn folders_list_their_entries_by_name_and_refuse_the_rest() {
        use wolf_core::StringHost;
        let dir = std::env::temp_dir().join(format!("easywolf-disklist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Save/Sub")).unwrap();
        std::fs::create_dir_all(dir.join("Empty")).unwrap();
        std::fs::write(dir.join("Save/b.sav"), b"b").unwrap();
        std::fs::write(dir.join("Save/a.sav"), b"a").unwrap();
        let folder = DiskGameFolder::new(dir.clone());
        assert_eq!(
            folder.list_folder("Save"),
            Some(vec![
                "Sub".to_owned(),
                "a.sav".to_owned(),
                "b.sav".to_owned()
            ])
        );
        assert_eq!(folder.list_folder("Save\\Sub"), Some(Vec::new()));
        assert_eq!(folder.list_folder("Empty"), Some(Vec::new()));
        assert_eq!(folder.list_folder("Missing"), None);
        assert_eq!(folder.list_folder("Save/a.sav"), None, "a file");
        assert_eq!(folder.list_folder("../"), None, "outside the folder");
        assert_eq!(folder.list_folder("/etc"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn directory_archives_mount_below_the_loose_files() {
        let dir = std::env::temp_dir().join(format!("easywolf-hostdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("MapChip")).unwrap();
        std::fs::write(dir.join("MapChip/Loose.png"), b"png").unwrap();
        std::fs::write(dir.join("Broken.WOLF"), b"not an archive").unwrap();
        let files = open_dir_files(&dir);
        assert_eq!(files.read("mapchip/loose.png"), Some(b"png".to_vec()));
        assert_eq!(files.read("Broken/anything.ogg"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn root_archives_mount_below_any_files() {
        let plain: Rc<dyn GameFiles> = Rc::new(memory(&["BasicData/Game.dat"]));
        let same = mount_archives(plain);
        assert_eq!(same.list(""), ["BasicData"]);
        let Some(archive) = v300_utf8_se() else {
            return;
        };
        let sound = "SE/BGS_Amusementpark_Outside.ogg";
        let mut loose = memory(&["Sub/Nested.wolf"]);
        loose.insert("SE.wolf", archive);
        loose.insert("Broken.wolf", b"not an archive".to_vec());
        let files = mount_archives(Rc::new(loose));
        assert!(files.read(sound).unwrap().starts_with(b"OggS"));
        assert_eq!(files.read("Broken/anything.ogg"), None);
    }

    /// A folder under the system temp folder, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "easywolf-layered-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn base_game() -> MemoryFiles {
        let mut base = MemoryFiles::new();
        base.insert("BasicData/Game.dat", b"base game".to_vec());
        base.insert("BasicData/CommonEvent.dat", b"base common".to_vec());
        base.insert("MapData/Town.mps", b"base town".to_vec());
        base.insert("MapData/Cave.mps", b"base cave".to_vec());
        base
    }

    fn layered(layers: Vec<Rc<dyn GameFiles>>) -> LayeredFiles {
        LayeredFiles::new(layers)
    }

    #[test]
    fn a_layer_whose_names_differ_by_case_replaces_the_file_and_adds_no_duplicate() {
        let patch = Scratch::new("case");
        patch.write("basicdata/commonevent.DAT", b"patched common");
        patch.write("mapdata/TOWN.mps", b"patched town");
        patch.write("mapdata/New.mps", b"new map");
        let files = layered(vec![Rc::new(DirFiles::new(&patch.0)), Rc::new(base_game())]);
        assert_eq!(
            files.read("BasicData/CommonEvent.dat"),
            Some(b"patched common".to_vec())
        );
        assert_eq!(
            files.read("MapData/Town.mps"),
            Some(b"patched town".to_vec())
        );
        assert_eq!(files.read("MapData/Cave.mps"), Some(b"base cave".to_vec()));
        assert_eq!(files.read("MapData/New.mps"), Some(b"new map".to_vec()));
        assert_eq!(files.read("MapData/Missing.mps"), None);
        // Every spelling reaches the patch.
        assert_eq!(
            files.read("MAPDATA/town.MPS"),
            Some(b"patched town".to_vec())
        );
        // One entry per file, in the highest layer's spelling.
        assert_eq!(
            files.list("BasicData"),
            ["BasicData/Game.dat", "BasicData/commonevent.DAT"]
        );
        assert_eq!(
            files.list("MapData"),
            ["MapData/Cave.mps", "MapData/New.mps", "MapData/TOWN.mps"]
        );
    }

    #[test]
    fn the_listing_of_a_folder_in_the_spelling_of_the_top_layer_still_shows_the_lower_layers() {
        let patch = Scratch::new("dirs");
        patch.write("mapdata/New.mps", b"new map");
        let files = layered(vec![Rc::new(DirFiles::new(&patch.0)), Rc::new(base_game())]);
        // The root lists `mapdata` (the patch) once, not beside `MapData` (the base)...
        let root = files.list("");
        assert_eq!(root, ["BasicData", "mapdata"]);
        // ...and listing it by that name reaches the base's `MapData` as well.
        assert_eq!(
            files.list("mapdata"),
            ["mapdata/Cave.mps", "mapdata/New.mps", "mapdata/Town.mps"]
        );
        // The path listed reads, whichever layer holds it.
        assert_eq!(
            files.read("mapdata/Town.mps"),
            Some(b"base town".to_vec()),
            "the base's file is reached through the spelling its listing showed"
        );
        assert_eq!(files.read("mapdata/New.mps"), Some(b"new map".to_vec()));
    }

    #[test]
    fn the_higher_of_two_layers_wins_and_reordering_flips_it() {
        let (low, high) = (Scratch::new("low"), Scratch::new("high"));
        low.write("MapData/Town.mps", b"low");
        low.write("MapData/OnlyLow.mps", b"only low");
        high.write("mapdata/town.mps", b"high");
        let dirs = |first: &Scratch, second: &Scratch| -> Vec<Rc<dyn GameFiles>> {
            vec![
                Rc::new(DirFiles::new(&first.0)),
                Rc::new(DirFiles::new(&second.0)),
                Rc::new(base_game()),
            ]
        };
        let files = layered(dirs(&high, &low));
        assert_eq!(files.read("MapData/Town.mps"), Some(b"high".to_vec()));
        assert_eq!(
            files.read("MapData/OnlyLow.mps"),
            Some(b"only low".to_vec())
        );
        assert_eq!(
            files.list("MapData"),
            [
                "MapData/Cave.mps",
                "MapData/OnlyLow.mps",
                "MapData/town.mps"
            ],
        );
        let flipped = layered(dirs(&low, &high));
        assert_eq!(flipped.read("MapData/Town.mps"), Some(b"low".to_vec()));
        assert_eq!(
            flipped.list("MapData"),
            [
                "MapData/Cave.mps",
                "MapData/OnlyLow.mps",
                "MapData/Town.mps"
            ],
        );
    }

    #[test]
    fn a_layer_with_nothing_in_it_serves_the_base_as_the_base_does() {
        let empty = Scratch::new("empty");
        let base = Rc::new(base_game());
        let files = layered(vec![Rc::new(DirFiles::new(&empty.0)), base.clone()]);
        for dir in ["", "BasicData", "MapData", "Nowhere"] {
            assert_eq!(files.list(dir), base.list(dir), "{dir:?}");
        }
        for path in [
            "BasicData/Game.dat",
            "BasicData/CommonEvent.dat",
            "MapData/Town.mps",
            "MapData/Cave.mps",
            "MapData/Gone.mps",
        ] {
            assert_eq!(files.read(path), base.read(path), "{path}");
        }
        // Before any listing showed a spelling, a base that matches exactly is asked what it was
        // asked without the layer.
        let fresh = layered(vec![Rc::new(DirFiles::new(&empty.0)), base.clone()]);
        assert_eq!(
            fresh.read("mapdata/town.mps"),
            base.read("mapdata/town.mps")
        );
    }

    #[test]
    fn pending_files_and_refusals_come_from_the_layers() {
        #[derive(Debug)]
        struct Refusing;
        impl GameFiles for Refusing {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
            fn list(&self, _: &str) -> Vec<String> {
                Vec::new()
            }
            fn is_pending(&self, path: &str) -> bool {
                path == "Later.png"
            }
            fn refusal(&self) -> Option<Refusal> {
                Some(Refusal::NeedsKey)
            }
        }
        let files = layered(vec![Rc::new(MemoryFiles::new()), Rc::new(Refusing)]);
        assert!(files.is_pending("Later.png"));
        assert!(!files.is_pending("Now.png"));
        assert_eq!(files.refusal(), Some(Refusal::NeedsKey));
    }
}
