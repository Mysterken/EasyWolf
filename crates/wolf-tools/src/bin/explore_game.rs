//! Autonomous game explorer: a headless bot that boots a game, answers its
//! title prompts, walks its maps toward every event it can reach, reads the
//! dialogue and logs the room-to-room transitions it finds.
//!
//! ```text
//! cargo run -p wolf-tools --bin explore_game -- [--target sample|v200|v3|v3733|v3735|v300_utf8|v2|v224|v224z]
//!     [--data-dir DIR] [--max-ticks N] [--max-maps N] [--prologue skip|view]
//!     [--save-renders [DIR]] [--exits-first] [--log-errors [FILE]] [--fuzz] [--seed N]
//!     [--fast-sim] [--branch-snapshots [MAX]] [--json FILE] [--lenient]
//! ```
//!
//! Each map is searched breadth-first over the tiles the hero can stand on
//! (events that are solid block the way). Events that start on the confirm
//! key are reached from an adjacent tile and pressed; events that start on
//! touch (doors, exits) are walked into. Messages are read to the end,
//! choices are answered by policy (`--exits-first` heads for the exits
//! before the events that start on the confirm key, and a key wait asked
//! over and over within one event is backed out of with cancel), and the scene invariants are checked on
//! every tick: no skipped opcode, no missing picture or inline image, no
//! forced route that never ends, no event that never ends. Exits with 1 when
//! one fails.
//!
//! `--log-errors [FILE]` appends every fault to `FILE` (default
//! `easywolf_errors.log`) as the engine records it. `--fuzz` replaces the
//! deterministic walk with a seeded random one: detours, alternating and
//! simultaneous directions, random choices and answers, and action/cancel
//! presses interleaved with the messages. A fuzz run goes on past the faults
//! that are not hangs, and lists the unique ones in an `[ERRORS]` block at
//! the end; the same `--seed` repeats the same run.
//!
//! `--fast-sim` shows each message at once (up to its `\!` holds) and settles
//! on a map in 6 ticks instead of 30, so the tick budget goes to the game's
//! logic and not to the typewriter. `--branch-snapshots [MAX]` keeps up to MAX
//! checkpoints (default 16) taken before a choice prompt (one per option not
//! taken) and before a portal that leaves events untried behind it; when
//! nothing reachable is left, the bot returns to the newest checkpoint and
//! tries the other branch. `--json FILE` writes the run's report as JSON.
//!
//! `--lenient` runs a game whose tileset image is missing instead of refusing it, and counts the
//! maps entered without their image (`maps_skipped`, "maps skipped: N (missing tileset image)").
//!
//! A custom menu that polls the keys (command 123) is answered by a cycle of
//! confirm, down, right, down-down and cancel presses, so a picture title
//! screen or a shop is walked through and backed out of.
//!
//! Every message, choice and text picture shown is checked for text codes
//! that were not expanded (`\cself[`, `\udb[`, ...), which fail the run, and
//! for glyphs no loaded font has, which are listed as warnings (they depend
//! on the host's fonts, not on the game).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wolf_core::find_path::run_find_path;
use wolf_core::interpreter::{ControlInput, EventInterpreter, OPCODE_SAVE_LOAD};
use wolf_core::message::ShownMessage;
use wolf_core::save::SaveWrite;
use wolf_core::variables::EventScope;
use wolf_core::{
    Direction, EventRunner, InputSnapshot, MapCollision, MemorySaves, PictureSource, Player,
    SeededRandom, TRIGGER_ACTION_KEY, TRIGGER_PLAYER_TOUCH,
};
use wolf_host::engine::{EngineFault, FaultCategory};
use wolf_host::library::load_game_fonts;
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_parsers::EventCommand;
use wolf_render::FrameBuffer;

use wolf_tools::game_data;
use wolf_tools::verify_support;
use wolf_tools::verify_support::write_json;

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

/// What `--log-errors` writes to without a file name.
const DEFAULT_ERROR_LOG: &str = "easywolf_errors.log";
/// The fuzzer's seed unless `--seed` gives one.
const DEFAULT_SEED: u64 = 0x5EED_E450_F00D;
/// Percent of the planning steps a fuzz run spends on a random detour.
const FUZZ_DETOUR_PERCENT: u32 = 20;

/// The slot the native-save probe writes and loads back.
const PROBE_SLOT: i32 = 1;
/// Ticks stepped after the probe's load, to see it does not fault.
const PROBE_LOAD_TICKS: u32 = 3;
/// Most ticks the probe waits for a hold to clear before its save command runs.
const PROBE_SAVE_MAX_TICKS: u32 = 120;

const DEFAULT_MAX_TICKS: u64 = 3000;
const DEFAULT_MAX_MAPS: usize = 5;

/// Consecutive idle ticks on arrival before the bot plans: lets the transfer
/// fade finish and any autorun event start.
const SETTLE_TICKS: u32 = 30;
/// [`SETTLE_TICKS`] under `--fast-sim`.
const FAST_SETTLE_TICKS: u32 = 6;
/// Checkpoints `--branch-snapshots` keeps without a number.
const DEFAULT_BRANCH_SNAPSHOTS: usize = 16;
/// Text codes that must be gone from anything the player can read.
const RAW_ESCAPE_PREFIXES: [&str; 8] = [
    "\\cself[", "\\cdb[", "\\udb[", "\\sdb[", "\\v[", "\\s[", "\\sys[", "\\self[",
];
/// Ticks between two looks at the text pictures (a message or a choice is
/// looked at on every tick).
const PICTURE_TEXT_PERIOD: u64 = 8;
/// Consecutive ticks a forced route may run under a busy event (Command 202
/// waits for it) before the wait counts as hung.
const ROUTE_TICK_LIMIT: u32 = 600;
/// Consecutive ticks an event may run before it counts as hung.
const EVENT_TICK_LIMIT: u32 = 6000;
/// Ticks a single tile step may take before the hero counts as blocked.
const STEP_TICK_LIMIT: u32 = 60;
/// Ticks the bot spends on one target before giving it up.
const TARGET_TICK_LIMIT: u64 = 900;
/// Blocked steps toward one target before giving it up.
const TARGET_BLOCK_LIMIT: u32 = 3;
/// Ticks a capture of the last map may wait for the scene to settle.
const GOAL_GRACE_TICKS: u64 = 120;
/// Ticks a confirmed choice prompt may take to close.
const CHOICE_CLOSE_TICKS: u32 = 10;
/// Ticks the typewriter may take to show a message.
const TYPE_TICK_LIMIT: u32 = 1000;
/// The same prompt answered this many times in a row moves on to the next
/// option, so a "try again?" loop cannot hold the bot.
const CHOICE_REPEATS_PER_OPTION: u32 = 2;
/// Key waits an event may make within one event before the menu cycle
/// ([`Bot::answer_key_wait`]) starts over: confirm twice, down, right,
/// down-down (each followed by confirm), then cancel to back out of a looping
/// menu (a save point, a shop).
const KEY_WAIT_CYCLE: u32 = 6;

type Run<T = ()> = Result<T, Stop>;
type Tile = (i32, i32);
/// The tiles the hero can walk to, each with the tile before it on a
/// shortest path (the hero's own maps to itself).
type Reach = HashMap<Tile, Tile>;

/// Why the exploration ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stop {
    /// `--max-maps` distinct maps were reached.
    Complete,
    /// `--max-ticks` ticks were simulated.
    OutOfTicks,
    /// Nothing reachable is left to try.
    Exhausted,
    /// A scene invariant failed.
    Failure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prologue {
    Skip,
    View,
}

struct Options {
    /// The alias, when the target was chosen by name.
    target: Option<String>,
    data_dir: PathBuf,
    max_ticks: u64,
    max_maps: usize,
    prologue: Prologue,
    save_renders: Option<PathBuf>,
    /// Head for the exits (touch events) before the events that start on
    /// the confirm key.
    exits_first: bool,
    /// Where the engine appends its faults; `--log-errors`.
    log_errors: Option<PathBuf>,
    /// Random walk, answers and presses instead of the deterministic plan.
    fuzz: bool,
    seed: u64,
    /// Show messages at once and settle quickly; `--fast-sim`.
    fast_sim: bool,
    /// Most checkpoints kept; `--branch-snapshots`, 0 without it.
    branch_snapshots: usize,
    /// Where the JSON report goes; `--json`.
    json: Option<PathBuf>,
    /// Run a game whose tileset image is missing; `--lenient`.
    lenient: bool,
}

fn usage() -> String {
    "usage: explore_game [--target sample|v200|v3|v3733|v3735|v300_utf8|v2|v224|v224z] [--data-dir DIR] \
     [--max-ticks N] [--max-maps N] [--prologue skip|view] [--save-renders [DIR]] [--exits-first] \
     [--log-errors [FILE]] [--fuzz] [--seed N] [--fast-sim] [--branch-snapshots [MAX]] [--json FILE] [--lenient]"
        .to_owned()
}

fn target_dir(alias: &str) -> Result<PathBuf, String> {
    TARGETS
        .iter()
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| Path::new(TARGETS_DIR).join(folder))
        .ok_or_else(|| format!("unknown target '{alias}'\n{}", usage()))
}

/// `--flag [value]`: the value of `--save-renders` is optional, a following
/// flag is not one. Every other flag needs its value.
fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut target = None;
    let mut data_dir = None;
    let mut max_ticks = DEFAULT_MAX_TICKS;
    let mut max_maps = DEFAULT_MAX_MAPS;
    let mut prologue = Prologue::Skip;
    let mut save_renders: Option<Option<PathBuf>> = None;
    let mut exits_first = false;
    let mut log_errors: Option<Option<PathBuf>> = None;
    let mut fuzz = false;
    let mut seed = DEFAULT_SEED;
    let mut fast_sim = false;
    let mut branch_snapshots = 0;
    let mut json = None;
    let mut lenient = false;
    let mut args = args.iter().peekable();
    while let Some(flag) = args.next() {
        if flag == "--save-renders" {
            save_renders = Some(
                args.next_if(|next| !next.starts_with("--"))
                    .map(PathBuf::from),
            );
            continue;
        }
        if flag == "--exits-first" {
            exits_first = true;
            continue;
        }
        if flag == "--log-errors" {
            log_errors = Some(
                args.next_if(|next| !next.starts_with("--"))
                    .map(PathBuf::from),
            );
            continue;
        }
        if flag == "--fuzz" {
            fuzz = true;
            continue;
        }
        if flag == "--lenient" {
            lenient = true;
            continue;
        }
        if flag == "--fast-sim" {
            fast_sim = true;
            continue;
        }
        if flag == "--branch-snapshots" {
            branch_snapshots = match args.next_if(|next| !next.starts_with("--")) {
                Some(count) => count
                    .parse()
                    .map_err(|_| format!("bad snapshot count '{count}'"))?,
                None => DEFAULT_BRANCH_SNAPSHOTS,
            };
            continue;
        }
        if flag == "-h" || flag == "--help" {
            return Err(usage());
        }
        let known = [
            "--target",
            "--data-dir",
            "--max-ticks",
            "--max-maps",
            "--prologue",
            "--seed",
            "--json",
        ];
        if !known.contains(&flag.as_str()) {
            return Err(format!("unknown argument {flag:?}\n{}", usage()));
        }
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--target" => target = Some(value.clone()),
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--max-ticks" => {
                max_ticks = value
                    .parse()
                    .map_err(|_| format!("bad tick count '{value}'"))?;
            }
            "--max-maps" => {
                max_maps = value
                    .parse()
                    .map_err(|_| format!("bad map count '{value}'"))?;
            }
            "--seed" => {
                seed = value.parse().map_err(|_| format!("bad seed '{value}'"))?;
            }
            "--json" => json = Some(PathBuf::from(value)),
            _ => {
                prologue = match value.as_str() {
                    "skip" => Prologue::Skip,
                    "view" => Prologue::View,
                    other => return Err(format!("bad prologue policy '{other}' (skip|view)")),
                };
            }
        }
    }
    let target = match (&data_dir, target) {
        (Some(_), _) => None,
        (None, Some(alias)) => Some(alias),
        (None, None) => Some(
            if game_data::data_dir(&target_dir("v200")?).is_dir() {
                "v200"
            } else {
                "sample"
            }
            .to_owned(),
        ),
    };
    let data_dir = match (data_dir, &target) {
        (Some(dir), _) => dir,
        (None, Some(alias)) => game_data::data_dir(&target_dir(alias)?),
        (None, None) => unreachable!("a target is chosen whenever there is no data dir"),
    };
    let save_renders = save_renders
        .map(|dir| dir.unwrap_or_else(|| game_data::game_dir(&data_dir).join("renders/explorer")));
    Ok(Options {
        target,
        data_dir,
        max_ticks,
        max_maps,
        prologue,
        save_renders,
        exits_first,
        log_errors: log_errors.map(|file| file.unwrap_or_else(|| DEFAULT_ERROR_LOG.into())),
        fuzz,
        seed,
        fast_sim,
        branch_snapshots,
        json,
        lenient,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_options(&args) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    if !options.data_dir.is_dir() {
        eprintln!("data folder {} not found", options.data_dir.display());
        return ExitCode::from(2);
    }
    let started = Instant::now();
    let mut bot = match Bot::new(options) {
        Ok(bot) => bot,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let stop = bot.explore();
    bot.probe_native_save();
    let elapsed = started.elapsed();
    bot.print(&stop, elapsed);
    if let Some(file) = &bot.options.json
        && let Err(why) = write_json(file, &bot.report(&stop, elapsed))
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    if bot.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

// ---------------------------------------------------------------------------
// The bot's records
// ---------------------------------------------------------------------------

/// A map the bot has stood on.
struct MapVisit {
    id: u32,
    name: String,
    first_tick: u64,
    /// Tiles the hero could reach, the most any plan on this map found.
    reachable: usize,
    /// Events that started while the bot was on this map.
    events: usize,
    rendered: bool,
}

struct Transition {
    tick: u64,
    from: u32,
    to: u32,
    /// Where the hero arrived.
    at: (i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    /// Started on the confirm key: pressed from a neighbouring tile.
    Action,
    /// Started on player touch: walked into.
    Portal,
}

/// An event page worth trying; each is tried once per map.
type TargetKey = (u32, usize, Kind);

/// What the bot learned about a map, kept for when it returns.
#[derive(Default, Clone)]
struct MapState {
    tried: HashSet<TargetKey>,
    /// Tiles the hero failed to enter although the tiles said they were open.
    blocked: HashSet<(i32, i32)>,
}

/// A checkpoint of the run, taken where the bot had a branch it did not take:
/// a choice option, or the rest of a map before a portal. The bot returns to
/// it when nothing reachable is left ([`Bot::backtrack`]).
#[derive(Clone)]
struct BranchSnapshot {
    map_id: u32,
    player: Player,
    events: EventRunner,
    states: HashMap<u32, MapState>,
    /// The option to answer when the open prompt `key` comes up again.
    forced_choice: Option<(String, usize)>,
}

/// The target being walked to.
struct Active {
    key: TargetKey,
    /// The tile to stand on.
    stand: (i32, i32),
    /// The way from `stand` to the event.
    toward: Direction,
    started: u64,
    blocks: u32,
}

#[derive(Default)]
struct Seen {
    /// Faults of the host already checked.
    faults: usize,
}

/// The fuzzer's random numbers (SplitMix64): the same seed makes the same run.
struct Rng(u64);

/// The run's machine-readable summary (`--json`).
#[derive(serde::Serialize)]
struct ExploreReport {
    target_name: String,
    data_dir: String,
    /// `Complete`, `OutOfTicks`, `Exhausted` or `Failure`.
    stop: String,
    ticks: u64,
    duration_ms: u64,
    fps: f64,
    fast_sim: bool,
    branch_snapshots: usize,
    backtracks: usize,
    maps_visited: usize,
    /// Maps entered whose tileset image is missing (`--lenient`); drawn with a blank sheet.
    maps_skipped: usize,
    maps: Vec<MapReport>,
    transitions: usize,
    messages_read: usize,
    choices_answered: usize,
    texts_checked: usize,
    skipped_opcodes: usize,
    /// Behavior anomalies the events counted, by kind.
    anomalies: std::collections::BTreeMap<String, u64>,
    missing_assets: usize,
    glyph_warnings: Vec<String>,
    /// Faults recorded, counting repeats.
    faults: usize,
    unique_faults: usize,
    /// Warnings (a character sheet the shipped game lacks), each once; they
    /// fail nothing.
    warnings: usize,
    fault_list: Vec<FaultReport>,
    failure: Option<String>,
    /// The end-of-run native save (an in-memory slot) was written as a Game.exe save and loaded
    /// back; false when it fell back to the engine's own snapshot or was not tried.
    native_save_ok: bool,
    /// Why the probe did not write a native save (`None` when it did).
    native_save_skip: Option<String>,
    /// `PASS` or `FAIL`.
    status: String,
}

#[derive(serde::Serialize)]
struct MapReport {
    id: u32,
    name: String,
    reachable_tiles: usize,
    events: usize,
    first_tick: u64,
}

#[derive(serde::Serialize)]
struct FaultReport {
    category: String,
    map_id: u32,
    tile: (i32, i32),
    tick: u64,
    count: usize,
    message: String,
}

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound` (0 when `bound` is 0).
    fn below(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        u32::try_from(self.next() % u64::from(bound)).unwrap_or(0)
    }

    fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    fn direction(&mut self) -> Direction {
        Direction::CARDINAL[self.below(4) as usize]
    }
}

struct Bot {
    options: Options,
    host: EngineHost,
    files: Arc<dyn GameFiles>,
    title: String,
    ticks: u64,
    /// Behavior anomalies the events counted over the run, by kind.
    anomalies: std::collections::BTreeMap<String, u64>,
    visits: Vec<MapVisit>,
    states: HashMap<u32, MapState>,
    transitions: Vec<Transition>,
    map: u32,
    active: Option<Active>,
    seen: Seen,
    rng: Rng,
    failure: Option<String>,
    /// Ticks in a row nothing ran and the hero stood still.
    idle_streak: u32,
    was_busy: bool,
    route_streak: u32,
    busy_streak: u32,
    /// The tick the last of `--max-maps` maps was entered.
    goal_tick: Option<u64>,
    messages: usize,
    choices_answered: usize,
    /// The last prompt answered and how many times in a row.
    last_prompt: (String, u32),
    /// Key waits answered in the event running now.
    consecutive_key_waits: u32,
    /// Checkpoints to return to, newest last (`--branch-snapshots`).
    snapshots: Vec<BranchSnapshot>,
    /// What was checkpointed already: (map, prompt or portal key, option).
    queued: HashSet<(u32, String, usize)>,
    /// The answer a restored checkpoint asks for.
    forced_choice: Option<(String, usize)>,
    backtracks: usize,
    /// The texts already checked for raw escapes and missing glyphs.
    checked_texts: HashSet<String>,
    /// Texts checked, and the glyph gaps found in them.
    texts_checked: usize,
    glyph_warnings: Vec<String>,
    /// See [`ExploreReport::native_save_ok`].
    native_save_ok: bool,
    native_save_skip: Option<String>,
    /// With `--lenient`: what the tileset images are looked up in.
    images: Option<(
        verify_support::FileIndex,
        Option<wolf_parsers::WolfTileSetData>,
    )>,
    /// The maps entered without their tileset image, by id.
    skipped_maps: Vec<u32>,
}

impl Bot {
    fn new(options: Options) -> Result<Self, String> {
        let files = open_dir_files(&options.data_dir);
        let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
        if options.lenient {
            game_data::require_complete_lenient(&loaded, &options.data_dir)?;
        } else {
            game_data::require_complete(&loaded, &options.data_dir)?;
        }
        let images = options.lenient.then(|| {
            let tilesets = ["BasicData/TileSetData.dat", "TileSetData.dat"]
                .iter()
                .find_map(|path| files.read(path))
                .and_then(|bytes| wolf_parsers::WolfTileSetData::from_bytes(&bytes).ok());
            (verify_support::FileIndex::build(files.as_ref()), tilesets)
        });
        let title = loaded.title.clone();
        let mut host = EngineHost::new(loaded);
        load_game_fonts(&mut host, Some(&options.data_dir));
        host.use_high_res_ui();
        host.error_log_path.clone_from(&options.log_errors);
        if options.fuzz {
            host.events
                .world
                .set_random(SeededRandom::new(options.seed));
        }
        let map = host.events.map_id;
        let rng = Rng(options.seed);
        let mut bot = Self {
            options,
            host,
            files,
            title,
            ticks: 0,
            anomalies: std::collections::BTreeMap::new(),
            visits: Vec::new(),
            states: HashMap::new(),
            transitions: Vec::new(),
            map,
            active: None,
            seen: Seen::default(),
            rng,
            failure: None,
            idle_streak: 0,
            was_busy: false,
            route_streak: 0,
            busy_streak: 0,
            goal_tick: None,
            messages: 0,
            choices_answered: 0,
            last_prompt: (String::new(), 0),
            consecutive_key_waits: 0,
            snapshots: Vec::new(),
            queued: HashSet::new(),
            forced_choice: None,
            backtracks: 0,
            checked_texts: HashSet::new(),
            texts_checked: 0,
            glyph_warnings: Vec::new(),
            native_save_ok: false,
            native_save_skip: Some("not tried".to_owned()),
            images,
            skipped_maps: Vec::new(),
        };
        bot.visit(map);
        Ok(bot)
    }

    // -----------------------------------------------------------------------
    // The exploration loop
    // -----------------------------------------------------------------------

    fn explore(&mut self) -> Stop {
        match self.run() {
            Err(stop) => stop,
            Ok(()) => unreachable!("the exploration loop only ends in a stop"),
        }
    }

    fn run(&mut self) -> Run {
        loop {
            if self.host.events.interpreter.choices().is_some() {
                self.answer_choice()?;
            } else if self.host.events.shown_message().is_some() {
                self.read_message()?;
            } else if self.host.events.interpreter.is_waiting_for_key() {
                self.consecutive_key_waits += 1;
                self.answer_key_wait()?;
            } else if self.host.events.is_busy()
                || self.host.player.is_moving
                || self.idle_streak < self.settle_ticks()
            {
                self.tick()?;
            } else {
                self.arrived()?;
                match self.act() {
                    Err(Stop::Exhausted) if self.backtrack() => {}
                    other => other?,
                }
            }
        }
    }

    /// Saves the game as it stands to slot 1 of an in-memory folder (the game's own `Save/` is
    /// never touched), loads it back and steps a few ticks. Records whether the save was a
    /// Game.exe one and, if not, why. Skipped after a failed run, whose state is not worth saving.
    fn probe_native_save(&mut self) {
        if self.failure.is_some() {
            self.native_save_skip = Some("run failed before the probe".to_owned());
            return;
        }
        let saves = Rc::new(MemorySaves::new());
        self.host.set_save_files(saves);
        let slot_command = |mode: i32| EventCommand {
            command_type: OPCODE_SAVE_LOAD,
            int_args: vec![mode, PROBE_SLOT],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: 0,
        };
        // A dedicated interpreter: the host's own may be parked on an active game event.
        let mut probe = EventInterpreter::new();
        probe.start(scope, &[slot_command(0)]);
        probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        // A transition, scroll or route hold makes `resume` return at once: tick until it clears.
        for _ in 0..PROBE_SAVE_MAX_TICKS {
            if self.host.events.world.saves.last_write().is_some() {
                break;
            }
            self.host.step();
            probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        }
        match self.host.events.world.saves.last_write() {
            Some((SaveWrite::Native | SaveWrite::NativeRebuilt, _)) => {
                self.native_save_ok = true;
                self.native_save_skip = None;
            }
            Some((SaveWrite::Snapshot(skip), _)) => {
                self.native_save_ok = false;
                self.native_save_skip = Some(format!("{skip:?}"));
            }
            Some((SaveWrite::Failed, _)) => {
                self.native_save_ok = false;
                self.native_save_skip = Some("write failed".to_owned());
            }
            None => {
                self.native_save_ok = false;
                self.native_save_skip = Some("no save command ran".to_owned());
            }
        }
        // Load slot 1 back and step on: a load fault panics or records a fault.
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: 0,
        };
        let mut probe = EventInterpreter::new();
        probe.start(scope, &[slot_command(1)]);
        probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        for _ in 0..PROBE_LOAD_TICKS {
            self.host.step();
        }
    }

    /// Quiet ticks on a map before the bot plans.
    fn settle_ticks(&self) -> u32 {
        if self.options.fast_sim {
            FAST_SETTLE_TICKS
        } else {
            SETTLE_TICKS
        }
    }

    /// Answers the key wait of a custom menu (command 123), the
    /// [`Self::consecutive_key_waits`]th of the event. Waits 1 and 2 confirm
    /// the default (a picture title screen's first item); 3, 4 and 5 move
    /// down, right and down twice and confirm (the second item of a vertical
    /// menu, of a horizontal one, the third); 6 backs out with cancel, and the
    /// cycle starts over.
    fn answer_key_wait(&mut self) -> Run {
        let wait = self.consecutive_key_waits.clamp(1, KEY_WAIT_CYCLE);
        if wait >= KEY_WAIT_CYCLE {
            self.consecutive_key_waits = 0;
        }
        if self.options.fuzz && self.rng.chance(30) {
            return self.tap(cancel());
        }
        let (moves, cancels) = key_wait_presses(wait);
        if cancels {
            return self.tap(cancel());
        }
        for &direction in moves {
            self.tap(held(direction))?;
        }
        self.tap(action())
    }

    /// Returns to the newest checkpoint that can be restored, to try its
    /// other branch; false when there is none, or the budget is spent.
    fn backtrack(&mut self) -> bool {
        if self.ticks >= self.options.max_ticks || self.visits.len() >= self.options.max_maps {
            return false;
        }
        while let Some(snapshot) = self.snapshots.pop() {
            let at = (snapshot.player.tile_x, snapshot.player.tile_y);
            // The map is loaded again when the bot left it; the checkpoint's
            // runner and hero then replace what the transfer set up.
            if self.host.events.map_id != snapshot.map_id
                && self.host.transfer(snapshot.map_id, at.0, at.1).is_err()
            {
                continue;
            }
            println!(
                "[tick {}] Map {} -> backtracking to Map {} ({} checkpoint(s) left{})",
                self.ticks,
                self.map,
                snapshot.map_id,
                self.snapshots.len(),
                snapshot
                    .forced_choice
                    .as_ref()
                    .map_or(String::new(), |(_, option)| format!(", option {option}")),
            );
            self.host.events = snapshot.events;
            self.host.player = snapshot.player;
            self.host.input = InputSnapshot::default();
            self.states = snapshot.states;
            self.forced_choice = snapshot.forced_choice;
            self.map = snapshot.map_id;
            self.visit(self.map);
            self.active = None;
            self.idle_streak = 0;
            self.was_busy = self.host.events.is_busy();
            self.route_streak = 0;
            self.busy_streak = 0;
            self.consecutive_key_waits = 0;
            self.last_prompt = (String::new(), 0);
            self.backtracks += 1;
            return true;
        }
        false
    }

    /// Keeps a checkpoint of the run as it is, unless the budget of
    /// checkpoints is spent or this branch was kept already. `branch` names
    /// what sets it apart (a prompt, a portal); `forced_choice` is the answer
    /// to give when it is restored.
    fn checkpoint(&mut self, branch: &str, option: usize, forced: Option<(String, usize)>) {
        if self.snapshots.len() >= self.options.branch_snapshots
            || !self.queued.insert((self.map, branch.to_owned(), option))
        {
            return;
        }
        self.snapshots.push(BranchSnapshot {
            map_id: self.map,
            player: self.host.player.clone(),
            events: self.host.events.clone(),
            states: self.states.clone(),
            forced_choice: forced,
        });
    }

    /// The hero has stood still on a quiet map for a while: capture the map
    /// once, and stop if the goal was met on arrival.
    fn arrived(&mut self) -> Run {
        self.arrived_now();
        if self.goal_tick.is_some() {
            return Err(Stop::Complete);
        }
        Ok(())
    }

    /// One step of the plan: choose a target, walk toward it, or interact.
    fn act(&mut self) -> Run {
        self.fuzz_detour()?;
        let (reach, obstacles) = self.reach();
        if self
            .active
            .as_ref()
            .is_some_and(|a| self.ticks.saturating_sub(a.started) > TARGET_TICK_LIMIT)
        {
            self.give_up("took too long");
        }
        if self.active.is_none() {
            self.active = self.plan(&reach);
        }
        let Some(active) = self.active.as_ref() else {
            return Err(Stop::Exhausted);
        };
        let (stand, toward, key) = (active.stand, active.toward, active.key);
        let here = (self.host.player.tile_x, self.host.player.tile_y);
        if here != stand {
            return self.walk_toward(stand, &reach, &obstacles);
        }
        // Standing on the tile: do what the target is for.
        self.active = None;
        self.state().tried.insert(key);
        match key.2 {
            Kind::Action => {
                self.face(toward)?;
                self.tap(action())
            }
            Kind::Portal => {
                // A portal may lead to a one-way room: keep the rest of this
                // map for later.
                if self.options.branch_snapshots > 0 && self.untried_remain(&reach) {
                    self.checkpoint(&format!("portal {}:{}", key.0, key.1), 0, None);
                }
                self.step(toward).map(drop)
            }
        }
    }

    /// Whether an event of this map is left to try from where the hero is.
    fn untried_remain(&mut self, reach: &Reach) -> bool {
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let distance = Self::distances(reach, start);
        let tried = self.states.entry(self.map).or_default().tried.clone();
        self.host
            .map
            .events
            .iter()
            .enumerate()
            .any(|(index, event)| {
                self.candidate(index, event, &tried, &distance, start)
                    .is_some()
            })
    }

    /// A fuzz run's detour from the plan: now and then the bot wanders, flips
    /// between directions, holds two at once, runs into the map's edge or
    /// mashes action and cancel together, then plans again from wherever the
    /// hero stands (and from whatever the presses started).
    fn fuzz_detour(&mut self) -> Run {
        if !self.options.fuzz || !self.rng.chance(FUZZ_DETOUR_PERCENT) {
            return Ok(());
        }
        match self.rng.below(5) {
            0 => {
                for _ in 0..=self.rng.below(4) {
                    let direction = self.rng.direction();
                    self.step(direction)?;
                }
            }
            1 => {
                let (first, second) = (self.rng.direction(), self.rng.direction());
                for _ in 0..2 + self.rng.below(6) {
                    self.press(held(first), 1)?;
                    self.press(held(second), 1)?;
                }
            }
            2 => {
                let (first, second) = (self.rng.direction(), self.rng.direction());
                let ticks = 1 + self.rng.below(4);
                self.press(both(held(first), held(second)), ticks)?;
            }
            3 => {
                let direction = self.rng.direction();
                let ticks = 8 + self.rng.below(16);
                self.press(held(direction), ticks)?;
            }
            _ => {
                for _ in 0..2 + self.rng.below(6) {
                    let (first, second) = if self.rng.chance(50) {
                        (action(), cancel())
                    } else {
                        (cancel(), action())
                    };
                    self.press(first, 1)?;
                    self.press(second, 1)?;
                }
            }
        }
        Ok(())
    }

    fn give_up(&mut self, why: &str) {
        if let Some(active) = self.active.take() {
            let key = active.key;
            println!(
                "[tick {}] Map {}: gave up on event {} ({why})",
                self.ticks, self.map, key.0
            );
            self.state().tried.insert(key);
        }
    }

    // -----------------------------------------------------------------------
    // Reachability and planning
    // -----------------------------------------------------------------------

    /// The tiles the hero can walk to, each with the tile before it on a
    /// shortest path (the hero's own maps to itself), and the tiles that
    /// block the way. Solid events block, as do tiles the hero was stopped
    /// at; the map's tiles decide the rest ([`MapCollision::is_fully_passable`]).
    fn reach(&mut self) -> (Reach, HashSet<Tile>) {
        let mut obstacles: HashSet<(i32, i32)> = self
            .host
            .events
            .solid_event_tiles(&self.host.map.events)
            .into_iter()
            .collect();
        obstacles.extend(self.state().blocked.iter().copied());
        let collision = MapCollision::new(&self.host.map, &self.host.tileset);
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let mut parent = HashMap::from([(start, start)]);
        let mut queue = VecDeque::from([start]);
        while let Some(tile) = queue.pop_front() {
            for direction in Direction::CARDINAL {
                let (dx, dy) = direction.to_delta();
                let next = (tile.0.saturating_add(dx), tile.1.saturating_add(dy));
                if !parent.contains_key(&next)
                    && !obstacles.contains(&next)
                    && collision.is_fully_passable(next.0, next.1)
                {
                    parent.insert(next, tile);
                    queue.push_back(next);
                }
            }
        }
        if let Some(visit) = self.visits.iter_mut().find(|v| v.id == self.map) {
            visit.reachable = visit.reachable.max(parent.len());
        }
        (parent, obstacles)
    }

    /// The number of steps from the hero to each tile of `reach`.
    fn distances(reach: &Reach, start: (i32, i32)) -> HashMap<(i32, i32), u32> {
        let mut distance = HashMap::new();
        for &tile in reach.keys() {
            let mut steps = 0_u32;
            let mut at = tile;
            while at != start {
                at = reach[&at];
                steps += 1;
            }
            distance.insert(tile, steps);
        }
        distance
    }

    /// The nearest untried event: confirm-key events first, then exits.
    fn plan(&mut self, reach: &Reach) -> Option<Active> {
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let distance = Self::distances(reach, start);
        let tried = self.states.entry(self.map).or_default().tried.clone();
        let mut best: [Option<(u32, Active)>; 2] = [None, None];
        for (index, event) in self.host.map.events.iter().enumerate() {
            let Some((steps, active)) = self.candidate(index, event, &tried, &distance, start)
            else {
                continue;
            };
            let slot = &mut best[usize::from(active.key.2 == Kind::Portal)];
            if slot
                .as_ref()
                .is_none_or(|(best_steps, _)| steps < *best_steps)
            {
                *slot = Some((steps, active));
            }
        }
        let [action, portal] = best;
        let (_, active) = if self.options.exits_first {
            portal.or(action)
        } else {
            action.or(portal)
        }?;
        println!(
            "[tick {}] Map {}: heading for {} event {} at {:?} (stand on {:?})",
            self.ticks,
            self.map,
            match active.key.2 {
                Kind::Action => "confirm-key",
                Kind::Portal => "touch",
            },
            active.key.0,
            self.event_tile(active.key.0),
            active.stand,
        );
        Some(active)
    }

    /// The target `event` (the map's `index`th) makes for the hero standing
    /// on `start`, with the steps to its stand tile: its page now showing
    /// starts on the confirm key or on touch, has commands, was not tried and
    /// has a tile to stand on within `distance`.
    fn candidate(
        &self,
        index: usize,
        event: &wolf_parsers::map::WolfMapEvent,
        tried: &HashSet<TargetKey>,
        distance: &HashMap<Tile, u32>,
        start: Tile,
    ) -> Option<(u32, Active)> {
        let events = &self.host.events;
        let page_index = events.shown_page_index(event)?;
        let page = event.pages.get(page_index)?;
        let kind = match page.trigger_type {
            TRIGGER_ACTION_KEY => Kind::Action,
            TRIGGER_PLAYER_TOUCH => Kind::Portal,
            _ => return None,
        };
        let key = (event.id, page_index, kind);
        if page.commands.is_empty() || tried.contains(&key) {
            return None;
        }
        let at = events.event_position(index, event);
        // Where the hero may stand, nearest first: beside the event (facing
        // it), or on a walk-through event's own tile.
        let mut stands: Vec<(Tile, Direction)> = Direction::CARDINAL
            .iter()
            .map(|&toward| {
                let (dx, dy) = toward.to_delta();
                ((at.0 - dx, at.1 - dy), toward)
            })
            .collect();
        if kind == Kind::Portal {
            stands.push((at, Direction::Down));
        }
        let (steps, stand, toward) = stands
            .into_iter()
            .filter_map(|(stand, toward)| Some((*distance.get(&stand)?, stand, toward)))
            .min_by_key(|&(steps, ..)| steps)?;
        // Standing on the exit already: only leaving and re-entering would
        // trigger it.
        if kind == Kind::Portal && stand == start && stand == at {
            return None;
        }
        Some((
            steps,
            Active {
                key,
                stand,
                toward,
                started: self.ticks,
                blocks: 0,
            },
        ))
    }

    fn event_tile(&self, id: u32) -> Option<(i32, i32)> {
        let index = self.host.map.events.iter().position(|e| e.id == id)?;
        Some(
            self.host
                .events
                .event_position(index, &self.host.map.events[index]),
        )
    }

    // -----------------------------------------------------------------------
    // Moving
    // -----------------------------------------------------------------------

    /// The first step of the engine's own path search (`<<FIND_PATH_DIR4>>`,
    /// refusing a blocked destination) from `here` to `stand`, over the map's
    /// tiles alone: events do not block it. `None` when there is no way, no
    /// tileset, or nothing to walk.
    fn engine_step(&self, here: (i32, i32), stand: (i32, i32)) -> Option<Direction> {
        let tiles = self.host.events.world.map_info.grid.unit_tiles()?;
        let command = format!(
            "<<FIND_PATH_DIR4/v2/SX={}/SY={}/EX={}/EY={}>>",
            here.0, here.1, stand.0, stand.1
        );
        let answer = run_find_path(&command, Some(&tiles), &[], None, (false, false));
        let digit = u8::try_from(answer.chars().next()?.to_digit(10)?).ok()?;
        Direction::from_numpad(digit)
    }

    /// One tile toward `stand`: the engine's own path search, unless that
    /// walks into an obstacle (it ignores events), then the bot's path.
    fn walk_toward(
        &mut self,
        stand: (i32, i32),
        reach: &Reach,
        obstacles: &HashSet<(i32, i32)>,
    ) -> Run {
        let here = (self.host.player.tile_x, self.host.player.tile_y);
        let engine_step = self.engine_step(here, stand).filter(|direction| {
            let (dx, dy) = direction.to_delta();
            !obstacles.contains(&(here.0 + dx, here.1 + dy))
        });
        let direction = engine_step.or_else(|| {
            // The tile on the way from `here` is the one whose parent is `here`.
            reach.contains_key(&stand).then_some(())?;
            let mut at = stand;
            while reach[&at] != here {
                at = reach[&at];
            }
            Direction::from_delta(at.0 - here.0, at.1 - here.1)
        });
        let Some(direction) = direction else {
            self.give_up("no way there");
            return Ok(());
        };
        if self.step(direction)? {
            return Ok(());
        }
        let (dx, dy) = direction.to_delta();
        let blocked = (here.0 + dx, here.1 + dy);
        self.state().blocked.insert(blocked);
        if let Some(active) = self.active.as_mut() {
            active.blocks += 1;
            if active.blocks >= TARGET_BLOCK_LIMIT {
                self.give_up("blocked");
            }
        }
        Ok(())
    }

    /// Holds `direction` until the hero begins a step or an event starts (a
    /// held key chains steps, so it is released as the step begins), then
    /// lets the step end. `false` when the hero never moved.
    fn step(&mut self, direction: Direction) -> Run<bool> {
        let begun = self.hold_until(direction, |host| {
            host.player.is_moving || host.events.is_busy()
        })?;
        if begun {
            while self.host.player.is_moving {
                self.tick()?;
            }
        }
        Ok(begun)
    }

    /// Turns the hero toward `direction`; a solid event only turns it.
    fn face(&mut self, direction: Direction) -> Run {
        if self.host.player.facing == direction {
            return Ok(());
        }
        self.hold_until(direction, |host| host.player.facing == direction)?;
        self.tick()
    }

    /// Holds `direction` up to [`STEP_TICK_LIMIT`] ticks until `done` holds.
    fn hold_until(
        &mut self,
        direction: Direction,
        done: impl Fn(&EngineHost) -> bool,
    ) -> Run<bool> {
        self.host.input = held(direction);
        let mut reached = false;
        for _ in 0..STEP_TICK_LIMIT {
            if let Err(stop) = self.tick() {
                self.host.input = InputSnapshot::default();
                return Err(stop);
            }
            if done(&self.host) {
                reached = true;
                break;
            }
        }
        self.host.input = InputSnapshot::default();
        Ok(reached)
    }

    /// Holds `input` for `ticks` ticks, then lets go.
    fn press(&mut self, input: InputSnapshot, ticks: u32) -> Run {
        self.host.input = input;
        let mut result = Ok(());
        for _ in 0..ticks {
            result = self.tick();
            if result.is_err() {
                break;
            }
        }
        self.host.input = InputSnapshot::default();
        result
    }

    /// A key press: one tick down, one tick up.
    fn tap(&mut self, input: InputSnapshot) -> Run {
        self.host.input = input;
        let down = self.tick();
        self.host.input = InputSnapshot::default();
        down?;
        self.tick()
    }

    // -----------------------------------------------------------------------
    // Dialogue and choices
    // -----------------------------------------------------------------------

    /// Lets the typewriter finish the open message, then dismisses it.
    fn read_message(&mut self) -> Run {
        // A fuzz run now and then presses before the typewriter is done.
        if self.options.fuzz && self.rng.chance(25) {
            let early = if self.rng.chance(50) {
                action()
            } else {
                cancel()
            };
            self.tap(early)?;
        }
        for _ in 0..TYPE_TICK_LIMIT {
            if self.options.fast_sim {
                // The text is shown at once, up to a `\!` that holds it.
                self.host.events.finish_message_reveal();
                self.check_texts();
            }
            if self
                .host
                .events
                .shown_message()
                .is_none_or(ShownMessage::is_complete)
            {
                break;
            }
            if self.options.fast_sim
                && self
                    .host
                    .events
                    .shown_message()
                    .is_some_and(ShownMessage::awaits_confirm)
            {
                // A `\!` waits for the key: press it, the text goes on.
                return self.tap(action());
            }
            self.tick()?;
        }
        if self.host.events.shown_message().is_some() {
            self.messages += 1;
            self.tap(action())?;
        }
        Ok(())
    }

    /// Picks an option by policy and confirms it.
    fn answer_choice(&mut self) -> Run {
        let Some(prompt) = self.host.events.interpreter.choices() else {
            return Ok(());
        };
        let options = prompt.options.clone();
        let key = options.join("|");
        if self.last_prompt.0 == key {
            self.last_prompt.1 += 1;
        } else {
            self.last_prompt = (key.clone(), 0);
        }
        // The message above the prompt must be all shown before it reads
        // keys.
        if self.options.fast_sim {
            self.host.events.finish_message_reveal();
        }
        self.check_texts();
        let wanted = match self.forced_choice.take() {
            Some((forced_key, option)) if forced_key == key && option < options.len() => option,
            _ => self.choose(&options),
        };
        // The options not taken are branches to come back to.
        if self.options.branch_snapshots > 0 && options.len() > 1 {
            for option in (0..options.len()).filter(|&option| option != wanted) {
                self.checkpoint(&key, option, Some((key.clone(), option)));
            }
        }
        println!(
            "[tick {}] Map {}: choice {:?} -> {:?}",
            self.ticks,
            self.map,
            options,
            options.get(wanted)
        );
        // The cursor wraps; at most one lap reaches any option.
        for _ in 0..=options.len() {
            let Some(prompt) = self.host.events.interpreter.choices() else {
                return Ok(());
            };
            if prompt.cursor == wanted {
                break;
            }
            self.tap(held(Direction::Down))?;
        }
        self.choices_answered += 1;
        self.tap(action())?;
        // The prompt closes a tick or two after the confirm; the same
        // prompt still open then is the answer being taken, not a new one.
        for _ in 0..CHOICE_CLOSE_TICKS {
            if self.host.events.interpreter.choices().is_none() {
                break;
            }
            self.tick()?;
        }
        Ok(())
    }

    /// The option to answer: the prologue prompt by policy, else the first,
    /// moving on after the same prompt keeps coming back (a fuzz run picks
    /// any).
    fn choose(&mut self, options: &[String]) -> usize {
        let lower: Vec<String> = options.iter().map(|o| o.to_lowercase()).collect();
        let skip = |text: &str| text.contains("skip") || text.contains("スキップ");
        let view = |text: &str| text.contains("view") || text.contains("見");
        let by_policy = lower.iter().position(|text| match self.options.prologue {
            Prologue::Skip => skip(text),
            Prologue::View => view(text) && !skip(text),
        });
        if self.options.fuzz && by_policy.is_none() {
            return self
                .rng
                .below(u32::try_from(options.len()).unwrap_or(u32::MAX))
                as usize;
        }
        by_policy.unwrap_or_else(|| {
            let lap = (self.last_prompt.1 / CHOICE_REPEATS_PER_OPTION) as usize;
            lap % options.len().max(1)
        })
    }

    // -----------------------------------------------------------------------
    // Ticks, invariants and bookkeeping
    // -----------------------------------------------------------------------

    /// One simulation tick, then the invariants and the map bookkeeping.
    fn tick(&mut self) -> Run {
        if self.failure.is_some() {
            return Err(Stop::Failure);
        }
        if self.ticks >= self.options.max_ticks {
            return Err(Stop::OutOfTicks);
        }
        self.host.step();
        self.ticks += 1;
        let counted = verify_support::anomaly_map(&self.host.take_anomalies());
        verify_support::merge_anomaly_maps(&mut self.anomalies, &counted);

        let busy = self.host.events.is_busy();
        if busy && !self.was_busy {
            self.visit_mut().events += 1;
        }
        self.was_busy = busy;
        if !busy {
            self.consecutive_key_waits = 0;
        }
        let still = !busy && !self.host.player.is_moving;
        self.idle_streak = if still { self.idle_streak + 1 } else { 0 };

        if self.host.events.map_id != self.map {
            self.changed_map();
        }
        self.check_texts();
        self.check_invariants(busy);
        if self.failure.is_some() {
            return Err(Stop::Failure);
        }
        // The last map is in: a capture waits for the scene to settle, but
        // not through a cutscene.
        match self.goal_tick {
            Some(entered)
                if self.options.save_renders.is_none()
                    || self.ticks - entered >= GOAL_GRACE_TICKS =>
            {
                self.arrived_now();
                Err(Stop::Complete)
            }
            _ => Ok(()),
        }
    }

    /// Captures the current map's frame if that has not been done.
    fn arrived_now(&mut self) {
        let Some(index) = self.visits.iter().position(|v| v.id == self.map) else {
            return;
        };
        if !self.visits[index].rendered {
            self.visits[index].rendered = true;
            if let Some(dir) = self.options.save_renders.clone() {
                self.capture(&dir, index);
            }
        }
        drop(self.reach());
    }

    fn visit_mut(&mut self) -> &mut MapVisit {
        let index = self
            .visits
            .iter()
            .position(|v| v.id == self.map)
            .expect("the current map was visited");
        &mut self.visits[index]
    }

    fn state(&mut self) -> &mut MapState {
        self.states.entry(self.map).or_default()
    }

    fn visit(&mut self, id: u32) {
        if self.visits.iter().all(|v| v.id != id) {
            self.visits.push(MapVisit {
                id,
                name: AssetLoader::map_file_name(&*self.files, id)
                    .unwrap_or_else(|| self.host.map.name.as_str().to_owned()),
                first_tick: self.ticks,
                reachable: 0,
                events: 0,
                rendered: false,
            });
            if let Some((index, Some(tilesets))) = &self.images
                && verify_support::missing_base_image(
                    index,
                    tilesets,
                    self.host.map.tileset_id as usize,
                )
                .is_some()
            {
                self.skipped_maps.push(id);
            }
        }
    }

    fn changed_map(&mut self) {
        let from = self.map;
        let to = self.host.events.map_id;
        let at = (self.host.player.tile_x, self.host.player.tile_y);
        self.map = to;
        self.visit(to);
        self.transitions.push(Transition {
            tick: self.ticks,
            from,
            to,
            at,
        });
        let name = self.visit_mut().name.clone();
        println!(
            "[tick {}] Map {from} -> Map {to} ({name}) at ({}, {})",
            self.ticks, at.0, at.1
        );
        self.active = None;
        self.idle_streak = 0;
        self.consecutive_key_waits = 0;
        if self.visits.len() >= self.options.max_maps {
            self.goal_tick = Some(self.ticks);
        }
    }

    /// Checks for hangs, then for the faults the host recorded since the last
    /// tick. A hang ends the run; any other fault does too, unless the run is
    /// fuzzing, which keeps going to find more.
    fn check_invariants(&mut self, busy: bool) {
        let routes = self.running_routes();
        self.route_streak = if busy && !routes.is_empty() {
            self.route_streak + 1
        } else {
            0
        };
        let mut hung = false;
        if self.route_streak >= ROUTE_TICK_LIMIT {
            hung = true;
            self.host.record_fault(
                FaultCategory::Hang,
                format!("route wait hung for {ROUTE_TICK_LIMIT} ticks (routes {routes:?})"),
            );
        }
        self.busy_streak = if busy { self.busy_streak + 1 } else { 0 };
        if self.busy_streak >= EVENT_TICK_LIMIT {
            hung = true;
            self.host.record_fault(
                FaultCategory::Hang,
                format!("event never ended in {EVENT_TICK_LIMIT} ticks"),
            );
        }

        // A warning (a sheet the shipped game never had) is listed in the
        // report and ends nothing.
        let new = &self.host.faults()[self.seen.faults..];
        let described: Vec<String> = new
            .iter()
            .filter(|fault| !fault.category.is_warning())
            .map(|fault| format!("{}: {}", fault.category, fault.message))
            .collect();
        self.seen.faults = self.host.faults().len();
        if described.is_empty() {
            return;
        }
        if self.options.fuzz && !hung {
            for fault in &described {
                println!(
                    "[tick {}] Map {} at ({}, {}): fault {fault}",
                    self.ticks, self.map, self.host.player.tile_x, self.host.player.tile_y
                );
            }
            return;
        }
        self.failure = Some(format!(
            "tick {}, Map {} at ({}, {}): {}",
            self.ticks,
            self.map,
            self.host.player.tile_x,
            self.host.player.tile_y,
            described.join("; ")
        ));
    }

    /// Looks at the texts on screen that were not looked at yet: the message,
    /// the choices and (every [`PICTURE_TEXT_PERIOD`] ticks) the text
    /// pictures. A text code that was not expanded is a [`FaultCategory::ScriptError`];
    /// a character no loaded font covers is a warning (the host's fonts, not
    /// the game, decide it).
    fn check_texts(&mut self) {
        let mut fresh: Vec<(String, String)> = Vec::new();
        let events = &self.host.events;
        let unseen = |seen: &HashSet<String>, text: &str| !text.is_empty() && !seen.contains(text);
        if let Some(message) = events.shown_message()
            && unseen(&self.checked_texts, &message.text)
        {
            fresh.push(("message".to_owned(), message.text.clone()));
        }
        if let Some(prompt) = events.interpreter.choices() {
            for option in &prompt.options {
                if unseen(&self.checked_texts, option) {
                    fresh.push(("choice".to_owned(), option.clone()));
                }
            }
        }
        if self.ticks.is_multiple_of(PICTURE_TEXT_PERIOD) {
            let shown_texts =
                events
                    .world
                    .pictures
                    .iter()
                    .filter_map(|(id, picture)| match &picture.source {
                        PictureSource::Text(text) if picture.look.opacity > 0 => {
                            Some((id, text.plain()))
                        }
                        _ => None,
                    });
            for (id, plain) in shown_texts {
                if unseen(&self.checked_texts, &plain) {
                    fresh.push((format!("text picture {id}"), plain));
                }
            }
        }
        for (what, plain) in fresh {
            if !self.checked_texts.insert(plain.clone()) {
                continue;
            }
            self.texts_checked += 1;
            if let Some(code) = RAW_ESCAPE_PREFIXES
                .iter()
                .find(|code| plain.contains(*code))
            {
                self.host.record_fault(
                    FaultCategory::ScriptError,
                    format!("{what} {plain:?} shows the text code {code} unexpanded"),
                );
            }
            let fonts = self.host.fonts.borrow();
            if !fonts.loaded_slots().is_empty() {
                let uncovered = fonts.uncovered_chars(&plain);
                if !uncovered.is_empty() {
                    let warning = format!(
                        "Map {}: {what} {plain:?} has no glyph for {uncovered:?}",
                        self.map
                    );
                    println!("[tick {}] warning: {warning}", self.ticks);
                    self.glyph_warnings.push(warning);
                }
            }
        }
    }

    /// Whether the run found anything wrong: a failed invariant, or a fault a
    /// fuzz run went on past.
    fn failed(&self) -> bool {
        self.failure.is_some() || self.host.faults().iter().any(|f| !f.category.is_warning())
    }

    /// The faults recorded, each once (same category and message), in the
    /// order first met, with how often it came; the warnings
    /// ([`FaultCategory::is_warning`]) are [`Self::unique_warnings`].
    fn unique_faults(&self) -> Vec<(&EngineFault, usize)> {
        self.unique_of(false)
    }

    /// The warnings recorded, each once.
    fn unique_warnings(&self) -> Vec<(&EngineFault, usize)> {
        self.unique_of(true)
    }

    fn unique_of(&self, warnings: bool) -> Vec<(&EngineFault, usize)> {
        let mut unique: Vec<(&EngineFault, usize)> = Vec::new();
        for fault in self
            .host
            .faults()
            .iter()
            .filter(|fault| fault.category.is_warning() == warnings)
        {
            match unique
                .iter_mut()
                .find(|(seen, _)| seen.category == fault.category && seen.message == fault.message)
            {
                Some((_, count)) => *count += 1,
                None => unique.push((fault, 1)),
            }
        }
        unique
    }

    /// The map events with a forced route running (the hero counts as 0).
    fn running_routes(&self) -> Vec<u32> {
        let events = &self.host.events;
        let hero = events.hero.has_forced_route().then_some(0);
        let actors = events
            .actors
            .iter()
            .filter(|actor| actor.has_forced_route())
            .filter_map(|actor| actor.event_id);
        hero.into_iter().chain(actors).collect()
    }

    // -----------------------------------------------------------------------
    // Output
    // -----------------------------------------------------------------------

    fn capture(&mut self, dir: &Path, index: usize) {
        self.host.render();
        let visit = &self.visits[index];
        let name = format!("map{:03}_{}.png", visit.id, sanitize(&visit.name));
        let path = dir.join(name);
        match save_png(&path, self.host.presentation()) {
            Ok(()) => println!("[tick {}] saved {}", self.ticks, path.display()),
            Err(why) => eprintln!("could not save the render: {why}"),
        }
    }

    /// The run as [`ExploreReport`].
    fn report(&self, stop: &Stop, elapsed: Duration) -> ExploreReport {
        let seconds = elapsed.as_secs_f64().max(1e-9);
        ExploreReport {
            target_name: self.title.clone(),
            data_dir: self.options.data_dir.display().to_string(),
            stop: format!("{stop:?}"),
            ticks: self.ticks,
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            fps: self.ticks as f64 / seconds,
            fast_sim: self.options.fast_sim,
            branch_snapshots: self.options.branch_snapshots,
            backtracks: self.backtracks,
            maps_visited: self.visits.len(),
            maps_skipped: self.skipped_maps.len(),
            maps: self
                .visits
                .iter()
                .map(|visit| MapReport {
                    id: visit.id,
                    name: visit.name.clone(),
                    reachable_tiles: visit.reachable,
                    events: visit.events,
                    first_tick: visit.first_tick,
                })
                .collect(),
            transitions: self.transitions.len(),
            messages_read: self.messages,
            choices_answered: self.choices_answered,
            texts_checked: self.texts_checked,
            skipped_opcodes: self.host.skipped.len(),
            anomalies: self.anomalies.clone(),
            missing_assets: self.host.missing_pictures().len()
                + self.host.missing_images().len()
                + self.host.missing_sprites().len(),
            glyph_warnings: self.glyph_warnings.clone(),
            faults: self.unique_faults().iter().map(|(_, count)| count).sum(),
            unique_faults: self.unique_faults().len(),
            warnings: self.unique_warnings().len(),
            fault_list: self
                .unique_faults()
                .into_iter()
                .map(|(fault, count)| FaultReport {
                    category: fault.category.to_string(),
                    map_id: fault.map_id,
                    tile: fault.tile,
                    tick: fault.tick,
                    count,
                    message: fault.message.clone(),
                })
                .collect(),
            failure: self.failure.clone(),
            native_save_ok: self.native_save_ok,
            native_save_skip: self.native_save_skip.clone(),
            status: if self.failed() { "FAIL" } else { "PASS" }.to_owned(),
        }
    }

    fn print(&self, stop: &Stop, elapsed: Duration) {
        let seconds = elapsed.as_secs_f64().max(1e-9);
        let label = self.options.target.as_deref().unwrap_or("custom");
        println!("\n=== Autonomous Exploration Summary ===");
        println!(
            "[TARGET] {} [{label}] ({})",
            self.title,
            self.options.data_dir.display()
        );
        if !self.skipped_maps.is_empty() {
            println!(
                "maps skipped: {} (missing tileset image)",
                self.skipped_maps.len()
            );
        }
        println!(
            "[TICKS] {} simulation ticks in {:.1}s ({:.0} FPS)",
            self.ticks,
            seconds,
            self.ticks as f64 / seconds
        );
        println!("[MAPS VISITED] {} distinct maps:", self.visits.len());
        for visit in &self.visits {
            println!(
                "  * Map {} ({}) -> {} reachable tiles, {} events triggered (first at tick {})",
                visit.id, visit.name, visit.reachable, visit.events, visit.first_tick
            );
        }
        println!("[TRANSITIONS]");
        if self.transitions.is_empty() {
            println!("  * none");
        }
        for t in &self.transitions {
            println!(
                "  * Map {} -> Map {} at ({}, {}) (tick {})",
                t.from, t.to, t.at.0, t.at.1, t.tick
            );
        }
        println!(
            "[DIALOGUE] {} message(s) read, {} choice(s) answered, {} text(s) checked",
            self.messages, self.choices_answered, self.texts_checked
        );
        if self.options.fast_sim || self.options.branch_snapshots > 0 {
            println!(
                "[MODES] fast-sim {}, branch snapshots {} ({} backtrack(s), {} left)",
                self.options.fast_sim,
                self.options.branch_snapshots,
                self.backtracks,
                self.snapshots.len()
            );
        }
        match &self.native_save_skip {
            None => println!("[NATIVE SAVE] written as a Game.exe save and loaded back"),
            Some(why) => println!("[NATIVE SAVE] fell back to the engine snapshot: {why}"),
        }
        if !self.glyph_warnings.is_empty() {
            println!(
                "[WARNINGS] {} text(s) with characters no loaded font covers (see above)",
                self.glyph_warnings.len()
            );
        }
        if self.options.fuzz {
            println!("[FUZZ] seed {}", self.options.seed);
        }
        println!("[INVARIANTS]");
        println!("  * Skipped opcodes: {}", self.host.skipped.len());
        if !self.anomalies.is_empty() {
            println!(
                "  * Behavior anomalies: {}",
                verify_support::format_anomalies(&self.anomalies)
            );
        }
        println!(
            "  * Missing assets: {}",
            self.host.missing_pictures().len()
                + self.host.missing_images().len()
                + self.host.missing_sprites().len()
        );
        println!(
            "  * Route wait hangs: {}",
            usize::from(self.route_streak >= ROUTE_TICK_LIMIT)
        );
        let warnings = self.unique_warnings();
        if !warnings.is_empty() {
            println!("[WARNINGS] {} unique:", warnings.len());
            for (fault, count) in &warnings {
                println!(
                    "  * [{}] Map {}, tick {}{}: {}",
                    fault.category,
                    fault.map_id,
                    fault.tick,
                    if *count > 1 {
                        format!(" (x{count})")
                    } else {
                        String::new()
                    },
                    fault.message
                );
            }
        }
        let unique = self.unique_faults();
        if !unique.is_empty() {
            println!(
                "[ERRORS] {} fault(s), {} unique:",
                unique.iter().map(|(_, count)| count).sum::<usize>(),
                unique.len()
            );
            for (fault, count) in &unique {
                println!(
                    "  * [{}] Map {} at ({}, {}), tick {}{}: {}",
                    fault.category,
                    fault.map_id,
                    fault.tile.0,
                    fault.tile.1,
                    fault.tick,
                    if *count > 1 {
                        format!(" (x{count})")
                    } else {
                        String::new()
                    },
                    fault.message
                );
            }
            if let Some(path) = &self.options.log_errors {
                println!("  * logged to {}", path.display());
            }
        }
        match (&self.failure, stop) {
            (Some(why), _) => println!("[STATUS] FAILURE - {why}"),
            (None, _) if !unique.is_empty() => println!(
                "[STATUS] FAILURE - {} unique fault(s) found while fuzzing",
                unique.len()
            ),
            (None, Stop::Complete) => {
                println!("[STATUS] SUCCESS - All quality gates passed!");
            }
            (None, Stop::OutOfTicks) => println!(
                "[STATUS] SUCCESS - tick budget spent with {} of {} maps discovered; all quality gates passed",
                self.visits.len(),
                self.options.max_maps
            ),
            (None, _) => println!(
                "[STATUS] SUCCESS - nothing reachable left to try with {} of {} maps discovered; all quality gates passed",
                self.visits.len(),
                self.options.max_maps
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Input and images
// ---------------------------------------------------------------------------

/// The presses that answer the `wait`th key wait (from 1) of an event: the
/// directions to tap before the confirm, or a cancel instead. The cycle is
/// [`KEY_WAIT_CYCLE`] long.
fn key_wait_presses(wait: u32) -> (&'static [Direction], bool) {
    match wait {
        3 => (&[Direction::Down], false),
        4 => (&[Direction::Right], false),
        5 => (&[Direction::Down, Direction::Down], false),
        KEY_WAIT_CYCLE => (&[], true),
        _ => (&[], false),
    }
}

fn action() -> InputSnapshot {
    InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    }
}

fn cancel() -> InputSnapshot {
    InputSnapshot {
        cancel: true,
        ..InputSnapshot::default()
    }
}

/// `a` and `b` pressed together.
fn both(a: InputSnapshot, b: InputSnapshot) -> InputSnapshot {
    InputSnapshot {
        up: a.up || b.up,
        down: a.down || b.down,
        left: a.left || b.left,
        right: a.right || b.right,
        ..InputSnapshot::default()
    }
}

fn held(direction: Direction) -> InputSnapshot {
    let mut input = InputSnapshot::default();
    match direction {
        Direction::Up => input.up = true,
        Direction::Down => input.down = true,
        Direction::Left => input.left = true,
        _ => input.right = true,
    }
    input
}

/// A file-name-safe form of a map name.
fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect()
}

fn save_png(path: &Path, frame: &FrameBuffer) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba_bytes())
        .ok_or("a frame holds width x height pixels")?
        .save(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        parse_options(&args)
    }

    #[test]
    fn the_new_flags_default_to_off() {
        let options = parse(&["--data-dir", "x"]).unwrap();
        assert!(!options.fast_sim);
        assert_eq!(options.branch_snapshots, 0);
        assert_eq!(options.json, None);
    }

    #[test]
    fn branch_snapshots_take_an_optional_count() {
        let count = |args: &[&str]| parse(args).unwrap().branch_snapshots;
        assert_eq!(
            count(&["--data-dir", "x", "--branch-snapshots"]),
            DEFAULT_BRANCH_SNAPSHOTS
        );
        // A following flag is not the count.
        assert_eq!(
            count(&["--data-dir", "x", "--branch-snapshots", "--fast-sim"]),
            DEFAULT_BRANCH_SNAPSHOTS
        );
        assert_eq!(count(&["--data-dir", "x", "--branch-snapshots", "8"]), 8);
        assert!(parse(&["--data-dir", "x", "--branch-snapshots", "many"]).is_err());
        let options = parse(&["--data-dir", "x", "--fast-sim", "--json", "out.json"]).unwrap();
        assert!(options.fast_sim);
        assert_eq!(options.json, Some(PathBuf::from("out.json")));
        assert!(parse(&["--data-dir", "x", "--json"]).is_err());
    }

    #[test]
    fn lenient_is_off_unless_asked() {
        assert!(!parse(&["--data-dir", "x"]).unwrap().lenient);
        assert!(parse(&["--data-dir", "x", "--lenient"]).unwrap().lenient);
    }

    #[test]
    fn a_custom_menu_is_confirmed_moved_through_and_backed_out_of() {
        let plan: Vec<(Vec<Direction>, bool)> = (1..=KEY_WAIT_CYCLE)
            .map(|wait| {
                let (moves, cancels) = key_wait_presses(wait);
                (moves.to_vec(), cancels)
            })
            .collect();
        assert_eq!(
            plan,
            [
                (vec![], false),
                (vec![], false),
                (vec![Direction::Down], false),
                (vec![Direction::Right], false),
                (vec![Direction::Down, Direction::Down], false),
                (vec![], true),
            ]
        );
    }

    #[test]
    fn raw_text_codes_are_found_by_their_prefix() {
        let leaks = |text: &str| RAW_ESCAPE_PREFIXES.iter().any(|code| text.contains(code));
        for text in ["HP \\cself[3]", "\\udb[0:1:2]", "\\v[10]", "\\sys[4]"] {
            assert!(leaks(text), "{text}");
        }
        assert!(!leaks("HP 120/150"));
        assert!(!leaks("\\c[2]red\\c[0]"));
    }
}
