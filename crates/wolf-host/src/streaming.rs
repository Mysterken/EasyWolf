// crates/wolf-host/src/streaming.rs
//! A game served from a remote ZIP archive: [`StreamingIndex`] knows where
//! every entry sits in the archive (read from its central directory, so that
//! a page fetches the entry's bytes with one HTTP range request), and
//! [`StreamingVfs`] holds the entries fetched so far as the game's `Data`
//! folder ([`GameFiles`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::RwLock;

use crate::assets::{AssetLoader, load_start_position};
use crate::files::{GameFiles, data_path};
use crate::sideload::{ZipEntry, find_data_root, normalize_path};

/// Bytes past an entry's data a range reaches: the local header's extra field
/// (its name and sizes are counted exactly).
const RANGE_SLACK: u64 = 64;
/// The fixed part of a ZIP local file header.
const LOCAL_HEADER_LEN: u64 = 30;

/// The entries of a remote archive, named as the game's `Data` folder names
/// them.
#[derive(Debug, Clone, Default)]
pub struct StreamingIndex {
    entries: BTreeMap<String, ZipEntry>,
    total_archive_size: u64,
}

impl StreamingIndex {
    /// The index of `entries`, read from the central directory of an archive
    /// of `total_archive_size` bytes. The `Data` folder is found in the
    /// entries' names ([`find_data_root`]); entries outside it are left out.
    pub fn new(entries: Vec<ZipEntry>, total_archive_size: u64) -> Self {
        let names: Vec<Option<String>> = entries
            .iter()
            .map(|entry| normalize_path(&entry.name))
            .collect();
        let root = find_data_root(names.iter().flatten().map(String::as_str));
        let entries = entries
            .into_iter()
            .zip(names)
            .filter_map(|(entry, name)| {
                let name = name?;
                let head = name.get(..root.prefix.len())?;
                let relative = head
                    .eq_ignore_ascii_case(&root.prefix)
                    .then(|| &name[root.prefix.len()..])
                    .filter(|relative| !relative.is_empty())?;
                Some((relative.to_owned(), entry))
            })
            .collect();
        Self {
            entries,
            total_archive_size,
        }
    }

    /// The size of the archive the index was read from.
    pub fn total_archive_size(&self) -> u64 {
        self.total_archive_size
    }

    /// The entry at `path` of the `Data` folder.
    pub fn get(&self, path: &str) -> Option<&ZipEntry> {
        self.entries.get(&data_path(path))
    }

    /// The bytes of the archive, first to last, that hold the entry at
    /// `path`: its local header, name, extra field and data.
    pub fn range_for(&self, path: &str) -> Option<(u64, u64)> {
        let entry = self.get(path)?;
        let start = entry.offset();
        let end = start
            .saturating_add(LOCAL_HEADER_LEN)
            .saturating_add(entry.name.len() as u64)
            .saturating_add(entry.compressed_size())
            .saturating_add(RANGE_SLACK);
        Some((start, end))
    }

    /// The paths of the `Data` folder's files, sorted.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }
}

/// The `Data` folder of a game being streamed: the entries fetched so far.
/// [`GameFiles::read`] answers `None` for an entry still to be fetched.
#[derive(Debug, Default)]
pub struct StreamingVfs {
    index: Option<StreamingIndex>,
    cached: RwLock<HashMap<String, Vec<u8>>>,
}

impl StreamingVfs {
    pub fn new(index: Option<StreamingIndex>) -> Self {
        Self {
            index,
            cached: RwLock::default(),
        }
    }

    /// The archive's index, when there is one.
    pub fn index(&self) -> Option<&StreamingIndex> {
        self.index.as_ref()
    }

    /// Stores the unpacked content of the entry at `path`.
    pub fn insert(&self, path: &str, bytes: Vec<u8>) {
        if let Ok(mut cached) = self.cached.write() {
            cached.insert(data_path(path), bytes);
        }
    }

    /// Whether the entry at `path` has been fetched.
    pub fn has(&self, path: &str) -> bool {
        self.cached
            .read()
            .is_ok_and(|cached| cached.contains_key(&data_path(path)))
    }

    /// Those of `paths` not fetched yet, in order, in the `/` form.
    pub fn missing_from<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let Ok(cached) = self.cached.read() else {
            return paths.into_iter().map(data_path).collect();
        };
        paths
            .into_iter()
            .map(data_path)
            .filter(|path| !cached.contains_key(path))
            .collect()
    }
}

impl GameFiles for StreamingVfs {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.cached.read().ok()?.get(&data_path(path)).cloned()
    }

    /// The entries directly inside `dir` among those the archive holds and
    /// those fetched, the first level of folders included.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = data_path(dir);
        let dir = dir.trim_end_matches('/');
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut children = BTreeSet::new();
        let mut add = |path: &str| {
            if let Some(rest) = path.strip_prefix(prefix.as_str()) {
                let name = rest.split_once('/').map_or(rest, |(folder, _)| folder);
                children.insert(format!("{prefix}{name}"));
            }
        };
        if let Some(index) = &self.index {
            index.paths().for_each(&mut add);
        }
        if let Ok(cached) = self.cached.read() {
            cached.keys().map(String::as_str).for_each(&mut add);
        }
        children.into_iter().collect()
    }
}

/// The file of the map a new game starts on, when the system database in
/// `vfs` (fetched already) names it and the archive holds it: the first of
/// the files [`AssetLoader::map_file_candidates`] tries that `index` has.
/// `None` when the database is not fetched or gives no starting position.
pub fn start_map_path(vfs: &StreamingVfs, index: &StreamingIndex) -> Option<String> {
    let (map_id, _) = load_start_position(vfs)?;
    AssetLoader::map_file_candidates(vfs, map_id)
        .into_iter()
        .find(|path| index.get(path).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sideload::read_zip_directory;
    use crate::sideload::read_zip_entry_slice;
    use crate::sideload::test_support::zip;
    use pretty_assertions::assert_eq;

    fn archive() -> Vec<u8> {
        zip(&[
            (b"Game/Data/BasicData/Game.dat", b"game-bytes", true),
            (b"Game/Data/MapData/Town.mps", b"town-bytes", false),
            (b"Game/Data/MapData/Cave.mps", b"cave-bytes", true),
            (b"Game/Game.exe", b"exe", true),
        ])
    }

    fn index_of(bytes: &[u8]) -> StreamingIndex {
        let entries = read_zip_directory(bytes).unwrap();
        StreamingIndex::new(entries, bytes.len() as u64)
    }

    #[test]
    fn the_index_names_entries_relative_to_the_data_folder() {
        let index = index_of(&archive());
        let mut paths: Vec<&str> = index.paths().collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            ["BasicData/Game.dat", "MapData/Cave.mps", "MapData/Town.mps"]
        );
        assert!(index.get("MapData\\Town.mps").is_some());
        assert!(index.get("Game.exe").is_none());
    }

    #[test]
    fn a_range_starts_at_the_local_header_and_covers_the_payload() {
        let bytes = archive();
        let index = index_of(&bytes);
        for path in ["BasicData/Game.dat", "MapData/Town.mps", "MapData/Cave.mps"] {
            let entry = index.get(path).unwrap();
            let (start, end) = index.range_for(path).unwrap();
            assert_eq!(start, entry.offset());
            assert_eq!(
                end,
                entry.offset() + 30 + entry.name.len() as u64 + entry.compressed_size() + 64
            );
            // The range, clamped by the server to the archive, is enough to
            // unpack the entry.
            let last = usize::try_from(end).unwrap().min(bytes.len() - 1);
            let slice = &bytes[usize::try_from(start).unwrap()..=last];
            assert!(read_zip_entry_slice(slice, entry).is_ok(), "{path}");
        }
        assert_eq!(index.range_for("Missing.dat"), None);
    }

    #[test]
    fn a_fetched_slice_unpacks_to_the_entry() {
        let bytes = archive();
        let index = index_of(&bytes);
        let (start, end) = index.range_for("MapData/Cave.mps").unwrap();
        let last = usize::try_from(end).unwrap().min(bytes.len() - 1);
        let slice = &bytes[usize::try_from(start).unwrap()..=last];
        let entry = index.get("MapData/Cave.mps").unwrap();
        assert_eq!(read_zip_entry_slice(slice, entry).unwrap(), b"cave-bytes");
    }

    #[test]
    fn only_hydrated_entries_read() {
        let vfs = StreamingVfs::new(Some(index_of(&archive())));
        assert_eq!(vfs.read("MapData/Town.mps"), None);
        vfs.insert("MapData/Town.mps", b"town".to_vec());
        assert_eq!(vfs.read("MapData/Town.mps"), Some(b"town".to_vec()));
        assert!(vfs.has("MapData/Town.mps"));
        assert!(!vfs.has("MapData/Cave.mps"));
    }

    #[test]
    fn listing_merges_the_index_and_the_cache() {
        let vfs = StreamingVfs::new(Some(index_of(&archive())));
        vfs.insert("MapData/Extra.mps", vec![1]);
        vfs.insert("Save/Save01.sav", vec![2]);
        assert_eq!(
            vfs.list("MapData"),
            ["MapData/Cave.mps", "MapData/Extra.mps", "MapData/Town.mps"]
        );
        assert_eq!(vfs.list(""), ["BasicData", "MapData", "Save"]);
        assert_eq!(vfs.list("Nowhere"), Vec::<String>::new());
    }

    #[test]
    fn a_vfs_without_an_index_lists_its_cache() {
        let vfs = StreamingVfs::new(None);
        vfs.insert("A/b.dat", vec![1]);
        assert_eq!(vfs.list("A"), ["A/b.dat"]);
    }

    #[test]
    fn missing_from_keeps_the_paths_not_yet_hydrated() {
        let vfs = StreamingVfs::new(Some(index_of(&archive())));
        vfs.insert("BasicData/Game.dat", vec![1]);
        assert_eq!(
            vfs.missing_from(["BasicData/Game.dat", "MapData\\Town.mps", "Other.bin"]),
            ["MapData/Town.mps", "Other.bin"]
        );
    }

    /// The Sample Game's `Data` folder (`.targets`, not checked in).
    fn sample_data() -> Option<std::path::PathBuf> {
        let data =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        data.join("BasicData").is_dir().then_some(data)
    }

    #[test]
    fn the_start_map_is_found_once_the_system_database_is_fetched() {
        let Some(data) = sample_data() else {
            eprintln!("skipped: the Sample Game is not in .targets");
            return;
        };
        let read = |relative: &str| std::fs::read(data.join(relative)).unwrap();
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"game", true),
            (
                b"Data/BasicData/SysDataBase.project",
                &read("BasicData/SysDataBase.project"),
                true,
            ),
            (
                b"Data/BasicData/SysDataBase.dat",
                &read("BasicData/SysDataBase.dat"),
                true,
            ),
            (
                b"Data/MapData/TitleMap.mps",
                &read("MapData/TitleMap.mps"),
                true,
            ),
            (b"Data/MapData/Other.mps", b"other", true),
        ]);
        let index = index_of(&bytes);
        let vfs = StreamingVfs::new(Some(index.clone()));
        assert_eq!(start_map_path(&vfs, &index), None);
        for path in ["BasicData/SysDataBase.project", "BasicData/SysDataBase.dat"] {
            vfs.insert(path, read(path));
        }
        assert_eq!(
            start_map_path(&vfs, &index).as_deref(),
            Some("MapData/TitleMap.mps")
        );
    }
}
