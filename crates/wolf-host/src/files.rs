//! The game's `Data` folder as the engine reads it: a virtual file system,
//! so hosts without a disk (the browser) serve the same files from memory.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_parsers::WolfArchive;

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
            .find_map(|name| self.archive.extract(&self.data, name).ok())
    }

    /// One level below `dir`, the archive's entries seen under the mount.
    fn list(&self, dir: &str) -> Vec<String> {
        list_archive(
            self.archive
                .entries()
                .iter()
                .map(|entry| entry.name.as_str()),
            self.mount_prefix.as_deref(),
            dir,
        )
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

    /// The layers' listings merged.
    fn list(&self, dir: &str) -> Vec<String> {
        let mut entries: Vec<String> = self.layers.iter().flat_map(|l| l.list(dir)).collect();
        entries.sort();
        entries.dedup();
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    #[test]
    fn paths_resolve_ignoring_case_on_a_case_sensitive_disk() {
        // a v2.x Wolf game asks for `SystemFile/タイトル1.png` where the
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

    /// a Wolf game ships `Data/SE.wolf` (`.targets/mayoroba`, not checked in).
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
}
