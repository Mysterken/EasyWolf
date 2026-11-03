// crates/wolf-host/examples/generate_save_goldens.rs
//! Generates the save-state catalog of a game: for each
//! map of the game it finds a tile to stand on, a tile facing an event that talks, and a tile with
//! an open step in front, puts a fresh game's hero there with command 130 as an event would, saves
//! the slot with command 220 (the native writer) and writes the slot as a checkpoint folder of
//! `.targets/<game>/save_goldens/`, the catalog `golden_compare --save-goldens` replays and
//! the native capture records on Windows.
//!
//! ```text
//! generate_save_goldens TARGET [--data DIR] [--out-dir DIR] [--types static,talk,step]
//!     [--max-per-map N] [--map ID] [--transfer-vars MAP,X,Y] [--seed-save FILE] [--dry-run]
//!     [--force]
//! ```
//!
//! `TARGET` is a reference game (`sample`, `v200`, `v3`, `v300_utf8`), a folder of `.targets/`, or the
//! folder of a game (its `Data` folder, `Save/System.sav` and `save_goldens/` are then looked for
//! inside it). The checkpoints are `<MapStem>_static` (the free tile nearest the map's centre,
//! facing down), `<MapStem>_<Event>_talk1` (the tile in front of the first event, in the order of
//! the map, that starts on the action key and shows a message or choices, the hero facing it, across
//! a counter when one is in the way) and `<MapStem>_step1` (a free tile with a free tile in front
//! of it); `--max-per-map` keeps the first N of them in that order. A checkpoint whose
//! `<checkpoint>/<checkpoint>.png` golden was promoted is kept unless `--force`. `--dry-run` scans
//! the maps and prints the checkpoints without writing, or running a map's events: a map whose
//! events do not end is found only by a run.
//!
//! Deviations from the specification, each from the engine's own rules:
//! - A tile is free, and an event solid, by what the engine says of the event page that is shown on
//!   a fresh game (`EventRunner::solid_event_tiles`, `shown_page_index`), not of page 0; a hero
//!   never stands on the tile of a shown event (a touch event would fire on the load's first step).
//! - A checkpoint's tile is chosen among the tiles the hero can walk to from the shown events (the
//!   largest walkable part that holds one, `Scene::reachable`), not among all the free tiles: the
//!   margins and voids of a picture-drawn map keep a passable collision. A map without events is
//!   scanned from its centre.
//! - A game whose load flow ends in an event that transfers the hero to the coordinates held in
//!   variables (the UTF-8 3.x game's map 190 autorun, command 130 with V162 as the map and V163, V164 as the
//!   tile) is given those variables: `--transfer-vars MAP,X,Y` names them (variable numbers), and
//!   `LOAD_TRANSFER_VARS` has the reference games'. Each checkpoint sets them to its own map and
//!   tile before it is saved, or Game.exe's load would send the hero to wherever they were left.
//! - A counter in front of an event is crossed from every side, not only from above: the action key
//!   looks past a counter in the facing direction (`mark_action_events`).
//! - The system variables of the system block (message window, key repeat) are not written: they
//!   are the engine's own after the game's common events ran, as in a game played to the map, and a
//!   fixed set would be one game's.
//! - A game whose new game plays a long cutscene with no prompt to skip (the UTF-8 3.x game's 40-second train
//!   intro) is booted from a seed save instead: `--seed-save FILE` names a slot saved after the
//!   intro, else `<game>/load_seed/Save/SaveData01.sav`, else `<game>/Save/SaveData01.sav` is used
//!   when present. Each checkpoint loads it with command 220, waits for the game's own load flow
//!   to end (the UTF-8 3.x game's flow takes the hero on to the map held in V162), and transfers the hero
//!   from there. A map whose autorun plays the opening again on a transfer into it (the UTF-8 3.x game's map
//!   190, whose events' self variables the seed holds only while it is the loaded map) is skipped
//!   by the run, as any map whose events do not end.
//! - A map whose events do not end after the transfer (an autorun loop), or leave the hero
//!   elsewhere, is skipped by the run, not by reading its pages.
//! - `System.sav` is Game.exe's: the engine never writes one, so each checkpoint gets a copy of the
//!   one Game.exe wrote for the game (its `Save/`, else the catalog's, else a seed folder's). A
//!   game without one gets a synthesized `System.sav` of its build (map ID `-1`), written to each
//!   checkpoint and to its `Save/` when that folder exists and holds none.
//! - A packaged game (a `Data.wolf` in its folder and no `Data` folder) is mounted from its
//!   containers, in memory; the target may be its folder or the `Data.wolf` itself.
//!
//! A map the engine can only save as its own snapshot (a tileset
//! short of the auto-tile files its build saves, 31, or 15 for the v2 game's layout `0x7D`) is
//! skipped with its reason. Exits 1 when a checkpoint could not be written or does not read back as
//! asked.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::interpreter::{
    ControlInput, OPCODE_CHOICES, OPCODE_MESSAGE, OPCODE_SAVE_LOAD, OPCODE_TRANSFER,
    TRANSFER_TARGET_HERO,
};
use wolf_core::save::{NativeSave, StateLayout};
use wolf_core::variables::EventScope;
use wolf_core::{
    Direction, InputSnapshot, MapCollision, MemorySaves, SaveFiles, SaveWrite, TRIGGER_ACTION_KEY,
};
use wolf_host::{
    AssetLoader, ContainerRegistry, EngineHost, GameFiles, LoadedGame, open_dir_files_with,
};
use wolf_parsers::EventCommand;
use wolf_parsers::save_cipher::{NativeSaveCipher, SaveHeaderRecord};
use wolf_parsers::text::encode_shift_jis;

const TARGETS_DIR: &str = ".targets";
/// Reference games: the alias and the `.targets/` folder (those of `golden_compare`).
const TARGETS: [(&str, &str); 5] = [
    ("sample", "wolf_game"),
    ("v200", "v200"),
    ("v3", "wolf_game_v3"),
    ("v300_utf8", "v300_utf8"),
    ("v3735", "wolf_game_v3735_ja"),
];
/// The variable numbers `[map, x, y]` of the transfer a game's load flow ends in, by game folder:
/// The UTF-8 3.x game's map 190 autorun is `130 [-1, V163, V164, V162, 1]`, the hero to the map V162 at the
/// tile (V163, V164).
const LOAD_TRANSFER_VARS: [(&str, TransferVars); 1] = [("v300_utf8", [162, 163, 164])];
const SAVE_GOLDENS_DIR: &str = "save_goldens";
/// The slot every checkpoint is saved to, and the one the capture loads.
const SLOT: i32 = 1;
const SLOT_FILE: &str = "SaveData01.sav";
const SYSTEM_FILE: &str = "System.sav";
/// The packed data container of a game shipped without a `Data` folder.
const DATA_CONTAINER: &str = "Data.wolf";
/// A map file of this size or less holds no map (a stub the editor left).
const STUB_MAP_BYTES: usize = 51;
/// The most checkpoints a map gets unless `--max-per-map` says otherwise.
const DEFAULT_MAX_PER_MAP: usize = 3;
/// The most ticks the title may take to show its prompt; a game with none starts on its first map.
const TITLE_LIMIT: u32 = 600;
/// Ticks a title prompt may take to close after it was answered.
const CHOICE_CLOSE_TICKS: u32 = 10;
/// Ticks a key is held, and then released, by a tap.
const TAP_TICKS: u32 = 3;
/// The most ticks a transfer may take to settle (the same as `write_seed`'s load).
const SETTLE_LIMIT: u32 = 1200;
const SAVE_MODE_SAVE: i32 = 0;
const SAVE_MODE_LOAD: i32 = 1;
/// Ticks run before a seed save's load (the title boots), and after it reaches the saved map.
const LOAD_TICKS: u32 = 5;

type Tile = (i32, i32);

/// The numbers of the variables holding a transfer's map, X and Y.
type TransferVars = [i32; 3];

/// The raw reference of variable `n` (`V[n]`) in an event command.
const VARIABLE_BASE: i32 = 2_000_000;

/// The kinds of checkpoint, in the order a map's are generated and truncated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Static,
    Talk,
    Step,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Static, Self::Talk, Self::Step];

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Talk => "talk",
            Self::Step => "step",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    target: String,
    data: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    types: Vec<Kind>,
    max_per_map: usize,
    map: Option<u32>,
    transfer_vars: Option<TransferVars>,
    seed_save: Option<PathBuf>,
    dry_run: bool,
    force: bool,
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut target = None;
    let mut options = Options {
        target: String::new(),
        data: None,
        out_dir: None,
        types: Kind::ALL.to_vec(),
        max_per_map: DEFAULT_MAX_PER_MAP,
        map: None,
        transfer_vars: None,
        seed_save: None,
        dry_run: false,
        force: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--data" => options.data = Some(PathBuf::from(value("--data")?)),
            "--out-dir" => options.out_dir = Some(PathBuf::from(value("--out-dir")?)),
            "--types" => options.types = parse_types(&value("--types")?)?,
            "--max-per-map" => {
                let text = value("--max-per-map")?;
                options.max_per_map = text
                    .trim()
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--max-per-map {text:?}: not a positive number"))?;
            }
            "--map" => {
                let text = value("--map")?;
                options.map = Some(
                    text.trim()
                        .parse()
                        .map_err(|_| format!("--map {text:?}: not a map ID"))?,
                );
            }
            "--transfer-vars" => {
                options.transfer_vars = Some(parse_transfer_vars(&value("--transfer-vars")?)?);
            }
            "--seed-save" => options.seed_save = Some(PathBuf::from(value("--seed-save")?)),
            "--dry-run" => options.dry_run = true,
            "--force" => options.force = true,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            name => {
                if target.replace(name.to_owned()).is_some() {
                    return Err("expected one TARGET".to_owned());
                }
            }
        }
    }
    options.target = target.ok_or("expected a TARGET, see the module documentation")?;
    Ok(options)
}

/// The variable numbers of `--transfer-vars`: the map, X and Y, as `MAP,X,Y`.
fn parse_transfer_vars(text: &str) -> Result<TransferVars, String> {
    let bad = || format!("--transfer-vars {text:?}: expected three variable numbers, MAP,X,Y");
    let numbers: Vec<i32> = text
        .split(',')
        .map(|n| n.trim().parse().ok().filter(|&n| n >= 0).ok_or_else(bad))
        .collect::<Result<_, _>>()?;
    numbers.try_into().map_err(|_| bad())
}

/// The variables to set for the transfer the game's load flow ends in: the option's, else the
/// reference game's (`LOAD_TRANSFER_VARS`, by the name of its folder).
fn transfer_vars(options: &Options, game: &Path) -> Option<TransferVars> {
    options.transfer_vars.or_else(|| {
        let folder = game.file_name()?.to_str()?;
        LOAD_TRANSFER_VARS
            .iter()
            .find_map(|&(name, vars)| (name == folder).then_some(vars))
    })
}

/// The seed save a game offers: the slot of its `load_seed/Save/`, else of its own `Save/`.
fn find_seed_save(game: &Path) -> Option<PathBuf> {
    [game.join("load_seed/Save"), game.join("Save")]
        .into_iter()
        .map(|dir| dir.join(SLOT_FILE))
        .find(|path| path.is_file())
}

/// The kinds named by `--types`, in generation order, each once.
fn parse_types(text: &str) -> Result<Vec<Kind>, String> {
    let mut named = Vec::new();
    for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        named.push(Kind::parse(name).ok_or_else(|| {
            format!("--types {name:?}: expected static, talk or step (comma-separated)")
        })?);
    }
    if named.is_empty() {
        return Err("--types names no checkpoint type".to_owned());
    }
    Ok(Kind::ALL
        .into_iter()
        .filter(|kind| named.contains(kind))
        .collect())
}

/// Where a game's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Paths {
    /// The game's folder: `Save/System.sav` is below it.
    game: PathBuf,
    data: PathBuf,
    out: PathBuf,
}

/// Whether `path` is a game's packed `Data.wolf`.
fn is_data_container(path: &Path) -> bool {
    path.is_file()
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(DATA_CONTAINER))
}

fn resolve(options: &Options, targets: &Path) -> Result<Paths, String> {
    let named = TARGETS
        .iter()
        .find(|(alias, _)| *alias == options.target)
        .map(|(_, folder)| targets.join(folder));
    let in_targets = targets.join(&options.target);
    let game = named
        .or_else(|| in_targets.is_dir().then_some(in_targets))
        .or_else(|| {
            let path = PathBuf::from(&options.target);
            path.is_dir().then_some(path)
        })
        .or_else(|| {
            // The packed data container itself names its game folder.
            let path = PathBuf::from(&options.target);
            is_data_container(&path)
                .then(|| path.parent().map(Path::to_path_buf))
                .flatten()
        })
        .ok_or_else(|| {
            format!(
                "{:?}: not a reference game, a folder of {} or a game folder",
                options.target,
                targets.display()
            )
        })?;
    let data = options.data.clone().unwrap_or_else(|| {
        let loose = game.join("Data");
        // A packaged game has no `Data` folder: its `Data.wolf` sits in the game's folder, which
        // is then mounted whole (loose files first, the containers behind them).
        if !loose.is_dir() && game.join(DATA_CONTAINER).is_file() {
            game.clone()
        } else {
            loose
        }
    });
    if !data.is_dir() {
        return Err(format!("{}: not a folder (see --data)", data.display()));
    }
    let out = options
        .out_dir
        .clone()
        .unwrap_or_else(|| game.join(SAVE_GOLDENS_DIR));
    Ok(Paths { game, data, out })
}

// ---------------------------------------------------------------------------
// Choosing the checkpoints of a map
// ---------------------------------------------------------------------------

/// An event that starts on the action key and talks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Talker {
    id: u32,
    name: String,
    at: Tile,
}

impl Talker {
    /// The event's name as a part of a checkpoint's name.
    fn label(&self) -> String {
        let name = sanitize(&self.name);
        if name.is_empty() {
            format!("ev{}", self.id)
        } else {
            name
        }
    }
}

/// `name` without what a checkpoint's folder name should not hold: only letters, digits and `_` stay.
fn sanitize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

/// What the choice of checkpoints reads of a map in its fresh state.
#[derive(Debug, Clone, Default)]
struct Scene {
    width: i32,
    height: i32,
    /// Tiles the hero cannot cross on all four edges.
    blocked: HashSet<Tile>,
    /// Tiles with the counter attribute.
    counters: HashSet<Tile>,
    /// Tiles of the events the hero cannot walk through.
    solid: HashSet<Tile>,
    /// Tiles of every event that shows a page.
    occupied: HashSet<Tile>,
    talkers: Vec<Talker>,
}

impl Scene {
    fn in_bounds(&self, (x, y): Tile) -> bool {
        (0..self.width).contains(&x) && (0..self.height).contains(&y)
    }

    fn open(&self, tile: Tile) -> bool {
        self.in_bounds(tile) && !self.blocked.contains(&tile)
    }

    /// A tile the hero may be saved on: open, with no shown event on it.
    fn standable(&self, tile: Tile) -> bool {
        self.open(tile) && !self.occupied.contains(&tile)
    }

    /// A tile the hero may step onto: open and not solid with an event.
    fn walkable(&self, tile: Tile) -> bool {
        self.open(tile) && !self.solid.contains(&tile)
    }
}

impl Scene {
    /// Whether the hero may be saved on `tile`: standable, and in `reachable` when that is not empty.
    fn stand_ok(&self, tile: Tile, reachable: &HashSet<Tile>) -> bool {
        self.standable(tile) && (reachable.is_empty() || reachable.contains(&tile))
    }

    /// The tiles the hero can walk to from the shown events, which is where the map is played: the
    /// largest connected part of the walkable tiles that holds an event (for an event on a tile the
    /// hero cannot enter, the tiles around it). Out-of-bounds margins and decorative voids keep a
    /// default passable collision and are not reached from any event, so a checkpoint is never put
    /// there. Empty for a map without events, which the scan from the centre then serves.
    fn reachable(&self) -> HashSet<Tile> {
        let around = |at: Tile| {
            Direction::CARDINAL.map(|facing| {
                let (dx, dy) = facing.to_delta();
                (at.0 + dx, at.1 + dy)
            })
        };
        // A talker behind a counter is faced across it (`talk_candidate`), so the tile past the
        // counter seeds as well.
        let across = self.talkers.iter().flat_map(|talker| {
            Direction::CARDINAL.into_iter().filter_map(|facing| {
                let (dx, dy) = facing.to_delta();
                let counter = (talker.at.0 + dx, talker.at.1 + dy);
                self.counters
                    .contains(&counter)
                    .then_some((counter.0 + dx, counter.1 + dy))
            })
        });
        let mut seeds: Vec<Tile> = self
            .occupied
            .iter()
            .copied()
            .chain(self.talkers.iter().map(|talker| talker.at))
            .flat_map(|at| std::iter::once(at).chain(around(at)))
            .chain(across)
            .filter(|&tile| self.walkable(tile))
            .collect();
        // The seeds come from sets: a fixed order keeps the choice between equal parts stable.
        seeds.sort_unstable();
        seeds.dedup();
        let mut reached: HashSet<Tile> = HashSet::new();
        let mut largest: HashSet<Tile> = HashSet::new();
        for seed in seeds {
            if reached.contains(&seed) {
                continue;
            }
            let part = self.flood(seed);
            reached.extend(&part);
            if part.len() > largest.len() {
                largest = part;
            }
        }
        largest
    }

    /// The walkable tiles connected to `seed` by cardinal steps.
    fn flood(&self, seed: Tile) -> HashSet<Tile> {
        let mut part = HashSet::from([seed]);
        let mut queue = VecDeque::from([seed]);
        while let Some(tile) = queue.pop_front() {
            for facing in Direction::CARDINAL {
                let (dx, dy) = facing.to_delta();
                let next = (tile.0 + dx, tile.1 + dy);
                if self.walkable(next) && part.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        part
    }
}

/// The tiles of a `width` x `height` map, the centre first and then outward, breadth first.
fn scan_order(width: i32, height: i32) -> Vec<Tile> {
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let start = (width / 2, height / 2);
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut order = Vec::new();
    while let Some(tile) = queue.pop_front() {
        order.push(tile);
        for direction in Direction::CARDINAL {
            let (dx, dy) = direction.to_delta();
            let next = (tile.0 + dx, tile.1 + dy);
            if (0..width).contains(&next.0) && (0..height).contains(&next.1) && seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    order
}

/// One checkpoint to write.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    kind: Kind,
    /// The part of the name after the map's stem.
    suffix: String,
    hero: Tile,
    facing: Direction,
    /// The event the hero faces, for a talk checkpoint.
    event: Option<(u32, String)>,
}

impl Candidate {
    fn name(&self, stem: &str) -> String {
        format!("{stem}_{}", self.suffix)
    }
}

fn static_candidate(scene: &Scene) -> Option<Candidate> {
    let reachable = scene.reachable();
    let hero = scan_order(scene.width, scene.height)
        .into_iter()
        .find(|&tile| scene.stand_ok(tile, &reachable))?;
    Some(Candidate {
        kind: Kind::Static,
        suffix: "static".to_owned(),
        hero,
        facing: Direction::Down,
        event: None,
    })
}

/// The directions the hero may face an event in, with the tile it stands on for each: the hero is
/// above an event it faces down.
const TALK_FACINGS: [Direction; 4] = [
    Direction::Down,
    Direction::Up,
    Direction::Left,
    Direction::Right,
];

fn talk_candidate(scene: &Scene) -> Option<Candidate> {
    let reachable = scene.reachable();
    scene.talkers.iter().find_map(|talker| {
        let before = |facing: Direction, tiles: i32| {
            let (dx, dy) = facing.to_delta();
            (talker.at.0 - dx * tiles, talker.at.1 - dy * tiles)
        };
        // Beside the event first, then across a counter.
        let beside = TALK_FACINGS
            .into_iter()
            .map(|facing| (facing, before(facing, 1)));
        let across = TALK_FACINGS
            .into_iter()
            .filter(|&facing| scene.counters.contains(&before(facing, 1)))
            .map(|facing| (facing, before(facing, 2)));
        let (facing, hero) = beside
            .chain(across)
            .find(|&(_, stand)| scene.stand_ok(stand, &reachable))?;
        Some(Candidate {
            kind: Kind::Talk,
            suffix: format!("{}_talk1", talker.label()),
            hero,
            facing,
            event: Some((talker.id, talker.name.clone())),
        })
    })
}

fn step_candidate(scene: &Scene) -> Option<Candidate> {
    let reachable = scene.reachable();
    scan_order(scene.width, scene.height)
        .into_iter()
        .filter(|&tile| scene.stand_ok(tile, &reachable))
        .find_map(|hero| {
            let facing = Direction::CARDINAL.into_iter().find(|facing| {
                let (dx, dy) = facing.to_delta();
                scene.walkable((hero.0 + dx, hero.1 + dy))
            })?;
            Some(Candidate {
                kind: Kind::Step,
                suffix: "step1".to_owned(),
                hero,
                facing,
                event: None,
            })
        })
}

/// The checkpoints of a map: of each of `kinds` the one it has, the first `max` of them.
fn candidates(scene: &Scene, kinds: &[Kind], max: usize) -> Vec<Candidate> {
    Kind::ALL
        .into_iter()
        .filter(|kind| kinds.contains(kind))
        .filter_map(|kind| match kind {
            Kind::Static => static_candidate(scene),
            Kind::Talk => talk_candidate(scene),
            Kind::Step => step_candidate(scene),
        })
        .take(max)
        .collect()
}

/// What the engine says of the map loaded in `host`, before any event ran.
fn scene_of(host: &EngineHost) -> Scene {
    let map = &host.map;
    let width = i32::try_from(map.width).unwrap_or(0);
    let height = i32::try_from(map.height).unwrap_or(0);
    let collision = MapCollision::new(map, &host.tileset);
    let mut scene = Scene {
        width,
        height,
        solid: host
            .events
            .solid_event_tiles(&map.events)
            .into_iter()
            .collect(),
        ..Scene::default()
    };
    for tile in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        if !collision.is_fully_passable(tile.0, tile.1) {
            scene.blocked.insert(tile);
        }
        if collision.has_counter(tile.0, tile.1) {
            scene.counters.insert(tile);
        }
    }
    for (index, event) in map.events.iter().enumerate() {
        let Some(page) = host
            .events
            .shown_page_index(event)
            .and_then(|page| event.pages.get(page))
        else {
            continue;
        };
        let at = host.events.event_position(index, event);
        scene.occupied.insert(at);
        let talks = page
            .commands
            .iter()
            .any(|c| matches!(c.command_type, OPCODE_MESSAGE | OPCODE_CHOICES));
        if page.trigger_type == TRIGGER_ACTION_KEY && talks {
            scene.talkers.push(Talker {
                id: event.id,
                name: event.name.as_str().to_owned(),
                at,
            });
        }
    }
    scene
}

// ---------------------------------------------------------------------------
// Running the engine
// ---------------------------------------------------------------------------

/// A fresh game of the loaded one. The system fonts and the high-resolution UI of the golden
/// replay's hosts are left out: a save holds neither, and loading the fonts takes seconds a host.
fn boot(loaded: &LoadedGame) -> EngineHost {
    let mut host = EngineHost::new(loaded.clone());
    host.set_warning_sink(Box::new(|_| {}));
    host.use_game_step_unit();
    host
}

fn command(command_type: u32, int_args: Vec<i32>) -> EventCommand {
    EventCommand {
        command_type,
        int_args,
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// Runs the engine until it is on `map`, no event runs and no screen transition holds the events.
fn settle(host: &mut EngineHost, map: u32) -> Result<(), String> {
    for _ in 0..SETTLE_LIMIT {
        let settled = host.events.map_id == map
            && !host.events.interpreter.is_running()
            && !host
                .events
                .world
                .screen_transition
                .holds_events(&host.events.world.transition);
        if settled {
            return Ok(());
        }
        host.step();
    }
    Err(format!(
        "map {map} did not settle in {SETTLE_LIMIT} ticks (its events do not end, or lead away)"
    ))
}

/// Holds `key` for a few ticks and releases it.
fn tap(host: &mut EngineHost, key: fn(&mut InputSnapshot)) {
    let mut held = InputSnapshot::default();
    key(&mut held);
    host.input = held;
    for _ in 0..TAP_TICKS {
        host.step();
    }
    host.input = InputSnapshot::default();
    for _ in 0..TAP_TICKS {
        host.step();
    }
}

/// The option of a title prompt to answer: one that skips (a prologue), else the first.
fn title_answer(options: &[String]) -> usize {
    options
        .iter()
        .position(|option| {
            let option = option.to_lowercase();
            option.contains("skip") || option.contains("スキップ")
        })
        .unwrap_or(0)
}

/// Starts a new game as a player does: the title's prompts answered ([`title_answer`]), which the
/// game's own events follow (they clear the title's pictures and take the hero to the first map).
/// It returns once the hero is on another map and no event runs, tapping through the texts met.
/// A game whose title shows no prompt is left as it is. The options answered, as the title shows them.
fn start_new_game(host: &mut EngineHost) -> Result<Vec<String>, String> {
    let title_map = host.events.map_id;
    let mut answered = Vec::new();
    let mut waited = 0;
    while host.events.interpreter.choices().is_none() {
        if waited >= TITLE_LIMIT {
            return Ok(answered);
        }
        host.step();
        waited += 1;
    }
    for _ in 0..SETTLE_LIMIT {
        if host.events.map_id != title_map && !host.events.is_busy() {
            return Ok(answered);
        }
        let Some(prompt) = host.events.interpreter.choices() else {
            // A warning or a prologue's text waits for the confirm key.
            if host.events.message().is_some() {
                tap(host, |input| input.action = true);
            } else {
                host.step();
            }
            continue;
        };
        let wanted = title_answer(&prompt.options);
        answered.push(prompt.options.get(wanted).cloned().unwrap_or_default());
        // The cursor wraps: at most one lap reaches the option.
        for _ in 0..=prompt.options.len() {
            if host
                .events
                .interpreter
                .choices()
                .is_none_or(|p| p.cursor == wanted)
            {
                break;
            }
            tap(host, |input| input.down = true);
        }
        tap(host, |input| input.action = true);
        // The prompt closes a tick or two after the confirm.
        for _ in 0..CHOICE_CLOSE_TICKS {
            if host.events.interpreter.choices().is_none() {
                break;
            }
            host.step();
        }
    }
    Err(format!(
        "the title's answers {answered:?} did not settle off map {title_map} in {SETTLE_LIMIT} ticks"
    ))
}

/// Why a checkpoint was not written.
#[derive(Debug)]
enum Fault {
    /// The map's own events do not allow the checkpoint: nothing is wrong with the tool.
    Skip(String),
    /// The checkpoint could not be made.
    Failed(String),
}

/// The bytes of `SaveData01.sav` of a fresh game whose hero was put on `candidate`'s tile of `map_id`.
///
/// With `transfer_vars` the variables of the transfer the game's load flow ends in are set to the
/// map and the tile first. With a `seed` (a slot saved after the game's opening) the game starts by
/// loading it, not by playing the title's new game.
fn synthesize(
    loaded: &LoadedGame,
    map_id: u32,
    candidate: &Candidate,
    transfer_vars: Option<TransferVars>,
    seed: Option<&[u8]>,
) -> Result<Vec<u8>, Fault> {
    let mut host = boot(loaded);
    let saves = Rc::new(MemorySaves::new());
    host.set_save_files(saves.clone());
    if let Some(seed) = seed {
        saves.write(&format!("Save/{SLOT_FILE}"), seed);
        // The title boots first, then command 220 loads the slot as the title's load entry does.
        for _ in 0..LOAD_TICKS {
            host.step();
        }
        let scope = EventScope {
            map_id: host.events.map_id,
            event_id: 0,
        };
        host.events.interpreter.start(
            scope,
            &[command(OPCODE_SAVE_LOAD, vec![SAVE_MODE_LOAD, SLOT])],
        );
        let saved_map = NativeSave::parse(seed)
            .map_err(|e| Fault::Failed(format!("the seed save is no native save: {e}")))?
            .native_state()
            .map_err(|e| Fault::Failed(format!("the seed save has no state stream: {e:?}")))?
            .map
            .id;
        // The load takes the engine more than a tick to reach the saved map.
        for _ in 0..SETTLE_LIMIT {
            if u32::try_from(saved_map) == Ok(host.events.map_id) {
                break;
            }
            host.step();
        }
        for _ in 0..LOAD_TICKS {
            host.step();
        }
        // The game's own load flow (the UTF-8 3.x game's map 190 autorun) ends before the checkpoint's
        // transfer starts.
        let mut ticks = 0;
        while host.events.interpreter.is_running()
            || host
                .events
                .world
                .screen_transition
                .holds_events(&host.events.world.transition)
        {
            if ticks >= SETTLE_LIMIT {
                return Err(Fault::Failed(format!(
                    "the seed save's load did not end in {SETTLE_LIMIT} ticks"
                )));
            }
            host.step();
            ticks += 1;
        }
    } else {
        start_new_game(&mut host).map_err(Fault::Failed)?;
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.input = InputSnapshot::default();
    let target = i32::try_from(map_id).map_err(|_| Fault::Failed(format!("map ID {map_id}")))?;
    // The load flow's own transfer (the UTF-8 3.x game's autorun) reads these variables, so they name the
    // checkpoint before the transfer runs, and again before the save.
    let set_transfer_vars = |host: &mut EngineHost| {
        if let Some(vars) = transfer_vars {
            let values = [target, candidate.hero.0, candidate.hero.1];
            for (var, value) in vars.into_iter().zip(values) {
                host.events
                    .world
                    .variables
                    .set_int(scope, VARIABLE_BASE + var, value);
            }
        }
    };
    set_transfer_vars(&mut host);
    // Command 130 as an event runs it (the hero, the tile in tiles, no transition, the facing in
    // `int_args[5]`), so the map, its events and the camera are those of a real transfer.
    let (x, y) = candidate.hero;
    let facing = i32::from(candidate.facing as u8);
    host.events.interpreter.start(
        scope,
        &[command(
            OPCODE_TRANSFER,
            vec![TRANSFER_TARGET_HERO, x, y, target, 0, facing],
        )],
    );
    settle(&mut host, map_id).map_err(Fault::Skip)?;
    let at = (host.player.tile_x, host.player.tile_y);
    if at != candidate.hero {
        return Err(Fault::Skip(format!(
            "the hero is on {at:?} after the transfer, not on {:?}",
            candidate.hero
        )));
    }

    set_transfer_vars(&mut host);

    host.events.interpreter.start(
        scope,
        &[command(OPCODE_SAVE_LOAD, vec![SAVE_MODE_SAVE, SLOT])],
    );
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    match host.events.world.saves.last_write() {
        Some((SaveWrite::NativeRebuilt, _)) | Some((SaveWrite::Native, _)) => {}
        Some((SaveWrite::Snapshot(why), _)) => {
            return Err(Fault::Skip(format!(
                "the engine can only save this map as its own snapshot ({why:?}), not as a native save"
            )));
        }
        Some((how, _)) => {
            return Err(Fault::Failed(format!(
                "the slot was written as {how:?}, not as a rebuilt native save"
            )));
        }
        None => {
            return Err(Fault::Failed(
                "the engine did not write the slot".to_owned(),
            ));
        }
    }
    let bytes = saves
        .file(&format!("Save/{SLOT_FILE}"))
        .ok_or_else(|| Fault::Failed("the engine wrote no slot file".to_owned()))?;
    let state = NativeSave::parse(&bytes)
        .map(|save| save.with_encoding(host.events.world.text_encoding))
        .map_err(|e| Fault::Failed(format!("the slot is no native save: {e}")))?
        .native_state()
        .map_err(|e| Fault::Failed(format!("the slot has no state stream: {e}")))?;
    let saved_tile = (
        state.hero.half_tile.0.div_euclid(2),
        state.hero.half_tile.1.div_euclid(2),
    );
    if state.map.id != target
        || saved_tile != candidate.hero
        || state.hero.direction != i16::from(candidate.facing as u8)
    {
        return Err(Fault::Failed(format!(
            "the slot holds map {} tile {saved_tile:?} facing {}, not map {map_id} tile {:?} facing {}",
            state.map.id, state.hero.direction, candidate.hero, candidate.facing as u8,
        )));
    }
    if let Some(vars) = transfer_vars {
        let (variables, _) = NativeSave::parse(&bytes)
            .map_err(|e| Fault::Failed(format!("the slot is no native save: {e}")))?
            .parse_variables()
            .map_err(|e| Fault::Failed(format!("the slot's variables do not read: {e}")))?;
        let held = |n: i32| {
            u32::try_from(n)
                .ok()
                .and_then(|n| variables.globals.get(&n))
        };
        for (var, value) in vars
            .into_iter()
            .zip([target, candidate.hero.0, candidate.hero.1])
        {
            if held(var) != Some(&value) {
                return Err(Fault::Failed(format!(
                    "the slot does not hold V{var} = {value} (is it in a bank the game's save holds?)"
                )));
            }
        }
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// The catalog on disk
// ---------------------------------------------------------------------------

/// The header record of a `System.sav` this build can open (v2 first, then v3: the container the
/// file declares is the one whose checksum holds), or `None`.
fn system_save_header(bytes: &[u8]) -> Option<SaveHeaderRecord> {
    let payload = NativeSaveCipher::decrypt_v2(bytes)
        .or_else(|_| NativeSaveCipher::decrypt_v3(bytes))
        .ok()?;
    SaveHeaderRecord::parse(&payload)
        .ok()
        .map(|(header, _)| header)
}

/// Whether `header` names the game titled `title`. The header keeps the title as the game's text
/// encoding has it (Shift-JIS up to v2.x, UTF-8 from v3), so the stored bytes are compared with
/// the title in both: `SaveHeaderRecord::title` always decodes Shift-JIS, which garbles a UTF-8
/// title of a v3 game.
fn header_names_title(header: &SaveHeaderRecord, title: &str) -> bool {
    let stored = header
        .title_raw
        .strip_suffix(&[0])
        .unwrap_or(&header.title_raw);
    stored == encode_shift_jis(title) || stored == title.as_bytes()
}

/// The `System.sav` Game.exe wrote for the game, which the engine never writes: the game's own
/// `Save/`, else a checkpoint already in the catalog, else the `Save/` of a seed folder of the game
/// (`<game>/<folder>/Save/`), the first of each in name order. With an `expected_title` (the title
/// of the game's `Game.dat`) a candidate is taken only when its decrypted header names that title:
/// Game.exe refuses another game's `System.sav` with `[Save Error: Different Game]`.
fn find_system_save(game: &Path, out: &Path, expected_title: Option<&str>) -> Option<PathBuf> {
    let subfolders = |dir: &Path| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        found.sort();
        found
    };
    let own = game.join("Save").join(SYSTEM_FILE);
    let checkpoints = subfolders(out).into_iter().map(|dir| dir.join(SYSTEM_FILE));
    let seeds = subfolders(game)
        .into_iter()
        .map(|dir| dir.join("Save").join(SYSTEM_FILE));
    let names_the_game = |path: &PathBuf| match expected_title {
        None => true,
        Some(expected) => std::fs::read(path)
            .ok()
            .and_then(|bytes| system_save_header(&bytes))
            .is_some_and(|header| header_names_title(&header, expected)),
    };
    std::iter::once(own)
        .chain(checkpoints)
        .chain(seeds)
        .filter(|path| path.is_file())
        .find(names_the_game)
}

/// Whether the checkpoint's native golden was promoted (`<name>/<name>.png`).
fn is_promoted(out: &Path, name: &str) -> bool {
    out.join(name).join(format!("{name}.png")).is_file()
}

/// The `System.sav` a game without one starts from: a fresh base of the game's build
/// ([`NativeSave::fresh_base`]: map ID `-1`, the hero `-2`), titled as the game, its bank sizes
/// the system database declares, in the container its build reads. Game.exe checks the title and
/// the version magic only, so this opens the game's save menus.
fn synthesize_system_save(loaded: &LoadedGame) -> Result<Vec<u8>, String> {
    let magic = loaded
        .system_info
        .native_save_magic
        .ok_or("the game has no Game.dat to name its build")?;
    let layout = StateLayout::from_magic(magic)
        .ok_or_else(|| format!("the version magic {magic:#x} has no decoded layout"))?;
    let banks = loaded.databases.bank_capacities();
    let base = NativeSave::fresh_base(
        layout,
        &loaded.title,
        loaded.system_info.text_encoding,
        banks.as_ref().map(<[usize; 10]>::as_slice),
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok(base.with_version_magic(magic).to_bytes())
}

/// Puts a synthesized `System.sav` in the game's own `Save/`, if it has one and holds no
/// `System.sav` there (another game's is never replaced). A failure is a warning: the
/// checkpoints carry their own copy.
fn install_system_save(game: &Path, bytes: &[u8]) {
    let dir = game.join("Save");
    let path = dir.join(SYSTEM_FILE);
    if dir.is_dir()
        && !path.exists()
        && let Err(e) = std::fs::write(&path, bytes)
    {
        eprintln!("warning: {}: {e}", path.display());
    }
}

fn write_checkpoint(
    out: &Path,
    name: &str,
    save: &[u8],
    system: Option<&[u8]>,
) -> Result<(), String> {
    let dir = out.join(name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let write = |file: &str, bytes: &[u8]| {
        let path = dir.join(file);
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(SLOT_FILE, save)?;
    if let Some(system) = system {
        write(SYSTEM_FILE, system)?;
    }
    Ok(())
}

/// What a run did, by checkpoint and map.
#[derive(Debug, Default)]
struct Tally {
    written: usize,
    kept: usize,
    planned: usize,
    skipped_checkpoints: usize,
    skipped_maps: usize,
    failed: usize,
}

/// The map IDs of the game (the rows of the map settings of the system database).
fn map_ids(loaded: &LoadedGame) -> Result<Vec<u32>, String> {
    let rows = loaded
        .databases
        .system
        .as_ref()
        .and_then(|database| database.types.first())
        .map(|map_settings| map_settings.data.len())
        .ok_or("the game has no system database (its map settings name the maps)")?;
    Ok((0..rows).filter_map(|id| u32::try_from(id).ok()).collect())
}

/// The stem of map `id`'s file, if it holds a map.
fn map_stem(files: &dyn GameFiles, id: u32) -> Result<String, String> {
    let stem = AssetLoader::map_file_name(files, id).ok_or("no map file")?;
    let bytes = files
        .read(&format!("MapData/{stem}.mps"))
        .unwrap_or_default();
    if bytes.len() <= STUB_MAP_BYTES {
        return Err(format!("a stub map file ({} bytes)", bytes.len()));
    }
    Ok(match sanitize(&stem) {
        clean if clean.is_empty() => format!("map{id}"),
        clean => clean,
    })
}

fn run(options: &Options) -> Result<Tally, String> {
    let paths = resolve(options, Path::new(TARGETS_DIR))?;
    let files = open_dir_files_with(&paths.data, &ContainerRegistry::builtin());
    let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
    let ids = match options.map {
        Some(id) => vec![id],
        None => map_ids(&loaded)?
            .into_iter()
            .filter(|&id| id != 0)
            .collect(),
    };
    let seed_path = options
        .seed_save
        .clone()
        .or_else(|| find_seed_save(&paths.game));
    let seed = seed_path.as_ref().and_then(|p| std::fs::read(p).ok());
    let system_path = find_system_save(&paths.game, &paths.out, Some(&loaded.title));
    let (system, system_note) = match &system_path {
        Some(path) => (
            std::fs::read(path).ok(),
            format!("copied from {}", path.display()),
        ),
        // A game without one (never saved, or unpacked fresh) gets the System.sav its build would
        // start from.
        None => match synthesize_system_save(&loaded) {
            Ok(bytes) => (
                Some(bytes),
                "synthesized (no Game.exe System.sav was found)".to_owned(),
            ),
            Err(why) => {
                eprintln!(
                    "warning: no {SYSTEM_FILE} of {} was found and none could be synthesized \
                     ({why}): the checkpoints are written without one, and the title's Continue \
                     needs it",
                    paths.game.display()
                );
                (None, String::new())
            }
        },
    };
    if !options.dry_run && !system_note.is_empty() {
        println!("{SYSTEM_FILE}: {system_note}");
        if system_path.is_none()
            && let Some(bytes) = &system
        {
            install_system_save(&paths.game, bytes);
        }
    }
    println!(
        "{} -> {} ({} map(s){})",
        paths.data.display(),
        paths.out.display(),
        ids.len(),
        if options.dry_run { ", dry run" } else { "" }
    );

    // What stops every checkpoint alike is said once: a build whose saves the engine does not write
    // natively, and a title that cannot be passed.
    let mut probe = boot(&loaded);
    if probe.events.world.saves.native_magic().is_none() {
        let note = "the engine writes no native saves of this build (its Game.dat settings are not a decoded layout)";
        if !options.dry_run {
            return Err(note.to_owned());
        }
        println!("note: {note}");
    }
    if !options.dry_run {
        match (&seed_path, &seed) {
            (Some(path), Some(_)) => println!("seed save: using {}", path.display()),
            _ => {
                let answered = start_new_game(&mut probe)?;
                println!("new game: the title's answers {answered:?}");
            }
        }
    }

    // One host walks the maps; the checkpoints are made by hosts of their own.
    let mut scanner = boot(&loaded);
    let mut tally = Tally::default();
    for id in ids {
        let stem = match map_stem(&*files, id) {
            Ok(stem) => stem,
            Err(why) => {
                println!("map {id}: skipped ({why})");
                tally.skipped_maps += 1;
                continue;
            }
        };
        if let Err(why) = scanner.transfer(id, 0, 0) {
            println!("map {id} {stem}: skipped (cannot be loaded: {why:?})");
            tally.skipped_maps += 1;
            continue;
        }
        let scene = scene_of(&scanner);
        let chosen = candidates(&scene, &options.types, options.max_per_map);
        println!(
            "map {id} {stem} ({}x{}): {} checkpoint(s)",
            scene.width,
            scene.height,
            chosen.len()
        );
        if options.dry_run && !scene.talkers.is_empty() {
            let talkers: Vec<_> = scene
                .talkers
                .iter()
                .map(|t| format!("{} {:?} {:?}", t.id, t.name, t.at))
                .collect();
            println!("  events that talk: {}", talkers.join(", "));
        }
        for candidate in chosen {
            let made = (id, stem.as_str());
            checkpoint(
                options,
                &paths,
                &loaded,
                (system.as_deref(), seed.as_deref()),
                made,
                &candidate,
                &mut tally,
            );
        }
    }
    Ok(tally)
}

fn checkpoint(
    options: &Options,
    paths: &Paths,
    loaded: &LoadedGame,
    (system, seed): (Option<&[u8]>, Option<&[u8]>),
    (id, stem): (u32, &str),
    candidate: &Candidate,
    tally: &mut Tally,
) {
    let name = candidate.name(stem);
    let event = candidate
        .event
        .as_ref()
        .map_or_else(String::new, |(id, name)| format!(" event {id} {name:?}"));
    let place = format!(
        "{name}: hero {:?} facing {:?}{event}",
        candidate.hero, candidate.facing
    );
    let promoted = is_promoted(&paths.out, &name);
    if promoted && !options.force {
        println!("  {place} - kept (promoted, --force overwrites)");
        tally.kept += 1;
    } else if options.dry_run {
        let note = if promoted {
            " (promoted: --force overwrites)"
        } else {
            ""
        };
        println!("  {place}{note}");
        tally.planned += 1;
    } else {
        match synthesize(
            loaded,
            id,
            candidate,
            transfer_vars(options, &paths.game),
            seed,
        )
        .map_err(|fault| match fault {
            Fault::Skip(why) => (false, why),
            Fault::Failed(why) => (true, why),
        })
        .and_then(|save| {
            write_checkpoint(&paths.out, &name, &save, system).map_err(|why| (true, why))
        }) {
            Ok(()) => {
                println!("  {place} - written");
                tally.written += 1;
            }
            Err((false, why)) => {
                println!("  {place} - skipped ({why})");
                tally.skipped_checkpoints += 1;
            }
            Err((true, why)) => {
                println!("  {place} - FAILED ({why})");
                tally.failed += 1;
            }
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args).and_then(|options| run(&options)) {
        Ok(tally) => {
            println!(
                "{} written, {} kept, {} planned, {} skipped, {} map(s) skipped, {} failed",
                tally.written,
                tally.kept,
                tally.planned,
                tally.skipped_checkpoints,
                tally.skipped_maps,
                tally.failed
            );
            if tally.failed == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(why) => {
            eprintln!("generate_save_goldens: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_host::open_dir_files;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn scene(width: i32, height: i32) -> Scene {
        Scene {
            width,
            height,
            ..Scene::default()
        }
    }

    fn talker(id: u32, name: &str, at: Tile) -> Talker {
        Talker {
            id,
            name: name.to_owned(),
            at,
        }
    }

    /// A folder below the system's temp folder, empty and unique to the test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("generate_save_goldens_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_defaults_and_the_options_are_read() {
        let o = parse_args(&args(&["sample"])).unwrap();
        assert_eq!(o.target, "sample");
        assert_eq!(o.types, Kind::ALL);
        assert_eq!(o.max_per_map, 3);
        assert!(!o.dry_run && !o.force && o.map.is_none() && o.data.is_none());

        let o = parse_args(&args(&[
            "--dry-run",
            "v200",
            "--data",
            "d",
            "--out-dir",
            "o",
            "--types",
            "step, static",
            "--max-per-map",
            "2",
            "--map",
            "7",
            "--force",
        ]))
        .unwrap();
        assert_eq!(o.target, "v200");
        assert_eq!(o.data, Some(PathBuf::from("d")));
        assert_eq!(o.out_dir, Some(PathBuf::from("o")));
        assert_eq!(o.types, [Kind::Static, Kind::Step]);
        assert_eq!((o.max_per_map, o.map), (2, Some(7)));
        assert!(o.dry_run && o.force);
    }

    #[test]
    fn the_transfer_variables_are_named_by_option_or_by_the_game() {
        let o = parse_args(&args(&["sample"])).unwrap();
        assert_eq!(o.transfer_vars, None);
        assert_eq!(
            transfer_vars(&o, Path::new("t/v300_utf8")),
            Some([162, 163, 164])
        );
        assert_eq!(transfer_vars(&o, Path::new("t/v200")), None);

        let o = parse_args(&args(&["v200", "--transfer-vars", "10, 11,12"])).unwrap();
        assert_eq!(o.transfer_vars, Some([10, 11, 12]));
        // The option wins over the game's default.
        assert_eq!(
            transfer_vars(&o, Path::new("t/v300_utf8")),
            Some([10, 11, 12])
        );
    }

    #[test]
    fn a_checkpoint_sets_the_variables_a_games_load_transfer_reads() {
        let Some(data) = sample_data() else {
            return;
        };
        let files = open_dir_files(&data);
        let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
        let mut scanner = boot(&loaded);
        for id in map_ids(&loaded).unwrap().into_iter().filter(|&id| id != 0) {
            if map_stem(&*files, id).is_err() || scanner.transfer(id, 0, 0).is_err() {
                continue;
            }
            let scene = scene_of(&scanner);
            let Some(first) = candidates(&scene, &Kind::ALL, 1).into_iter().next() else {
                continue;
            };
            let read = |bytes: &[u8]| {
                let (variables, _) = NativeSave::parse(bytes).unwrap().parse_variables().unwrap();
                [10, 11, 12].map(|n| variables.globals.get(&n).copied().unwrap_or(0))
            };
            let Ok(with) = synthesize(&loaded, id, &first, Some([10, 11, 12]), None) else {
                continue;
            };
            let map = i32::try_from(id).unwrap();
            assert_eq!(read(&with), [map, first.hero.0, first.hero.1], "map {id}");
            // A variable the slot does not hold (the save has banks of them; -1 is none) is an
            // error, not a silent miss.
            let missing = synthesize(&loaded, id, &first, Some([-1, 11, 12]), None);
            assert!(
                matches!(missing, Err(Fault::Failed(_))),
                "map {id}: {:?}",
                missing.map(|b| b.len())
            );
            let without = synthesize(&loaded, id, &first, None, None).unwrap();
            assert_eq!(read(&without), [0, 0, 0], "map {id}");
            return;
        }
        panic!("no map of the Sample game could be saved");
    }

    #[test]
    fn the_seed_save_is_named_by_option_or_found_in_the_game_folder() {
        let o = parse_args(&args(&["sample"])).unwrap();
        assert_eq!(o.seed_save, None);
        let o = parse_args(&args(&["sample", "--seed-save", "s/SaveData01.sav"])).unwrap();
        assert_eq!(o.seed_save, Some(PathBuf::from("s/SaveData01.sav")));
        assert!(parse_args(&args(&["sample", "--seed-save"])).is_err());

        let game = scratch("seed_save");
        assert_eq!(find_seed_save(&game), None);
        std::fs::create_dir_all(game.join("Save")).unwrap();
        std::fs::write(game.join("Save").join(SYSTEM_FILE), b"system").unwrap();
        assert_eq!(find_seed_save(&game), None, "System.sav is no slot");
        std::fs::write(game.join("Save").join(SLOT_FILE), b"own").unwrap();
        assert_eq!(
            find_seed_save(&game),
            Some(game.join("Save").join(SLOT_FILE))
        );
        // The seed folder wins over the game's own Save folder, which Game.exe rewrites.
        std::fs::create_dir_all(game.join("load_seed/Save")).unwrap();
        std::fs::write(game.join("load_seed/Save").join(SLOT_FILE), b"seed").unwrap();
        assert_eq!(
            find_seed_save(&game),
            Some(game.join("load_seed/Save").join(SLOT_FILE))
        );
    }

    #[test]
    fn a_checkpoint_can_be_synthesized_from_a_seed_save() {
        let Some(data) = sample_data() else {
            return;
        };
        let files = open_dir_files(&data);
        let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
        let mut scanner = boot(&loaded);
        let mut made = Vec::new();
        for id in map_ids(&loaded).unwrap().into_iter().filter(|&id| id != 0) {
            if map_stem(&*files, id).is_err() || scanner.transfer(id, 0, 0).is_err() {
                continue;
            }
            let scene = scene_of(&scanner);
            let Some(first) = candidates(&scene, &Kind::ALL, 1).into_iter().next() else {
                continue;
            };
            let Ok(bytes) = synthesize(&loaded, id, &first, None, None) else {
                continue;
            };
            made.push((id, first, bytes));
            if made.len() == 2 {
                break;
            }
        }
        let [(_, _, seed), (id, first, plain)] = &made[..] else {
            panic!("two maps of the Sample game could be saved");
        };
        // A new game's checkpoint and the seeded one hold the same map and tile.
        let seeded = synthesize(&loaded, *id, first, None, Some(seed)).unwrap();
        let read = |bytes: &[u8]| {
            let state = NativeSave::parse(bytes).unwrap().native_state().unwrap();
            (state.map.id, state.hero.half_tile, state.hero.direction)
        };
        assert_eq!(read(&seeded), read(plain));
        // A seed that is no native save is an error, not a new game.
        let bad = synthesize(&loaded, *id, first, None, Some(b"not a save"));
        assert!(
            matches!(bad, Err(Fault::Failed(_))),
            "{:?}",
            bad.map(|b| b.len())
        );
    }

    #[test]
    fn bad_options_are_refused() {
        for bad in [
            &["a", "--transfer-vars", "1,2"][..],
            &["a", "--transfer-vars", "1,2,x"],
            &["a", "--transfer-vars", "1,2,-3"],
            &["a", "--transfer-vars"],
            &["a", "b"],
            &["a", "--types", "talk,fight"],
            &["a", "--types", ","],
            &["a", "--max-per-map", "0"],
            &["a", "--max-per-map", "x"],
            &["a", "--map", "-1"],
            &["a", "--map"],
            &["a", "--nope"],
        ] {
            assert!(parse_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_target_is_a_reference_game_a_folder_of_targets_or_a_game_folder() {
        let root = scratch("resolve");
        let targets = root.join("targets");
        std::fs::create_dir_all(targets.join("other/Data")).unwrap();
        std::fs::create_dir_all(root.join("game/Data")).unwrap();
        let options = |target: &str| parse_args(&args(&[target])).unwrap();

        // An alias names its folder whether or not it exists; the data folder must.
        assert!(resolve(&options("sample"), &targets).is_err());
        let found = resolve(&options("other"), &targets).unwrap();
        assert_eq!(found.data, targets.join("other/Data"));
        assert_eq!(found.out, targets.join("other/save_goldens"));
        let path = root.join("game");
        let found = resolve(&options(path.to_str().unwrap()), &targets).unwrap();
        assert_eq!(found.game, path);
        assert!(resolve(&options("nowhere"), &targets).is_err());

        let mut custom = options("other");
        custom.out_dir = Some(PathBuf::from("elsewhere"));
        assert_eq!(
            resolve(&custom, &targets).unwrap().out,
            Path::new("elsewhere")
        );
        custom.data = Some(root.join("missing"));
        assert!(resolve(&custom, &targets).is_err());
    }

    #[test]
    fn a_packaged_game_is_mounted_from_its_folder_or_its_data_container() {
        let root = scratch("packaged");
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        let options = |target: &Path| parse_args(&args(&[target.to_str().unwrap()])).unwrap();
        // No `Data` folder and no container: nothing to mount.
        assert!(resolve(&options(&game), &root).is_err());

        std::fs::write(game.join(DATA_CONTAINER), b"").unwrap();
        let found = resolve(&options(&game), &root).unwrap();
        assert_eq!(
            (found.game.as_path(), found.data.as_path()),
            (&*game, &*game)
        );
        assert_eq!(found.out, game.join("save_goldens"));
        // The container itself names the same game.
        let found = resolve(&options(&game.join(DATA_CONTAINER)), &root).unwrap();
        assert_eq!(
            (found.game.as_path(), found.data.as_path()),
            (&*game, &*game)
        );

        // A `Data` folder wins over a container.
        std::fs::create_dir_all(game.join("Data")).unwrap();
        assert_eq!(
            resolve(&options(&game), &root).unwrap().data,
            game.join("Data")
        );
    }

    #[test]
    fn a_game_without_a_system_save_gets_one_of_its_build() {
        // No `Game.dat` names no build.
        let empty = AssetLoader::load_from(None);
        assert!(synthesize_system_save(&empty).is_err());

        let Some(data) = sample_data() else {
            return;
        };
        let loaded = AssetLoader::load_from(Some(open_dir_files(&data)));
        let bytes = synthesize_system_save(&loaded).unwrap();

        // It reads as a save of the game's build, titled as the game, at map -1.
        let save = NativeSave::parse(&bytes).unwrap();
        assert_eq!(
            Some(save.header.version_magic),
            loaded.system_info.native_save_magic
        );
        assert!(header_names_title(&save.header, &loaded.title));
        let stream = save.native_stream().unwrap();
        assert_eq!(stream.map.id, -1);
        assert_eq!(stream.hero_block.hero.id, -2);

        // The catalog accepts it as the game's own.
        let game = scratch("synthesized");
        std::fs::create_dir_all(game.join("Save")).unwrap();
        let out = game.join("save_goldens");
        assert_eq!(find_system_save(&game, &out, Some(&loaded.title)), None);
        install_system_save(&game, &bytes);
        let own = game.join("Save").join(SYSTEM_FILE);
        assert_eq!(std::fs::read(&own).unwrap(), bytes);
        assert_eq!(
            find_system_save(&game, &out, Some(&loaded.title)),
            Some(own.clone())
        );
        // A System.sav there is never replaced, and a game with no `Save/` gets none.
        install_system_save(&game, b"another game's");
        assert_eq!(std::fs::read(&own).unwrap(), bytes);
        let bare = scratch("synthesized_bare");
        install_system_save(&bare, &bytes);
        assert!(!bare.join("Save").exists());
    }

    #[test]
    fn names_keep_letters_digits_and_underscores() {
        assert_eq!(sanitize("Goal_Lady"), "Goal_Lady");
        assert_eq!(sanitize(" Old man #2 "), "Oldman2");
        assert_eq!(sanitize("003子供部屋"), "003子供部屋");
        assert_eq!(sanitize("!?"), "");
        assert_eq!(talker(9, "!?", (0, 0)).label(), "ev9");
        assert_eq!(talker(9, "chest", (0, 0)).label(), "chest");
    }

    #[test]
    fn the_scan_starts_at_the_centre_and_covers_the_map_once() {
        let order = scan_order(5, 4);
        assert_eq!(order[0], (2, 2));
        assert_eq!(order.len(), 20);
        assert_eq!(order.iter().collect::<HashSet<_>>().len(), 20);
        assert!(scan_order(0, 3).is_empty());
        assert_eq!(scan_order(1, 1), [(0, 0)]);
    }

    #[test]
    fn the_static_tile_is_the_free_tile_nearest_the_centre() {
        let mut s = scene(5, 5);
        let c = static_candidate(&s).unwrap();
        assert_eq!(
            (c.hero, c.facing, c.suffix.as_str()),
            ((2, 2), Direction::Down, "static")
        );

        s.blocked.insert((2, 2));
        s.occupied.insert((2, 3));
        let next = static_candidate(&s).unwrap().hero;
        assert_ne!(next, (2, 2));
        assert_ne!(next, (2, 3));
        assert_eq!(
            (next.0 - 2).abs() + (next.1 - 2).abs(),
            1,
            "still next to the centre"
        );

        s.blocked.extend(scan_order(5, 5));
        assert_eq!(static_candidate(&s), None);
    }

    #[test]
    fn the_hero_faces_the_first_talker_from_a_free_tile_beside_it() {
        let mut s = scene(6, 6);
        s.talkers = vec![talker(5, "Professor", (3, 3))];
        let c = talk_candidate(&s).unwrap();
        assert_eq!(
            (c.hero, c.facing, c.suffix.as_str()),
            ((3, 2), Direction::Down, "Professor_talk1")
        );
        assert_eq!(c.event, Some((5, "Professor".to_owned())));

        // Above is blocked: from below, facing up.
        s.blocked.insert((3, 2));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((3, 4), Direction::Up));
        // Below holds a shown event: from the right, facing left.
        s.occupied.insert((3, 4));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((4, 3), Direction::Left));
        s.blocked.insert((4, 3));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((2, 3), Direction::Right));
    }

    #[test]
    fn a_talker_behind_a_counter_is_faced_across_it() {
        let mut s = scene(6, 6);
        s.talkers = vec![talker(1, "Clerk", (3, 1))];
        // The tiles beside the clerk but the one below, across the counter, are walls.
        s.blocked.extend([(3, 0), (2, 1), (4, 1), (3, 2)]);
        s.counters.insert((3, 2));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((3, 3), Direction::Up));

        // The same counter on the other side of the clerk is crossed facing down.
        let mut s = scene(6, 6);
        s.talkers = vec![talker(1, "Clerk", (3, 3))];
        s.blocked.extend([(3, 4), (2, 3), (4, 3), (3, 2)]);
        s.counters.insert((3, 2));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((3, 1), Direction::Down));

        // No counter, no standing two tiles away.
        s.counters.clear();
        assert_eq!(talk_candidate(&s), None);
    }

    #[test]
    fn a_talker_that_cannot_be_faced_gives_way_to_the_next() {
        let mut s = scene(4, 4);
        s.talkers = vec![talker(1, "Walled", (0, 0)), talker(2, "Open", (2, 2))];
        s.blocked.extend([(1, 0), (0, 1)]);
        let c = talk_candidate(&s).unwrap();
        assert_eq!(c.event, Some((2, "Open".to_owned())));
        s.talkers.clear();
        assert_eq!(talk_candidate(&s), None);
    }

    #[test]
    fn the_step_tile_has_a_walkable_tile_in_front() {
        let mut s = scene(5, 5);
        let c = step_candidate(&s).unwrap();
        assert_eq!(
            (c.hero, c.facing, c.suffix.as_str()),
            ((2, 2), Direction::Down, "step1")
        );

        // A solid event below and a wall left of the centre: the hero faces right.
        s.solid.insert((2, 3));
        s.blocked.insert((1, 2));
        assert_eq!(step_candidate(&s).unwrap().facing, Direction::Right);

        // Hemmed in at the centre: the scan goes on to the next tile.
        s.solid.insert((3, 2));
        s.blocked.insert((2, 1));
        let c = step_candidate(&s).unwrap();
        assert_ne!(c.hero, (2, 2));
        let (dx, dy) = c.facing.to_delta();
        assert!(s.walkable((c.hero.0 + dx, c.hero.1 + dy)));

        // A one-tile map has nowhere to step.
        assert_eq!(step_candidate(&scene(1, 1)), None);
    }

    /// A 9x5 map whose centre (4, 2) is a free pocket walled in on four sides, with a shown event at
    /// (1, 1) in the open part.
    fn map_with_a_walled_in_pocket() -> Scene {
        let mut s = scene(9, 5);
        s.blocked.extend([(3, 2), (5, 2), (4, 1), (4, 3)]);
        s.occupied.insert((1, 1));
        s
    }

    #[test]
    fn the_static_tile_is_reachable_from_the_events_not_a_pocket_nearer_the_centre() {
        let s = map_with_a_walled_in_pocket();
        assert!(s.standable((4, 2)), "the pocket is free by itself");
        let c = static_candidate(&s).unwrap();
        assert_ne!(c.hero, (4, 2));
        assert!(s.reachable().contains(&c.hero));
        assert!(!s.reachable().contains(&(4, 2)));
    }

    #[test]
    fn the_step_tile_is_reachable_from_the_events() {
        let mut s = map_with_a_walled_in_pocket();
        // A second pocket, a corridor of two free tiles, so that a step in it is possible.
        s.blocked.extend([(3, 3), (3, 4), (4, 4), (5, 3), (5, 4)]);
        s.blocked.remove(&(4, 3));
        let c = step_candidate(&s).unwrap();
        assert!(s.reachable().contains(&c.hero), "{:?}", c.hero);
    }

    #[test]
    fn a_talker_is_faced_from_a_reachable_tile() {
        let mut s = scene(9, 5);
        // The tile above the solid talker at (4, 2) is a walled-in pocket; the tile below is open.
        s.blocked.extend([(4, 0), (3, 1), (5, 1)]);
        s.solid.insert((4, 2));
        s.talkers = vec![talker(1, "Sign", (4, 2))];
        s.occupied.insert((4, 2));
        let c = talk_candidate(&s).unwrap();
        assert_eq!((c.hero, c.facing), ((4, 3), Direction::Up));
    }

    #[test]
    fn the_largest_component_the_events_reach_is_the_reachable_set() {
        let mut s = scene(9, 3);
        // A wall at x = 6 splits a wide part (0..6) from a narrow one (7..9); each holds an event.
        s.blocked.extend((0..3).map(|y| (6, y)));
        s.occupied.extend([(1, 1), (8, 1)]);
        let reachable = s.reachable();
        assert!(reachable.contains(&(0, 0)) && reachable.contains(&(5, 2)));
        assert!(!reachable.contains(&(7, 1)));
        assert_eq!(reachable.len(), 18);
    }

    #[test]
    fn an_event_on_a_solid_tile_seeds_from_the_tiles_around_it() {
        let mut s = scene(5, 3);
        s.solid.insert((2, 1));
        s.occupied.insert((2, 1));
        assert!(s.reachable().contains(&(1, 1)));
        assert!(!s.reachable().contains(&(2, 1)));
    }

    #[test]
    fn a_map_without_events_falls_back_to_the_scan_from_the_centre() {
        let s = scene(5, 5);
        assert!(s.reachable().is_empty());
        assert_eq!(static_candidate(&s).unwrap().hero, (2, 2));
    }

    #[test]
    fn a_map_gets_its_kinds_in_order_up_to_the_maximum() {
        let mut s = scene(6, 6);
        s.talkers = vec![talker(1, "Sign", (4, 4))];
        let names = |s: &Scene, kinds: &[Kind], max| -> Vec<String> {
            candidates(s, kinds, max)
                .iter()
                .map(|c| c.name("Map"))
                .collect()
        };
        assert_eq!(
            names(&s, &Kind::ALL, 3),
            ["Map_static", "Map_Sign_talk1", "Map_step1"]
        );
        assert_eq!(names(&s, &Kind::ALL, 2), ["Map_static", "Map_Sign_talk1"]);
        assert_eq!(
            names(&s, &[Kind::Step, Kind::Talk], 3),
            ["Map_Sign_talk1", "Map_step1"]
        );
        assert_eq!(names(&s, &[Kind::Step], 1), ["Map_step1"]);
        s.talkers.clear();
        assert_eq!(names(&s, &Kind::ALL, 3), ["Map_static", "Map_step1"]);
    }

    #[test]
    fn only_a_checkpoint_with_its_png_is_promoted() {
        let out = scratch("promoted");
        write_checkpoint(&out, "A_static", b"save", Some(b"system")).unwrap();
        assert!(!is_promoted(&out, "A_static"));
        std::fs::write(out.join("A_static/A_static.png"), b"png").unwrap();
        assert!(is_promoted(&out, "A_static"));
        assert!(!is_promoted(&out, "B_static"));
    }

    #[test]
    fn a_checkpoint_folder_holds_the_slot_and_the_system_save() {
        let out = scratch("write");
        write_checkpoint(&out, "A_step1", b"save", Some(b"system")).unwrap();
        assert_eq!(
            std::fs::read(out.join("A_step1/SaveData01.sav")).unwrap(),
            b"save"
        );
        assert_eq!(
            std::fs::read(out.join("A_step1/System.sav")).unwrap(),
            b"system"
        );

        // Without a system save the slot alone is written, over an earlier one.
        write_checkpoint(&out, "B_step1", b"one", None).unwrap();
        write_checkpoint(&out, "B_step1", b"two", None).unwrap();
        assert_eq!(
            std::fs::read(out.join("B_step1/SaveData01.sav")).unwrap(),
            b"two"
        );
        assert!(!out.join("B_step1/System.sav").exists());
    }

    #[test]
    fn the_system_save_is_the_games_own_else_the_catalogs_else_a_seed_folders() {
        let root = scratch("system");
        let (game, out) = (root.join("game"), root.join("game/save_goldens"));
        let put = |dir: &str, bytes: &[u8]| {
            let dir = game.join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("System.sav"), bytes).unwrap();
        };
        assert_eq!(find_system_save(&game, &out, None), None);

        put("load_seed/Save", b"seed");
        let found = find_system_save(&game, &out, None).unwrap();
        assert_eq!(std::fs::read(found).unwrap(), b"seed");

        put("save_goldens/B_static", b"catalog b");
        put("save_goldens/A_static", b"catalog a");
        let found = find_system_save(&game, &out, None).unwrap();
        assert_eq!(std::fs::read(found).unwrap(), b"catalog a");

        put("Save", b"own");
        let found = find_system_save(&game, &out, None).unwrap();
        assert_eq!(std::fs::read(found).unwrap(), b"own");
    }

    /// A v2 `System.sav` whose header record stores `title` as `raw` (null-terminated here).
    fn system_sav(raw: &[u8]) -> Vec<u8> {
        let mut raw = raw.to_vec();
        raw.push(0);
        let mut payload = vec![0x19];
        payload.extend_from_slice(&u16::try_from(raw.len()).unwrap().to_le_bytes());
        payload.extend_from_slice(&raw);
        payload.extend_from_slice(&0x7Du16.to_le_bytes());
        payload.extend_from_slice(b"rest of the record");
        NativeSaveCipher::encrypt_v2(&payload, [0x21, 0x43, 0x65])
    }

    #[test]
    fn a_system_save_names_its_game_in_either_text_encoding() {
        let title = "ウルファールのサンプルゲーム";
        let sjis = system_save_header(&system_sav(&encode_shift_jis(title))).unwrap();
        let utf8 = system_save_header(&system_sav(title.as_bytes())).unwrap();
        for header in [&sjis, &utf8] {
            assert!(header_names_title(header, title));
            assert!(!header_names_title(header, "Wolfarl's Sample Game"));
            assert!(!header_names_title(header, ""));
        }
        assert!(system_save_header(b"not a save").is_none());
    }

    #[test]
    fn a_system_save_of_another_title_is_passed_over() {
        let root = scratch("system_title");
        let (game, out) = (root.join("game"), root.join("game/save_goldens"));
        let put = |dir: &str, bytes: &[u8]| {
            let dir = game.join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("System.sav"), bytes).unwrap();
        };
        let stale = system_sav(&encode_shift_jis("ウルファールのサンプルゲーム"));
        let current = system_sav(b"Wolfarl's Sample Game");

        // The game's own Save/ is the stale one: the catalog's matching copy wins over it.
        put("Save", &stale);
        put("save_goldens/A_static", &current);
        let found = find_system_save(&game, &out, Some("Wolfarl's Sample Game")).unwrap();
        assert_eq!(std::fs::read(&found).unwrap(), current);
        assert!(found.starts_with(&out));

        // Without a title to check against, the first candidate stands.
        let found = find_system_save(&game, &out, None).unwrap();
        assert_eq!(std::fs::read(found).unwrap(), stale);

        // Nothing names the title, or the bytes are no save at all: no System.sav.
        put("load_seed/Save", b"not a save");
        assert_eq!(find_system_save(&game, &out, Some("Another Game")), None);
        std::fs::remove_dir_all(game.join("Save")).unwrap();
        std::fs::remove_dir_all(game.join("save_goldens")).unwrap();
        assert_eq!(
            find_system_save(&game, &out, Some("Wolfarl's Sample Game")),
            None
        );
    }

    /// The Sample Game's data folder, when the checkout has the games.
    fn sample_data() -> Option<PathBuf> {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        data.is_dir().then_some(data)
    }

    #[test]
    fn the_sample_game_gives_native_checkpoints_on_its_maps() {
        let Some(data) = sample_data() else {
            return;
        };
        let files = open_dir_files(&data);
        let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
        let ids = map_ids(&loaded).unwrap();
        assert!(ids.len() > 1);
        let mut scanner = boot(&loaded);
        let mut made = 0;
        for id in ids.into_iter().filter(|&id| id != 0) {
            if map_stem(&*files, id).is_err() || scanner.transfer(id, 0, 0).is_err() {
                continue;
            }
            let scene = scene_of(&scanner);
            let chosen = candidates(&scene, &Kind::ALL, DEFAULT_MAX_PER_MAP);
            let first = chosen.first().expect("a map with a free tile");
            assert!(scene.standable(first.hero), "map {id}");
            let bytes = match synthesize(&loaded, id, first, None, None) {
                Ok(bytes) => bytes,
                Err(Fault::Skip(_)) => continue,
                Err(Fault::Failed(why)) => panic!("map {id}: {why}"),
            };
            let (variables, _) = NativeSave::parse(&bytes)
                .unwrap_or_else(|e| panic!("map {id}: {e}"))
                .parse_variables()
                .unwrap();
            // The message and choice window variables of the system block are what the game's
            // common events set (those of the native Goal Lady save), not a fixed set.
            let system = |n| variables.system.get(&n).copied();
            let window = [1, 20, 172, 160, 70, 160, 60];
            for (n, value) in (0..).zip(window) {
                assert_eq!(system(n), Some(value), "map {id}: system variable {n}");
            }
            assert_eq!(
                (system(15), system(16)),
                (Some(14), Some(8)),
                "map {id}: key repeat"
            );
            made += 1;
        }
        assert!(made > 0, "no map of the Sample Game gave a checkpoint");
    }
}
