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

mod bot;
mod checks;
mod report;
mod talk;
#[cfg(test)]
mod tests;

use crate::bot::Bot;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use wolf_core::{Direction, EventRunner, Player};
use wolf_tools::game_data;
use wolf_tools::verify_support::write_json;

pub(crate) const TARGETS_DIR: &str = ".targets";

/// Target aliases and the reference-games folder each names.
pub(crate) const TARGETS: [(&str, &str); 10] = [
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
pub(crate) const DEFAULT_ERROR_LOG: &str = "easywolf_errors.log";

/// The fuzzer's seed unless `--seed` gives one.
pub(crate) const DEFAULT_SEED: u64 = 0x5EED_E450_F00D;

/// Percent of the planning steps a fuzz run spends on a random detour.
pub(crate) const FUZZ_DETOUR_PERCENT: u32 = 20;

/// The slot the native-save probe writes and loads back.
pub(crate) const PROBE_SLOT: i32 = 1;

/// Ticks stepped after the probe's load, to see it does not fault.
pub(crate) const PROBE_LOAD_TICKS: u32 = 3;

/// Most ticks the probe waits for a hold to clear before its save command runs.
pub(crate) const PROBE_SAVE_MAX_TICKS: u32 = 120;

pub(crate) const DEFAULT_MAX_TICKS: u64 = 3000;

pub(crate) const DEFAULT_MAX_MAPS: usize = 5;

/// Consecutive idle ticks on arrival before the bot plans: lets the transfer
/// fade finish and any autorun event start.
pub(crate) const SETTLE_TICKS: u32 = 30;

/// [`SETTLE_TICKS`] under `--fast-sim`.
pub(crate) const FAST_SETTLE_TICKS: u32 = 6;

/// Checkpoints `--branch-snapshots` keeps without a number.
pub(crate) const DEFAULT_BRANCH_SNAPSHOTS: usize = 16;

/// Text codes that must be gone from anything the player can read.
pub(crate) const RAW_ESCAPE_PREFIXES: [&str; 8] = [
    "\\cself[", "\\cdb[", "\\udb[", "\\sdb[", "\\v[", "\\s[", "\\sys[", "\\self[",
];

/// Ticks between two looks at the text pictures (a message or a choice is
/// looked at on every tick).
pub(crate) const PICTURE_TEXT_PERIOD: u64 = 8;

/// Consecutive ticks a forced route may run under a busy event (Command 202
/// waits for it) before the wait counts as hung.
pub(crate) const ROUTE_TICK_LIMIT: u32 = 600;

/// Consecutive ticks an event may run before it counts as hung.
pub(crate) const EVENT_TICK_LIMIT: u32 = 6000;

/// Ticks a single tile step may take before the hero counts as blocked.
pub(crate) const STEP_TICK_LIMIT: u32 = 60;

/// Ticks the bot spends on one target before giving it up.
pub(crate) const TARGET_TICK_LIMIT: u64 = 900;

/// Blocked steps toward one target before giving it up.
pub(crate) const TARGET_BLOCK_LIMIT: u32 = 3;

/// Ticks a capture of the last map may wait for the scene to settle.
pub(crate) const GOAL_GRACE_TICKS: u64 = 120;

/// Ticks a confirmed choice prompt may take to close.
pub(crate) const CHOICE_CLOSE_TICKS: u32 = 10;

/// Ticks the typewriter may take to show a message.
pub(crate) const TYPE_TICK_LIMIT: u32 = 1000;

/// The same prompt answered this many times in a row moves on to the next
/// option, so a "try again?" loop cannot hold the bot.
pub(crate) const CHOICE_REPEATS_PER_OPTION: u32 = 2;

/// Key waits an event may make within one event before the menu cycle
/// ([`Bot::answer_key_wait`]) starts over: confirm twice, down, right,
/// down-down (each followed by confirm), then cancel to back out of a looping
/// menu (a save point, a shop).
pub(crate) const KEY_WAIT_CYCLE: u32 = 6;

pub(crate) type Run<T = ()> = Result<T, Stop>;

pub(crate) type Tile = (i32, i32);

/// The tiles the hero can walk to, each with the tile before it on a
/// shortest path (the hero's own maps to itself).
pub(crate) type Reach = HashMap<Tile, Tile>;

/// Why the exploration ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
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
pub(crate) enum Prologue {
    Skip,
    View,
}

pub(crate) struct Options {
    /// The alias, when the target was chosen by name.
    pub(crate) target: Option<String>,
    pub(crate) data_dir: PathBuf,
    pub(crate) max_ticks: u64,
    pub(crate) max_maps: usize,
    pub(crate) prologue: Prologue,
    pub(crate) save_renders: Option<PathBuf>,
    /// Head for the exits (touch events) before the events that start on
    /// the confirm key.
    pub(crate) exits_first: bool,
    /// Where the engine appends its faults; `--log-errors`.
    pub(crate) log_errors: Option<PathBuf>,
    /// Random walk, answers and presses instead of the deterministic plan.
    pub(crate) fuzz: bool,
    pub(crate) seed: u64,
    /// Show messages at once and settle quickly; `--fast-sim`.
    pub(crate) fast_sim: bool,
    /// Most checkpoints kept; `--branch-snapshots`, 0 without it.
    pub(crate) branch_snapshots: usize,
    /// Where the JSON report goes; `--json`.
    pub(crate) json: Option<PathBuf>,
    /// Run a game whose tileset image is missing; `--lenient`.
    pub(crate) lenient: bool,
}

pub(crate) fn usage() -> String {
    "usage: explore_game [--target sample|v200|v3|v3733|v3735|v300_utf8|v2|v224|v224z] [--data-dir DIR] \
     [--max-ticks N] [--max-maps N] [--prologue skip|view] [--save-renders [DIR]] [--exits-first] \
     [--log-errors [FILE]] [--fuzz] [--seed N] [--fast-sim] [--branch-snapshots [MAX]] [--json FILE] [--lenient]"
        .to_owned()
}

pub(crate) fn target_dir(alias: &str) -> Result<PathBuf, String> {
    TARGETS
        .iter()
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| Path::new(TARGETS_DIR).join(folder))
        .ok_or_else(|| format!("unknown target '{alias}'\n{}", usage()))
}

/// `--flag [value]`: the value of `--save-renders` is optional, a following
/// flag is not one. Every other flag needs its value.
pub(crate) fn parse_options(args: &[String]) -> Result<Options, String> {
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
pub(crate) struct MapVisit {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) first_tick: u64,
    /// Tiles the hero could reach, the most any plan on this map found.
    pub(crate) reachable: usize,
    /// Events that started while the bot was on this map.
    pub(crate) events: usize,
    pub(crate) rendered: bool,
}

pub(crate) struct Transition {
    pub(crate) tick: u64,
    pub(crate) from: u32,
    pub(crate) to: u32,
    /// Where the hero arrived.
    pub(crate) at: (i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// Started on the confirm key: pressed from a neighbouring tile.
    Action,
    /// Started on player touch: walked into.
    Portal,
}

/// An event page worth trying; each is tried once per map.
pub(crate) type TargetKey = (u32, usize, Kind);

/// What the bot learned about a map, kept for when it returns.
#[derive(Default, Clone)]
pub(crate) struct MapState {
    pub(crate) tried: HashSet<TargetKey>,
    /// Tiles the hero failed to enter although the tiles said they were open.
    pub(crate) blocked: HashSet<(i32, i32)>,
}

/// A checkpoint of the run, taken where the bot had a branch it did not take:
/// a choice option, or the rest of a map before a portal. The bot returns to
/// it when nothing reachable is left ([`Bot::backtrack`]).
#[derive(Clone)]
pub(crate) struct BranchSnapshot {
    pub(crate) map_id: u32,
    pub(crate) player: Player,
    pub(crate) events: EventRunner,
    pub(crate) states: HashMap<u32, MapState>,
    /// The option to answer when the open prompt `key` comes up again.
    pub(crate) forced_choice: Option<(String, usize)>,
}

/// The target being walked to.
pub(crate) struct Active {
    pub(crate) key: TargetKey,
    /// The tile to stand on.
    pub(crate) stand: (i32, i32),
    /// The way from `stand` to the event.
    pub(crate) toward: Direction,
    pub(crate) started: u64,
    pub(crate) blocks: u32,
}

#[derive(Default)]
pub(crate) struct Seen {
    /// Faults of the host already checked.
    pub(crate) faults: usize,
}

/// The fuzzer's random numbers (SplitMix64): the same seed makes the same run.
pub(crate) struct Rng(u64);

/// The run's machine-readable summary (`--json`).
#[derive(serde::Serialize)]
pub(crate) struct ExploreReport {
    pub(crate) target_name: String,
    pub(crate) data_dir: String,
    /// `Complete`, `OutOfTicks`, `Exhausted` or `Failure`.
    pub(crate) stop: String,
    pub(crate) ticks: u64,
    pub(crate) duration_ms: u64,
    pub(crate) fps: f64,
    pub(crate) fast_sim: bool,
    pub(crate) branch_snapshots: usize,
    pub(crate) backtracks: usize,
    pub(crate) maps_visited: usize,
    /// Maps entered whose tileset image is missing (`--lenient`); drawn with a blank sheet.
    pub(crate) maps_skipped: usize,
    pub(crate) maps: Vec<MapReport>,
    pub(crate) transitions: usize,
    pub(crate) messages_read: usize,
    pub(crate) choices_answered: usize,
    pub(crate) texts_checked: usize,
    pub(crate) skipped_opcodes: usize,
    /// Behavior anomalies the events counted, by kind.
    pub(crate) anomalies: std::collections::BTreeMap<String, u64>,
    pub(crate) missing_assets: usize,
    pub(crate) glyph_warnings: Vec<String>,
    /// Faults recorded, counting repeats.
    pub(crate) faults: usize,
    pub(crate) unique_faults: usize,
    /// Warnings (a character sheet the shipped game lacks), each once; they
    /// fail nothing.
    pub(crate) warnings: usize,
    pub(crate) fault_list: Vec<FaultReport>,
    pub(crate) failure: Option<String>,
    /// The end-of-run native save (an in-memory slot) was written as a Game.exe save and loaded
    /// back; false when it fell back to the engine's own snapshot or was not tried.
    pub(crate) native_save_ok: bool,
    /// Why the probe did not write a native save (`None` when it did).
    pub(crate) native_save_skip: Option<String>,
    /// `PASS` or `FAIL`.
    pub(crate) status: String,
}

#[derive(serde::Serialize)]
pub(crate) struct MapReport {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) reachable_tiles: usize,
    pub(crate) events: usize,
    pub(crate) first_tick: u64,
}

#[derive(serde::Serialize)]
pub(crate) struct FaultReport {
    pub(crate) category: String,
    pub(crate) map_id: u32,
    pub(crate) tile: (i32, i32),
    pub(crate) tick: u64,
    pub(crate) count: usize,
    pub(crate) message: String,
}

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound` (0 when `bound` is 0).
    pub(crate) fn below(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        u32::try_from(self.next() % u64::from(bound)).unwrap_or(0)
    }

    pub(crate) fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    pub(crate) fn direction(&mut self) -> Direction {
        Direction::CARDINAL[self.below(4) as usize]
    }
}
