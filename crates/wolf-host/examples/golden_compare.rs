// crates/wolf-host/examples/golden_compare.rs
//! Gold-master comparison: replays a capture script headlessly and diffs the
//! engine's frames against the goldens the native Windows `Game.exe` produced
//! for the same script (`tools/golden_capture.py`).
//!
//! ```text
//! cargo run -p wolf-host --example golden_compare -- [--target sample|mf|v3|mayoroba]...
//!     [--script FILE] [--goldens DIR] [--print-plan]
//! ```
//!
//! Without `--target` all four reference games run. A target whose `.targets/`
//! folder, goldens or script is missing is skipped, so the recipe passes on a
//! checkout without the games. Exits 1 if a checkpoint is over its scene-class
//! budget (`golden_support`) or the state oracle finds a mismatch.
//!
//! Tick mapping, shared with the capture driver: the game runs at 60 Hz, so a
//! wait of `ms` is `(ms * 60 + 500) / 1000` ticks, and a `tap` holds its
//! key `hold_ms` (default `tap_hold_ms`, 100) and releases it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::{
    InputSnapshot, MemorySaves, RecordingAudio, SaveData, SaveFiles, Saves, VariableStore,
};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

// Each example uses part of the shared golden helpers.
#[allow(dead_code)]
#[path = "golden_support/mod.rs"]
mod golden_support;
use golden_support::{SceneClass, diff_images, frame_image, save_image};

const TARGETS_DIR: &str = ".targets";
const SCRIPTS_DIR: &str = "tools/golden_capture/scripts";
/// Reference games: the alias and the `.targets/` folder.
const TARGETS: [(&str, &str); 4] = [
    ("sample", "wolf_game"),
    ("mf", "mad_father"),
    ("v3", "wolf_game_v3"),
    ("mayoroba", "mayoroba"),
];
const TICK_HZ: u64 = 60;
const DEFAULT_TAP_HOLD_MS: u32 = 100;
/// The most ticks the replay waits for a first picture.
const SYNC_LIMIT: u32 = 600;
/// Ticks the replay runs after its first picture before the script's clock starts.
/// The native clock starts when the capture driver's polling sees the window's first
/// picture, a few frames after it is drawn; the animation counters (water autotiles)
/// had run that much longer. A sweep (`--pre-ticks`) found 10..=20 ticks make the Sample
/// Game's and the v3 sample's first map match the native frame exactly (0 px), and 0..=6
/// and 30..=90 not; 15 is the middle. It moves no checkpoint of a v2.x Wolf game (map-bound
/// animations start on arrival) and a Wolf game's static scenes.
const NATIVE_SYNC_LAG_TICKS: u32 = 15;

type Step<T = ()> = Result<T, String>;

/// Milliseconds to 60 Hz ticks, rounding half up (the capture driver's mapping,
/// `(ms * 60 + 500) / 1000` in integers).
fn ms_to_ticks(ms: u32) -> u32 {
    u32::try_from((u64::from(ms) * TICK_HZ + 500) / 1000).unwrap_or(u32::MAX)
}

// ---------------------------------------------------------------------------
// Script
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Wait(u32),
    KeyDown(String),
    KeyUp(String),
    Tap(String, u32),
    /// A checkpoint of a scene class, and for `text` the glyphs the scene
    /// shows (`golden_support::GLYPH_INK_BUDGET`).
    Checkpoint(String, SceneClass, usize),
    /// Compare the engine's V / S with the `.sav` Game.exe wrote (replay-only).
    Oracle(String),
}

#[derive(Debug)]
struct Script {
    steps: Vec<Op>,
}

/// One `key = value` pair of the script's TOML subset: strings and integers.
fn parse_value(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('"') {
        let end = inner.find('"').ok_or("unterminated string")?;
        return Ok(Value::Str(inner[..end].to_owned()));
    }
    let number = raw.split('#').next().unwrap_or("").trim();
    number
        .parse::<u32>()
        .map(Value::Int)
        .map_err(|_| format!("unsupported value {raw:?}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Str(String),
    Int(u32),
}

/// Parses the capture scripts: top-level keys, then `[[step]]` tables with one
/// operation each (`wait_ms`, `key_down`, `key_up`, `tap`, `checkpoint`).
fn parse_script(text: &str) -> Step<Script> {
    let mut tap_hold_ms = DEFAULT_TAP_HOLD_MS;
    let mut tables: Vec<Vec<(String, Value)>> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[step]]" {
            tables.push(Vec::new());
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("line {}: expected key = value", n + 1))?;
        let value = parse_value(value).map_err(|why| format!("line {}: {why}", n + 1))?;
        match tables.last_mut() {
            Some(table) => table.push((key.trim().to_owned(), value)),
            None if key.trim() == "tap_hold_ms" => {
                if let Value::Int(ms) = value {
                    tap_hold_ms = ms;
                }
            }
            None => {}
        }
    }
    let mut steps = Vec::new();
    for (index, table) in tables.iter().enumerate() {
        let get = |key: &str| table.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let text_of = |key: &str| match get(key) {
            Some(Value::Str(text)) => Some(text.clone()),
            _ => None,
        };
        // `only = "native"` steps are Game.exe's alone: a numbered divergence of
        // the engine, skipped here so the checkpoints after it stay comparable.
        match text_of("only").as_deref() {
            Some("native") => continue,
            Some("engine") | None => {}
            Some(other) => return Err(format!("step {}: bad only {other:?}", index + 1)),
        }
        let op = if let Some(Value::Int(ms)) = get("wait_ms") {
            Op::Wait(*ms)
        } else if let Some(key) = text_of("key_down") {
            Op::KeyDown(key)
        } else if let Some(key) = text_of("key_up") {
            Op::KeyUp(key)
        } else if let Some(key) = text_of("tap") {
            let hold = match get("hold_ms") {
                Some(Value::Int(ms)) => *ms,
                _ => tap_hold_ms,
            };
            Op::Tap(key, hold)
        } else if let Some(file) = text_of("oracle") {
            Op::Oracle(file)
        } else if let Some(name) = text_of("checkpoint") {
            let class = text_of("class").unwrap_or_else(|| "static".to_owned());
            let class = SceneClass::parse(&class)
                .ok_or_else(|| format!("step {}: unknown class {class:?}", index + 1))?;
            let glyphs = match get("glyphs") {
                Some(Value::Int(glyphs)) => usize::try_from(*glyphs).unwrap_or(usize::MAX),
                _ => 0,
            };
            if glyphs > 0 && class != SceneClass::Text {
                return Err(format!(
                    "step {}: glyphs belong to the text class only",
                    index + 1
                ));
            }
            Op::Checkpoint(name, class, glyphs)
        } else {
            return Err(format!("step {}: no known operation", index + 1));
        };
        steps.push(op);
    }
    Ok(Script { steps })
}

/// Applies a key's held state to the snapshot, as the desktop's input map does.
fn set_key(input: &mut InputSnapshot, key: &str, held: bool) -> Step {
    let dom = match key {
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "z" => "KeyZ",
        "x" => "KeyX",
        "c" => "KeyC",
        "enter" => "Enter",
        "space" => "Space",
        "esc" => "Escape",
        "shift" => "ShiftLeft",
        other => return Err(format!("unknown key {other:?}")),
    };
    if let Some(dik) = wolf_core::dik_code(dom) {
        input.keys.set(dik, held);
    }
    let field = match key {
        "up" => &mut input.up,
        "down" => &mut input.down,
        "left" => &mut input.left,
        "right" => &mut input.right,
        "z" | "enter" | "space" => &mut input.action,
        "x" | "esc" => &mut input.cancel,
        _ => &mut input.sub,
    };
    *field = held;
    Ok(())
}

/// The plan as `(tick, text)` rows: the capture driver's `ticks` output.
fn plan_rows(script: &Script) -> Vec<(u32, String)> {
    let mut rows = Vec::new();
    let mut tick = 0;
    for op in &script.steps {
        match op {
            Op::Wait(ms) => {
                rows.push((tick, format!("wait {ms} ms")));
                tick += ms_to_ticks(*ms);
            }
            Op::Tap(key, hold) => {
                rows.push((tick, format!("tap {key} ({} ticks)", ms_to_ticks(*hold))));
                tick += ms_to_ticks(*hold);
            }
            Op::Checkpoint(name, class, _) => {
                rows.push((tick, format!("checkpoint {name} [{}]", class.label())));
            }
            Op::Oracle(file) => rows.push((tick, format!("oracle {file}"))),
            Op::KeyDown(key) => rows.push((tick, format!("key_down {key}"))),
            Op::KeyUp(key) => rows.push((tick, format!("key_up {key}"))),
        }
    }
    rows.push((tick, "end".to_owned()));
    rows
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

struct Options {
    targets: Vec<String>,
    script: Option<PathBuf>,
    goldens: Option<PathBuf>,
    print_plan: bool,
    /// Lists the pictures on screen at each checkpoint (diagnosing a blank frame).
    pictures: bool,
    /// Writes the diff mask of every differing checkpoint, passing ones too,
    /// and lists the bounding boxes of its red clusters.
    masks: bool,
    /// Ticks run after the first picture before the script's clock starts
    /// (default `NATIVE_SYNC_LAG_TICKS`; the flag probes other offsets).
    pre_ticks: u32,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        targets: Vec::new(),
        script: None,
        goldens: None,
        print_plan: false,
        pictures: false,
        masks: false,
        pre_ticks: NATIVE_SYNC_LAG_TICKS,
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let mut value = |what: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{what} needs a value"))
        };
        match flag.as_str() {
            "--target" => options.targets.push(value("--target")?),
            "--script" => options.script = Some(PathBuf::from(value("--script")?)),
            "--goldens" => options.goldens = Some(PathBuf::from(value("--goldens")?)),
            "--print-plan" => options.print_plan = true,
            "--pictures" => options.pictures = true,
            "--masks" => options.masks = true,
            "--pre-ticks" => {
                options.pre_ticks = value("--pre-ticks")?
                    .parse()
                    .map_err(|_| "--pre-ticks needs a number".to_owned())?;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if options.targets.is_empty() {
        options.targets = TARGETS
            .iter()
            .map(|(alias, _)| (*alias).to_owned())
            .collect();
    }
    Ok(options)
}

fn target_folder(alias: &str) -> Option<&'static str> {
    TARGETS
        .iter()
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| *folder)
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Pass,
    Fail,
    /// A report-only class (`particles`): the diff is shown, nothing is judged.
    Report,
    /// Over budget, but the native captures differ from each other by more than the
    /// budget: the golden itself is not reproducible, so the miss proves nothing.
    NonDeterministic,
    NoGolden,
}

struct Outcome {
    target: String,
    name: String,
    class: SceneClass,
    /// [`SceneClass::budget_for`] the checkpoint's glyphs.
    budget: Option<usize>,
    differing: usize,
    verdict: Verdict,
    /// Run-to-run pixel differences of the native captures, when measured.
    jitter: Option<usize>,
    mask: Option<PathBuf>,
    /// The engine's map and hero tile at the checkpoint, for diagnosing diffs.
    engine_at: String,
    /// The fewest pixels the engine's frame differs by from any native run: how
    /// close it came to the native phase it might have been captured in.
    best_run: Option<usize>,
    /// Layout probe of the diff (only for diffs over budget).
    probe: Option<String>,
    /// Bounding boxes of the diff's pixel clusters (`--masks`).
    clusters: Vec<String>,
}

/// Side of the grid cells [`diff_clusters`] groups the differing pixels by.
const CLUSTER_CELL: u32 = 8;

/// The differing (red) pixels of `mask` grouped into clusters of touching
/// [`CLUSTER_CELL`]-sized cells: `N px in (x0,y0)-(x1,y1)` per cluster, the
/// largest first.
fn diff_clusters(mask: &image::RgbaImage) -> Vec<String> {
    let is_diff = |x: u32, y: u32| mask.get_pixel(x, y).0 == [255, 0, 0, 255];
    let (cols, rows) = (
        mask.width().div_ceil(CLUSTER_CELL),
        mask.height().div_ceil(CLUSTER_CELL),
    );
    let index = |cx: u32, cy: u32| (cy * cols + cx) as usize;
    let mut counts = vec![0usize; (cols * rows) as usize];
    for (x, y, _) in mask.enumerate_pixels().filter(|&(x, y, _)| is_diff(x, y)) {
        counts[index(x / CLUSTER_CELL, y / CLUSTER_CELL)] += 1;
    }
    let mut seen = vec![false; counts.len()];
    let mut clusters = Vec::new();
    for (start_y, start_x) in (0..rows).flat_map(|y| (0..cols).map(move |x| (y, x))) {
        if counts[index(start_x, start_y)] == 0 || seen[index(start_x, start_y)] {
            continue;
        }
        let (mut pixels, mut min, mut max) = (0, (u32::MAX, u32::MAX), (0, 0));
        let mut stack = vec![(start_x, start_y)];
        seen[index(start_x, start_y)] = true;
        while let Some((cx, cy)) = stack.pop() {
            pixels += counts[index(cx, cy)];
            min = (min.0.min(cx), min.1.min(cy));
            max = (max.0.max(cx), max.1.max(cy));
            for (nx, ny) in (cy.saturating_sub(1)..=(cy + 1).min(rows - 1)).flat_map(|ny| {
                (cx.saturating_sub(1)..=(cx + 1).min(cols - 1)).map(move |nx| (nx, ny))
            }) {
                if counts[index(nx, ny)] > 0 && !seen[index(nx, ny)] {
                    seen[index(nx, ny)] = true;
                    stack.push((nx, ny));
                }
            }
        }
        // Tight pixel bounds of the cluster's cells.
        let (x0, y0) = (min.0 * CLUSTER_CELL, min.1 * CLUSTER_CELL);
        let (x1, y1) = (
            ((max.0 + 1) * CLUSTER_CELL).min(mask.width()),
            ((max.1 + 1) * CLUSTER_CELL).min(mask.height()),
        );
        let bounds = (x0..x1)
            .flat_map(|x| (y0..y1).map(move |y| (x, y)))
            .filter(|&(x, y)| is_diff(x, y))
            .fold((u32::MAX, u32::MAX, 0, 0), |b, (x, y)| {
                (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))
            });
        clusters.push((
            pixels,
            format!(
                "{pixels} px in ({},{})-({},{})",
                bounds.0, bounds.1, bounds.2, bounds.3
            ),
        ));
    }
    clusters.sort_by_key(|cluster| std::cmp::Reverse(cluster.0));
    clusters.into_iter().map(|(_, text)| text).collect()
}

/// The `max_px` jitter the capture driver measured for each checkpoint
/// (`goldens/jitter.tsv`: name, class, `max_px`, deterministic).
fn read_jitter(goldens: &Path) -> Vec<(String, usize)> {
    let Ok(text) = std::fs::read_to_string(goldens.join("jitter.tsv")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let name = cols.next()?;
            let max = cols.nth(1)?.parse().ok()?;
            Some((name.to_owned(), max))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Replay
// ---------------------------------------------------------------------------

/// The engine's V / S against the `.sav` Game.exe wrote, at one point of the replay.
struct OracleResult {
    /// Which capture the save came from: `golden` (the promoted run) or `run N`.
    source: String,
    file: String,
    tick: u64,
    /// The engine side is the save its own command 220 wrote, not the live
    /// variables at `tick` ([`engine_variables`]).
    snapshot: bool,
    numbers: usize,
    strings: usize,
    /// Non-zero numbers in the save, and in the engine's whole store.
    native_nonzero: usize,
    engine_nonzero: usize,
    /// `V[n]` / `S[n]` lines where the engine differs from the save.
    mismatches: Vec<String>,
    /// Why nothing was compared (no save, unreadable, no variable store).
    unavailable: Option<String>,
}

/// The variables the engine is compared by, and whether they are its own save.
///
/// Game.exe writes a `.sav` where the game's own command 220 runs (a v2.x Wolf game's
/// `AutoSave.sav` at the end of the nursery intro event), so the file is the
/// state at that command, not at the oracle step several events later. When
/// the engine's 220 wrote `Save/<file>` into `saves`, that snapshot is what
/// the save is compared with; otherwise (no 220 yet, or a file that is not a
/// save) the live store is.
fn engine_variables(
    live: &VariableStore,
    saves: &MemorySaves,
    file: &str,
) -> (VariableStore, bool) {
    saves
        .file(&format!("Save/{file}"))
        .and_then(|bytes| SaveData::from_bytes(&bytes))
        .map_or_else(|| (live.clone(), false), |data| (data.variables, true))
}

/// Reads `file` from the goldens' `Save/` and compares every number and string
/// variable it holds with the engine's. Map-event self variables, system
/// variables and the common events' self variables are not compared: the
/// numbers and strings of `NativeSave::parse_variables` are what a save holds
/// for them.
fn run_oracle(
    host: &EngineHost,
    saves: &MemorySaves,
    path: &Path,
    source: &str,
    file: &str,
    tick: u64,
) -> OracleResult {
    let (engine, snapshot) = engine_variables(&host.events.world.variables, saves, file);
    let mut result = OracleResult {
        source: source.to_owned(),
        file: file.to_owned(),
        tick,
        snapshot,
        numbers: 0,
        strings: 0,
        native_nonzero: 0,
        engine_nonzero: engine.globals.values().filter(|&&value| value != 0).count(),
        mismatches: Vec::new(),
        unavailable: None,
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            result.unavailable = Some(format!("{}: {error}", path.display()));
            return result;
        }
    };
    // The strings of a native save are in the game's text encoding (inferred).
    let parsed = wolf_core::save::NativeSave::parse(&bytes)
        .map(|save| save.with_encoding(host.events.world.text_encoding))
        .map_err(|error| error.to_string())
        .and_then(|save| save.parse_variables().map_err(|error| error.to_string()));
    let native = match parsed {
        Ok((native, _commons)) => native,
        Err(why) => {
            result.unavailable = Some(format!("{}: {why}", path.display()));
            return result;
        }
    };
    let engine = &engine;
    let mut numbers: Vec<_> = native.globals.iter().collect();
    numbers.sort_unstable();
    for (&n, &value) in numbers {
        result.numbers += 1;
        result.native_nonzero += usize::from(value != 0);
        let ours = engine.globals.get(&n).copied().unwrap_or(0);
        if ours != value {
            result
                .mismatches
                .push(format!("V[{n}] native {value}, engine {ours}"));
        }
    }
    let mut strings: Vec<_> = native.strings.iter().collect();
    strings.sort_unstable();
    for (&n, value) in strings {
        result.strings += 1;
        let ours = engine.strings.get(&n).map_or("", String::as_str);
        if ours != value {
            result
                .mismatches
                .push(format!("S[{n}] native {value:?}, engine {ours:?}"));
        }
    }
    // An empty comparison must not read as agreement.
    if result.numbers + result.strings == 0 && result.unavailable.is_none() {
        result.unavailable = Some(format!(
            "{}: NativeSave read no variables from this save",
            path.display()
        ));
    }
    result
}

struct Replay {
    /// Oracle steps the script has.
    oracle_steps: usize,
    /// Ticks the replay ran before its clock started (the first picture).
    sync: u32,
    oracles: Vec<OracleResult>,
    checkpoints: Vec<(String, SceneClass, usize, image::RgbaImage, String)>,
    ticks: u64,
}

fn boot(data_dir: &Path) -> EngineHost {
    let audio = RecordingAudio::new();
    let files = open_dir_files(data_dir);
    let mut host = EngineHost::new(AssetLoader::load_from(Some(Rc::clone(&files))));
    host.set_audio(Box::new(audio));
    host.use_system_fonts();
    host.use_high_res_ui();
    // Game.exe walks in the unit of Game.dat's settings byte 8; the
    // whole-tile default would put a half-tile start on the wrong rows.
    host.use_game_step_unit();
    host
}

/// The mean of R, G and B over every 8th pixel in each direction: the capture
/// driver's "is there a picture yet" measure of the native window.
fn mean_level(image: &image::RgbaImage) -> f64 {
    let (mut sum, mut count) = (0u64, 0u64);
    for y in (0..image.height()).step_by(8) {
        for x in (0..image.width()).step_by(8) {
            let pixel = image.get_pixel(x, y);
            sum += u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]);
            count += 1;
        }
    }
    sum as f64 / (3 * count.max(1)) as f64
}

/// Ticks before the first frame with a picture (mean level above 0.5), at most
/// `SYNC_LIMIT`. The capture driver starts the script's clock at the native
/// window's first such frame, so the replay starts its own there too: both then
/// count from the game's first drawn frame, and animation phases agree.
fn sync_first_frame(host: &mut EngineHost) -> u32 {
    for tick in 0..SYNC_LIMIT {
        host.render();
        if mean_level(&frame_image(host.presentation())) > 0.5 {
            return tick;
        }
        host.step();
    }
    SYNC_LIMIT
}

fn replay(data_dir: &Path, goldens: &Path, script: &Script, options: &Options) -> Step<Replay> {
    let mut host = boot(data_dir);
    let mut oracles = Vec::new();
    let mut oracle_steps = 0;
    let mut input = InputSnapshot::default();
    let mut checkpoints = Vec::new();
    // The game's own saves (command 220) stay in memory: the oracle compares
    // against what the engine wrote, and no file reaches the disk.
    let saves = MemorySaves::new();
    host.events.world.saves = Saves::new(Rc::new(saves.clone()) as Rc<dyn SaveFiles>);
    let sync = sync_first_frame(&mut host);
    for _ in 0..options.pre_ticks {
        host.step();
    }
    let list_pictures = options.pictures;
    let mut ticks = 0u64;
    let run = |host: &mut EngineHost, input: &InputSnapshot, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            host.input = *input;
            let before = host.player.position();
            host.step();
            *ticks += 1;
            if list_pictures && host.player.position() != before {
                println!(
                    "  hero moved at tick {}: {:?} -> {:?} (map {}, busy {}, scope {:?}, forced route {}, {:?} steps of {} unit(s))",
                    *ticks,
                    before,
                    host.player.position(),
                    host.events.map_id,
                    host.events.is_busy(),
                    host.events.interpreter.scope(),
                    host.events.hero.has_forced_route(),
                    host.events.step_unit,
                    host.events.hero.step_units
                );
            }
        }
    };
    for op in &script.steps {
        match op {
            Op::Wait(ms) => run(&mut host, &input, ms_to_ticks(*ms), &mut ticks),
            Op::KeyDown(key) => set_key(&mut input, key, true)?,
            Op::KeyUp(key) => set_key(&mut input, key, false)?,
            Op::Tap(key, hold) => {
                set_key(&mut input, key, true)?;
                run(&mut host, &input, ms_to_ticks(*hold), &mut ticks);
                set_key(&mut input, key, false)?;
            }
            Op::Oracle(file) => {
                oracle_steps += 1;
                // The promoted run's save first, then every captured run's own.
                let mut sources = vec![("golden".to_owned(), goldens.join("Save").join(file))];
                let mut runs: Vec<_> = std::fs::read_dir(goldens.join("runs"))
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .map(|run| run.path())
                    .collect();
                runs.sort();
                for run in runs {
                    let label = run
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    sources.push((label, run.join("Save").join(file)));
                }
                for (source, path) in sources {
                    if path.is_file() {
                        oracles.push(run_oracle(&host, &saves, &path, &source, file, ticks));
                    }
                }
            }
            Op::Checkpoint(name, class, glyphs) => {
                host.render();
                let at = format!(
                    "map {} ({}, {}) {:?}, step {} ticks; busy {}, tone {:?}, frozen {}",
                    host.events.map_id,
                    host.player.tile_x,
                    host.player.tile_y,
                    host.player.facing,
                    host.player.step_duration,
                    host.events.is_busy(),
                    host.events.world.screen_tone.offsets(),
                    host.events.world.screen_transition.frozen
                );
                if list_pictures {
                    println!("  pictures at {name}:");
                    for (id, picture) in host.events.world.pictures.iter() {
                        let source = match &picture.source {
                            wolf_core::picture::PictureSource::File(file) => file.clone(),
                            wolf_core::picture::PictureSource::Text(text) => {
                                format!("text {:?}", text.plain())
                            }
                            wolf_core::picture::PictureSource::Window {
                                file,
                                width,
                                height,
                            } => {
                                format!("window {file} {width}x{height}")
                            }
                        };
                        println!(
                            "    {id}: {source} blend {:?} z {} divisions {:?} pattern {} (shown {}) {:?}",
                            picture.blend,
                            picture.z_order,
                            picture.divisions,
                            picture.pattern,
                            picture.shown_pattern(),
                            picture.look
                        );
                    }
                }
                if list_pictures {
                    let hero = &host.events.hero;
                    println!(
                        "  hero at {name}: tile ({}, {}) half {:?} {:?}, graphic {} ({:?}), opacity {}, idle effects {}",
                        host.player.tile_x,
                        host.player.tile_y,
                        host.player.position(),
                        host.player.facing,
                        host.player_texture.is_some(),
                        host.events.world.party.leader(),
                        hero.opacity,
                        hero.effects.is_idle()
                    );
                    println!(
                        "    busy {}, running {}, key permissions {:?}, input down {}",
                        host.events.is_busy(),
                        host.events.interpreter.is_running(),
                        host.events.world.key_permissions,
                        input.down
                    );
                    for actor in &host.events.actors {
                        println!(
                            "    event {:?}: {:?} page {:?} opacity {}",
                            actor.event_id,
                            actor.position(),
                            actor.page,
                            actor.opacity
                        );
                    }
                }
                checkpoints.push((
                    name.clone(),
                    *class,
                    *glyphs,
                    frame_image(host.presentation()),
                    at,
                ));
            }
        }
    }
    Ok(Replay {
        oracle_steps,
        sync,
        oracles,
        checkpoints,
        ticks,
    })
}

// ---------------------------------------------------------------------------
// Per-target run
// ---------------------------------------------------------------------------

enum TargetRun {
    Skipped(String),
    Done(Vec<Outcome>, Box<Replay>),
}

fn run_target(alias: &str, options: &Options) -> Step<TargetRun> {
    let folder = target_folder(alias).ok_or_else(|| format!("unknown target {alias:?}"))?;
    let root = Path::new(TARGETS_DIR).join(folder);
    let data_dir = root.join("Data");
    if !data_dir.is_dir() {
        return Ok(TargetRun::Skipped(format!(
            "{} not found",
            data_dir.display()
        )));
    }
    let goldens = options
        .goldens
        .clone()
        .unwrap_or_else(|| root.join("goldens"));
    if !goldens.is_dir() {
        return Ok(TargetRun::Skipped(format!(
            "no goldens in {} (run `just golden-capture {alias} {alias}` on Windows)",
            goldens.display()
        )));
    }
    let script_path = options
        .script
        .clone()
        .unwrap_or_else(|| Path::new(SCRIPTS_DIR).join(format!("{alias}.toml")));
    let text = std::fs::read_to_string(&script_path)
        .map_err(|error| format!("{}: {error}", script_path.display()))?;
    let script = parse_script(&text).map_err(|why| format!("{}: {why}", script_path.display()))?;
    if options.print_plan {
        for (tick, row) in plan_rows(&script) {
            println!("{tick:>7}  {row}");
        }
    }
    let replayed = replay(&data_dir, &goldens, &script, options)?;
    let jitter = read_jitter(&goldens);
    let renders = root.join("renders/gold");
    let diffs = root.join("renders/diff");
    let mut outcomes = Vec::new();
    for (name, class, glyphs, actual, at) in &replayed.checkpoints {
        save_image(&renders.join(format!("{name}.png")), actual)?;
        let golden_path = goldens.join(format!("{name}.png"));
        let jitter = jitter.iter().find(|(n, _)| n == name).map(|(_, px)| *px);
        let mut outcome = Outcome {
            target: alias.to_owned(),
            name: name.clone(),
            class: *class,
            budget: class.budget_for(*glyphs),
            differing: 0,
            verdict: Verdict::NoGolden,
            jitter,
            mask: None,
            engine_at: at.clone(),
            best_run: None,
            probe: None,
            clusters: Vec::new(),
        };
        if golden_path.is_file() {
            let golden = image::open(&golden_path)
                .map_err(|error| format!("{}: {error}", golden_path.display()))?
                .to_rgba8();
            let (differing, mask) = diff_images(actual, &golden);
            outcome.differing = differing;
            outcome.best_run = best_run_diff(&goldens, name, actual);
            outcome.verdict = match outcome.budget {
                None => Verdict::Report,
                Some(budget) if differing <= budget => Verdict::Pass,
                Some(budget) if jitter.is_some_and(|px| px > budget) => Verdict::NonDeterministic,
                Some(_) => Verdict::Fail,
            };
            if outcome.verdict != Verdict::Pass {
                outcome.probe = golden_support::shift_probe(actual, &golden).map(|probe| {
                    let shift = if probe.shifted_before == 0 {
                        "no shift of +-4 px helps".to_owned()
                    } else {
                        format!(
                            "native offset ({},{}) cuts {} -> {} px",
                            probe.best_shift.0,
                            probe.best_shift.1,
                            probe.shifted_before,
                            probe.shifted_after
                        )
                    };
                    format!(
                        "{} dense tile(s), {} px in ({},{})-({},{}); {shift}",
                        probe.dense_tiles,
                        probe.dense_pixels,
                        probe.bbox.0,
                        probe.bbox.1,
                        probe.bbox.2,
                        probe.bbox.3
                    )
                });
            }
            if outcome.verdict != Verdict::Pass || (options.masks && differing > 0) {
                let path = diffs.join(format!("{name}_gold_diff.png"));
                save_image(&path, &mask)?;
                outcome.mask = Some(path);
            }
            if options.masks {
                outcome.clusters = diff_clusters(&mask);
            }
        }
        outcomes.push(outcome);
    }
    Ok(TargetRun::Done(outcomes, Box::new(replayed)))
}

/// The smallest diff of `actual` against any captured native run of checkpoint `name`.
fn best_run_diff(goldens: &Path, name: &str, actual: &image::RgbaImage) -> Option<usize> {
    let runs = std::fs::read_dir(goldens.join("runs")).ok()?;
    runs.filter_map(Result::ok)
        .filter_map(|run| image::open(run.path().join(format!("{name}.png"))).ok())
        .map(|golden| diff_images(actual, &golden.to_rgba8()).0)
        .min()
}

/// Prints one oracle comparison; the number of failures it counts (0 or 1).
fn print_oracle(alias: &str, oracle: &OracleResult, previous: &mut Vec<String>) -> usize {
    const SHOWN: usize = 25;
    if let Some(why) = &oracle.unavailable {
        println!(
            "[oracle] {alias} {} ({}) at tick {}: not compared ({why})",
            oracle.file, oracle.source, oracle.tick
        );
        return 0;
    }
    println!(
        "[oracle] {alias} {} ({}) at tick {}{}: {} number(s) and {} string(s) compared, {} mismatch(es) \
         (non-zero numbers: save {}, engine {})",
        oracle.file,
        oracle.source,
        oracle.tick,
        if oracle.snapshot {
            " against the engine's own save"
        } else {
            ""
        },
        oracle.numbers,
        oracle.strings,
        oracle.mismatches.len(),
        oracle.native_nonzero,
        oracle.engine_nonzero
    );
    if !oracle.mismatches.is_empty() && *previous == oracle.mismatches {
        println!("           (the same mismatches as above)");
    } else {
        for line in oracle.mismatches.iter().take(SHOWN) {
            println!("           {line}");
        }
        if oracle.mismatches.len() > SHOWN {
            println!("           ... {} more", oracle.mismatches.len() - SHOWN);
        }
    }
    previous.clone_from(&oracle.mismatches);
    usize::from(!oracle.mismatches.is_empty())
}

fn print_outcomes(outcomes: &[Outcome]) {
    println!(
        "{:<9} {:<28} {:<10} {:>9} {:>8} {:>8}  verdict",
        "target", "checkpoint", "class", "px diff", "budget", "jitter"
    );
    for o in outcomes {
        let budget = o.budget.map_or_else(|| "-".to_owned(), |b| b.to_string());
        let jitter = o.jitter.map_or_else(|| "-".to_owned(), |j| j.to_string());
        let verdict = match o.verdict {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::Report => "report-only",
            Verdict::NonDeterministic => "NONDET",
            Verdict::NoGolden => "no golden",
        };
        let diff = if o.verdict == Verdict::NoGolden {
            "-".to_owned()
        } else {
            o.differing.to_string()
        };
        println!(
            "{:<9} {:<28} {:<10} {:>9} {:>8} {:>8}  {verdict}{}",
            o.target,
            o.name,
            o.class.label(),
            diff,
            budget,
            jitter,
            o.mask
                .as_ref()
                .map_or(String::new(), |m| format!("  mask {}", m.display()))
        );
        println!("{:<9} {:<28} engine at {}", "", "", o.engine_at);
        if o.verdict != Verdict::Pass {
            let best = o
                .best_run
                .map_or_else(|| "-".to_owned(), |px| px.to_string());
            println!("{:<9} {:<28} best native run {best} px", "", "");
        }
        if let Some(probe) = &o.probe {
            println!("{:<9} {:<28} {probe}", "", "");
        }
        for cluster in &o.clusters {
            println!("{:<9} {:<28} cluster {cluster}", "", "");
        }
    }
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
    let mut outcomes = Vec::new();
    let mut errors = 0;
    let mut oracle_failures = 0;
    let mut skipped = BTreeSet::new();
    for alias in &options.targets {
        match run_target(alias, &options) {
            Ok(TargetRun::Skipped(why)) => {
                println!("[SKIP] {alias}: {why}");
                skipped.insert(alias.clone());
            }
            Ok(TargetRun::Done(done, replayed)) => {
                println!(
                    "[{alias}] replayed {} ticks after {} to the first picture, {} checkpoint(s)",
                    replayed.ticks,
                    replayed.sync,
                    done.len()
                );
                outcomes.extend(done);
                let mut previous = Vec::new();
                for oracle in &replayed.oracles {
                    oracle_failures += print_oracle(alias, oracle, &mut previous);
                }
                // No readable save at all: the oracle had nothing to compare.
                if replayed.oracle_steps > 0
                    && replayed.oracles.iter().all(|o| o.unavailable.is_some())
                {
                    println!("[oracle] {alias}: no readable save to compare");
                    oracle_failures += 1;
                }
            }
            Err(why) => {
                eprintln!("[ERROR] {alias}: {why}");
                errors += 1;
            }
        }
    }
    if !outcomes.is_empty() {
        println!();
        print_outcomes(&outcomes);
    }
    let failed = outcomes
        .iter()
        .filter(|o| o.verdict == Verdict::Fail)
        .count();
    let passed = outcomes
        .iter()
        .filter(|o| o.verdict == Verdict::Pass)
        .count();
    println!(
        "\n{passed} passed, {failed} failed, {} report-only, {} non-deterministic, {oracle_failures} oracle failure(s), {} skipped target(s), {errors} error(s)",
        outcomes
            .iter()
            .filter(|o| o.verdict == Verdict::Report)
            .count(),
        outcomes
            .iter()
            .filter(|o| o.verdict == Verdict::NonDeterministic)
            .count(),
        skipped.len()
    );
    if failed == 0 && errors == 0 && oracle_failures == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkpoint_declares_the_glyphs_of_its_text() {
        let script = parse_script(
            "[[step]]\ncheckpoint = \"a\"\nclass = \"text\"\nglyphs = 25\n\
             [[step]]\ncheckpoint = \"b\"\nclass = \"text\"\n",
        )
        .unwrap();
        assert_eq!(
            script.steps,
            [
                Op::Checkpoint("a".to_owned(), SceneClass::Text, 25),
                Op::Checkpoint("b".to_owned(), SceneClass::Text, 0),
            ]
        );
    }

    /// A store with `V[7] = value`.
    fn store(value: i32) -> VariableStore {
        let mut variables = VariableStore::default();
        variables.globals.insert(7, value);
        variables
    }

    #[test]
    fn the_engine_is_compared_by_its_own_save_when_a_220_wrote_one() {
        // a v2.x Wolf game writes `Save/AutoSave.sav` with `220 [0, S3]` at the
        // end of the nursery intro event; the events after it change the live
        // variables the oracle step would otherwise read (V[7] here).
        let saves = MemorySaves::new();
        let at_220 = SaveData {
            variables: store(0),
            ..SaveData::default()
        };
        assert!(saves.write("Save/AutoSave.sav", &at_220.to_bytes()));
        let (variables, snapshot) = engine_variables(&store(13), &saves, "AutoSave.sav");
        assert!(snapshot);
        assert_eq!(variables.globals.get(&7), Some(&0));
    }

    #[test]
    fn the_engine_is_compared_live_without_a_save_of_its_own() {
        let saves = MemorySaves::new();
        let (variables, snapshot) = engine_variables(&store(13), &saves, "AutoSave.sav");
        assert!(!snapshot);
        assert_eq!(variables.globals.get(&7), Some(&13));
        // A file that is not a save does not count either.
        assert!(saves.write("Save/AutoSave.sav", b"not a save"));
        let (variables, snapshot) = engine_variables(&store(13), &saves, "AutoSave.sav");
        assert!(!snapshot);
        assert_eq!(variables.globals.get(&7), Some(&13));
    }

    #[test]
    fn glyphs_belong_to_text_scenes_only() {
        let error = parse_script("[[step]]\ncheckpoint = \"a\"\nclass = \"static\"\nglyphs = 3\n")
            .unwrap_err();
        assert!(error.contains("glyphs"), "{error}");
    }
}
