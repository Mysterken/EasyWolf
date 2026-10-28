// crates/wolf-host/src/streaming.rs
//! A game served from a remote ZIP archive: [`StreamingIndex`] knows where
//! every entry sits in the archive (read from its central directory, so that
//! a page fetches the entry's bytes with one HTTP range request), and
//! [`StreamingVfs`] holds the entries fetched so far as the game's `Data`
//! folder ([`GameFiles`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::RwLock;

use wolf_core::SceneDependencies;

use crate::assets::{AssetLoader, load_start_position};
use crate::files::{GameFiles, data_path, join};
use crate::sideload::{ZipEntry, find_data_root, normalize_path};

/// Bytes past an entry's data a range reaches: the local header's extra field
/// (its name and sizes are counted exactly) and a data descriptor.
const RANGE_SLACK: u64 = 256;
/// The fixed part of a ZIP local file header.
const LOCAL_HEADER_LEN: u64 = 30;

/// The entries of a remote archive, named as the game's `Data` folder names
/// them.
#[derive(Debug, Clone, Default)]
pub struct StreamingIndex {
    entries: BTreeMap<String, ZipEntry>,
    total_archive_size: u64,
    /// Where each local header of the archive starts, sorted: an entry's
    /// bytes end before the next one's.
    starts: Vec<u64>,
    /// Where the central directory starts: the end of the last entry.
    directory_start: u64,
}

/// The last byte to fetch for an entry at `offset` whose name is `name_len`
/// bytes and data `compressed` bytes: past the data by [`RANGE_SLACK`], but
/// not into the entry that starts at `next_start`.
fn range_end(offset: u64, name_len: u64, compressed: u64, next_start: u64) -> u64 {
    offset
        .saturating_add(LOCAL_HEADER_LEN)
        .saturating_add(name_len)
        .saturating_add(compressed)
        .saturating_add(RANGE_SLACK)
        .min(next_start.saturating_sub(1))
}

impl StreamingIndex {
    /// The index of `entries`, read from the central directory of an archive
    /// of `total_archive_size` bytes. The `Data` folder is found in the
    /// entries' names ([`find_data_root`]); entries outside it are left out.
    pub fn new(entries: Vec<ZipEntry>, total_archive_size: u64) -> Self {
        let mut starts: Vec<u64> = entries.iter().map(ZipEntry::offset).collect();
        starts.sort_unstable();
        starts.dedup();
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
            starts,
            directory_start: total_archive_size,
        }
    }

    /// The index with the central directory starting at `offset`
    /// ([`crate::sideload::locate_zip_directory`]), which bounds the last
    /// entry's range. Without it the archive's end does.
    #[must_use]
    pub fn with_directory_start(mut self, offset: u64) -> Self {
        self.directory_start = offset;
        self
    }

    /// Where the entry after the one at `offset` starts.
    fn next_start(&self, offset: u64) -> u64 {
        let after = self.starts.partition_point(|&start| start <= offset);
        self.starts
            .get(after)
            .copied()
            .unwrap_or(self.directory_start)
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
    /// `path`: its local header, name, extra field and data, with
    /// [`RANGE_SLACK`] bytes to spare but not into the next entry. A header
    /// with a longer extra field than that needs [`Self::full_range_for`].
    pub fn range_for(&self, path: &str) -> Option<(u64, u64)> {
        let entry = self.get(path)?;
        let end = range_end(
            entry.offset(),
            entry.name.len() as u64,
            entry.compressed_size(),
            self.next_start(entry.offset()),
        );
        Some((entry.offset(), end))
    }

    /// Every byte of the entry at `path` up to the next entry: what holds
    /// it whatever its header's extra field.
    pub fn full_range_for(&self, path: &str) -> Option<(u64, u64)> {
        let offset = self.get(path)?.offset();
        Some((offset, self.next_start(offset).saturating_sub(1)))
    }

    /// The files of the `Data` folder that `deps` (a map's) need and this
    /// archive holds, each once, as paths of the `Data` folder: the files
    /// of the maps it transfers to (as [`AssetLoader::load_map_by_id`] looks
    /// for them, using the system database in `data` when that is fetched),
    /// then its character sheets, pictures and sounds. A name the archive
    /// does not hold is left out. A character sheet may be a file name in
    /// `CharaChip/`, a sound one in `BGM/`, `BGS/` or `SE/`, as the loaders
    /// look for them.
    pub fn resolve_dependencies(
        &self,
        data: &dyn GameFiles,
        deps: &SceneDependencies,
    ) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut resolved = Vec::new();
        let mut take = |path: String| {
            if seen.insert(path.clone()) {
                resolved.push(path);
            }
        };
        for &id in &deps.transfer_map_ids {
            let candidates = AssetLoader::map_file_candidates(data, id);
            if let Some(path) = candidates.into_iter().find(|path| self.get(path).is_some()) {
                take(data_path(&path));
            }
        }
        let in_folder = |folder: &str, name: &str| {
            let path = data_path(name);
            let file = path.rsplit('/').next().unwrap_or(&path);
            join(folder, file)
        };
        for name in &deps.character_sheets {
            let candidates = [data_path(name), in_folder("CharaChip", name)];
            if let Some(path) = candidates.into_iter().find(|path| self.get(path).is_some()) {
                take(path);
            }
        }
        for name in &deps.pictures {
            if self.get(name).is_some() {
                take(data_path(name));
            }
        }
        for name in &deps.audio_files {
            let candidates = std::iter::once(data_path(name))
                .chain(["BGM", "BGS", "SE"].map(|folder| in_folder(folder, name)));
            if let Some(path) = candidates.into_iter().find(|path| self.get(path).is_some()) {
                take(path);
            }
        }
        resolved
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
    /// Paths a fetch was started for and has not stored yet.
    requested: RwLock<HashSet<String>>,
}

impl StreamingVfs {
    pub fn new(index: Option<StreamingIndex>) -> Self {
        Self {
            index,
            cached: RwLock::default(),
            requested: RwLock::default(),
        }
    }

    /// The archive's index, when there is one.
    pub fn index(&self) -> Option<&StreamingIndex> {
        self.index.as_ref()
    }

    /// Stores the unpacked content of the entry at `path`.
    pub fn insert(&self, path: &str, bytes: Vec<u8>) {
        let path = data_path(path);
        if let Ok(mut requested) = self.requested.write() {
            requested.remove(&path);
        }
        if let Ok(mut cached) = self.cached.write() {
            cached.insert(path, bytes);
        }
    }

    /// Whether the entry at `path` has been fetched.
    pub fn has(&self, path: &str) -> bool {
        self.cached
            .read()
            .is_ok_and(|cached| cached.contains_key(&data_path(path)))
    }

    /// Those of `paths` neither fetched nor claimed yet, in order and once,
    /// in the `/` form; they are claimed, so that a second fetcher asking
    /// for the same files does not fetch them again. [`Self::insert`]
    /// settles a claim, [`Self::release`] gives one up.
    pub fn claim_missing<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let (Ok(cached), Ok(mut requested)) = (self.cached.read(), self.requested.write()) else {
            return Vec::new();
        };
        paths
            .into_iter()
            .map(data_path)
            .filter(|path| !cached.contains_key(path) && requested.insert(path.clone()))
            .collect()
    }

    /// Gives up the claim on `path` (its fetch failed), so that it can be
    /// claimed again.
    pub fn release(&self, path: &str) {
        if let Ok(mut requested) = self.requested.write() {
            requested.remove(&data_path(path));
        }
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
    use crate::sideload::read_zip_entry_slice;
    use crate::sideload::test_support::zip;
    use crate::sideload::{ZipEntry, locate_zip_directory, read_zip_directory};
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

    /// The offsets at which the local headers of `bytes` start, sorted.
    fn header_offsets(bytes: &[u8]) -> Vec<u64> {
        let mut offsets: Vec<u64> = read_zip_directory(bytes)
            .unwrap()
            .iter()
            .map(ZipEntry::offset)
            .collect();
        offsets.sort_unstable();
        offsets
    }

    #[test]
    fn a_range_starts_at_the_local_header_and_stops_before_the_next_entry() {
        let bytes = archive();
        let index = index_of(&bytes);
        let offsets = header_offsets(&bytes);
        for path in ["BasicData/Game.dat", "MapData/Town.mps", "MapData/Cave.mps"] {
            let entry = index.get(path).unwrap();
            let (start, end) = index.range_for(path).unwrap();
            assert_eq!(start, entry.offset());
            let next = offsets
                .iter()
                .copied()
                .find(|&offset| offset > start)
                .unwrap_or(bytes.len() as u64);
            assert!(end < next, "{path}: {end} reaches into the next entry");
            let last = usize::try_from(end).unwrap();
            let slice = &bytes[usize::try_from(start).unwrap()..=last];
            assert!(read_zip_entry_slice(slice, entry).is_ok(), "{path}");
        }
        assert_eq!(index.range_for("Missing.dat"), None);
    }

    #[test]
    fn the_last_entry_stops_at_the_central_directory() {
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"game-bytes", true),
            (b"Data/MapData/Town.mps", b"town-bytes", false),
        ]);
        let directory = locate_zip_directory(&bytes).unwrap().offset;
        let index = index_of(&bytes).with_directory_start(directory);
        let (start, end) = index.range_for("MapData/Town.mps").unwrap();
        assert_eq!(start, *header_offsets(&bytes).last().unwrap());
        assert_eq!(end, directory - 1);
        // An entry outside the Data folder still bounds the one before it.
        let archive = archive();
        let index = index_of(&archive);
        let exe = header_offsets(&archive)[3];
        assert_eq!(index.range_for("MapData/Cave.mps").unwrap().1, exe - 1);
    }

    #[test]
    fn a_range_ends_after_the_payload_and_slack_unless_the_next_entry_comes_first() {
        // Header 30 + name 10 + payload 100 + slack 256 from offset 1000.
        assert_eq!(range_end(1000, 10, 100, 5000), 1000 + 30 + 10 + 100 + 256);
        assert_eq!(range_end(1000, 10, 100, 1200), 1199);
        assert_eq!(range_end(u64::MAX - 5, 10, 100, u64::MAX), u64::MAX - 1);
    }

    #[test]
    fn the_whole_entry_runs_up_to_the_next_header() {
        let bytes = archive();
        let index = index_of(&bytes);
        let offsets = header_offsets(&bytes);
        let (start, end) = index.full_range_for("BasicData/Game.dat").unwrap();
        assert_eq!(start, offsets[0]);
        assert_eq!(end, offsets[1] - 1);
    }

    #[test]
    fn a_fetched_slice_unpacks_to_the_entry() {
        let bytes = archive();
        let index = index_of(&bytes);
        let (start, end) = index.range_for("MapData/Cave.mps").unwrap();
        let slice = &bytes[usize::try_from(start).unwrap()..=usize::try_from(end).unwrap()];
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

    fn deps(
        maps: &[u32],
        sheets: &[&str],
        pictures: &[&str],
        audio: &[&str],
    ) -> wolf_core::SceneDependencies {
        let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        wolf_core::SceneDependencies {
            transfer_map_ids: maps.to_vec(),
            character_sheets: owned(sheets),
            pictures: owned(pictures),
            audio_files: owned(audio),
        }
    }

    fn index_with(paths: &[&str]) -> StreamingIndex {
        let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
        names.extend(paths.iter().map(|path| format!("Data/{path}")));
        let entries: Vec<(&[u8], &[u8], bool)> = names
            .iter()
            .map(|name| (name.as_bytes(), b"x".as_slice(), false))
            .collect();
        index_of(&zip(&entries))
    }

    #[test]
    fn dependencies_resolve_to_the_archives_data_paths() {
        let index = index_with(&[
            "MapData/SampleMapB.mps",
            "MapData/Map009.mps",
            "CharaChip/Hero.png",
            "CharaChip/Hero2.png",
            "Picture/Fog.png",
            "SE/Hit.ogg",
            "SE/Get.ogg",
            "BGM/Theme.mid",
        ]);
        let wanted = deps(
            // Map 2 by the Sample Game's layout, map 9 by its number, and a
            // map the archive lacks.
            &[2, 9, 40],
            // A sheet by its path, one by its file name only, a missing one.
            &["CharaChip/Hero.png", "Hero2.png", "CharaChip/Gone.png"],
            // A file, a pseudo name and a missing file.
            &["Picture/Fog.png", "<SQUARE>", "Picture/Gone.png"],
            // A path, a bare name in BGM (found in SE), and a backslash path.
            &["SE/Hit.ogg", "Get.ogg", "BGM\\Theme.mid"],
        );
        assert_eq!(
            index.resolve_dependencies(&StreamingVfs::default(), &wanted),
            [
                "MapData/SampleMapB.mps",
                "MapData/Map009.mps",
                "CharaChip/Hero.png",
                "CharaChip/Hero2.png",
                "Picture/Fog.png",
                "SE/Hit.ogg",
                "SE/Get.ogg",
                "BGM/Theme.mid",
            ]
        );
    }

    #[test]
    fn a_dependency_is_resolved_once() {
        let index = index_with(&["MapData/Map002.mps", "MapData/SampleMapB.mps", "SE/a.ogg"]);
        let wanted = deps(&[2, 2], &[], &[], &["SE/a.ogg", "a.ogg", "SE\\a.ogg"]);
        // The numbered file comes before the Sample Game's name.
        assert_eq!(
            index.resolve_dependencies(&StreamingVfs::default(), &wanted),
            ["MapData/Map002.mps", "SE/a.ogg"]
        );
    }

    #[test]
    fn claiming_skips_what_is_fetched_or_already_requested() {
        let vfs = StreamingVfs::default();
        vfs.insert("A.dat", vec![1]);
        assert_eq!(
            vfs.claim_missing(["A.dat", "B.dat", "C.dat"]),
            ["B.dat", "C.dat"]
        );
        // B and C are in flight: a second ask gets only what is new.
        assert_eq!(vfs.claim_missing(["B.dat", "D.dat"]), ["D.dat"]);
        // A failed fetch frees its path to be asked again.
        vfs.release("B.dat");
        assert_eq!(vfs.claim_missing(["B.dat", "C.dat"]), ["B.dat"]);
        // A fetched path is no longer in flight.
        vfs.insert("C.dat", vec![2]);
        assert_eq!(vfs.claim_missing(["C.dat"]), Vec::<String>::new());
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
