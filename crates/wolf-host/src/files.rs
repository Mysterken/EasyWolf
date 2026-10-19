//! The game's `Data` folder as the engine reads it: a virtual file system,
//! so hosts without a disk (the browser) serve the same files from memory.

use std::collections::BTreeMap;
use std::fmt;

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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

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
}
