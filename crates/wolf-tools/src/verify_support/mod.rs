//! Shared by the autonomous verification tools (`audit_game_static`,
//! `sweep_maps` and `fuzz_common_events`): the `--target` aliases, the flag
//! parser, a case-insensitive index of the game's files and the list of the
//! maps a game holds.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wolf_core::AnomalyCounters;
use wolf_host::GameFiles;
use wolf_host::files::{data_path, join};
use wolf_parsers::{MapTree, WolfDatabase, WolfTileSetData};

use crate::game_data;

const TARGETS_DIR: &str = ".targets";
/// Target aliases and the reference-games folder each names.
const TARGETS: [(&str, &str); 10] = [
    ("sample", "wolf_game_v3691_en"),
    ("v3691", "wolf_game_v3691_en"),
    ("v200", "v200"),
    ("v3", "wolf_game_v3733_ja"),
    ("v3733", "wolf_game_v3733_ja"),
    ("v3735", "wolf_game_v3735_ja"),
    ("v300_utf8", "v300_utf8"),
    ("v2", "wolf_game_v3691_en"),
    ("v224", "wolf_game_v224z_en"),
    ("v224z", "wolf_game_v224z_en"),
];

/// The map settings type of the system database, and the string slot of a
/// row that holds the map's file name (`assets.rs` reads the same cells).
const MAP_SETTINGS_TYPE: usize = 0;
const MAP_FILENAME_SLOT: usize = 0;

/// The kinds `counters` counted at least once, by name, for a report.
pub fn anomaly_map(counters: &AnomalyCounters) -> BTreeMap<String, u64> {
    counters
        .iter()
        .map(|(anomaly, count)| (anomaly.to_string(), count))
        .collect()
}

/// Adds `more` into `total`.
pub fn merge_anomaly_maps(total: &mut BTreeMap<String, u64>, more: &BTreeMap<String, u64>) {
    for (name, count) in more {
        let slot = total.entry(name.clone()).or_insert(0);
        *slot = slot.saturating_add(*count);
    }
}

/// `Kind=n, Kind=n` for a printed line.
pub fn format_anomalies(map: &BTreeMap<String, u64>) -> String {
    map.iter()
        .map(|(name, count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The command line: `--flag value` pairs and bare `--flag` switches.
pub struct Args {
    values: HashMap<String, String>,
    switches: HashSet<String>,
}

impl Args {
    /// Splits `args` into the flags of `value_flags` (each takes a value) and
    /// of `switches` (each takes none); anything else is an error carrying
    /// `usage`.
    pub fn parse(
        args: &[String],
        value_flags: &[&str],
        switches: &[&str],
        usage: &str,
    ) -> Result<Self, String> {
        let mut parsed = Self {
            values: HashMap::new(),
            switches: HashSet::new(),
        };
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            if flag == "-h" || flag == "--help" {
                return Err(usage.to_owned());
            }
            if switches.contains(&flag.as_str()) {
                parsed.switches.insert(flag.clone());
            } else if value_flags.contains(&flag.as_str()) {
                let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
                parsed.values.insert(flag.clone(), value.clone());
            } else {
                return Err(format!("unknown argument {flag:?}\n{usage}"));
            }
        }
        Ok(parsed)
    }

    pub fn value(&self, flag: &str) -> Option<&str> {
        self.values.get(flag).map(String::as_str)
    }

    pub fn has(&self, flag: &str) -> bool {
        self.switches.contains(flag)
    }

    /// The number after `flag`, or `default` without it.
    pub fn number<T: std::str::FromStr>(&self, flag: &str, default: T) -> Result<T, String> {
        match self.value(flag) {
            None => Ok(default),
            Some(text) => text
                .parse()
                .map_err(|_| format!("bad value '{text}' for {flag}")),
        }
    }
}

/// The game a tool runs on.
pub struct Target {
    /// The alias, or the folder's name for a `--data-dir`.
    pub label: String,
    pub data_dir: PathBuf,
}

/// The target `--target` or `--data-dir` names (the v2 game, else the Sample
/// Game, without either).
pub fn resolve_target(args: &Args, usage: &str) -> Result<Target, String> {
    let folder = |alias: &str| {
        TARGETS
            .iter()
            .find(|(name, _)| *name == alias)
            .map(|(_, folder)| game_data::data_dir(&Path::new(TARGETS_DIR).join(folder)))
            .ok_or_else(|| format!("unknown target '{alias}'\n{usage}"))
    };
    let target = if let Some(dir) = args.value("--data-dir") {
        let data_dir = PathBuf::from(dir);
        let label = game_data::game_dir(&data_dir).file_name().map_or_else(
            || dir.to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        Target { label, data_dir }
    } else {
        let alias = match args.value("--target") {
            Some(alias) => alias,
            None if folder("v200")?.is_dir() => "v200",
            None => "sample",
        };
        Target {
            label: alias.to_owned(),
            data_dir: folder(alias)?,
        }
    };
    if target.data_dir.is_dir() {
        Ok(target)
    } else {
        Err(format!(
            "data folder {} not found",
            target.data_dir.display()
        ))
    }
}

/// Every file of a game folder (loose or inside a `.wolf` archive), by its
/// lowercase `/`-separated path: the case-insensitive existence check the
/// game's Windows disk gave its paths, without reading a file.
pub struct FileIndex {
    paths: HashSet<String>,
}

impl FileIndex {
    /// An index of `paths`, for tests.
    pub fn from_paths(paths: impl IntoIterator<Item = String>) -> Self {
        Self {
            paths: paths.into_iter().map(|path| path.to_lowercase()).collect(),
        }
    }

    pub fn build(files: &dyn GameFiles) -> Self {
        let mut paths = HashSet::new();
        let mut folders = vec![String::new()];
        while let Some(folder) = folders.pop() {
            for entry in files.list(&folder) {
                let name = entry.rsplit('/').next().unwrap_or(&entry);
                // A name with an extension is a file: listing it would cost a
                // directory read each, and a game holds thousands.
                if name.contains('.') {
                    paths.insert(entry.to_lowercase());
                    continue;
                }
                let inside = files.list(&entry);
                if inside.is_empty() {
                    paths.insert(entry.to_lowercase());
                } else {
                    folders.push(entry);
                }
            }
        }
        Self { paths }
    }

    /// Whether `path` (a WOLF path, `\` allowed) names a file.
    pub fn contains(&self, path: &str) -> bool {
        self.paths.contains(&data_path(path).to_lowercase())
    }

    /// Whether any of `candidates` names a file.
    pub fn contains_any(&self, candidates: &[String]) -> bool {
        candidates.iter().any(|path| self.contains(path))
    }

    /// How many files the game holds.
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

/// The files a tileset image `name` is looked for in: relative to the `Data`
/// folder, then inside `MapChip/` (`assets.rs` resolves it the same way).
pub fn map_chip_paths(name: &str) -> Vec<String> {
    vec![data_path(name), join("MapChip", name)]
}

/// Why tileset `id` cannot be drawn: its entry names a base image the game does not hold.
/// `None` when the image is there, when the entry names none (a game of autotiles and event
/// pictures; the engine's blank sheet is then what the game asks for) and when the tileset is
/// not in the data, which is another fault.
pub fn missing_base_image(
    index: &FileIndex,
    tilesets: &WolfTileSetData,
    id: usize,
) -> Option<String> {
    let name = tilesets.tilesets.get(id)?.base_tileset_file.as_str();
    if name.is_empty() || index.contains_any(&map_chip_paths(name)) {
        None
    } else {
        Some(format!("tileset {id} image {name:?} not found"))
    }
}

/// A map file of a game.
#[derive(Debug, Clone)]
pub struct MapEntry {
    /// The map's ID in `MapTree.dat`; `None` for a file the tree does not
    /// list.
    pub id: Option<u32>,
    /// The file, relative to the `Data` folder.
    pub path: String,
}

/// The maps of a game: those of `MapTree.dat` and of the system database's
/// map settings (a file named there, else `MapData/Map<ID>.mps`), then the
/// `.mps` files of `MapData` that neither names.
pub fn list_maps(
    files: &Arc<dyn GameFiles>,
    index: &FileIndex,
    system: Option<&WolfDatabase>,
) -> Vec<MapEntry> {
    let tree = files
        .read("BasicData/MapTree.dat")
        .or_else(|| files.read("MapTree.dat"))
        .and_then(|bytes| MapTree::from_bytes(&bytes).ok());
    let file_of = |id: u32| {
        let named = system
            .and_then(|db| db.types.get(MAP_SETTINGS_TYPE))
            .and_then(|settings| settings.get_row(usize::try_from(id).ok()?))
            .and_then(|row| row.get_raw_string(MAP_FILENAME_SLOT))
            .filter(|file| !file.is_empty())
            .map(data_path);
        let numbered = format!("MapData/Map{id:03}.mps");
        named
            .into_iter()
            .chain([numbered])
            .find(|path| index.contains(path))
    };
    // Shipped games often strip the tree down to its root (the v2 game lists
    // map 0 alone): the map settings rows name the rest.
    let ids: BTreeSet<u32> = tree
        .iter()
        .flat_map(|tree| tree.nodes.iter().map(|node| node.map_id))
        .chain(
            (0..system
                .and_then(|db| db.types.get(MAP_SETTINGS_TYPE))
                .map_or(0, |settings| settings.data.len()))
                .filter_map(|row| u32::try_from(row).ok()),
        )
        .collect();
    let mut seen = HashSet::new();
    let mut maps = Vec::new();
    for id in ids {
        if let Some(path) = file_of(id)
            && seen.insert(path.to_lowercase())
        {
            maps.push(MapEntry { id: Some(id), path });
        }
    }
    for path in files.list("MapData") {
        if path.to_lowercase().ends_with(".mps") && seen.insert(path.to_lowercase()) {
            maps.push(MapEntry { id: None, path });
        }
    }
    maps
}

/// Writes `value` to `path` as pretty JSON, creating the folder.
pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

thread_local! {
    /// What the last panic of this thread said, kept by the hook so it is
    /// not printed (a tool that sweeps on several threads catches each
    /// thread's panics apart).
    static LAST_PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Silences panics and keeps the last one's message and place for
/// [`take_panic`]: a tool that catches panics reports them as results.
pub fn install_panic_capture() {
    std::panic::set_hook(Box::new(|info| {
        let place = info
            .location()
            .map(|at| format!(" at {}:{}", at.file(), at.line()))
            .unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_owned());
        LAST_PANIC.with(|last| *last.borrow_mut() = Some(format!("{message}{place}")));
    }));
}

/// The message and place of the last panic [`install_panic_capture`] saw on
/// this thread.
pub fn take_panic() -> String {
    LAST_PANIC
        .with(|last| last.borrow_mut().take())
        .unwrap_or_else(|| "panic".to_owned())
}
