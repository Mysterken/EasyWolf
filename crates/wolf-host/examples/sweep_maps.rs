// crates/wolf-host/examples/sweep_maps.rs
//! Isolated map sweeper: puts the hero on every map of a game, each on a
//! fresh engine, and runs it for a second of game time. The story walls that
//! stop a walking bot (`explore_game`) do not matter here: each room is
//! entered directly, so a room's autorun events, parallel events, tile layers,
//! autotiles and panorama all run, whatever the game's progress.
//!
//! ```text
//! cargo run -p wolf-host --example sweep_maps -- [--target sample|v200|v3|v3735|v300_utf8|v224|...]
//!     [--data-dir DIR] [--max-maps N] [--ticks N] [--continue-on-error] [--json FILE]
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

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use wolf_core::{MapCollision, RecordingAudio};
use wolf_host::assets::{load_databases, load_start_position};
use wolf_host::engine::{FaultCategory, TransferError};
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_parsers::{WolfMap, WolfTileSetData};

#[allow(dead_code)]
#[path = "verify_support/mod.rs"]
mod verify_support;
use verify_support::{
    Args, FileIndex, install_panic_capture, list_maps, map_chip_paths, resolve_target, take_panic,
    write_json,
};

const USAGE: &str = "usage: sweep_maps [--target sample|v200|v3|v3735|v300_utf8|v224|...] \
                     [--data-dir DIR] [--max-maps N] [--ticks N] [--continue-on-error] [--json FILE]";

/// Ticks a map runs unless `--ticks` says otherwise: one second of game time.
const DEFAULT_TICKS: u32 = 60;
/// Event commands the running events may execute on one map. The interpreter
/// stops a turn at 100,000 commands, so a loop that never waits reaches this
/// in 50 ticks.
const OPERATION_LIMIT: u64 = 5_000_000;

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
}

#[derive(Debug, Default, serde::Serialize)]
struct SweepReport {
    target_name: String,
    ticks_per_map: u32,
    maps_swept: usize,
    maps_failed: usize,
    total_operations: u64,
    duration_ms: u64,
    results: Vec<MapResult>,
}

struct Options {
    max_maps: usize,
    ticks: u32,
    continue_on_error: bool,
}

/// What the sweep reads of the game, once.
struct Game {
    index: FileIndex,
    tilesets: Option<WolfTileSetData>,
    loaded: wolf_host::LoadedGame,
    files: std::rc::Rc<dyn GameFiles>,
    /// The map and tile a new game starts on.
    start: Option<(u32, (i32, i32))>,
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

/// Sweeps map `map_id`; a panic anywhere in it is a result, not a crash.
fn sweep_map(game: &Game, map_id: u32, file: &str, ticks: u32) -> MapResult {
    let started = Instant::now();
    let mut result = MapResult {
        map_id,
        file: file.to_owned(),
        final_map: map_id,
        ..MapResult::default()
    };
    let swept = catch_unwind(AssertUnwindSafe(|| {
        run_map(game, map_id, ticks, &mut result)
    }));
    if swept.is_err() {
        result.issues.push(Issue {
            kind: IssueKind::Panic,
            message: take_panic(),
        });
    }
    result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    result
}

fn run_map(game: &Game, map_id: u32, ticks: u32, result: &mut MapResult) {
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

    let spawn = match game.start {
        Some((start_map, tile)) if start_map == map_id => Some(tile),
        _ => {
            let collision = MapCollision::new(&host.map, &host.tileset);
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
    }
    host.render();

    result.operations = host.events.interpreter.executed();
    if result.operations > OPERATION_LIMIT {
        result.issues.push(Issue {
            kind: IssueKind::OperationGuard,
            message: format!(
                "{} event commands ran in {ticks} ticks (limit {OPERATION_LIMIT})",
                result.operations
            ),
        });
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
        result
            .issues
            .push(fault_issue(fault.category, &fault.message));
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
            missing(
                result,
                format!("tileset {tileset_id} image {name:?} not found"),
            );
        }
    }
}

fn print_result(result: &MapResult) {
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
}

fn parse_options(args: &Args) -> Result<Options, String> {
    Ok(Options {
        max_maps: args.number("--max-maps", usize::MAX)?,
        ticks: args.number("--ticks", DEFAULT_TICKS)?,
        continue_on_error: args.has("--continue-on-error"),
    })
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let setup = Args::parse(
        &raw,
        &["--target", "--data-dir", "--json", "--max-maps", "--ticks"],
        &["--continue-on-error"],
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
    let files = open_dir_files(&target.data_dir);
    let index = FileIndex::build(files.as_ref());
    let databases = load_databases(files.as_ref());
    let maps: Vec<_> = list_maps(&files, &index, databases.system.as_ref())
        .into_iter()
        .filter_map(|entry| Some((entry.id?, entry.path)))
        .take(options.max_maps)
        .collect();
    let game = Game {
        tilesets: ["BasicData/TileSetData.dat", "TileSetData.dat"]
            .iter()
            .find_map(|path| files.read(path))
            .and_then(|bytes| WolfTileSetData::from_bytes(&bytes).ok()),
        loaded: {
            let mut loaded = AssetLoader::load_from(Some(files.clone()));
            // A sweep checks maps, not typography: without the game's font
            // families no font file is parsed (a new engine takes 1.4 s for
            // the v2 game's 14 MB face, 6 ms without it) and text draws in the
            // built-in bitmap font.
            loaded.fonts.names = Default::default();
            loaded
        },
        start: load_start_position(files.as_ref()),
        index,
        files,
    };
    let _ = &game.files;

    install_panic_capture();
    let mut report = SweepReport {
        target_name: target.label.clone(),
        ticks_per_map: options.ticks,
        ..SweepReport::default()
    };
    println!(
        "== sweep_maps: {} ({} maps, {} ticks each) ==",
        target.label,
        maps.len(),
        options.ticks
    );
    for (map_id, file) in &maps {
        let result = sweep_map(&game, *map_id, file, options.ticks);
        print_result(&result);
        report.maps_swept += 1;
        report.total_operations += result.operations;
        let failed = !result.issues.is_empty();
        report.maps_failed += usize::from(failed);
        report.results.push(result);
        if failed && !options.continue_on_error {
            println!("stopping at the first failing map (--continue-on-error sweeps on)");
            break;
        }
    }
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    println!(
        "{} maps swept, {} failed, {} commands run, {} ms",
        report.maps_swept, report.maps_failed, report.total_operations, report.duration_ms
    );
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
    fn options_read_their_numbers() {
        let parse = |args: &[&str]| {
            let raw: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            Args::parse(
                &raw,
                &["--max-maps", "--ticks"],
                &["--continue-on-error"],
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
        assert!(parse(&["--ticks", "many"]).is_err());
        assert!(parse(&["--ticks"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }
}
