//! Isolated map sweeper: puts the hero on every map of a game, each on a
//! fresh engine, and runs it for a second of game time. The story walls that
//! stop a walking bot (`explore_game`) do not matter here: each room is
//! entered directly, so a room's autorun events, parallel events, tile layers,
//! autotiles and panorama all run, whatever the game's progress.
//!
//! ```text
//! cargo run -p wolf-tools --bin sweep_maps -- [--target sample|v200|v3|v3735|v300_utf8|v224|...]
//!     [--data-dir DIR] [--max-maps N] [--ticks N] [--continue-on-error] [--json FILE] [--lenient]
//!     [--jobs N] [--all-pages]
//! ```
//!
//! The maps are those of `MapTree.dat` and of the system database's map
//! settings (shipped games often strip the tree to its root). Per map the
//! sweep checks that nothing panics (loading, stepping, drawing), that the
//! tileset, its images and the panorama are in the game, that the event
//! commands that ran stay under an operation budget (no runaway autorun loop),
//! that no transfer is skipped, and that the engine records no fault. It stops
//! at the first map that fails unless `--continue-on-error`; the exit code is
//! 1 when a map failed.
//!
//! `--jobs N` sweeps N maps at a time (default: the machine's cores). Each
//! worker thread opens the game for itself, and the results are listed in map
//! order whatever the threads did, so the output and the `--json` report are
//! the same from run to run.
//!
//! `--all-pages` also runs each map with its gated event pages switched on:
//! the start conditions (a variable compared to a value) of the pages after
//! the first are met by setting the variables they test, in up to
//! [`MAX_PAGE_OVERRIDES`] states per map of [`PAGE_OVERRIDE_TICKS`] ticks each, so the
//! boss phases and post-quest scenes that a fresh game never shows are run
//! too.

use std::collections::{BTreeMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use wolf_core::variables::Comparison;
use wolf_core::{EventScope, MapCollision, RecordingAudio};
use wolf_host::assets::{load_databases, load_start_position};
use wolf_host::engine::{FaultCategory, TransferError};
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_parsers::{WolfMap, WolfTileSetData};

use wolf_tools::game_data;
use wolf_tools::verify_support::{
    Args, FileIndex, anomaly_map, format_anomalies, install_panic_capture, list_maps,
    map_chip_paths, merge_anomaly_maps, missing_base_image, resolve_target, take_panic, write_json,
};

const USAGE: &str = "usage: sweep_maps [--target sample|v200|v3|v3735|v300_utf8|v224|...] \
                     [--data-dir DIR] [--max-maps N] [--ticks N] [--continue-on-error] [--json FILE] \
                     [--jobs N] [--all-pages] [--lenient]";

/// Ticks a map runs unless `--ticks` says otherwise: one second of game time.
const DEFAULT_TICKS: u32 = 60;
/// Event commands the running events may execute on one map. The interpreter
/// stops a turn at 100,000 commands, so a loop that never waits reaches this
/// in 50 ticks.
const OPERATION_LIMIT: u64 = 5_000_000;
/// Variable states `--all-pages` runs a map in, at most.
const MAX_PAGE_OVERRIDES: usize = 4;
/// Ticks each of those runs lasts.
const PAGE_OVERRIDE_TICKS: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum IssueKind {
    /// Loading, stepping or drawing the map panicked.
    Panic,
    /// A tileset, tileset image, autotile image or panorama is not in the game.
    MissingAsset,
    /// More event commands than [`OPERATION_LIMIT`] ran.
    OperationGuard,
    /// A transfer was skipped, or the map could not be entered.
    TransferAnomaly,
    /// The engine recorded another fault (a missing picture or sheet, a
    /// skipped opcode).
    EngineFault,
}

#[derive(Debug, Clone, serde::Serialize)]
struct Issue {
    kind: IssueKind,
    message: String,
}

#[derive(Debug, Default, serde::Serialize)]
struct MapResult {
    map_id: u32,
    file: String,
    /// Where the hero was put; `None` when the map could not be entered.
    spawn: Option<(i32, i32)>,
    ticks_run: u32,
    /// Event commands executed by the main event runner.
    operations: u64,
    /// The map the hero stood on at the end (another when an event moved it).
    final_map: u32,
    duration_ms: u64,
    issues: Vec<Issue>,
    /// What is worth knowing and fails nothing.
    notes: Vec<String>,
    /// Variable states `--all-pages` ran the map in.
    page_overrides: usize,
    /// Event commands those runs executed.
    override_operations: u64,
    /// Behavior anomalies the events counted, by kind (default state and page overrides).
    anomalies: BTreeMap<String, u64>,
    /// Why the map was not run (`--lenient`: its tileset image is missing); it fails nothing.
    skipped: Option<String>,
}

#[derive(Debug, Default, serde::Serialize)]
struct SweepReport {
    target_name: String,
    ticks_per_map: u32,
    maps_swept: usize,
    maps_failed: usize,
    /// Maps `--lenient` left out for want of a tileset image; they are not in `maps_swept`.
    maps_skipped: usize,
    jobs: usize,
    all_pages: bool,
    total_operations: u64,
    duration_ms: u64,
    /// Behavior anomalies over every map, by kind.
    anomalies: BTreeMap<String, u64>,
    results: Vec<MapResult>,
}

struct Options {
    max_maps: usize,
    ticks: u32,
    continue_on_error: bool,
    jobs: usize,
    all_pages: bool,
    /// Skip the maps whose tileset image is missing instead of refusing the game.
    lenient: bool,
}

/// What the sweep reads of the game, once per thread.
struct Game {
    index: FileIndex,
    tilesets: Option<WolfTileSetData>,
    loaded: wolf_host::LoadedGame,
    files: std::sync::Arc<dyn GameFiles>,
    /// The map and tile a new game starts on.
    start: Option<(u32, (i32, i32))>,
}

impl Game {
    fn open(data_dir: &Path) -> Self {
        let files = open_dir_files(data_dir);
        let index = FileIndex::build(files.as_ref());
        Self {
            tilesets: ["BasicData/TileSetData.dat", "TileSetData.dat"]
                .iter()
                .find_map(|path| files.read(path))
                .and_then(|bytes| WolfTileSetData::from_bytes(&bytes).ok()),
            loaded: {
                let mut loaded = AssetLoader::load_from(Some(files.clone()));
                // A sweep checks maps, not typography: without the game's
                // font families no font file is parsed (a new engine takes
                // 1.4 s for the v2 game's 14 MB face, 6 ms without it) and
                // text draws in the built-in bitmap font.
                loaded.fonts.names = Default::default();
                loaded
            },
            start: load_start_position(files.as_ref()),
            index,
            files,
        }
    }
}

/// The aliases some pages store for an event's own self variables `0..10`,
/// and what to add to reach their `1100000 + n` references (as the engine's
/// page test does).
const PAGE_SELF_ALIASES: std::ops::Range<i32> = 1_000_000..1_000_010;
const PAGE_SELF_ALIAS_OFFSET: i32 = 100_000;

/// One variable write that switches a gated page on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Assignment {
    /// The event whose self variables the write may target.
    event_id: u32,
    /// The variable reference as the page stores it.
    variable: i32,
    value: i32,
}

/// A variable state: the writes that switch several event pages on together.
type PageOverride = Vec<Assignment>;

/// The start conditions of one page after the first of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PageGate {
    event_id: u32,
    page: usize,
    /// (variable, operator byte, value) of each condition in use.
    conditions: Vec<(i32, u8, i32)>,
}

/// The gates of the pages after the first of `events` that have a start
/// condition.
fn page_gates(events: &[wolf_parsers::map::WolfMapEvent]) -> Vec<PageGate> {
    let mut gates = Vec::new();
    for event in events {
        for (page_index, page) in event.pages.iter().enumerate().skip(1) {
            let conditions: Vec<(i32, u8, i32)> = (0..4)
                .filter(|&i| page.condition_operators[i] & 0x0F != 0)
                .map(|i| {
                    (
                        page.condition_variables[i],
                        page.condition_operators[i],
                        page.condition_values[i],
                    )
                })
                .collect();
            if !conditions.is_empty() {
                gates.push(PageGate {
                    event_id: event.id,
                    page: page_index,
                    conditions,
                });
            }
        }
    }
    gates
}

/// A value of the variable that satisfies `comparison` against `rhs`: `rhs`
/// itself, or one above or below it.
fn satisfying_value(operator: u8, rhs: i32) -> Option<i32> {
    let comparison = Comparison::from_code(i32::from(operator >> 4))?;
    [rhs, rhs.saturating_add(1), rhs.saturating_sub(1)]
        .into_iter()
        .find(|&value| comparison.holds(value, rhs))
}

/// At most `limit` variable states that between them switch on as many of
/// the `gates`' pages as possible. A state takes the pages one after another
/// (an event's second page is left to another state) as long as their
/// writes agree with the ones already in it.
fn synthesize_overrides(gates: &[PageGate], limit: usize) -> Vec<PageOverride> {
    // The variable a write lands on, as the page stores it: a self variable
    // is the event's own, so its key holds the event.
    let key = |gate: &PageGate, variable: i32| {
        let slot = if PAGE_SELF_ALIASES.contains(&variable) {
            variable + PAGE_SELF_ALIAS_OFFSET
        } else {
            variable
        };
        (is_self_variable(slot).then_some(gate.event_id), slot)
    };
    let mut remaining: Vec<(&PageGate, Vec<Assignment>)> = gates
        .iter()
        .filter_map(|gate| {
            let mut writes: BTreeMap<(Option<u32>, i32), Assignment> = BTreeMap::new();
            for &(variable, operator, rhs) in &gate.conditions {
                let value = satisfying_value(operator, rhs)?;
                let at = key(gate, variable);
                // Two conditions of one page on one variable must agree.
                if let Some(existing) = writes.get(&at)
                    && existing.value != value
                {
                    return None;
                }
                writes.insert(
                    at,
                    Assignment {
                        // Only a self variable depends on the event.
                        event_id: at.0.unwrap_or(0),
                        variable: at.1,
                        value,
                    },
                );
            }
            Some((gate, writes.into_values().collect()))
        })
        .collect();
    let mut overrides: Vec<PageOverride> = Vec::new();
    while overrides.len() < limit && !remaining.is_empty() {
        let mut state: PageOverride = Vec::new();
        let mut events_in = HashSet::new();
        let mut rest = Vec::new();
        for (gate, writes) in remaining {
            let conflicts = events_in.contains(&gate.event_id)
                || writes.iter().any(|write| {
                    state.iter().any(|have| {
                        have.variable == write.variable
                            && have.value != write.value
                            && (!is_self_variable(write.variable)
                                || have.event_id == write.event_id)
                    })
                });
            if conflicts {
                rest.push((gate, writes));
                continue;
            }
            events_in.insert(gate.event_id);
            for write in writes {
                if !state.contains(&write) {
                    state.push(write);
                }
            }
        }
        remaining = rest;
        if !state.is_empty() && !overrides.contains(&state) {
            overrides.push(state);
        }
    }
    overrides
}

fn is_self_variable(variable: i32) -> bool {
    matches!(
        wolf_core::VarRef::decode(variable),
        wolf_core::VarRef::SelfVar(_)
    )
}

/// `V[...] = value` for a state's writes, for the report.
fn describe_override(state: &PageOverride) -> String {
    let writes: Vec<String> = state
        .iter()
        .take(6)
        .map(|write| {
            if is_self_variable(write.variable) {
                format!(
                    "event {} {} = {}",
                    write.event_id, write.variable, write.value
                )
            } else {
                format!("{} = {}", write.variable, write.value)
            }
        })
        .collect();
    let more = state.len().saturating_sub(writes.len());
    if more > 0 {
        format!("{} (+{more} more)", writes.join(", "))
    } else {
        writes.join(", ")
    }
}

/// The first tile, by row then column, the hero can stand on: open on all
/// four edges, with no solid event on it.
fn find_sweep_spawn(
    map: &WolfMap,
    collision: &MapCollision<'_>,
    solid: &[(i32, i32)],
) -> Option<(i32, i32)> {
    let solid: HashSet<(i32, i32)> = solid.iter().copied().collect();
    let width = i32::try_from(map.width).ok()?;
    let height = i32::try_from(map.height).ok()?;
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .find(|&(x, y)| collision.is_fully_passable(x, y) && !solid.contains(&(x, y)))
}

/// Whether a map of this size is an event-only controller map: it has no
/// tiles to walk on.
fn is_controller_map(width: u32, height: u32) -> bool {
    width == 0 || height == 0
}

/// The issue an engine fault is, by what it reports.
fn fault_issue(category: FaultCategory, message: &str) -> Issue {
    let kind = match category {
        FaultCategory::ScriptError => IssueKind::TransferAnomaly,
        // The panorama's image is not in the game.
        FaultCategory::MissingImage if message.starts_with("panorama") => IssueKind::MissingAsset,
        _ => IssueKind::EngineFault,
    };
    Issue {
        kind,
        message: format!("{category}: {message}"),
    }
}

/// Sweeps map `map_id`; a panic anywhere in it is a result, not a crash. With
/// `all_pages` the map is also run in the variable states that switch its
/// gated event pages on.
fn sweep_map(game: &Game, map_id: u32, file: &str, options: &Options) -> MapResult {
    let (ticks, all_pages) = (options.ticks, options.all_pages);
    let started = Instant::now();
    let mut result = MapResult {
        map_id,
        file: file.to_owned(),
        final_map: map_id,
        ..MapResult::default()
    };
    if options.lenient
        && let Some(why) = missing_image_of_map(game, map_id)
    {
        result.skipped = Some(why);
        return result;
    }
    let swept = catch_unwind(AssertUnwindSafe(|| {
        run_map(game, map_id, ticks, &[], &mut result)
    }));
    if swept.is_err() {
        result.issues.push(Issue {
            kind: IssueKind::Panic,
            message: take_panic(),
        });
    } else if all_pages {
        sweep_page_overrides(game, map_id, &mut result);
    }
    result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    result
}

/// Why map `map_id` has no tileset image to draw with, when it has none.
fn missing_image_of_map(game: &Game, map_id: u32) -> Option<String> {
    let map = AssetLoader::load_map_by_id(game.files.as_ref(), map_id)?;
    let tilesets = game.tilesets.as_ref()?;
    missing_base_image(&game.index, tilesets, map.tileset_id as usize)
}

/// Runs the map in the states [`synthesize_overrides`] finds for its gated
/// pages; what goes wrong in one is an issue of `result`, named by the state.
fn sweep_page_overrides(game: &Game, map_id: u32, result: &mut MapResult) {
    let Some(map) = AssetLoader::load_map_by_id(game.files.as_ref(), map_id) else {
        return;
    };
    let overrides = synthesize_overrides(&page_gates(&map.events), MAX_PAGE_OVERRIDES);
    for (number, state) in overrides.iter().enumerate() {
        let mut sub = MapResult {
            map_id,
            final_map: map_id,
            ..MapResult::default()
        };
        let swept = catch_unwind(AssertUnwindSafe(|| {
            run_map(game, map_id, PAGE_OVERRIDE_TICKS, state, &mut sub);
        }));
        if swept.is_err() {
            sub.issues.push(Issue {
                kind: IssueKind::Panic,
                message: take_panic(),
            });
        }
        result.page_overrides += 1;
        result.override_operations += sub.operations;
        merge_anomaly_maps(&mut result.anomalies, &sub.anomalies);
        let label = format!(
            "[pages {}/{}: {}]",
            number + 1,
            overrides.len(),
            describe_override(state)
        );
        for issue in sub.issues {
            // A state no game would reach can spin an event forever: that is
            // worth knowing, not a failure.
            if issue.kind == IssueKind::OperationGuard {
                result.notes.push(format!("{label} {}", issue.message));
                continue;
            }
            // What the default state shows already is not shown again.
            if result
                .issues
                .iter()
                .any(|seen| seen.kind == issue.kind && seen.message.ends_with(&issue.message))
            {
                continue;
            }
            result.issues.push(Issue {
                kind: issue.kind,
                message: format!("{label} {}", issue.message),
            });
        }
    }
}

/// Runs map `map_id` for `ticks` ticks into `result`, after writing the
/// variables of `overrides`.
fn run_map(game: &Game, map_id: u32, ticks: u32, overrides: &[Assignment], result: &mut MapResult) {
    let mut host = EngineHost::new(game.loaded.clone());
    host.set_audio(Box::new(RecordingAudio::new()));

    // Enter the map at its corner, which loads it with its actors; the
    // hero's tile is chosen from what is then on the map.
    if let Err(error) = host.transfer(map_id, 0, 0) {
        result.issues.push(Issue {
            kind: IssueKind::TransferAnomaly,
            message: match error {
                TransferError::MapNotFound { .. } => "map file is missing or unreadable".to_owned(),
                other => format!("map could not be entered: {other:?}"),
            },
        });
        return;
    }
    check_map_assets(game, &host, result);
    for write in overrides {
        let scope = EventScope {
            map_id,
            event_id: write.event_id,
        };
        host.events
            .world
            .variables
            .set_int(scope, write.variable, write.value);
    }

    let spawn = match game.start {
        Some((start_map, tile))
            if start_map == map_id && tile_on_map(host.map.width, host.map.height, tile) =>
        {
            Some(tile)
        }
        _ => {
            let collision = MapCollision::new(&host.map, host.tileset());
            let solid = host.events.solid_event_tiles(&host.map.events);
            find_sweep_spawn(&host.map, &collision, &solid)
        }
    };
    let (x, y) = spawn.unwrap_or_else(|| {
        result
            .notes
            .push("no tile the hero can stand on; placed at (0, 0)".to_owned());
        (0, 0)
    });
    if let Err(error) = host.transfer(map_id, x, y) {
        result.issues.push(Issue {
            kind: IssueKind::TransferAnomaly,
            message: format!("hero cannot be placed at ({x}, {y}): {error:?}"),
        });
        return;
    }
    result.spawn = Some((x, y));

    for _ in 0..ticks {
        host.step();
        result.ticks_run += 1;
        // A runaway loop is judged below; running it on only costs time.
        if host.events.interpreter.executed() > OPERATION_LIMIT {
            break;
        }
    }
    host.render();

    result.anomalies = anomaly_map(&host.take_anomalies());
    result.operations = host.events.interpreter.executed();
    if result.operations > OPERATION_LIMIT {
        let message = format!(
            "{} event commands ran in {ticks} ticks (limit {OPERATION_LIMIT})",
            result.operations
        );
        if is_cold_entry(game, map_id, host.map.width, host.map.height) {
            // An event-only map holds the game's own controller events, and a
            // map other than the start map is entered without the state the
            // game's flow gives it: an autorun event can spin. That is worth
            // knowing, not a failure.
            result.notes.push(format!("warning: {message}"));
        } else {
            result.issues.push(Issue {
                kind: IssueKind::OperationGuard,
                message,
            });
        }
    }
    if host.pending_transfer().is_some() {
        result.issues.push(Issue {
            kind: IssueKind::TransferAnomaly,
            message: "a transfer is still waiting for its map".to_owned(),
        });
    }
    result.final_map = host.events.map_id;
    if result.final_map != map_id {
        result.notes.push(format!(
            "an event moved the hero to map {}",
            result.final_map
        ));
    }
    for fault in host.faults() {
        if is_unshipped_fault(&game.index, fault.category, &fault.message) {
            result
                .notes
                .push(format!("warning: {}: {}", fault.category, fault.message));
        } else {
            file_fault(result, fault.category, &fault.message);
        }
    }
}

/// Whether tile `(x, y)` lies on a `width` x `height` map; an event-only
/// controller map has only tile (0, 0) to stand on.
fn tile_on_map(width: u32, height: u32, (x, y): (i32, i32)) -> bool {
    (0..i32::try_from(width).unwrap_or(0)).contains(&x)
        && (0..i32::try_from(height).unwrap_or(0)).contains(&y)
        || is_controller_map(width, height) && (x, y) == (0, 0)
}

/// Whether the sweep entered map `map_id` cold: an event-only controller map,
/// or any map but the one the game starts on (`game.start` unknown means the
/// map is judged as the start map).
fn is_cold_entry(game: &Game, map_id: u32, width: u32, height: u32) -> bool {
    is_controller_map(width, height) || game.start.is_some_and(|(start_map, _)| start_map != map_id)
}

/// Whether a fault only says the sweep reached something the game does not
/// ship: a picture file absent from the game, or a map it never had. The
/// shipped game never runs that path, so it is a note, not a failure.
fn is_unshipped_fault(index: &FileIndex, category: FaultCategory, message: &str) -> bool {
    match category {
        FaultCategory::MissingPicture => {
            let named = message
                .split_once('"')
                .and_then(|(_, rest)| rest.rsplit_once('"'))
                .map(|(file, _)| file);
            named.is_some_and(|file| file.contains("<<NotFound>>") || !index.contains(file))
        }
        FaultCategory::ScriptError => message.contains("MapNotFound"),
        _ => false,
    }
}

/// Files a fault the engine recorded: a warning (art the shipped game never
/// had) is a note and fails nothing, any other is an issue.
fn file_fault(result: &mut MapResult, category: FaultCategory, message: &str) {
    if category.is_warning() {
        result.notes.push(format!("warning: {category}: {message}"));
    } else {
        result.issues.push(fault_issue(category, message));
    }
}

/// The map's tileset and the images it names are in the game: the engine
/// stands in a synthetic tileset or a blank chip for what is missing.
fn check_map_assets(game: &Game, host: &EngineHost, result: &mut MapResult) {
    let missing = |result: &mut MapResult, message: String| {
        result.issues.push(Issue {
            kind: IssueKind::MissingAsset,
            message,
        });
    };
    let tileset_id = host.map.tileset_id as usize;
    let Some(tilesets) = &game.tilesets else {
        return;
    };
    let Some(tileset) = tilesets.tilesets.get(tileset_id) else {
        missing(
            result,
            format!("tileset {tileset_id} is not in TileSetData.dat"),
        );
        return;
    };
    let named = std::iter::once(&tileset.base_tileset_file)
        .chain(&tileset.auto_tile_files)
        .map(|name| name.as_str())
        .filter(|name| !name.is_empty());
    for name in named {
        if !game.index.contains_any(&map_chip_paths(name)) {
            // A chip file the game names and does not ship: the engine
            // draws a blank one, and the gap is the game's.
            result.notes.push(format!(
                "warning: tileset {tileset_id} image {name:?} not found"
            ));
        }
    }
}

fn print_result(result: &MapResult) {
    if let Some(why) = &result.skipped {
        println!("map {:>4} skip {why}  {}", result.map_id, result.file);
        return;
    }
    let status = if result.issues.is_empty() {
        "ok"
    } else {
        "FAIL"
    };
    let spawn = result
        .spawn
        .map_or_else(|| "-".to_owned(), |(x, y)| format!("({x}, {y})"));
    println!(
        "map {:>4} {status:<4} spawn {spawn:<10} {:>8} ops {:>5} ms  {}",
        result.map_id, result.operations, result.duration_ms, result.file
    );
    for issue in &result.issues {
        println!("        [{:?}] {}", issue.kind, issue.message);
    }
    for note in &result.notes {
        println!("        note: {note}");
    }
    if !result.anomalies.is_empty() {
        println!("        anomalies: {}", format_anomalies(&result.anomalies));
    }
}

fn parse_options(args: &Args) -> Result<Options, String> {
    Ok(Options {
        max_maps: args.number("--max-maps", usize::MAX)?,
        ticks: args.number("--ticks", DEFAULT_TICKS)?,
        continue_on_error: args.has("--continue-on-error"),
        jobs: args
            .number(
                "--jobs",
                std::thread::available_parallelism().map_or(4, usize::from),
            )?
            .max(1),
        all_pages: args.has("--all-pages"),
        lenient: args.has("--lenient"),
    })
}

/// What the workers share: the results by map index, and how many are
/// printed (the printing keeps the maps' order).
struct Collected {
    results: Vec<Option<MapResult>>,
    printed: usize,
    /// The map index of the first failure, when the sweep stops at one.
    stopped_at: Option<usize>,
}

/// Sweeps `maps` on `jobs` threads, each with a game of its own, and returns
/// the results in map order, ending with the first failing map unless the
/// sweep goes on past failures. Each result is printed once every map before
/// it is.
fn sweep_all(
    game: &Game,
    data_dir: &Path,
    maps: &[(u32, String)],
    options: &Options,
    jobs: usize,
) -> Vec<MapResult> {
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let collected = Mutex::new(Collected {
        results: maps.iter().map(|_| None).collect(),
        printed: 0,
        stopped_at: None,
    });
    let work = |game: &Game| {
        while !stop.load(Ordering::Relaxed) {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some((map_id, file)) = maps.get(index) else {
                break;
            };
            let result = sweep_map(game, *map_id, file, options);
            let Ok(mut shared) = collected.lock() else {
                break;
            };
            shared.results[index] = Some(result);
            while shared.stopped_at.is_none() && shared.printed < maps.len() {
                let at = shared.printed;
                let Some(done) = shared.results[at].as_ref() else {
                    break;
                };
                print_result(done);
                if !done.issues.is_empty() && !options.continue_on_error {
                    shared.stopped_at = Some(at);
                    stop.store(true, Ordering::Relaxed);
                }
                shared.printed += 1;
            }
        }
    };
    if jobs <= 1 {
        work(game);
    } else {
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| work(&Game::open(data_dir)));
            }
        });
    }
    let collected = collected
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let end = collected.stopped_at.map_or(maps.len(), |at| at + 1);
    collected
        .results
        .into_iter()
        .take(end)
        .map_while(|result| result)
        .collect()
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let setup = Args::parse(
        &raw,
        &[
            "--target",
            "--data-dir",
            "--json",
            "--max-maps",
            "--ticks",
            "--jobs",
        ],
        &["--continue-on-error", "--all-pages", "--lenient"],
        USAGE,
    )
    .and_then(|args| {
        let target = resolve_target(&args, USAGE)?;
        let options = parse_options(&args)?;
        Ok((args, target, options))
    });
    let (args, target, options) = match setup {
        Ok(setup) => setup,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };

    let started = Instant::now();
    let game = Game::open(&target.data_dir);
    let complete = if options.lenient {
        game_data::require_complete_lenient(&game.loaded, &target.data_dir)
    } else {
        game_data::require_complete(&game.loaded, &target.data_dir)
    };
    if let Err(why) = complete {
        eprintln!("{why}");
        return ExitCode::from(2);
    }
    let databases = load_databases(game.files.as_ref());
    let maps: Vec<_> = list_maps(&game.files, &game.index, databases.system.as_deref())
        .into_iter()
        .filter_map(|entry| Some((entry.id?, entry.path)))
        .take(options.max_maps)
        .collect();

    install_panic_capture();
    let jobs = options.jobs.min(maps.len()).max(1);
    let mut report = SweepReport {
        target_name: target.label.clone(),
        ticks_per_map: options.ticks,
        jobs,
        all_pages: options.all_pages,
        ..SweepReport::default()
    };
    println!(
        "== sweep_maps: {} ({} maps, {} ticks each{}, {jobs} job(s)) ==",
        target.label,
        maps.len(),
        options.ticks,
        if options.all_pages { ", all pages" } else { "" },
    );
    let results = sweep_all(&game, &target.data_dir, &maps, &options, jobs);
    drop(game);
    for result in results {
        if result.skipped.is_some() {
            report.maps_skipped += 1;
            report.results.push(result);
            continue;
        }
        report.maps_swept += 1;
        report.total_operations += result.operations + result.override_operations;
        report.maps_failed += usize::from(!result.issues.is_empty());
        merge_anomaly_maps(&mut report.anomalies, &result.anomalies);
        report.results.push(result);
    }
    if report.maps_failed > 0 && !options.continue_on_error {
        println!("stopped at the first failing map (--continue-on-error sweeps on)");
    }
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    println!(
        "{} maps swept, {} failed, {} commands run, {} ms",
        report.maps_swept, report.maps_failed, report.total_operations, report.duration_ms
    );
    if report.maps_skipped > 0 {
        println!(
            "maps skipped: {} (missing tileset image)",
            report.maps_skipped
        );
    }
    if !report.anomalies.is_empty() {
        println!(
            "behavior anomalies: {}",
            format_anomalies(&report.anomalies)
        );
    }
    if let Some(file) = args.value("--json")
        && let Err(why) = write_json(&PathBuf::from(file), &report)
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    ExitCode::from(u8::from(report.maps_failed > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::collision::BASE_TILE_SLOT_OFFSET;
    use wolf_parsers::tileset::passability::ALL_BLOCKED;
    use wolf_parsers::{WolfString, WolfTileSet};

    /// A `width` x `height` map of one layer of base tiles `tiles`.
    fn map(width: u32, height: u32, tiles: &[u32]) -> WolfMap {
        WolfMap {
            is_utf8: false,
            version: 0x67,
            name: WolfString::default(),
            tileset_id: 0,
            width,
            height,
            layer_count: 1,
            tiles: tiles.to_vec(),
            events: Vec::new(),
            footer_byte: 0,
        }
    }

    /// A tileset whose base tile 1 is a wall and every other tile is open.
    fn tileset() -> WolfTileSet {
        let mut passability_flags = vec![0; BASE_TILE_SLOT_OFFSET + 4];
        passability_flags[BASE_TILE_SLOT_OFFSET + 1] = ALL_BLOCKED;
        WolfTileSet {
            name: WolfString::default(),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: vec![0; BASE_TILE_SLOT_OFFSET + 4],
            passability_flags,
            past_end_passes: false,
        }
    }

    #[test]
    fn the_spawn_is_the_first_open_tile_in_row_order() {
        // Row 0 is walls, so the first open tile is in row 1.
        let map = map(3, 2, &[1, 1, 1, 1, 0, 0]);
        let tileset = tileset();
        let collision = MapCollision::new(&map, &tileset);
        assert_eq!(find_sweep_spawn(&map, &collision, &[]), Some((1, 1)));
        // A solid event on it moves the spawn to the next open tile.
        assert_eq!(find_sweep_spawn(&map, &collision, &[(1, 1)]), Some((2, 1)));
        // With every open tile held by an event there is no spawn.
        assert_eq!(
            find_sweep_spawn(&map, &collision, &[(0, 1), (1, 1), (2, 1)]),
            None
        );
    }

    #[test]
    fn a_map_of_walls_has_no_spawn() {
        let map = map(2, 2, &[1, 1, 1, 1]);
        let tileset = tileset();
        let collision = MapCollision::new(&map, &tileset);
        assert_eq!(find_sweep_spawn(&map, &collision, &[]), None);
    }

    #[test]
    fn faults_become_the_issue_they_report() {
        let kind = |category, message| fault_issue(category, message).kind;
        assert_eq!(
            kind(FaultCategory::ScriptError, "map transfer skipped"),
            IssueKind::TransferAnomaly
        );
        assert_eq!(
            kind(FaultCategory::MissingImage, "panorama \"a.png\" not found"),
            IssueKind::MissingAsset
        );
        assert_eq!(
            kind(FaultCategory::MissingImage, "icon 3 not found"),
            IssueKind::EngineFault
        );
        assert_eq!(
            kind(FaultCategory::SkippedOpcode, "skipped 125"),
            IssueKind::EngineFault
        );
    }

    #[test]
    fn a_map_without_tiles_is_a_controller_map() {
        assert!(is_controller_map(0, 0));
        assert!(is_controller_map(0, 15));
        assert!(!is_controller_map(20, 15));
    }

    #[test]
    fn a_missing_sprite_is_a_note_and_other_faults_are_issues() {
        let mut result = MapResult::default();
        file_fault(
            &mut result,
            FaultCategory::MissingSprite,
            "character sprite \"CharaChip/misaneTX.png\" not found",
        );
        assert_eq!(result.issues.len(), 0);
        assert_eq!(
            result.notes,
            ["warning: MissingSprite: character sprite \"CharaChip/misaneTX.png\" not found"]
        );
        file_fault(
            &mut result,
            FaultCategory::MissingPicture,
            "picture \"a.png\" not found",
        );
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.notes.len(), 1);
    }

    #[test]
    fn a_start_tile_off_the_map_is_not_used() {
        assert!(tile_on_map(10, 8, (9, 7)));
        assert!(!tile_on_map(10, 8, (10, 7)));
        assert!(!tile_on_map(10, 8, (3, -1)));
        // A controller map has only tile (0, 0).
        assert!(tile_on_map(0, 0, (0, 0)));
        assert!(!tile_on_map(0, 0, (1, 0)));
    }

    #[test]
    fn a_map_but_the_start_map_is_entered_cold() {
        let game = |start| Game {
            index: FileIndex::from_paths([]),
            tilesets: None,
            loaded: AssetLoader::load_from(None),
            files: std::sync::Arc::new(wolf_host::MemoryFiles::default()),
            start,
        };
        assert!(is_cold_entry(&game(Some((1, (0, 0)))), 2, 20, 15));
        assert!(!is_cold_entry(&game(Some((1, (0, 0)))), 1, 20, 15));
        assert!(!is_cold_entry(&game(None), 2, 20, 15));
        assert!(is_cold_entry(&game(None), 2, 0, 0));
    }

    #[test]
    fn an_unshipped_picture_or_map_is_a_cold_sweep_artifact() {
        let index = FileIndex::from_paths(["picture/here.png".to_owned()]);
        let unshipped = |category, message| is_unshipped_fault(&index, category, message);
        assert!(unshipped(
            FaultCategory::MissingPicture,
            "picture \"Picture/Gone.png\" not found"
        ));
        assert!(unshipped(
            FaultCategory::MissingPicture,
            "picture \"Picture/<<NotFound>>.png\" not found"
        ));
        // A file the game ships (any case) that fails to load is still a fault.
        assert!(!unshipped(
            FaultCategory::MissingPicture,
            "picture \"Picture/HERE.png\" not found"
        ));
        assert!(unshipped(
            FaultCategory::ScriptError,
            "transfer failed: MapNotFound { map_id: 9 }"
        ));
        assert!(!unshipped(FaultCategory::ScriptError, "stack overflow"));
        assert!(!unshipped(FaultCategory::Hang, "MapNotFound"));
    }

    /// ">" is code 0, ">=" 1, "==" 2, "<=" 3, "<" 4, "!=" 5, "&" 6; the low
    /// nibble 1 marks a condition in use.
    fn operator(code: u8) -> u8 {
        (code << 4) | 1
    }

    fn gate(event_id: u32, page: usize, conditions: &[(i32, u8, i32)]) -> PageGate {
        PageGate {
            event_id,
            page,
            conditions: conditions.to_vec(),
        }
    }

    #[test]
    fn a_satisfying_value_meets_each_comparison() {
        for (code, rhs) in (0..=6).flat_map(|code| [-3, 0, 7].map(|rhs| (code, rhs))) {
            let value = satisfying_value(operator(code), rhs).unwrap();
            let comparison = Comparison::from_code(i32::from(code)).unwrap();
            assert!(comparison.holds(value, rhs), "code {code} rhs {rhs}");
        }
        assert_eq!(satisfying_value(operator(0), 4), Some(5), "> goes above");
        assert_eq!(satisfying_value(operator(4), 4), Some(3), "< goes below");
        assert_eq!(satisfying_value(operator(2), 4), Some(4));
        assert_eq!(satisfying_value(operator(5), 4), Some(5));
        // `&` with 0 holds for any value; an unknown comparison has none.
        assert_eq!(satisfying_value(operator(6), 0), Some(0));
        assert_eq!(satisfying_value(operator(6), 6), Some(6));
        assert_eq!(satisfying_value(operator(9), 1), None);
    }

    #[test]
    fn pages_that_agree_share_a_state() {
        // Two events gated on different variables, and a third that wants
        // another value of the first one's variable.
        let gates = [
            gate(1, 1, &[(2_000_000, operator(2), 3)]),
            gate(2, 1, &[(2_000_001, operator(1), 5)]),
            gate(3, 1, &[(2_000_000, operator(2), 9)]),
        ];
        let states = synthesize_overrides(&gates, MAX_PAGE_OVERRIDES);
        assert_eq!(states.len(), 2, "{states:?}");
        let write = |event_id, variable, value| Assignment {
            event_id,
            variable,
            value,
        };
        assert_eq!(states[0], [write(0, 2_000_000, 3), write(0, 2_000_001, 5)]);
        assert_eq!(states[1], [write(0, 2_000_000, 9)]);
        // The limit holds.
        assert_eq!(synthesize_overrides(&gates, 1).len(), 1);
    }

    #[test]
    fn self_variables_belong_to_their_event() {
        // Both events test their own self variable 0 (stored as the
        // 1000000 alias too): different values do not conflict.
        let gates = [
            gate(1, 1, &[(1_000_000, operator(2), 1)]),
            gate(2, 1, &[(1_100_000, operator(2), 2)]),
        ];
        let states = synthesize_overrides(&gates, MAX_PAGE_OVERRIDES);
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].len(), 2);
        assert!(states[0].iter().all(|write| write.variable == 1_100_000));
    }

    #[test]
    fn a_page_with_clashing_conditions_is_left_out() {
        // The same variable both equal to 1 and equal to 2.
        let gates = [gate(
            1,
            1,
            &[(2_000_000, operator(2), 1), (2_000_000, operator(2), 2)],
        )];
        assert!(synthesize_overrides(&gates, MAX_PAGE_OVERRIDES).is_empty());
        assert!(synthesize_overrides(&[], MAX_PAGE_OVERRIDES).is_empty());
    }

    #[test]
    fn an_events_second_gated_page_waits_for_another_state() {
        let gates = [
            gate(1, 1, &[(2_000_000, operator(2), 1)]),
            gate(1, 2, &[(2_000_001, operator(2), 1)]),
        ];
        assert_eq!(synthesize_overrides(&gates, MAX_PAGE_OVERRIDES).len(), 2);
    }

    #[test]
    fn a_tileset_image_the_game_lacks_is_named_and_one_it_holds_is_not() {
        let named = |file: &str| {
            let mut set = tileset();
            set.base_tileset_file = WolfString::new(file);
            WolfTileSetData {
                is_utf8: true,
                version: 0,
                tilesets: vec![set],
            }
        };
        let index = FileIndex::from_paths(["mapchip/Chip.PNG".to_owned()]);
        assert_eq!(
            missing_base_image(&index, &named("chip.png"), 0),
            None,
            "case"
        );
        assert!(
            missing_base_image(&index, &named("gone.png"), 0)
                .is_some_and(|why| why.contains("gone.png"))
        );
        assert_eq!(
            missing_base_image(&index, &named(""), 0),
            None,
            "an entry that names no image asks for none"
        );
        assert_eq!(
            missing_base_image(&index, &named("gone.png"), 9),
            None,
            "no such tileset"
        );
    }

    #[test]
    fn options_read_their_numbers() {
        let parse = |args: &[&str]| {
            let raw: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            Args::parse(
                &raw,
                &["--max-maps", "--ticks", "--jobs"],
                &["--continue-on-error", "--all-pages", "--lenient"],
                USAGE,
            )
            .and_then(|args| parse_options(&args))
        };
        let defaults = parse(&[]).unwrap();
        assert_eq!(
            (
                defaults.max_maps,
                defaults.ticks,
                defaults.continue_on_error
            ),
            (usize::MAX, DEFAULT_TICKS, false)
        );
        let given = parse(&["--max-maps", "3", "--ticks", "10", "--continue-on-error"]).unwrap();
        assert_eq!(
            (given.max_maps, given.ticks, given.continue_on_error),
            (3, 10, true)
        );
        let parallel = parse(&["--jobs", "3", "--all-pages"]).unwrap();
        assert_eq!((parallel.jobs, parallel.all_pages), (3, true));
        assert!(!defaults.all_pages && defaults.jobs >= 1);
        assert!(!defaults.lenient, "strict unless asked");
        assert!(parse(&["--lenient"]).unwrap().lenient);
        assert_eq!(parse(&["--jobs", "0"]).unwrap().jobs, 1, "at least one");
        assert!(parse(&["--jobs", "many"]).is_err());
        assert!(parse(&["--ticks", "many"]).is_err());
        assert!(parse(&["--ticks"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }
}
