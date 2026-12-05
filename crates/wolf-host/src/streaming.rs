//! A game served from a remote ZIP archive: [`StreamingIndex`] knows where
//! every entry sits in the archive (read from its central directory, so that
//! a page fetches the entry's bytes with one HTTP range request), and
//! [`StreamingVfs`] holds the entries fetched so far as the game's `Data`
//! folder ([`GameFiles`]).

use std::collections::{BTreeMap, HashSet};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use wolf_core::SceneDependencies;
use wolf_parsers::WolfMap;

use crate::assets::{
    AssetLoader, game_image_candidates, load_start_position, map_image_candidates,
    system_sound_candidates,
};
use crate::containers::ContainerRegistry;
use crate::files::{CaseIndex, GameFiles, data_path, join, list_keys};
use crate::sideload::{ZipEntry, find_data_root_reading, normalize_path};

/// The files the game cannot start without, in the order they are fetched:
/// its settings, the databases (the system one in either spelling) and the
/// tilesets and common events. An archive may lack some (`System.dat` and the
/// second spelling of the system database are for other builds of the
/// editor).
const TIER1_CORE: [&str; 15] = [
    "BasicData/Game.dat",
    wolf_parsers::pe_version::EXE_VERSION_RECORD,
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
        .filter_map(|path| index.canonical_path(path));
    let mut seen = std::collections::HashSet::new();
    index
        .container_paths(registry)
        .into_iter()
        .map(str::to_owned)
        .chain(core.map(str::to_owned))
        .filter(|path| seen.insert(path.clone()))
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
    /// The first of `entries` by sorted path for each lower-cased path.
    lower: CaseIndex,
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
    /// entries' names ([`crate::sideload::find_data_root`]); entries outside it are left out.
    pub fn new(entries: Vec<ZipEntry>, total_archive_size: u64) -> Self {
        Self::new_reading(entries, total_archive_size, crate::ArchiveNames::BUILTIN)
    }

    /// [`Self::new`] where the archives `names` reads name the `Data` folder too
    /// ([`crate::sideload::find_data_root_reading`]).
    pub fn new_reading(
        entries: Vec<ZipEntry>,
        total_archive_size: u64,
        names: crate::ArchiveNames<'_>,
    ) -> Self {
        let mut starts: Vec<u64> = entries.iter().map(ZipEntry::offset).collect();
        starts.sort_unstable();
        starts.dedup();
        let paths: Vec<Option<String>> = entries
            .iter()
            .map(|entry| normalize_path(&entry.name))
            .collect();
        let root = find_data_root_reading(paths.iter().flatten().map(String::as_str), names);
        let entries: BTreeMap<String, ZipEntry> = entries
            .into_iter()
            .zip(paths)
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
        let lower = CaseIndex::from_keys(entries.keys().map(String::as_str));
        Self {
            entries,
            lower,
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

    /// The path the archive holds for `path` of the `Data` folder, in any case: the exact
    /// spelling when the archive has it, else the first in sorted order that differs only in
    /// case, as the game's own disk finds it. Fetches and caches key on this spelling so that
    /// two spellings of one file are one.
    pub fn canonical_path<'a>(&'a self, path: &str) -> Option<&'a str> {
        self.lower.canonical(&self.entries, path)
    }

    /// The entry at `path` of the `Data` folder, in any case ([`Self::canonical_path`]).
    pub fn get(&self, path: &str) -> Option<&ZipEntry> {
        self.entries.get(self.canonical_path(path)?)
    }

    /// The bytes of the archive, first to last, that hold the entry at
    /// `path`: its local header, name, extra field and data, with
    /// `RANGE_SLACK` bytes to spare but not into the next entry. A header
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
            if let Some(path) = candidates
                .into_iter()
                .find_map(|path| self.canonical_path(&path))
            {
                take(path.to_owned());
            }
        }
        let in_folder = |folder: &str, name: &str| {
            let path = data_path(name);
            let file = path.rsplit('/').next().unwrap_or(&path);
            join(folder, file)
        };
        for name in &deps.character_sheets {
            let candidates = [data_path(name), in_folder("CharaChip", name)];
            if let Some(path) = candidates
                .into_iter()
                .find_map(|path| self.canonical_path(&path))
            {
                take(path.to_owned());
            }
        }
        for name in &deps.pictures {
            if let Some(path) = self.canonical_path(name) {
                take(path.to_owned());
            }
        }
        for name in &deps.audio_files {
            let candidates = std::iter::once(data_path(name))
                .chain(["BGM", "BGS", "SE"].map(|folder| in_folder(folder, name)));
            if let Some(path) = candidates
                .into_iter()
                .find_map(|path| self.canonical_path(&path))
            {
                take(path.to_owned());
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

/// The entries fetched so far, by the path the archive holds them under.
#[derive(Debug, Default)]
struct Fetched {
    files: BTreeMap<String, Vec<u8>>,
    /// The first of `files` by sorted path for each lower-cased path: the answer for a path no
    /// archive index names.
    lower: CaseIndex,
}

/// The `Data` folder of a game being streamed: the entries fetched so far.
/// [`GameFiles::read`] answers `None` for an entry still to be fetched.
///
/// A path is taken in any case: it is the archive's own spelling of it
/// ([`StreamingIndex::canonical_path`]) that is claimed, demanded and kept, so two spellings of
/// one file are fetched and counted once.
#[derive(Debug, Default)]
pub struct StreamingVfs {
    index: Option<StreamingIndex>,
    cached: RwLock<Fetched>,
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
    /// Creates a file tree over `index`, with nothing fetched yet; `None` for a tree with no file.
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

    /// The key `path` is kept under: the archive's spelling of it, else that of an entry fetched
    /// without one, else the path as normalized.
    fn key_of(&self, fetched: &Fetched, path: &str) -> String {
        self.index
            .as_ref()
            .and_then(|index| index.canonical_path(path))
            .or_else(|| fetched.lower.canonical(&fetched.files, path))
            .map_or_else(|| data_path(path), str::to_owned)
    }

    /// Stores the unpacked content of the entry at `path`.
    pub fn insert(&self, path: &str, bytes: Vec<u8>) {
        let Ok(mut cached) = self.cached.write() else {
            return;
        };
        let key = self.key_of(&cached, path);
        cached.lower.insert(&key);
        let added = bytes.len() as u64;
        let replaced = cached
            .files
            .insert(key.clone(), bytes)
            .map_or(0, |old| old.len() as u64);
        // Under the write lock, so that the sum never trails an entry.
        self.cached_bytes.fetch_add(added, Ordering::Relaxed);
        self.cached_bytes.fetch_sub(replaced, Ordering::Relaxed);
        if let Ok(mut requested) = self.requested.write() {
            requested.remove(&key);
        }
    }

    /// How many entries have been fetched.
    pub fn cached_count(&self) -> usize {
        self.cached.read().map_or(0, |cached| cached.files.len())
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
            .is_ok_and(|cached| cached.files.contains_key(&self.key_of(&cached, path)))
    }

    /// Those of `paths` neither fetched nor claimed yet, in order and once,
    /// in the `/` form and the archive's spelling; they are claimed, so that a second fetcher
    /// asking for the same files does not fetch them again. [`Self::insert`]
    /// settles a claim, [`Self::release`] gives one up.
    pub fn claim_missing<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let (Ok(cached), Ok(mut requested)) = (self.cached.read(), self.requested.write()) else {
            return Vec::new();
        };
        paths
            .into_iter()
            .map(|path| self.key_of(&cached, path))
            .filter(|key| !cached.files.contains_key(key) && requested.insert(key.clone()))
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
        for key in paths.into_iter().map(|path| self.key_of(&cached, path)) {
            if cached.files.contains_key(&key) || !requested.insert(key.clone()) {
                continue;
            }
            bytes += index.get(&key).map_or(0, ZipEntry::compressed_size);
            claimed.push(key);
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
        let Ok(cached) = self.cached.read() else {
            return;
        };
        let key = self.key_of(&cached, path);
        if let Ok(mut requested) = self.requested.write() {
            requested.remove(&key);
        }
    }

    /// Those of `paths` not fetched yet, in order, in the `/` form and the archive's spelling.
    pub fn missing_from<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let Ok(cached) = self.cached.read() else {
            return paths.into_iter().map(data_path).collect();
        };
        paths
            .into_iter()
            .map(|path| self.key_of(&cached, path))
            .filter(|key| !cached.files.contains_key(key))
            .collect()
    }

    /// The bytes fetched for `path`, in any case.
    fn fetched(&self, path: &str) -> Option<Vec<u8>> {
        let cached = self.cached.read().ok()?;
        cached.files.get(&self.key_of(&cached, path)).cloned()
    }
}

impl GameFiles for StreamingVfs {
    /// The file when fetched; else, when the archive holds it, it is
    /// recorded as demanded.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.fetched(path) {
            return Some(bytes);
        }
        if let Some(key) = self
            .index
            .as_ref()
            .and_then(|index| index.canonical_path(path))
            && let Ok(mut demanded) = self.demanded.write()
        {
            demanded.insert(key.to_owned());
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
        let Ok(cached) = self.cached.read() else {
            return Vec::new();
        };
        let keys: Vec<&str> = self
            .index
            .iter()
            .flat_map(StreamingIndex::paths)
            .chain(cached.files.keys().map(String::as_str))
            .collect();
        list_keys(keys.iter().copied(), dir)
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
        self.0.fetched(path)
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
        .find_map(|path| index.canonical_path(&path).map(str::to_owned))
}

/// The ID and file of the map a new game starts on, when the system database
/// in `vfs` (fetched already) names it and the archive holds it. `None` when
/// the database is not fetched or gives no starting position.
fn start_map(vfs: &StreamingVfs, index: &StreamingIndex) -> Option<(u32, String)> {
    let (map_id, _) = load_start_position(&vfs.planning())?;
    Some((map_id, target_map_path(vfs, index, map_id)?))
}

/// The file of the map a new game starts on (`start_map`).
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
        .filter_map(|tries| tries.iter().find_map(|path| index.canonical_path(path)))
        .map(str::to_owned)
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
/// the files past `BOOT_SE_BUDGET`. Empty before the system database is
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
            .find_map(|candidate| index.canonical_path(&candidate).map(str::to_owned))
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
mod tests;
