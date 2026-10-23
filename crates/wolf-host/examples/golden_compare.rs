// crates/wolf-host/examples/golden_compare.rs
//! Gold-master comparison: replays a capture script headlessly and diffs the
//! engine's frames against the goldens the native Windows `Game.exe` produced
//! for the same script (`tools/golden_capture.py`).
//!
//! ```text
//! cargo run -p wolf-host --example golden_compare -- [--target sample|mf|v3|mayoroba]...
//!     [--script FILE] [--goldens DIR] [--print-plan] [--tick-sweep NAME:FIRST:LAST]
//!     [--shift-clusters NAME[,NAME]]
//! ```
//!
//! A checkpoint step with `residual = N` is a known difference: it is judged against N px, the px measured when the mark
//! was set plus a 10 % margin (rounded up), instead of its class budget. Within N it reports
//! `RESIDUAL (px, cap N)` and does not fail the run; above N it fails, whether or not the
//! native runs agree. Checkpoints without the key are strict (class budget; over budget with
//! disagreeing native runs is NONDET, report-only). The oracle's run-dependent variables
//! (V[0..3] and V[44]) are listed as such and are not failures.
//!
//! Without `--target` all four reference games run. A target whose `.targets/`
//! folder, goldens or script is missing is skipped, so the recipe passes on a
//! checkout without the games. Exits 1 if a checkpoint is over its scene-class
//! budget (`golden_support`) or the state oracle finds a mismatch.
//!
//! Tick mapping, shared with the capture driver: the game runs at 60 Hz by
//! default, and a `tap` holds its key `hold_ms` (default `tap_hold_ms`, 100)
//! and releases it.
//!
//! A script may declare `native_ups = 45.0`, the logic updates per wall second
//! the native game ran at while the goldens were captured. Its `wait_ms` steps
//! and tap holds then convert at that rate (`ticks = ms * native_ups / 1000`,
//! rounded on the running total of milliseconds so the sum does not drift).
//!
//! A script may also declare `grab_ms`: the capture driver's grab (`PrintWindow`)
//! takes that long while the native game keeps updating, so after every
//! `checkpoint` the plan advances `grab_ms` of game time, converted like a wait.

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

/// Converts a script's waits to ticks at its `native_ups`, rounding the running
/// total of milliseconds (half up) and handing out the difference, so that
/// rounding errors never add up.
#[derive(Debug, Clone, Copy)]
struct WaitClock {
    /// Updates per second in thousandths (60.0 is 60000).
    ups_milli: u64,
    ms: u64,
    ticks: u64,
}

impl WaitClock {
    fn new(ups_milli: u32) -> Self {
        Self {
            ups_milli: u64::from(ups_milli),
            ms: 0,
            ticks: 0,
        }
    }

    /// The ticks a wait of `ms` adds.
    fn wait(&mut self, ms: u32) -> u32 {
        self.ms += u64::from(ms);
        let total = (self.ms * self.ups_milli + 500_000) / 1_000_000;
        let ticks = total - self.ticks;
        self.ticks = total;
        u32::try_from(ticks).unwrap_or(u32::MAX)
    }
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
    Checkpoint(CheckpointSpec),
    /// Compare the engine's V / S with the `.sav` Game.exe wrote (replay-only).
    Oracle(String),
}

/// A screen region `(x, y, width, height)` in presentation pixels.
type Region = (u32, u32, u32, u32);

/// A checkpoint of a scene class, and for `text` the glyphs the scene shows
/// (`golden_support::GLYPH_INK_BUDGET`). `masks` are regions the strict check
/// leaves out: pixels the native game draws nondeterministically (the save
/// menu's selection blink), declared by `mask = "x,y,w,h;x,y,w,h"`.
///
/// `residual` is the cap of a checkpoint the engine is known to differ on
/// (`residual = 3335`, absolute px: the px measured when it was set plus 10 %, rounded up).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CheckpointSpec {
    name: String,
    class: SceneClass,
    glyphs: usize,
    masks: Vec<Region>,
    residual: Option<usize>,
}

/// The regions of a `mask = "x,y,w,h;..."` value.
fn parse_masks(raw: &str) -> Result<Vec<Region>, String> {
    raw.split(';')
        .map(|region| {
            let numbers: Vec<u32> = region
                .split(',')
                .map(|n| {
                    n.trim()
                        .parse::<u32>()
                        .map_err(|_| format!("bad mask {region:?}"))
                })
                .collect::<Result<_, _>>()?;
            match numbers[..] {
                [x, y, w, h] => Ok((x, y, w, h)),
                _ => Err(format!("a mask is x,y,w,h, not {region:?}")),
            }
        })
        .collect()
}

/// Whether `(x, y)` is inside one of `masks`.
fn is_masked(masks: &[Region], x: u32, y: u32) -> bool {
    masks
        .iter()
        .any(|&(mx, my, w, h)| x >= mx && y >= my && x - mx < w && y - my < h)
}

#[derive(Debug)]
struct Script {
    steps: Vec<Op>,
    /// `native_ups` in thousandths of an update per second (default 60.0).
    ups_milli: u32,
    /// Game time the native game ran during each checkpoint's grab, in milliseconds.
    grab_ms: u32,
}

/// One `key = value` pair of the script's TOML subset: strings, integers and
/// decimals (kept in thousandths).
fn parse_value(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('"') {
        let end = inner.find('"').ok_or("unterminated string")?;
        return Ok(Value::Str(inner[..end].to_owned()));
    }
    let number = raw.split('#').next().unwrap_or("").trim();
    if let Ok(int) = number.parse::<u32>() {
        return Ok(Value::Int(int));
    }
    let milli = number
        .parse::<f64>()
        .ok()
        .map(|decimal| (decimal * 1000.0).round())
        .filter(|milli| (0.0..=f64::from(u32::MAX)).contains(milli))
        .ok_or_else(|| format!("unsupported value {raw:?}"))?;
    // The range check above keeps the cast in bounds.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Value::Milli(milli as u32))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Str(String),
    Int(u32),
    /// A decimal number in thousandths.
    Milli(u32),
}

/// Parses the capture scripts: top-level keys, then `[[step]]` tables with one
/// operation each (`wait_ms`, `key_down`, `key_up`, `tap`, `checkpoint`).
fn parse_script(text: &str) -> Step<Script> {
    let mut tap_hold_ms = DEFAULT_TAP_HOLD_MS;
    let mut ups_milli = u32::try_from(TICK_HZ * 1000).unwrap_or(u32::MAX);
    let mut grab_ms = 0;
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
            None if key.trim() == "native_ups" => {
                ups_milli = match value {
                    Value::Int(ups) if ups > 0 => ups.saturating_mul(1000),
                    Value::Milli(milli) if milli > 0 => milli,
                    _ => return Err(format!("line {}: native_ups needs a number > 0", n + 1)),
                };
            }
            None if key.trim() == "grab_ms" => {
                if let Value::Int(ms) = value {
                    grab_ms = ms;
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
            let masks = match text_of("mask") {
                Some(raw) => {
                    parse_masks(&raw).map_err(|why| format!("step {}: {why}", index + 1))?
                }
                None => Vec::new(),
            };
            let residual = match get("residual") {
                None => None,
                Some(Value::Int(cap)) => Some(usize::try_from(*cap).unwrap_or(usize::MAX)),
                Some(_) => {
                    return Err(format!(
                        "step {}: residual needs a whole number of pixels",
                        index + 1
                    ));
                }
            };
            Op::Checkpoint(CheckpointSpec {
                name,
                class,
                glyphs,
                masks,
                residual,
            })
        } else {
            return Err(format!("step {}: no known operation", index + 1));
        };
        steps.push(op);
    }
    Ok(Script {
        steps,
        ups_milli,
        grab_ms,
    })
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
    let mut clock = WaitClock::new(script.ups_milli);
    for op in &script.steps {
        match op {
            Op::Wait(ms) => {
                rows.push((tick, format!("wait {ms} ms")));
                tick += clock.wait(*ms);
            }
            Op::Tap(key, hold) => {
                let held = clock.wait(*hold);
                rows.push((tick, format!("tap {key} ({held} ticks)")));
                tick += held;
            }
            Op::Checkpoint(spec) => {
                let (name, class) = (&spec.name, spec.class);
                rows.push((tick, format!("checkpoint {name} [{}]", class.label())));
                tick += clock.wait(script.grab_ms);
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
    /// Traces a map: its events' commands on arrival, then the hero tile and the
    /// camera every `trace_every` ticks up to 2400 ticks after the arrival.
    trace_map: Option<u32>,
    /// Ticks between `--trace-map` lines.
    trace_every: u64,
    /// Checkpoints whose pixel clusters are listed per native run: the engine
    /// against each run, and the runs against each other (the native jitter).
    run_clusters: Vec<String>,
    /// Checkpoints whose engine-vs-native clusters of 100 px or more are listed with the best
    /// shift of the native content and the engine characters under them; a `--tick-sweep` of
    /// such a checkpoint also lists the clusters and the hero's box at every swept tick.
    shift_clusters: Vec<String>,
    /// Writes the diff mask of every differing checkpoint, passing ones too,
    /// and lists the bounding boxes of its red clusters.
    masks: bool,
    /// Ticks run after the first picture before the script's clock starts
    /// (default `NATIVE_SYNC_LAG_TICKS`; the flag probes other offsets).
    pre_ticks: u32,
    /// Prints, at every checkpoint, the ticks since the current map was entered
    /// and this map event's idle accumulator and cycle (diagnosing idle phase).
    idle_event: Option<u32>,
    /// At this checkpoint, steps on 0..=`IDLE_SWEEP_TICKS` extra ticks, diffing
    /// each frame against the golden, and stops the replay there.
    idle_sweep: Option<String>,
    /// `(checkpoint, first, last)`: replays up to the checkpoint's tick shifted by `first`
    /// (negative: earlier, taken off the wait before it), then steps through `last`, diffing
    /// each frame against the golden, and stops the replay there.
    tick_sweep: Option<(String, i32, i32)>,
    /// How picture text is rasterised on the logical layer (`vector[:THRESHOLD]` or
    /// `strike[:EXTRA_PITCH[:ADVANCE_FROM_PPEM[:THRESHOLD]]]`); the engine's default when absent.
    picture_text: Option<wolf_render::PictureText>,
}

fn parse_picture_text(text: &str) -> Step<wolf_render::PictureText> {
    let mut parts = text.split(':');
    let number = |part: Option<&str>, default: i32| -> Step<i32> {
        part.map_or(Ok(default), |p| {
            p.parse()
                .map_err(|_| format!("--picture-text: bad number {p:?}"))
        })
    };
    let threshold =
        |value: i32| u8::try_from(value).map_err(|_| "--picture-text: threshold".to_owned());
    let default = i32::from(wolf_render::DEFAULT_THRESHOLD);
    match parts.next() {
        Some("vector") => Ok(wolf_render::PictureText::Vector {
            threshold: threshold(number(parts.next(), default)?)?,
        }),
        Some("strike") => Ok(wolf_render::PictureText::Strike {
            extra: number(parts.next(), 0)?,
            advance_from: u8::try_from(number(parts.next(), 0)?)
                .map_err(|_| "--picture-text: advance_from".to_owned())?,
            threshold: threshold(number(parts.next(), default)?)?,
        }),
        _ => Err(format!(
            "--picture-text: {text:?} is not vector[:N] or strike[:N[:N[:N]]]"
        )),
    }
}

/// `NAME:FIRST:LAST`, the capture ticks to sweep around a checkpoint's own tick.
fn parse_tick_sweep(text: &str) -> Result<(String, i32, i32), String> {
    let bad = || format!("--tick-sweep: {text:?} is not NAME:FIRST:LAST");
    let mut parts = text.split(':');
    let name = parts
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(bad)?;
    let first: i32 = parts.next().and_then(|n| n.parse().ok()).ok_or_else(bad)?;
    let last: i32 = parts.next().and_then(|n| n.parse().ok()).ok_or_else(bad)?;
    if parts.next().is_some() || first > last {
        return Err(bad());
    }
    Ok((name.to_owned(), first, last))
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        targets: Vec::new(),
        script: None,
        goldens: None,
        print_plan: false,
        pictures: false,
        masks: false,
        trace_map: None,
        trace_every: 60,
        run_clusters: Vec::new(),
        shift_clusters: Vec::new(),
        pre_ticks: NATIVE_SYNC_LAG_TICKS,
        idle_event: None,
        idle_sweep: None,
        tick_sweep: None,
        picture_text: None,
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
            "--run-clusters" => {
                options.run_clusters = value("--run-clusters")?
                    .split(',')
                    .map(str::to_owned)
                    .collect();
            }
            "--shift-clusters" => {
                options.shift_clusters = value("--shift-clusters")?
                    .split(',')
                    .map(str::to_owned)
                    .collect();
            }
            "--trace-map" => {
                options.trace_map = Some(
                    value("--trace-map")?
                        .parse()
                        .map_err(|_| "--trace-map needs a map id".to_owned())?,
                );
            }
            "--trace-every" => {
                options.trace_every = value("--trace-every")?
                    .parse()
                    .ok()
                    .filter(|&every| every > 0)
                    .ok_or_else(|| "--trace-every needs a tick count".to_owned())?;
            }
            "--idle-event" => {
                options.idle_event = Some(
                    value("--idle-event")?
                        .parse()
                        .map_err(|_| "--idle-event needs an event id".to_owned())?,
                );
            }
            "--idle-sweep" => options.idle_sweep = Some(value("--idle-sweep")?),
            "--tick-sweep" => options.tick_sweep = Some(parse_tick_sweep(&value("--tick-sweep")?)?),
            "--picture-text" => {
                options.picture_text = Some(parse_picture_text(&value("--picture-text")?)?);
            }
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
    /// A checkpoint the script marks `residual`, within its cap: a known difference, reported and not failed.
    Residual,
    NoGolden,
}

/// The verdict of a checkpoint that differs by `differing` px: a `residual` cap replaces the
/// class budget and the native jitter (a residual above its cap fails even when the native
/// runs disagree); without one, the class `budget` judges, and an over-budget miss the
/// native runs differ by more than the budget on (`jitter`) is non-deterministic.
fn judge(
    budget: Option<usize>,
    residual: Option<usize>,
    differing: usize,
    jitter: Option<usize>,
) -> Verdict {
    if let Some(cap) = residual {
        return if differing <= cap {
            Verdict::Residual
        } else {
            Verdict::Fail
        };
    }
    match budget {
        None => Verdict::Report,
        Some(budget) if differing <= budget => Verdict::Pass,
        Some(budget) if jitter.is_some_and(|px| px > budget) => Verdict::NonDeterministic,
        Some(_) => Verdict::Fail,
    }
}

struct Outcome {
    target: String,
    name: String,
    class: SceneClass,
    /// [`SceneClass::budget_for`] the checkpoint's glyphs.
    budget: Option<usize>,
    differing: usize,
    verdict: Verdict,
    /// The checkpoint's residual cap, if the script marks one.
    cap: Option<usize>,
    /// Run-to-run pixel differences of the native captures, when measured.
    jitter: Option<usize>,
    /// Differing pixels inside the checkpoint's masked regions: not judged.
    masked: usize,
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
    cluster_boxes(mask)
        .into_iter()
        .map(|(pixels, b)| format!("{pixels} px in ({},{})-({},{})", b.0, b.1, b.2, b.3))
        .collect()
}

/// The clusters of [`diff_clusters`] as `(pixels, (x0, y0, x1, y1))`, the largest first.
fn cluster_boxes(mask: &image::RgbaImage) -> Vec<(usize, (u32, u32, u32, u32))> {
    let is_diff =
        |x: u32, y: u32| [[255, 0, 0, 255], MASKED_DIFF].contains(&mask.get_pixel(x, y).0);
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
        clusters.push((pixels, bounds));
    }
    clusters.sort_by_key(|cluster| std::cmp::Reverse(cluster.0));
    clusters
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

/// The color a differing pixel inside a masked region is painted in the diff
/// image (the others are red).
const MASKED_DIFF: [u8; 4] = [255, 160, 0, 255];

/// `differing` and `mask` of a diff with the pixels inside `masks` left out:
/// the count outside them, and the mask with those pixels painted orange
/// instead of red.
fn leave_out_masks(
    differing: usize,
    mut mask: image::RgbaImage,
    masks: &[Region],
) -> (usize, image::RgbaImage) {
    if masks.is_empty() {
        return (differing, mask);
    }
    let mut outside = 0;
    for (x, y, pixel) in mask.enumerate_pixels_mut() {
        if pixel.0 != [255, 0, 0, 255] {
            continue;
        }
        if is_masked(masks, x, y) {
            *pixel = image::Rgba(MASKED_DIFF);
        } else {
            outside += 1;
        }
    }
    (outside, mask)
}

/// The most the native runs of checkpoint `name` differ from each other
/// outside `masks`; `None` without two runs.
fn masked_jitter(goldens: &Path, name: &str, masks: &[Region]) -> Option<usize> {
    let runs: Vec<image::RgbaImage> = std::fs::read_dir(goldens.join("runs"))
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|run| image::open(run.path().join(format!("{name}.png"))).ok())
        .map(|image| image.to_rgba8())
        .collect();
    let mut most = None;
    for (i, first) in runs.iter().enumerate() {
        for second in &runs[i + 1..] {
            let (all, mask) = diff_images(first, second);
            let (outside, _) = leave_out_masks(all, mask, masks);
            most = most.max(Some(outside));
        }
    }
    most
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

/// One `--trace-map` line: the hero and the camera `since` ticks after the arrival.
fn trace_map_state(host: &EngineHost, since: u64, note: &str) {
    use wolf_core::map_info::character_field::{SCREEN_X, SCREEN_Y};
    let scroll = &host.events.world.screen_scroll;
    let info = &host.events.world.map_info;
    let screen = |field| info.character_field(&info.hero, field).unwrap_or(0);
    println!(
        "  trace map {} +{since}: hero tile ({}, {}) half {:?} {:?} screen ({}, {}), camera {:?}, scroll offset {:?} locked {} moving {}, \
         walk column {} step {}/{} stepping {}, busy {}, forced route {} {note}",
        host.events.map_id,
        host.player.tile_x,
        host.player.tile_y,
        host.player.position(),
        host.player.facing,
        screen(SCREEN_X),
        screen(SCREEN_Y),
        host.events.world.map_info.camera,
        scroll.offset(),
        scroll.is_locked(),
        scroll.is_moving(),
        host.player.animation_column(),
        host.player.step_progress,
        host.player.step_duration,
        host.player.is_moving,
        host.events.is_busy(),
        host.events.hero.has_forced_route(),
    );
}

/// Ticks one step takes at each move speed 0..=6 (the engine's own table).
const STEP_TICKS: [u32; 7] = [64, 32, 16, 8, 4, 2, 1];

/// Prints the commands of the map's events 4 and 5, with each route expanded:
/// the move speed in force at every route command and the frames its step takes.
fn print_map_events(map: &wolf_parsers::WolfMap) {
    println!("  map {} {}x{}", map.name.as_str(), map.width, map.height);
    for event in map.events.iter().filter(|e| e.id == 4 || e.id == 5) {
        println!(
            "  event {} {:?} at ({}, {}), {} page(s)",
            event.id,
            event.name.as_str(),
            event.x,
            event.y,
            event.pages.len()
        );
        for (index, page) in event.pages.iter().enumerate() {
            println!(
                "    page {index}: trigger {}, move type {}, speed {}, route flags {:#x}",
                page.trigger_type,
                page.move_type,
                page.move_speed(),
                page.route_flags
            );
            for command in &page.commands {
                let strings: Vec<_> = command.str_args.iter().map(|s| s.as_str()).collect();
                println!(
                    "      {}{} {:?} {:?}",
                    "  ".repeat(usize::from(command.branch_depth)),
                    command.command_type,
                    command.int_args,
                    strings
                );
                if let Some(route) = &command.route {
                    let mut speed = i32::from(page.move_speed());
                    println!("        route flags {:#x}:", route.flags);
                    for step in &route.commands {
                        let note = match step.id {
                            29 => {
                                speed = step.args.first().copied().unwrap_or(0);
                                String::new()
                            }
                            0..=7 => {
                                let level = usize::try_from(speed.clamp(0, 6)).unwrap_or(0);
                                format!(" (speed {speed}: {} ticks per step)", STEP_TICKS[level])
                            }
                            _ => String::new(),
                        };
                        println!("          {} {:?}{note}", step.id, step.args);
                    }
                }
            }
        }
    }
}

struct Replay {
    /// Oracle steps the script has.
    oracle_steps: usize,
    /// Ticks the replay ran before its clock started (the first picture).
    sync: u32,
    oracles: Vec<OracleResult>,
    checkpoints: Vec<(CheckpointSpec, image::RgbaImage, String)>,
    /// The characters on screen at each checkpoint, in step with `checkpoints`.
    characters: Vec<Vec<Character>>,
    ticks: u64,
}

/// A character on screen: its sprite's box in frame pixels and a description.
struct Character {
    bounds: (i32, i32, i32, i32),
    text: String,
}

/// The characters the host draws now: the map events with a graphic, then the hero.
fn characters_at(host: &EngineHost) -> Vec<Character> {
    use wolf_render::{EntityGraphic, RenderEntity};
    let scale = host.presentation().width as f32 / host.framebuffer.width.max(1) as f32;
    let tile_size = host.tile_size;
    let tile = i32::try_from(tile_size).unwrap_or(i32::MAX);
    let diagonal = host.events.character_settings.diagonal_sprites;
    let describe = |label: String, entity: &RenderEntity, half: String| {
        let [left, top, right, bottom] = entity.world_bounds(tile_size);
        #[allow(clippy::cast_possible_truncation)]
        let frame = |world: f32, camera: f32| ((world - camera) * scale).round() as i32;
        let bounds = (
            frame(left, host.camera.x),
            frame(top, host.camera.y),
            frame(right, host.camera.x),
            frame(bottom, host.camera.y),
        );
        let graphic = match entity.graphic {
            EntityGraphic::Sheet { column, facing, .. } => {
                format!("facing {facing:?} column {column}")
            }
            EntityGraphic::Tile(id) => format!("tile chip {id}"),
        };
        let text = format!(
            "{label}: {graphic}, half {half}, tile top y {}, drawn y {}..{} (frame px)",
            frame(entity.world_y - entity.lift, host.camera.y),
            bounds.1,
            bounds.3
        );
        Character { bounds, text }
    };
    let mut found = Vec::new();
    for (index, event) in host.map.events.iter().enumerate() {
        let Some(page) = host
            .events
            .shown_page_index(event)
            .and_then(|page| event.pages.get(page))
        else {
            continue;
        };
        let actor = host.events.actors.get(index);
        let Some(entity) = RenderEntity::from_event_page(
            event,
            page,
            actor,
            &host.event_textures,
            &host.shadow_textures,
            tile_size,
        ) else {
            continue;
        };
        let entity = entity.with_diagonal_sprites(diagonal);
        let sheet = actor.map_or(page.graphic_name.as_str(), |a| a.sprite_name(page));
        let half = actor.map_or_else(String::new, |a| {
            let at = a.body.position();
            format!("({}, {})", at.x, at.y)
        });
        found.push(describe(
            format!(
                "event {} {:?} sheet {sheet:?}",
                event.id,
                event.name.as_str()
            ),
            &entity,
            half,
        ));
    }
    if let Some(texture) = &host.player_texture {
        let hero = &host.events.hero;
        let entity = RenderEntity::player(&host.player, texture, tile_size)
            .with_diagonal_sprites(diagonal)
            .with_lift_and_shadow(hero.lift(tile), None);
        let at = host.player.position();
        found.push(describe(
            "hero".to_owned(),
            &entity,
            format!("({}, {})", at.x, at.y),
        ));
    }
    found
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

/// Extra ticks the idle sweep steps on past the checkpoint: the idle cycle's
/// 132 frames at animation frequency 4 (4 steps of 33).
const IDLE_SWEEP_TICKS: u32 = 132;

/// Steps `first..=last` extra ticks around checkpoint `name` (the host is already `first`
/// ticks from its script tick) and prints each frame's diff against its golden, then the
/// windows of extra ticks that give the least (the replay stops after this).
fn idle_sweep(
    host: &mut EngineHost,
    input: &InputSnapshot,
    goldens: &Path,
    name: &str,
    event: Option<u32>,
    (first, last): (i32, i32),
    detail: bool,
) {
    let Ok(golden) = image::open(goldens.join(format!("{name}.png"))) else {
        println!("  idle sweep: no golden for {name}");
        return;
    };
    let golden = golden.to_rgba8();
    println!(
        "  idle sweep before {name} (extra ticks: px vs golden, event column/accumulator/cycle):"
    );
    let mut results = Vec::new();
    for extra in first..=last {
        if extra > first {
            host.input = *input;
            host.step();
        }
        host.render();
        let (px, mask) = diff_images(&frame_image(host.presentation()), &golden);
        let idle = event
            .and_then(|id| host.events.actors.iter().find(|a| a.event_id == Some(id)))
            .map(|actor| {
                let (accumulator, cycle) = actor.idle_progress();
                format!("{}/{accumulator}/{cycle}", actor.sheet_column())
            })
            .unwrap_or_default();
        println!("    {extra:+4}: {px:6} px  {idle}");
        if detail {
            for cluster in diff_clusters(&mask) {
                println!("          cluster {cluster}");
            }
            for character in characters_at(host)
                .iter()
                .filter(|c| c.text.starts_with("hero"))
            {
                println!("          {}", character.text);
            }
        }
        results.push(px);
    }
    let least = results.iter().copied().min().unwrap_or(0);
    let mut windows: Vec<(i32, i32)> = Vec::new();
    for (extra, &px) in (first..=last).zip(&results) {
        if px == least {
            match windows.last_mut() {
                Some(window) if window.1 + 1 == extra => window.1 = extra,
                _ => windows.push((extra, extra)),
            }
        }
    }
    println!("  idle sweep: least {least} px, at extra ticks {windows:?}");
}

fn replay(data_dir: &Path, goldens: &Path, script: &Script, options: &Options) -> Step<Replay> {
    let mut host = boot(data_dir);
    if let Some(mode) = options.picture_text {
        host.fonts.borrow().set_picture_text(mode);
    }
    let mut oracles = Vec::new();
    let mut oracle_steps = 0;
    let mut input = InputSnapshot::default();
    let mut checkpoints = Vec::new();
    let mut characters = Vec::new();
    // The game's own saves (command 220) stay in memory: the oracle compares
    // against what the engine wrote, and no file reaches the disk.
    let saves = MemorySaves::new();
    host.events.world.saves = Saves::new(Rc::new(saves.clone()) as Rc<dyn SaveFiles>);
    let sync = sync_first_frame(&mut host);
    for _ in 0..options.pre_ticks {
        host.step();
    }
    let list_pictures = options.pictures;
    let trace_map = options.trace_map;
    let trace_every = options.trace_every;
    let mut ticks = 0u64;
    let mut clock = WaitClock::new(script.ups_milli);
    // The map the replay is on and the script tick it was entered at.
    let map_watch = std::cell::Cell::new((host.events.map_id, 0u64));
    let run = |host: &mut EngineHost, input: &InputSnapshot, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            host.input = *input;
            let before = host.player.position();
            host.step();
            *ticks += 1;
            if host.events.map_id != map_watch.get().0 {
                if trace_map == Some(map_watch.get().0) {
                    trace_map_state(host, *ticks - map_watch.get().1, "left the map");
                }
                map_watch.set((host.events.map_id, *ticks));
                if trace_map == Some(host.events.map_id) {
                    print_map_events(&host.map);
                    trace_map_state(host, 0, "arrived");
                }
            } else if trace_map == Some(host.events.map_id) {
                let since = *ticks - map_watch.get().1;
                if since.is_multiple_of(trace_every) && since <= 2400 {
                    trace_map_state(host, since, "");
                }
            }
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
    let sweep_name = options.tick_sweep.as_ref().map(|(name, ..)| name.as_str());
    let mut sweep_ready = false;
    for (index, op) in script.steps.iter().enumerate() {
        match op {
            Op::Wait(ms) => {
                let mut count = clock.wait(*ms);
                // The wait before the swept checkpoint stops `first` ticks from it.
                if let (Some((_, first, _)), Some(Op::Checkpoint(next))) =
                    (&options.tick_sweep, script.steps.get(index + 1))
                    && Some(next.name.as_str()) == sweep_name
                {
                    count = count.checked_add_signed(*first).ok_or_else(|| {
                        format!("--tick-sweep: {first} ticks is more than the {count} of the wait")
                    })?;
                    sweep_ready = true;
                }
                run(&mut host, &input, count, &mut ticks);
            }
            Op::KeyDown(key) => set_key(&mut input, key, true)?,
            Op::KeyUp(key) => set_key(&mut input, key, false)?,
            Op::Tap(key, hold) => {
                set_key(&mut input, key, true)?;
                run(&mut host, &input, clock.wait(*hold), &mut ticks);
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
            Op::Checkpoint(spec) => {
                let name = &spec.name;
                if let Some(id) = options.idle_event {
                    let (map, entered) = map_watch.get();
                    let since = ticks - entered;
                    match host.events.actors.iter().find(|a| a.event_id == Some(id)) {
                        Some(actor) => {
                            let (accumulator, cycle) = actor.idle_progress();
                            println!(
                                "  idle at {name}: map {map} entered at script tick {entered}, {since} tick(s) ago \
                                 (script tick {ticks}, + {} sync + {} pre); event {id} accumulator {accumulator}, \
                                 cycle {cycle}, column {}, frequency {}",
                                sync,
                                options.pre_ticks,
                                actor.sheet_column(),
                                actor.animation_frequency
                            );
                        }
                        None => println!("  idle at {name}: map {map} has no event {id}"),
                    }
                }
                let sweep = match (&options.tick_sweep, &options.idle_sweep) {
                    (Some((swept, first, last)), _) if swept == name => {
                        if !sweep_ready {
                            return Err(format!("--tick-sweep: {name} must follow a wait"));
                        }
                        Some((*first, *last))
                    }
                    (_, Some(swept)) if swept == name => {
                        Some((0, i32::try_from(IDLE_SWEEP_TICKS).unwrap_or(i32::MAX)))
                    }
                    _ => None,
                };
                if let Some(range) = sweep {
                    let detail = options.shift_clusters.iter().any(|n| n == name);
                    idle_sweep(
                        &mut host,
                        &input,
                        goldens,
                        name,
                        options.idle_event,
                        range,
                        detail,
                    );
                    return Ok(Replay {
                        oracle_steps,
                        sync,
                        oracles,
                        checkpoints,
                        characters,
                        ticks,
                    });
                }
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
                            "    {id}: {source} anchor {:?} blend {:?} z {} divisions {:?} pattern {} (shown {}) {:?}",
                            picture.anchor,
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
                            "    event {:?}: {:?} page {:?} opacity {} sheet column {} pattern {} animation frequency {}",
                            actor.event_id,
                            actor.position(),
                            actor.page,
                            actor.opacity,
                            actor.sheet_column(),
                            actor.pattern,
                            actor.animation_frequency
                        );
                    }
                }
                characters.push(characters_at(&host));
                checkpoints.push((spec.clone(), frame_image(host.presentation()), at));
                run(&mut host, &input, clock.wait(script.grab_ms), &mut ticks);
            }
        }
    }
    Ok(Replay {
        oracle_steps,
        sync,
        oracles,
        checkpoints,
        characters,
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
    for ((spec, actual, at), characters) in replayed.checkpoints.iter().zip(&replayed.characters) {
        let CheckpointSpec {
            name,
            class,
            glyphs,
            masks,
            residual,
        } = spec;
        save_image(&renders.join(format!("{name}.png")), actual)?;
        let golden_path = goldens.join(format!("{name}.png"));
        if options.run_clusters.contains(name) {
            print_run_clusters(alias, &goldens, name, actual);
        }
        if options.shift_clusters.contains(name) {
            print_shift_clusters(alias, &goldens, name, actual, characters);
        }
        let jitter = if masks.is_empty() {
            jitter.iter().find(|(n, _)| n == name).map(|(_, px)| *px)
        } else {
            masked_jitter(&goldens, name, masks)
        };
        let mut outcome = Outcome {
            target: alias.to_owned(),
            name: name.clone(),
            class: *class,
            budget: class.budget_for(*glyphs),
            differing: 0,
            verdict: Verdict::NoGolden,
            cap: *residual,
            jitter,
            masked: 0,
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
            let (all_differing, mask) = diff_images(actual, &golden);
            // The masked regions are not judged: only the diff outside them
            // counts, and the diff image keeps them (orange) for the eye.
            let (differing, mask) = leave_out_masks(all_differing, mask, masks);
            outcome.differing = differing;
            outcome.masked = all_differing - differing;
            outcome.best_run = best_run_diff(&goldens, name, actual);
            outcome.verdict = judge(outcome.budget, *residual, differing, jitter);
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

/// Lists the pixel clusters of checkpoint `name` per native run: the engine against
/// each run, then each pair of runs (the native game's own jitter).
fn print_run_clusters(alias: &str, goldens: &Path, name: &str, actual: &image::RgbaImage) {
    let mut runs: Vec<_> = std::fs::read_dir(goldens.join("runs"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|run| {
            let label = run.file_name().to_string_lossy().into_owned();
            let image = image::open(run.path().join(format!("{name}.png"))).ok()?;
            Some((label, image.to_rgba8()))
        })
        .collect();
    runs.sort_by(|a, b| a.0.cmp(&b.0));
    let list = |title: String, first: &image::RgbaImage, second: &image::RgbaImage| {
        let (px, mask) = diff_images(first, second);
        println!("  [{alias}] {name}: {title}: {px} px");
        for cluster in diff_clusters(&mask) {
            println!("      {cluster}");
        }
    };
    for (label, native) in &runs {
        list(format!("engine vs {label}"), actual, native);
    }
    for (i, (first, a)) in runs.iter().enumerate() {
        for (second, b) in &runs[i + 1..] {
            list(format!("{first} vs {second}"), a, b);
        }
    }
}

/// Smallest cluster [`print_shift_clusters`] lists.
const SHIFT_CLUSTER_MIN_PX: usize = 100;
/// Largest shift of the native content [`print_shift_clusters`] tries, in frame pixels.
const SHIFT_CLUSTER_RANGE: i32 = 12;

/// The native run of checkpoint `name` closest to `actual`: its label and image.
fn closest_run(
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
) -> Option<(String, image::RgbaImage)> {
    std::fs::read_dir(goldens.join("runs"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|run| {
            let label = run.file_name().to_string_lossy().into_owned();
            let image = image::open(run.path().join(format!("{name}.png"))).ok()?;
            Some((label, image.to_rgba8()))
        })
        .min_by_key(|(_, image)| diff_images(actual, image).0)
}

/// Pixels of `actual` inside `bbox` that differ from `native` at `(x + dx, y + dy)`.
fn differing_in(
    actual: &image::RgbaImage,
    native: &image::RgbaImage,
    bbox: (u32, u32, u32, u32),
    (dx, dy): (i32, i32),
) -> usize {
    let mut count = 0;
    for y in bbox.1..=bbox.3.min(actual.height().saturating_sub(1)) {
        for x in bbox.0..=bbox.2.min(actual.width().saturating_sub(1)) {
            let other = x
                .checked_add_signed(dx)
                .zip(y.checked_add_signed(dy))
                .filter(|&(nx, ny)| nx < native.width() && ny < native.height());
            count += usize::from(other.is_none_or(|(nx, ny)| {
                let (a, n) = (actual.get_pixel(x, y), native.get_pixel(nx, ny));
                (0..3).any(|c| a[c].abs_diff(n[c]) > golden_support::CHANNEL_TOLERANCE)
            }));
        }
    }
    count
}

/// Lists the clusters of 100 px or more of the engine against the closest native run of
/// checkpoint `name`: the box, the pixels inside it at shift (0, 0), the shift of the native
/// content within +-12 px that leaves the fewest, and the engine characters whose sprite
/// overlaps the box.
fn print_shift_clusters(
    alias: &str,
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
    characters: &[Character],
) {
    let Some((label, native)) = closest_run(goldens, name, actual) else {
        println!("  [{alias}] {name}: shift clusters: no native run");
        return;
    };
    let (total, mask) = diff_images(actual, &native);
    println!("  [{alias}] {name}: shift clusters against {label} ({total} px):");
    for (pixels, bbox) in cluster_boxes(&mask)
        .into_iter()
        .filter(|&(pixels, _)| pixels >= SHIFT_CLUSTER_MIN_PX)
    {
        let here = differing_in(actual, &native, bbox, (0, 0));
        let (best, there) = (-SHIFT_CLUSTER_RANGE..=SHIFT_CLUSTER_RANGE)
            .flat_map(|dy| (-SHIFT_CLUSTER_RANGE..=SHIFT_CLUSTER_RANGE).map(move |dx| (dx, dy)))
            .map(|shift| (shift, differing_in(actual, &native, bbox, shift)))
            .min_by_key(|&((dx, dy), px)| (px, dx.abs() + dy.abs()))
            .unwrap_or_default();
        println!(
            "      {pixels} px in ({},{})-({},{}): {here} px at (0,0); best native offset ({},{}) {there} px",
            bbox.0, bbox.1, bbox.2, bbox.3, best.0, best.1
        );
        let overlapping = characters.iter().filter(|c| {
            let (l, t, r, b) = c.bounds;
            i64::from(l) <= i64::from(bbox.2)
                && i64::from(r) >= i64::from(bbox.0)
                && i64::from(t) <= i64::from(bbox.3)
                && i64::from(b) >= i64::from(bbox.1)
        });
        for character in overlapping {
            println!("          {}", character.text);
        }
    }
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
    let (real, run_dependent) = split_run_dependent(&oracle.mismatches);
    println!(
        "[oracle] {alias} {} ({}) at tick {}{}: {} number(s) and {} string(s) compared, {} mismatch(es), \
         {} run-dependent (non-zero numbers: save {}, engine {})",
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
        real.len(),
        run_dependent.len(),
        oracle.native_nonzero,
        oracle.engine_nonzero
    );
    if !oracle.mismatches.is_empty() && *previous == oracle.mismatches {
        println!("           (the same mismatches as above)");
    } else {
        for line in real.iter().take(SHOWN) {
            println!("           {line}");
        }
        if real.len() > SHOWN {
            println!("           ... {} more", real.len() - SHOWN);
        }
        for line in &run_dependent {
            println!("           {line}  [run-dependent]");
        }
    }
    previous.clone_from(&oracle.mismatches);
    usize::from(!real.is_empty())
}

/// The variables that differ between native runs (the random number state and values
/// derived from the clock): a mismatch on one is reported, not counted as a failure.
const RUN_DEPENDENT_VARIABLES: [&str; 5] = ["V[0]", "V[1]", "V[2]", "V[3]", "V[44]"];

/// `mismatches` split into the real ones and those on [`RUN_DEPENDENT_VARIABLES`].
fn split_run_dependent(mismatches: &[String]) -> (Vec<&str>, Vec<&str>) {
    mismatches.iter().map(String::as_str).partition(|line| {
        !RUN_DEPENDENT_VARIABLES.iter().any(|name| {
            line.strip_prefix(name)
                .is_some_and(|rest| rest.starts_with(' '))
        })
    })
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
            Verdict::Residual => "RESIDUAL",
            Verdict::NoGolden => "no golden",
        };
        // A residual shows its px and cap; a checkpoint over its cap says so.
        let verdict = match o.cap {
            Some(cap) if o.verdict == Verdict::Residual => {
                format!("{verdict} ({}, cap {cap})", o.differing)
            }
            Some(cap) if o.verdict == Verdict::Fail => {
                format!("{verdict} (residual over its cap: {} > {cap})", o.differing)
            }
            _ => verdict.to_owned(),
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
        if o.masked > 0 {
            println!(
                "{:<9} {:<28} masked: {} px inside the declared region(s), not judged",
                "", "", o.masked
            );
        }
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
    let residual = outcomes
        .iter()
        .filter(|o| o.verdict == Verdict::Residual)
        .count();
    println!(
        "\n{passed} passed, {residual} residual (within cap), {failed} failed, {} report-only, {} non-deterministic, {oracle_failures} oracle failure(s), {} skipped target(s), {errors} error(s)",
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
    fn waits_convert_at_the_scripts_native_ups_without_drift() {
        let mut sixty = WaitClock::new(60_000);
        assert_eq!(sixty.wait(3000), 180);
        let mut slow = WaitClock::new(45_000);
        assert_eq!(slow.wait(3000), 135);
        // 100 ms is 4.5 ticks: rounding each wait would give 5 every time (500 for
        // 100 waits); the running total gives 450.
        let total: u32 = (0..100).map(|_| slow.wait(100)).sum();
        assert_eq!(total, 450);
    }

    #[test]
    fn tap_holds_and_waits_share_one_running_total() {
        let script = parse_script(
            "native_ups = 45.0\ntap_hold_ms = 100\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n\
             [[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n",
        )
        .unwrap();
        let rows = plan_rows(&script);
        // 100 ms is 4.5 -> 5 (total 5); 3100 ms is 139.5 -> 140 (+135); 3200 ms is 144 (+4, a hold of
        // 4 ticks since the running total, not each hold, is rounded); 6200 ms is 279.
        assert_eq!(rows[0].1, "tap z (5 ticks)");
        assert_eq!(rows[2].1, "tap z (4 ticks)");
        assert_eq!(rows.last().unwrap().0, 279);
    }

    #[test]
    fn native_ups_is_a_top_level_decimal_defaulting_to_60() {
        let plain = parse_script("[[step]]\nwait_ms = 100\n").unwrap();
        assert_eq!(plain.ups_milli, 60_000);
        let slow = parse_script("native_ups = 45.0\n[[step]]\nwait_ms = 100\n").unwrap();
        assert_eq!(slow.ups_milli, 45_000);
        assert_eq!(
            parse_script("native_ups = 44.94\n").unwrap().ups_milli,
            44_940
        );
        assert!(parse_script("native_ups = 0\n").is_err());
    }

    #[test]
    fn grab_ms_advances_game_time_after_every_checkpoint() {
        let script = parse_script(
            "native_ups = 45.0\ngrab_ms = 90\n[[step]]\ncheckpoint = \"a\"\n[[step]]\nwait_ms = 1000\n\
             [[step]]\ncheckpoint = \"b\"\n",
        )
        .unwrap();
        assert_eq!(script.grab_ms, 90);
        let rows = plan_rows(&script);
        // 90 ms is 4.05 -> 4 ticks; 1090 ms is 49.05 -> 49 (+45); the second grab: 1180 ms is 53.1 -> 53 (+4).
        assert_eq!(rows[1].0, 4);
        assert_eq!(rows[2].0, 49);
        assert_eq!(rows.last().unwrap().0, 53);
        assert_eq!(parse_script("[[step]]\nwait_ms = 1\n").unwrap().grab_ms, 0);
    }

    #[test]
    fn a_tick_sweep_names_a_checkpoint_and_a_signed_range() {
        assert_eq!(
            parse_tick_sweep("03_message_window:-8:8"),
            Ok(("03_message_window".to_owned(), -8, 8))
        );
        assert!(parse_tick_sweep("03_message_window:8:-8").is_err());
        assert!(parse_tick_sweep(":-8:8").is_err());
        assert!(parse_tick_sweep("03_message_window:-8").is_err());
    }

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
                Op::Checkpoint(CheckpointSpec {
                    name: "a".to_owned(),
                    class: SceneClass::Text,
                    glyphs: 25,
                    masks: Vec::new(),
                    residual: None,
                }),
                Op::Checkpoint(CheckpointSpec {
                    name: "b".to_owned(),
                    class: SceneClass::Text,
                    glyphs: 0,
                    masks: Vec::new(),
                    residual: None,
                }),
            ]
        );
    }

    #[test]
    fn a_checkpoint_declares_regions_the_strict_check_leaves_out() {
        let script = parse_script(
            "[[step]]\ncheckpoint = \"a\"\nclass = \"text\"\nmask = \"30,72,580,96; 0,0,4,2\"\n",
        )
        .unwrap();
        let Op::Checkpoint(spec) = &script.steps[0] else {
            panic!("a checkpoint")
        };
        assert_eq!(spec.masks, [(30, 72, 580, 96), (0, 0, 4, 2)]);
        assert!(is_masked(&spec.masks, 30, 72) && is_masked(&spec.masks, 609, 167));
        assert!(!is_masked(&spec.masks, 610, 100) && !is_masked(&spec.masks, 29, 72));
        assert!(parse_script("[[step]]\ncheckpoint = \"a\"\nmask = \"1,2,3\"\n").is_err());
    }

    #[test]
    fn masked_pixels_are_not_counted_against_the_budget() {
        let golden = image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 0, 0, 255]));
        let mut actual = golden.clone();
        for x in 0..8 {
            actual.put_pixel(x, 1, image::Rgba([255, 255, 255, 255]));
        }
        let (all, mask) = diff_images(&actual, &golden);
        assert_eq!(all, 8);
        let (outside, painted) = leave_out_masks(all, mask, &[(0, 0, 4, 4)]);
        assert_eq!(outside, 4, "only x 4..8 of row 1 count");
        assert_eq!(painted.get_pixel(1, 1).0, MASKED_DIFF);
        assert_eq!(painted.get_pixel(5, 1).0, [255, 0, 0, 255]);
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

    #[test]
    fn a_residual_checkpoint_passes_within_its_cap_and_fails_above_it() {
        // Over the class budget (300) but within the cap, whether or not the native runs agree.
        assert_eq!(judge(Some(300), Some(3335), 3032, None), Verdict::Residual);
        assert_eq!(
            judge(Some(300), Some(3335), 3032, Some(1304)),
            Verdict::Residual
        );
        assert_eq!(judge(Some(300), Some(3335), 3335, None), Verdict::Residual);
        assert_eq!(judge(Some(300), Some(3335), 3336, None), Verdict::Fail);
        // Non-deterministic natives do not excuse a residual above its cap.
        assert_eq!(
            judge(Some(300), Some(3335), 4000, Some(90336)),
            Verdict::Fail
        );
        // A report-only class with a cap is judged against the cap.
        assert_eq!(judge(None, Some(100), 101, None), Verdict::Fail);
        assert_eq!(judge(None, Some(100), 100, None), Verdict::Residual);
    }

    #[test]
    fn a_checkpoint_without_a_cap_keeps_its_class_budget() {
        assert_eq!(judge(Some(300), None, 300, None), Verdict::Pass);
        assert_eq!(judge(Some(300), None, 301, None), Verdict::Fail);
        assert_eq!(
            judge(Some(300), None, 301, Some(301)),
            Verdict::NonDeterministic
        );
        assert_eq!(judge(None, None, 9999, None), Verdict::Report);
    }

    #[test]
    fn a_script_marks_a_residual_checkpoint_with_its_cap() {
        let script = parse_script(
            "[[step]]\ncheckpoint = \"a\"\nclass = \"static\"\nresidual = 3335\n\
             [[step]]\ncheckpoint = \"b\"\n",
        )
        .unwrap();
        let caps: Vec<_> = script
            .steps
            .iter()
            .filter_map(|op| match op {
                Op::Checkpoint(spec) => Some(spec.residual),
                _ => None,
            })
            .collect();
        assert_eq!(caps, [Some(3335), None]);
        assert!(parse_script("[[step]]\ncheckpoint = \"a\"\nresidual = \"x\"\n").is_err());
    }

    #[test]
    fn the_run_dependent_variables_are_not_oracle_failures() {
        let mismatches: Vec<String> = [
            "V[0] native 23, engine 84",
            "V[3] native 209, engine 56",
            "V[44] native 4, engine 79",
            "V[440] native 1, engine 2",
            "V[12] native 1, engine 2",
        ]
        .map(str::to_owned)
        .to_vec();
        let (real, run_dependent) = split_run_dependent(&mismatches);
        assert_eq!(run_dependent.len(), 3);
        assert_eq!(
            real,
            ["V[440] native 1, engine 2", "V[12] native 1, engine 2"]
        );
    }
}
