// crates/wolf-host/src/streaming.rs
//! A game served from a remote ZIP archive: [`StreamingIndex`] knows where
//! every entry sits in the archive (read from its central directory, so that
//! a page fetches the entry's bytes with one HTTP range request), and
//! [`StreamingVfs`] holds the entries fetched so far as the game's `Data`
//! folder ([`GameFiles`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use wolf_core::SceneDependencies;
use wolf_parsers::WolfMap;

use crate::assets::{
    AssetLoader, game_image_candidates, load_start_position, map_image_candidates,
    system_sound_candidates,
};
use crate::containers::ContainerRegistry;
use crate::files::{GameFiles, data_path, join};
use crate::sideload::{ZipEntry, find_data_root, normalize_path};

/// The files the game cannot start without, in the order they are fetched:
/// its settings, the databases (the system one in either spelling) and the
/// tilesets and common events. An archive may lack some (`System.dat` and the
/// second spelling of the system database are for other builds of the
/// editor).
const TIER1_CORE: [&str; 14] = [
    "BasicData/Game.dat",
    "BasicData/System.dat",
    "BasicData/SysDataBase.project",
    "BasicData/SysDataBase.dat",
    "BasicData/SysDatabase.project",
    "BasicData/SysDatabase.dat",
    "BasicData/DataBase.project",
    "BasicData/DataBase.dat",
    "BasicData/CDataBase.project",
    "BasicData/CDataBase.dat",
    "BasicData/TileSetData.dat",
    "BasicData/CommonEvent.dat",
    "TileSetData.dat",
    "CommonEvent.dat",
];

/// The files of the first tier that `index` holds, as paths of the `Data`
/// folder: the containers `registry` claims first (the `.wolf` archives; a
/// game packaged in one holds its core files there, and they are fetched
/// whole and read in memory), then the core files themselves.
pub fn tier1_core_paths(index: &StreamingIndex, registry: &ContainerRegistry) -> Vec<String> {
    let core = TIER1_CORE
        .iter()
        .copied()
        .filter(|path| index.get(path).is_some());
    index
        .container_paths(registry)
        .into_iter()
        .map(str::to_owned)
        .chain(core.map(str::to_owned))
        .collect()
}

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

    /// How many files of the `Data` folder the archive holds.
    pub fn total_count(&self) -> usize {
        self.entries.len()
    }

    /// The bytes of the `Data` folder's files, unpacked: what the vfs holds
    /// ([`StreamingVfs::cached_bytes`]) once it holds them all. The archive's
    /// own size ([`Self::total_archive_size`]) counts the packing, the headers
    /// and the files outside the folder, so it is not what a saturated vfs
    /// reaches.
    pub fn total_data_bytes(&self) -> u64 {
        self.entries.values().map(ZipEntry::size).sum()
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

    /// The containers `registry` claims (the `.wolf` archives, for the
    /// built-in ones) among the `Data` folder's files, sorted.
    pub fn container_paths(&self, registry: &ContainerRegistry) -> Vec<&str> {
        self.paths()
            .filter(|path| registry.is_container_name(path))
            .collect()
    }

    /// The paths of the `Data` folder's files, sorted.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Whether the archive holds MIDI music (`.mid` / `.midi`, in any case):
    /// a game with none plays everything from Ogg Vorbis or WAVE files and
    /// needs no SoundFont.
    pub fn has_midi_tracks(&self) -> bool {
        self.paths().any(|path| {
            let lower = path.to_ascii_lowercase();
            lower.ends_with(".mid") || lower.ends_with(".midi")
        })
    }

    /// The paths of the `Data` folder's files in the order the archive
    /// stores them: files fetched in this order are neighbours in the
    /// archive, so their ranges can be merged into one request.
    pub fn paths_by_offset(&self) -> Vec<&str> {
        let mut paths: Vec<(&str, u64)> = self
            .entries
            .iter()
            .map(|(path, entry)| (path.as_str(), entry.offset()))
            .collect();
        paths.sort_by_key(|&(_, offset)| offset);
        paths.into_iter().map(|(path, _)| path).collect()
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
    /// Paths the engine read before they were fetched, to be fetched next
    /// ([`Self::take_demanded`]).
    demanded: RwLock<HashSet<String>>,
    /// The bytes in `cached`, kept as entries come so that progress is read
    /// without walking them.
    cached_bytes: AtomicU64,
}

impl StreamingVfs {
    pub fn new(index: Option<StreamingIndex>) -> Self {
        Self {
            index,
            cached: RwLock::default(),
            requested: RwLock::default(),
            demanded: RwLock::default(),
            cached_bytes: AtomicU64::new(0),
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
            let added = bytes.len() as u64;
            let replaced = cached.insert(path, bytes).map_or(0, |old| old.len() as u64);
            // Under the write lock, so that the sum never trails an entry.
            self.cached_bytes.fetch_add(added, Ordering::Relaxed);
            self.cached_bytes.fetch_sub(replaced, Ordering::Relaxed);
        }
    }

    /// How many entries have been fetched.
    pub fn cached_count(&self) -> usize {
        self.cached.read().map_or(0, |cached| cached.len())
    }

    /// The bytes of the entries fetched, unpacked.
    pub fn cached_bytes(&self) -> u64 {
        self.cached_bytes.load(Ordering::Relaxed)
    }

    /// How far fetching the archive has got, against `index`: the entries
    /// and bytes fetched, then the entries and bytes there are
    /// ([`StreamingIndex::total_data_bytes`]).
    pub fn saturation_metrics(&self, index: &StreamingIndex) -> (usize, usize, u64, u64) {
        (
            self.cached_count(),
            index.total_count(),
            self.cached_bytes(),
            index.total_data_bytes(),
        )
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

    /// Like [`Self::claim_missing`], but claims the first of `paths` neither
    /// fetched nor claimed whose compressed sizes in `index` add up to
    /// `budget` bytes: the file that reaches it is the last, so a batch is as
    /// large as the files still to fetch allow however many `paths` are
    /// already claimed by others, and is never empty while a file is left
    /// (a path `index` does not hold counts as nothing).
    pub fn claim_missing_within<'a>(
        &self,
        index: &StreamingIndex,
        paths: impl IntoIterator<Item = &'a str>,
        budget: u64,
    ) -> Vec<String> {
        let (Ok(cached), Ok(mut requested)) = (self.cached.read(), self.requested.write()) else {
            return Vec::new();
        };
        let mut claimed = Vec::new();
        let mut bytes = 0u64;
        for path in paths.into_iter().map(data_path) {
            if cached.contains_key(&path) || !requested.insert(path.clone()) {
                continue;
            }
            bytes += index.get(&path).map_or(0, ZipEntry::compressed_size);
            claimed.push(path);
            if bytes >= budget {
                break;
            }
        }
        claimed
    }

    /// The entries the engine read since the last call that the archive
    /// holds and had not been fetched, in the `/` form: files the static
    /// scan of a scene missed, such as a sheet a variable names. Reading
    /// them again leaves them here until they are taken.
    pub fn take_demanded(&self) -> Vec<String> {
        self.demanded
            .write()
            .map(|mut demanded| demanded.drain().collect())
            .unwrap_or_default()
    }

    /// The files as the planning of fetches reads them: [`GameFiles::read`]
    /// of a file not fetched yet is not a demand for it.
    pub fn planning(&self) -> Planning<'_> {
        Planning(self)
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
    /// The file when fetched; else, when the archive holds it, it is
    /// recorded as demanded.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let key = data_path(path);
        if let Some(bytes) = self.cached.read().ok()?.get(&key) {
            return Some(bytes.clone());
        }
        if self
            .index
            .as_ref()
            .is_some_and(|index| index.get(&key).is_some())
            && let Ok(mut demanded) = self.demanded.write()
        {
            demanded.insert(key);
        }
        None
    }

    /// In the archive and not fetched yet.
    fn is_pending(&self, path: &str) -> bool {
        self.index
            .as_ref()
            .is_some_and(|index| index.get(path).is_some())
            && !self.has(path)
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

/// A [`StreamingVfs`] read to plan fetches ([`StreamingVfs::planning`]): it
/// answers as the vfs does but records no demands, so that looking at a file
/// that is not here yet (the next map's, say) does not fetch it at the
/// engine's priority.
#[derive(Debug)]
pub struct Planning<'a>(&'a StreamingVfs);

impl GameFiles for Planning<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.cached.read().ok()?.get(&data_path(path)).cloned()
    }

    fn is_pending(&self, path: &str) -> bool {
        self.0.is_pending(path)
    }

    fn list(&self, dir: &str) -> Vec<String> {
        self.0.list(dir)
    }
}

/// The file of map `map_id` the archive holds: the first of the files
/// [`AssetLoader::map_file_candidates`] tries that `index` has. The system
/// database in `vfs` names the map's file, so it is fetched first.
pub fn target_map_path(vfs: &StreamingVfs, index: &StreamingIndex, map_id: u32) -> Option<String> {
    AssetLoader::map_file_candidates(&vfs.planning(), map_id)
        .into_iter()
        .find(|path| index.get(path).is_some())
}

/// The ID and file of the map a new game starts on, when the system database
/// in `vfs` (fetched already) names it and the archive holds it. `None` when
/// the database is not fetched or gives no starting position.
fn start_map(vfs: &StreamingVfs, index: &StreamingIndex) -> Option<(u32, String)> {
    let (map_id, _) = load_start_position(&vfs.planning())?;
    Some((map_id, target_map_path(vfs, index, map_id)?))
}

/// The file of the map a new game starts on ([`start_map`]).
pub fn start_map_path(vfs: &StreamingVfs, index: &StreamingIndex) -> Option<String> {
    start_map(vfs, index).map(|(_, path)| path)
}

/// The first path of each of `images` that `index` holds.
fn present<'a>(
    index: &'a StreamingIndex,
    images: &'a [Vec<String>],
) -> impl Iterator<Item = String> + 'a {
    images
        .iter()
        .filter_map(|tries| tries.iter().find(|path| index.get(path).is_some()))
        .map(|path| data_path(path))
}

/// The images drawn on `map` (map `map_id`, if known) that the archive
/// holds, as paths of the `Data` folder: its tileset's images, panorama,
/// event character sheets and the pictures its events show. The engine loads
/// the first three as it enters the map and a picture once, when it is first
/// shown, so they must be here by then. The tileset data and system database
/// are read from `vfs`.
pub fn map_visual_paths(
    vfs: &StreamingVfs,
    index: &StreamingIndex,
    map: &WolfMap,
    map_id: Option<u32>,
) -> Vec<String> {
    let scene = wolf_core::extract_scene_dependencies(map);
    let deps = SceneDependencies {
        character_sheets: scene.character_sheets,
        pictures: scene.pictures,
        ..SceneDependencies::default()
    };
    let vfs = vfs.planning();
    let images = map_image_candidates(&vfs, map, map_id);
    let mut seen = HashSet::new();
    present(index, &images)
        .chain(index.resolve_dependencies(&vfs, &deps))
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

/// The images the game needs to start without stand-ins, once the core files
/// ([`tier1_core_paths`]) and the start map ([`start_map_path`]) are in
/// `vfs`: those of the start map ([`map_visual_paths`]), the hero's sheet,
/// the window images and the shadow sprites, the fonts, the system sounds
/// ([`boot_system_se_paths`]) and the system UI files
/// ([`boot_system_file_paths`]). Empty before the core files are fetched.
pub fn boot_visual_paths(vfs: &StreamingVfs, index: &StreamingIndex) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some((map_id, path)) = start_map(vfs, index)
        && let Some(map) = vfs
            .planning()
            .read(&path)
            .and_then(|bytes| WolfMap::from_bytes(&bytes).ok())
    {
        paths.extend(map_visual_paths(vfs, index, &map, Some(map_id)));
    }
    let images = game_image_candidates(&vfs.planning());
    let mut seen: HashSet<String> = paths.iter().cloned().collect();
    let fonts = boot_font_paths(index);
    let sounds = boot_system_se_paths(vfs, index);
    let system_files = boot_system_file_paths(index);
    paths.extend(
        present(index, &images)
            .chain(fonts)
            .chain(sounds)
            .chain(system_files)
            .filter(|path| seen.insert(path.clone())),
    );
    paths
}

/// The most compressed bytes of system sounds the boot set holds. The SE
/// list of a real game runs on to dozens of rows, door and footstep sounds
/// among them, and holds the menu sounds first.
const BOOT_SE_BUDGET: u64 = 2 * 1024 * 1024;

/// The sound effects of the system database's SE list that the archive
/// holds, in row order, as paths of the `Data` folder: the choice window
/// plays rows of it for confirm, cursor and cancel (system variables
/// 17..=19, set by the game's events), and a sound effect not fetched when it
/// is played is lost, so they are in the boot set ([`boot_visual_paths`])
/// before the first menu key. A file is found where the engine looks: at its
/// path, else by name in `SE/`. The list stops before the row that would take
/// the files past [`BOOT_SE_BUDGET`]. Empty before the system database is
/// fetched.
pub fn boot_system_se_paths(vfs: &StreamingVfs, index: &StreamingIndex) -> Vec<String> {
    se_within_budget(
        index,
        system_sound_candidates(&vfs.planning()),
        BOOT_SE_BUDGET,
    )
}

/// The files of `candidates` that `index` holds ([`boot_system_se_paths`]),
/// each once, up to the row that would take their compressed sizes past
/// `budget`.
fn se_within_budget(index: &StreamingIndex, candidates: Vec<String>, budget: u64) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    let mut paths = Vec::new();
    for path in candidates {
        let name = path.rsplit('/').next().unwrap_or(&path);
        let Some(found) = [path.clone(), join("SE", name)]
            .into_iter()
            .find(|candidate| index.get(candidate).is_some())
        else {
            continue;
        };
        if !seen.insert(found.clone()) {
            continue;
        }
        bytes += index.get(&found).map_or(0, ZipEntry::compressed_size);
        if bytes > budget {
            break;
        }
        paths.push(found);
    }
    paths
}

/// The font files the archive holds: those with a font extension (`.ttf`,
/// `.otf`, `.ttc`, `.woff2`, in any case) and everything under a `Font`
/// folder. Text is drawn with them from the first frame, so they are in the
/// boot set ([`boot_visual_paths`]).
pub fn boot_font_paths(index: &StreamingIndex) -> Vec<String> {
    index
        .paths()
        .filter(|path| {
            let lower = path.to_ascii_lowercase();
            lower.starts_with("font/")
                || [".ttf", ".otf", ".ttc", ".woff2"]
                    .iter()
                    .any(|extension| lower.ends_with(extension))
        })
        .map(str::to_owned)
        .collect()
}

/// The files under the system UI folders (`SystemFile/`, `SystemGraphic/`,
/// also below `Data/`, in any case): the pause and menu windows, icons and
/// cursors that common events draw, which are in the boot set
/// ([`boot_visual_paths`]) so that a menu opened before the player has
/// walked anywhere has all its frames.
pub fn boot_system_file_paths(index: &StreamingIndex) -> Vec<String> {
    const FOLDERS: [&str; 4] = [
        "systemfile/",
        "systemgraphic/",
        "data/systemfile/",
        "data/systemgraphic/",
    ];
    index
        .paths()
        .filter(|path| {
            let lower = path.to_ascii_lowercase();
            FOLDERS.iter().any(|folder| lower.starts_with(folder))
        })
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sideload::read_zip_entry_slice;
    use crate::sideload::test_support::zip;
    use crate::sideload::{ZipEntry, locate_zip_directory, read_zip_directory};
    use pretty_assertions::assert_eq;
    use std::rc::Rc;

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

    #[test]
    fn a_batch_claims_only_what_it_takes() {
        // Four stored files of 100 bytes.
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"game", false),
            (b"Data/A.dat", &[1; 100], false),
            (b"Data/B.dat", &[2; 100], false),
            (b"Data/C.dat", &[3; 100], false),
            (b"Data/D.dat", &[4; 100], false),
            (b"Data/E.dat", &[5; 100], false),
        ]);
        let index = index_of(&bytes);
        let vfs = StreamingVfs::default();
        vfs.insert("A.dat", vec![1]);
        // A is fetched and B is in flight: a budget of 150 bytes takes C and D.
        vfs.claim_missing(["B.dat"]);
        assert_eq!(
            vfs.claim_missing_within(&index, ["A.dat", "B.dat", "C.dat", "D.dat", "E.dat"], 150),
            ["C.dat", "D.dat"]
        );
        // E was not claimed by that batch.
        assert_eq!(vfs.claim_missing(["E.dat"]), ["E.dat"]);
        assert_eq!(
            vfs.claim_missing_within(&index, ["A.dat", "B.dat"], 400),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_batch_ends_with_the_file_that_reaches_the_budget() {
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"game", false),
            (b"Data/A.dat", &[1; 100], false),
            (b"Data/B.dat", &[2; 100], false),
            (b"Data/C.dat", &[3; 100], false),
        ]);
        let index = index_of(&bytes);
        let vfs = StreamingVfs::default();
        let all = ["A.dat", "B.dat", "C.dat"];
        // Exactly on the budget: that file is the last.
        assert_eq!(
            vfs.claim_missing_within(&index, all, 200),
            ["A.dat", "B.dat"]
        );
        // A budget below one file still takes one; a path out of the archive is free.
        assert_eq!(
            vfs.claim_missing_within(&index, ["Gone.dat", "C.dat"], 1),
            ["Gone.dat", "C.dat"]
        );
        assert_eq!(
            vfs.claim_missing_within(&index, all, 0),
            Vec::<String>::new()
        );
    }

    #[test]
    fn saturation_counts_what_is_fetched_against_what_the_archive_holds() {
        let bytes = archive();
        let index = index_of(&bytes);
        let vfs = StreamingVfs::new(Some(index.clone()));
        // `Game.exe` is outside the Data folder: three files, 10 + 10 + 10 bytes.
        assert_eq!(index.total_count(), 3);
        assert_eq!(index.total_data_bytes(), 30);
        assert_eq!(vfs.saturation_metrics(&index), (0, 3, 0, 30));
        vfs.insert("BasicData/Game.dat", b"game-bytes".to_vec());
        vfs.insert("MapData/Town.mps", b"town".to_vec());
        assert_eq!(vfs.saturation_metrics(&index), (2, 3, 14, 30));
        // Storing a file again replaces it: its bytes are not counted twice.
        vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
        assert_eq!(vfs.saturation_metrics(&index), (2, 3, 20, 30));
        vfs.insert("MapData/Cave.mps", b"cave-bytes".to_vec());
        assert_eq!(vfs.saturation_metrics(&index), (3, 3, 30, 30));
        assert_eq!(index.total_archive_size(), bytes.len() as u64);
    }

    #[test]
    fn paths_by_offset_follow_the_archive_not_the_names() {
        let index = index_of(&archive());
        assert_eq!(
            index.paths_by_offset(),
            ["BasicData/Game.dat", "MapData/Town.mps", "MapData/Cave.mps"]
        );
        assert_eq!(
            index.paths().collect::<Vec<_>>(),
            ["BasicData/Game.dat", "MapData/Cave.mps", "MapData/Town.mps"]
        );
    }

    /// A streamed game that ships `Data.wolf` and `SE.wolf` beside a loose font.
    fn packaged_game() -> Vec<u8> {
        let data = wolf_parsers::archive_fixture::stored_v3_archive(&[
            ("BasicData/Game.dat", b"packed-game"),
            ("MapData/Town.mps", b"packed-town"),
        ]);
        let se = wolf_parsers::archive_fixture::stored_v3_archive(&[("Step.ogg", b"OggS-step")]);
        zip(&[
            (b"Game/Data/Data.wolf", &data, false),
            (b"Game/Data/SE.wolf", &se, false),
            (b"Game/Data/Font.ttf", b"font", true),
            (b"Game/Game.exe", b"exe", true),
        ])
    }

    #[test]
    fn packaged_archives_are_fetched_first_and_read_in_memory() {
        let bytes = packaged_game();
        let index = index_of(&bytes);
        assert_eq!(
            index.container_paths(&ContainerRegistry::builtin()),
            ["Data.wolf", "SE.wolf"]
        );
        assert_eq!(
            tier1_core_paths(&index, &ContainerRegistry::builtin()),
            ["Data.wolf", "SE.wolf"]
        );

        let vfs = Rc::new(StreamingVfs::new(Some(index.clone())));
        // Before the archives are fetched nothing of them reads.
        assert_eq!(vfs.read("BasicData/Game.dat"), None);
        hydrate_from(
            &bytes,
            &vfs,
            &tier1_core_paths(&index, &ContainerRegistry::builtin()),
        );
        let files = crate::mount_archives_with(vfs.clone(), &ContainerRegistry::builtin());
        assert_eq!(
            files.read("BasicData/Game.dat"),
            Some(b"packed-game".to_vec())
        );
        assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS-step".to_vec()));
        assert!(
            files
                .list("MapData")
                .contains(&"MapData/Town.mps".to_owned())
        );
        // A loose entry that is still to come is pending, not missing.
        assert!(files.is_pending("Font.ttf"));
        assert!(!files.is_pending("MapData/Town.mps"));
        vfs.insert("Font.ttf", b"font".to_vec());
        assert!(!files.is_pending("Font.ttf"));
    }

    #[test]
    fn a_path_in_the_archive_but_not_fetched_is_pending() {
        let vfs = StreamingVfs::new(Some(index_with(&["MapData/Map002.mps"])));
        assert!(vfs.is_pending("MapData/Map002.mps"));
        assert!(vfs.is_pending("MapData\\Map002.mps"));
        assert!(!vfs.is_pending("MapData/Map003.mps"), "not in the archive");
        vfs.insert("MapData/Map002.mps", vec![1]);
        assert!(!vfs.is_pending("MapData/Map002.mps"), "fetched");
        assert!(!StreamingVfs::new(None).is_pending("MapData/Map002.mps"));
    }

    /// The files under `dir`, as `(path relative to dir, bytes)`.
    fn read_tree(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
        fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
            entries.sort_by_key(std::fs::DirEntry::path);
            for entry in entries {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                    out.push((relative.replace('\\', "/"), std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, dir, &mut files);
        files
    }

    /// Fetches `paths` out of `archive` into `vfs`, as the browser does by
    /// range requests.
    fn hydrate_from(archive: &[u8], vfs: &StreamingVfs, paths: &[String]) {
        let index = vfs.index().unwrap();
        for path in paths {
            let entry = index.get(path).unwrap();
            vfs.insert(
                path,
                crate::sideload::read_zip_entry(archive, entry).unwrap(),
            );
        }
    }

    /// An archive of every file of the `Data` folder `data`, stored.
    fn whole_game_archive(data: &std::path::Path) -> Vec<u8> {
        let files = read_tree(data);
        let named: Vec<(Vec<u8>, &[u8])> = files
            .iter()
            .map(|(path, bytes)| (format!("Data/{path}").into_bytes(), bytes.as_slice()))
            .collect();
        let entries: Vec<(&[u8], &[u8], bool)> = named
            .iter()
            .map(|(name, bytes)| (name.as_slice(), *bytes, false))
            .collect();
        zip(&entries)
    }

    #[test]
    fn a_maps_visual_set_loads_its_tileset_sheets_and_pictures() {
        let Some(data) = sample_data() else {
            eprintln!("skipped: the Sample Game is not in .targets");
            return;
        };
        let archive = whole_game_archive(&data);
        let index = index_of(&archive);
        let vfs = Rc::new(StreamingVfs::new(Some(index.clone())));
        hydrate_from(
            &archive,
            &vfs,
            &tier1_core_paths(&index, &ContainerRegistry::builtin()),
        );
        let town = std::fs::read(data.join("MapData/SampleMapA.mps")).unwrap();
        let map = WolfMap::from_bytes(&town).unwrap();
        let wanted = wolf_core::extract_scene_dependencies(&map);
        assert!(!wanted.character_sheets.is_empty() && !wanted.pictures.is_empty());

        let visuals = map_visual_paths(&vfs, &index, &map, Some(1));
        hydrate_from(&archive, &vfs, &visuals);
        for sheet in &wanted.character_sheets {
            assert!(vfs.has(sheet), "{sheet}");
        }
        for picture in wanted.pictures.iter().filter(|p| index.get(p).is_some()) {
            assert!(vfs.has(picture), "{picture}");
        }
        let mut synthetic = Vec::new();
        let assets = crate::AssetLoader::load_map_assets(vfs.as_ref(), &map, 16, &mut synthetic);
        assert_eq!(synthetic, Vec::<&str>::new());
        assert_eq!(assets.event_textures.len(), wanted.character_sheets.len());
        // Paths are listed once, and no sound is among them.
        let unique: HashSet<&String> = visuals.iter().collect();
        assert_eq!(unique.len(), visuals.len());
        assert!(
            visuals
                .iter()
                .all(|p| !p.starts_with("SE/") && !p.ends_with(".ogg"))
        );
    }

    #[test]
    fn the_boot_set_leaves_no_synthetic_graphics() {
        let Some(data) = sample_data() else {
            eprintln!("skipped: the Sample Game is not in .targets");
            return;
        };
        let archive = whole_game_archive(&data);
        let index = index_of(&archive);
        let vfs = Rc::new(StreamingVfs::new(Some(index.clone())));

        // The three stages the browser fetches before the game starts.
        hydrate_from(
            &archive,
            &vfs,
            &tier1_core_paths(&index, &ContainerRegistry::builtin()),
        );
        hydrate_from(&archive, &vfs, &[start_map_path(&vfs, &index).unwrap()]);
        let visuals = boot_visual_paths(&vfs, &index);
        hydrate_from(&archive, &vfs, &visuals);

        let game = crate::AssetLoader::load_from(Some(vfs.clone()));
        assert_eq!(game.synthetic, Vec::<&str>::new());
        // This Game.dat names no hero sheet, so the engine loads none.
        assert!(game.player_texture.is_none());
        // Its graphics are those of the game with every file fetched.
        let whole = Rc::new(StreamingVfs::new(Some(index.clone())));
        let everything: Vec<String> = index.paths().map(str::to_owned).collect();
        hydrate_from(&archive, &whole, &everything);
        let whole = crate::AssetLoader::load_from(Some(whole));
        assert_eq!(game.map_id, whole.map_id);
        assert_eq!(game.base_texture.width, whole.base_texture.width);
        assert_eq!(game.base_texture.height, whole.base_texture.height);
        let loaded = |textures: &[Option<wolf_render::Texture>]| {
            textures.iter().filter(|texture| texture.is_some()).count()
        };
        assert!(
            loaded(&whole.autotile_textures) > 0,
            "the map uses autotiles"
        );
        assert_eq!(
            loaded(&game.autotile_textures),
            loaded(&whole.autotile_textures)
        );
        assert_eq!(game.event_textures.len(), whole.event_textures.len());
        // Music and the map's own sound effects are not part of it.
        assert!(
            visuals
                .iter()
                .all(|path| !path.starts_with("BGM/") && !path.starts_with("SE/")),
            "{visuals:?}"
        );

        assert!(visuals.len() < index.paths().count() / 2, "{visuals:?}");
    }

    #[test]
    fn midi_tracks_are_told_by_extension() {
        assert!(index_with(&["BGM/Town.mid"]).has_midi_tracks());
        assert!(index_with(&["BGM/Town.MIDI"]).has_midi_tracks());
        assert!(!index_with(&["BGM/Town.ogg", "SE/Get.wav", "Mid/x.mid.ogg"]).has_midi_tracks());
        assert!(!index_with(&[]).has_midi_tracks());
    }

    #[test]
    fn system_sounds_are_the_se_list_rows_the_archive_holds() {
        let Some(data) = sample_data() else {
            eprintln!("skipped: the Sample Game is not in .targets");
            return;
        };
        let archive = whole_game_archive(&data);
        let index = index_of(&archive);
        let vfs = StreamingVfs::new(Some(index.clone()));
        // The system database names them, so nothing is known before it is fetched.
        assert_eq!(boot_system_se_paths(&vfs, &index), Vec::<String>::new());
        hydrate_from(
            &archive,
            &vfs,
            &tier1_core_paths(&index, &ContainerRegistry::builtin()),
        );
        let sounds = boot_system_se_paths(&vfs, &index);
        assert_eq!(
            sounds,
            [
                "SystemFile/SE_Enter.ogg",
                "SystemFile/SE_Cursor.ogg",
                "SystemFile/SE_Cancel.ogg"
            ]
        );
        // They are part of the boot set, once.
        let boot = boot_visual_paths(&vfs, &index);
        for sound in &sounds {
            assert_eq!(
                boot.iter().filter(|path| *path == sound).count(),
                1,
                "{sound}"
            );
        }
    }

    #[test]
    fn a_sound_is_found_by_its_name_in_the_se_folder() {
        let index = index_with(&["SE/Enter.wav", "SE/Cancel.wav"]);
        let rows = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            se_within_budget(
                &index,
                rows(&[
                    "SE/Enter.wav",
                    "Other/Cancel.wav",
                    "SE/Enter.wav",
                    "SE/Gone.wav"
                ]),
                u64::MAX
            ),
            ["SE/Enter.wav", "SE/Cancel.wav"]
        );
    }

    #[test]
    fn the_system_sounds_stop_before_the_row_past_the_budget() {
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"game", false),
            (b"Data/SE/A.wav", &[1; 100], false),
            (b"Data/SE/B.wav", &[2; 100], false),
            (b"Data/SE/C.wav", &[3; 100], false),
        ]);
        let index = index_of(&bytes);
        let rows: Vec<String> = ["SE/A.wav", "SE/B.wav", "SE/C.wav"]
            .map(str::to_owned)
            .into();
        assert_eq!(
            se_within_budget(&index, rows.clone(), 250),
            ["SE/A.wav", "SE/B.wav"]
        );
        assert_eq!(se_within_budget(&index, rows.clone(), 300).len(), 3);
        assert_eq!(se_within_budget(&index, rows, 50), Vec::<String>::new());
    }

    #[test]
    fn the_hero_sheet_is_part_of_the_boot_set_when_the_game_has_one() {
        // Without a Game.dat the engine tries the Sample Game's heroine.
        let index = index_with(&[
            "CharaChip/Special_Wolfarl.png",
            "CharaChip/Other.png",
            "SE/Hit.ogg",
        ]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        assert_eq!(
            boot_visual_paths(&vfs, &index),
            ["CharaChip/Special_Wolfarl.png"]
        );
    }

    #[test]
    fn a_map_in_the_archive_is_found_by_its_id() {
        let index = index_with(&["MapData/SampleMapB.mps"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        assert_eq!(
            target_map_path(&vfs, &index, 2).as_deref(),
            Some("MapData/SampleMapB.mps")
        );
        assert_eq!(target_map_path(&vfs, &index, 40), None);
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

    #[test]
    fn a_read_of_an_entry_still_downloading_is_demanded() {
        let bytes = archive();
        let vfs = StreamingVfs::new(Some(index_of(&bytes)));
        assert_eq!(vfs.read("MapData/Town.mps"), None);
        assert_eq!(vfs.read("MapData/Town.mps"), None);
        // An entry the archive lacks is missing, not on its way.
        assert_eq!(vfs.read("MapData/Nowhere.mps"), None);
        assert_eq!(vfs.take_demanded(), ["MapData/Town.mps"]);
        assert_eq!(vfs.take_demanded(), Vec::<String>::new());
    }

    #[test]
    fn a_fetched_entry_is_not_demanded() {
        let bytes = archive();
        let vfs = StreamingVfs::new(Some(index_of(&bytes)));
        vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
        assert_eq!(vfs.read("MapData/Town.mps"), Some(b"town-bytes".to_vec()));
        assert_eq!(vfs.take_demanded(), Vec::<String>::new());
    }

    #[test]
    fn a_backslash_path_is_demanded_in_the_slash_form() {
        let bytes = archive();
        let vfs = StreamingVfs::new(Some(index_of(&bytes)));
        assert_eq!(vfs.read("MapData\\Town.mps"), None);
        assert_eq!(vfs.take_demanded(), ["MapData/Town.mps"]);
    }

    #[test]
    fn planning_what_to_fetch_demands_nothing() {
        let bytes = archive();
        let index = index_of(&bytes);
        let vfs = StreamingVfs::new(Some(index.clone()));
        // These read the databases and maps, none of them fetched yet.
        let _ = boot_visual_paths(&vfs, &index);
        let _ = start_map_path(&vfs, &index);
        let _ = target_map_path(&vfs, &index, 1);
        assert_eq!(vfs.take_demanded(), Vec::<String>::new());
    }

    #[test]
    fn the_archives_fonts_are_listed_by_extension_or_folder() {
        let index = index_with(&[
            "Mincho.TTF",
            "Fonts/Gothic.otf",
            "Collection.ttc",
            "Web.woff2",
            "Font/Odd.dat",
            "font/lower.bin",
            "CharaChip/Font.png",
        ]);
        assert_eq!(
            boot_font_paths(&index),
            [
                "Collection.ttc",
                "Font/Odd.dat",
                "Fonts/Gothic.otf",
                "Mincho.TTF",
                "Web.woff2",
                "font/lower.bin",
            ]
        );
    }

    #[test]
    fn the_boot_set_holds_the_fonts() {
        let index = index_with(&["Mincho.ttf", "CharaChip/Other.png"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        assert_eq!(boot_visual_paths(&vfs, &index), ["Mincho.ttf"]);
    }

    #[test]
    fn the_system_ui_folders_are_listed_in_any_case() {
        let index = index_with(&[
            "SystemFile/Text_Pause.png",
            "systemgraphic/Cursor.PNG",
            "Data/SystemFile/Window_NES.png",
            "Data/SystemGraphic/Frame.bmp",
            "SystemFileExtra/Nope.png",
            "CharaChip/SystemFile/Nope.png",
        ]);
        assert_eq!(
            boot_system_file_paths(&index),
            [
                "Data/SystemFile/Window_NES.png",
                "Data/SystemGraphic/Frame.bmp",
                "SystemFile/Text_Pause.png",
                "systemgraphic/Cursor.PNG",
            ]
        );
    }

    #[test]
    fn the_boot_set_holds_the_system_ui_files() {
        let index = index_with(&["SystemFile/Text_Pause.png", "CharaChip/Other.png"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        assert_eq!(
            boot_visual_paths(&vfs, &index),
            ["SystemFile/Text_Pause.png"]
        );
    }

    #[test]
    fn the_fallback_hero_is_fetched_though_game_dat_names_none() {
        let Some(data) = sample_data() else {
            eprintln!("skipped: the Sample Game is not in .targets");
            return;
        };
        let game = std::fs::read(data.join("BasicData/Game.dat")).unwrap();
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", &game, true),
            (b"Data/CharaChip/Special_Wolfarl.png", b"png", true),
            (b"Data/CharaChip/Other.png", b"png", true),
        ]);
        let index = index_of(&bytes);
        let vfs = StreamingVfs::new(Some(index.clone()));
        vfs.insert("BasicData/Game.dat", game);
        assert_eq!(
            boot_visual_paths(&vfs, &index),
            ["CharaChip/Special_Wolfarl.png"]
        );
    }
}
