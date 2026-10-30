//! The game's `Data` folder as the engine reads it: a virtual file system,
//! so hosts without a disk (the browser) serve the same files from memory.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_parsers::{WolfArchive, WolfArchiveError};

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
}

/// A WOLF path relative to the `Data` folder, which may use `\` separators,
/// in the `/` form [`GameFiles`] takes.
pub fn data_path(relative: &str) -> String {
    relative.replace('\\', "/")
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

/// A filesystem-backed game folder: save files (commands 220..222) and the
/// text files of command 122, both under one root (the game folder, the parent
/// of `Data`). A name that is absolute, names a drive (`:`) or steps up (`..`)
/// is refused.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskGameFolder {
    root: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl DiskGameFolder {
    /// The folder at `root`, which saves land inside as `Save/SaveData01.sav`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The folder the game reads and writes below.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, file: &str) -> Option<PathBuf> {
        let relative = PathBuf::from(file.replace('\\', "/"));
        let inside = !file.contains(':')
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
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        <Self as wolf_core::SaveFiles>::read(self, file)
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        <Self as wolf_core::SaveFiles>::write(self, file, bytes)
    }

    /// The entry names of the folder (`FindFirstFileW`, minus `.` and `..`), sorted; `None` when it is no folder inside the game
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

    /// Files directly inside `dir`, and the first level of its folders.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = dir.trim_end_matches('/');
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut entries: Vec<String> = self
            .files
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
}

/// A `.wolf` archive read as a folder of the `Data` tree. `Data.wolf` mounts
/// at the root (no prefix); another archive such as `SE.wolf` mounts as the
/// folder of its name (`SE/…`).
#[derive(Clone)]
pub struct WolfArchiveFiles {
    archive: WolfArchive,
    data: Rc<Vec<u8>>,
    mount_prefix: Option<String>,
}

impl WolfArchiveFiles {
    /// `data` is the archive file `archive` was opened from.
    pub fn new(archive: WolfArchive, data: Rc<Vec<u8>>, mount_prefix: Option<String>) -> Self {
        Self {
            archive,
            data,
            mount_prefix: mount_prefix.map(|prefix| prefix.trim_matches('/').to_owned()),
        }
    }
}

/// The archive and its size only: the bytes run to megabytes.
impl fmt::Debug for WolfArchiveFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WolfArchiveFiles")
            .field("archive", &self.archive)
            .field("bytes", &self.data.len())
            .field("mount_prefix", &self.mount_prefix)
            .finish()
    }
}

impl GameFiles for WolfArchiveFiles {
    /// The file under the mount prefix, else the file at `path` itself.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        archive_paths(self.mount_prefix.as_deref(), path)
            .iter()
            .find_map(|name| self.archive.read(&self.data, name).ok())
    }

    /// One level below `dir`, the archive's entries seen under the mount.
    fn list(&self, dir: &str) -> Vec<String> {
        list_archive(self.archive.names(), self.mount_prefix.as_deref(), dir)
    }
}

/// `path` without `folder/` at its start, ignoring ASCII case.
fn strip_folder<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    let head = path.get(..folder.len())?;
    let rest = path[folder.len()..].strip_prefix('/')?;
    head.eq_ignore_ascii_case(folder).then_some(rest)
}

/// The archive paths that may hold `path`, best first: with the mount prefix
/// stripped, then `path` as it is.
fn archive_paths(mount_prefix: Option<&str>, path: &str) -> Vec<String> {
    let path = data_path(path);
    let stripped = mount_prefix
        .filter(|prefix| !prefix.is_empty())
        .and_then(|prefix| strip_folder(&path, prefix));
    stripped
        .map(str::to_owned)
        .into_iter()
        .chain(Some(path.clone()))
        .collect()
}

/// [`GameFiles::list`] over archive entry `names`, mounted at `mount_prefix`.
fn list_archive<'a>(
    names: impl Iterator<Item = &'a str>,
    mount_prefix: Option<&str>,
    dir: &str,
) -> Vec<String> {
    let dir = data_path(dir);
    let dir = dir.trim_matches('/');
    let mut entries: Vec<String> = names
        .filter_map(|name| {
            let below = match mount_prefix.filter(|prefix| !prefix.is_empty()) {
                Some(prefix) => format!("{prefix}/{name}"),
                None => name.to_owned(),
            };
            let rest = if dir.is_empty() {
                &below
            } else {
                strip_folder(&below, dir)?
            };
            let first = rest.split('/').next()?;
            Some(if dir.is_empty() {
                first.to_owned()
            } else {
                format!("{dir}/{first}")
            })
        })
        .collect();
    entries.sort();
    entries.dedup();
    entries
}

/// Several [`GameFiles`] layered: the first that has a file serves it, so a
/// loose file shadows the same file packed in an archive.
#[derive(Debug, Default, Clone)]
pub struct FallbackFiles {
    layers: Vec<Rc<dyn GameFiles>>,
}

impl FallbackFiles {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `layer` below the layers already pushed.
    pub fn push(&mut self, layer: Rc<dyn GameFiles>) {
        self.layers.push(layer);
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

    /// The layers' listings merged.
    fn list(&self, dir: &str) -> Vec<String> {
        let mut entries: Vec<String> = self.layers.iter().flat_map(|l| l.list(dir)).collect();
        entries.sort();
        entries.dedup();
        entries
    }
}

/// `bytes`, the archive file `name` (`Data.wolf`, `SE.wolf`), mounted as
/// `Data.wolf` holds the `Data` folder itself and any other archive the
/// folder of its stem, so `SE.wolf` is `SE/…`.
fn mount_archive(name: &str, bytes: Vec<u8>) -> Result<WolfArchiveFiles, WolfArchiveError> {
    let archive = WolfArchive::open(&bytes)?;
    let file = name.rsplit('/').next().unwrap_or(name);
    let stem = file
        .get(..file.len() - ARCHIVE_EXTENSION.len())
        .unwrap_or(file);
    let prefix = (!stem.eq_ignore_ascii_case("Data")).then(|| stem.to_owned());
    Ok(WolfArchiveFiles::new(archive, Rc::new(bytes), prefix))
}

/// Whether `name` ends with `.wolf`, ignoring case.
pub fn is_archive_name(name: &str) -> bool {
    name.len() > ARCHIVE_EXTENSION.len()
        && name
            .get(name.len() - ARCHIVE_EXTENSION.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(ARCHIVE_EXTENSION))
}

const ARCHIVE_EXTENSION: &str = ".wolf";

/// The files of `memory` with each `*.wolf` archive in it (sorted by path)
/// read as a folder below the loose files: a loose file shadows the same
/// file inside an archive. An archive that cannot be read is skipped with a
/// warning. Without archives `memory` is served as it is.
pub fn open_memory_files(memory: MemoryFiles) -> Rc<dyn GameFiles> {
    let archives: Vec<String> = memory
        .files
        .keys()
        .filter(|path| is_archive_name(path))
        .cloned()
        .collect();
    if archives.is_empty() {
        return Rc::new(memory);
    }
    layer_archives(Rc::new(memory), &archives)
}

/// `files` with each `*.wolf` archive directly in its root (sorted) read as
/// a folder below it, as [`open_memory_files`] does: for files that are
/// listed but not held in a map, such as the APK's assets. `files` itself
/// when it has no archives.
pub fn mount_archives(files: Rc<dyn GameFiles>) -> Rc<dyn GameFiles> {
    let archives: Vec<String> = files
        .list("")
        .into_iter()
        .filter(|name| is_archive_name(name))
        .collect();
    if archives.is_empty() {
        return files;
    }
    layer_archives(files, &archives)
}

/// `base` with the archives at `paths` of it mounted below.
fn layer_archives(base: Rc<dyn GameFiles>, paths: &[String]) -> Rc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(base.clone());
    for path in paths {
        let Some(bytes) = base.read(path) else {
            continue;
        };
        match mount_archive(path, bytes) {
            Ok(archive) => files.push(Rc::new(archive)),
            Err(error) => eprintln!("skipped archive {path}: {error}"),
        }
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
        std::fs::read(self.root.join(path))
            .ok()
            .or_else(|| std::fs::read(resolve_ignoring_case(&self.root, path)?).ok())
    }

    /// Sorted, so the choice among them is deterministic (`read_dir` order
    /// is not).
    fn list(&self, dir: &str) -> Vec<String> {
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
        entries
    }
}

/// The files of `data_dir`: the loose files first, then each `*.wolf` archive
/// in it (sorted by name). `Data.wolf` holds the `Data` folder itself; any
/// other archive holds the folder of its name, so `SE.wolf` is `SE/…`. An
/// archive that cannot be read is skipped with a warning.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_dir_files(data_dir: &Path) -> Rc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(Rc::new(DirFiles::new(data_dir)));
    push_dir_archives(&mut files, data_dir, |_| true);
    Rc::new(files)
}

/// Mounts onto `files` each `*.wolf` archive directly in `dir` (sorted by
/// path) that `keep` accepts, skipping unreadable ones with a warning.
#[cfg(not(target_arch = "wasm32"))]
fn push_dir_archives(files: &mut FallbackFiles, dir: &Path, keep: impl Fn(&Path) -> bool) {
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.to_str().is_some_and(is_archive_name) && keep(path))
        .collect();
    archives.sort();
    for path in archives {
        let name = path.to_string_lossy();
        let mounted = std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| mount_archive(&name, bytes).map_err(|error| error.to_string()));
        match mounted {
            Ok(archive) => files.push(Rc::new(archive)),
            Err(error) => eprintln!("skipped archive {}: {error}", path.display()),
        }
    }
}

/// The `.wolf` archive file `archive` as the `Data` tree. A file named
/// `Data.wolf` (ignoring case) is the root, with the `*.wolf` archives beside
/// it mounted below as [`open_dir_files`] does (`SE.wolf` is `SE/…`), but no
/// loose files. Any other archive is mounted alone as the root, whatever its
/// name. `None` if the archive cannot be read.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_archive_files(archive: &Path) -> Option<Rc<dyn GameFiles>> {
    let mounted = std::fs::read(archive)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            let parsed = WolfArchive::open(&bytes).map_err(|error| error.to_string())?;
            Ok(WolfArchiveFiles::new(parsed, Rc::new(bytes), None))
        });
    let root = match mounted {
        Ok(files) => files,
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
        return Some(Rc::new(root));
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let mut files = FallbackFiles::new();
    files.push(Rc::new(root));
    push_dir_archives(&mut files, dir, |path| {
        path.file_name() != archive.file_name()
    });
    Some(Rc::new(files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::path::Path;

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
    fn archive_paths_try_the_mount_prefix_first() {
        let mounted = |path| archive_paths(Some("SE"), path);
        assert_eq!(mounted("SE/a.ogg"), ["a.ogg", "SE/a.ogg"]);
        assert_eq!(mounted(r"SE\Sub\a.ogg"), ["Sub/a.ogg", "SE/Sub/a.ogg"]);
        assert_eq!(mounted("se/a.ogg"), ["a.ogg", "se/a.ogg"], "ignoring case");
        assert_eq!(mounted("a.ogg"), ["a.ogg"]);
        assert_eq!(mounted("SEX/a.ogg"), ["SEX/a.ogg"], "whole folder names");
        assert_eq!(archive_paths(None, r"MapData\A.mps"), ["MapData/A.mps"]);
    }

    #[test]
    fn archive_listing_is_one_level_below_the_mount() {
        let names = ["b.ogg", "a.ogg", "Sub/c.ogg", "Sub/Deep/d.ogg"];
        let list = |prefix, dir| list_archive(names.iter().copied(), prefix, dir);
        assert_eq!(
            list(Some("SE"), "SE"),
            ["SE/Sub", "SE/a.ogg", "SE/b.ogg"],
            "the mount folder"
        );
        assert_eq!(list(Some("SE"), "SE/Sub"), ["SE/Sub/Deep", "SE/Sub/c.ogg"]);
        assert_eq!(list(Some("SE"), r"SE\Sub\Deep"), ["SE/Sub/Deep/d.ogg"]);
        assert_eq!(list(Some("SE"), ""), ["SE"], "the root holds the mount");
        assert!(list(Some("SE"), "BGM").is_empty());
        assert_eq!(list(None, ""), ["Sub", "a.ogg", "b.ogg"]);
        assert_eq!(list(None, "sub/"), ["sub/Deep", "sub/c.ogg"]);
    }

    /// The UTF-8 3.x game ships `Data/SE.wolf` (`.targets/mayoroba`, not checked in).
    /// Skipped when absent.
    #[test]
    fn wolf_archive_files_read_a_real_archive() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mayoroba/Data/SE.wolf");
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let archive = wolf_parsers::WolfArchive::open(&bytes).unwrap();
        let files = WolfArchiveFiles::new(archive, Rc::new(bytes), Some("/SE/".to_owned()));
        let name = "SE/BGS_Amusementpark_Outside.ogg";
        assert!(files.read(name).unwrap().starts_with(b"OggS"));
        assert_eq!(
            files.read(name),
            files.read("BGS_Amusementpark_Outside.ogg")
        );
        assert_eq!(files.read("SE/NoSuchSound.ogg"), None);
        assert!(files.list("SE").contains(&name.to_owned()));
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

    /// The UTF-8 3.x game ships `Data/SE.wolf` (`.targets/mayoroba`, not checked in).
    fn v300_utf8_se() -> Option<Vec<u8>> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mayoroba/Data/SE.wolf");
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
}
