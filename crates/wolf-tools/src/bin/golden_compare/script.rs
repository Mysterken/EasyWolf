//! The capture script: its operations, checkpoints and TOML subset.

use crate::{DEFAULT_SETTLE_MS, DEFAULT_TAP_HOLD_MS, TICK_HZ};
use std::collections::BTreeSet;
use wolf_tools::golden_support::SceneClass;

pub(crate) type Step<T = ()> = Result<T, String>;

/// Converts a script's waits to ticks at its `native_ups`, rounding the running
/// total of milliseconds (half up) and handing out the difference, so that
/// rounding errors never add up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WaitClock {
    /// Updates per second in thousandths (60.0 is 60000).
    pub(crate) ups_milli: u64,
    pub(crate) ms: u64,
    pub(crate) ticks: u64,
}

impl WaitClock {
    pub(crate) fn new(ups_milli: u32) -> Self {
        Self {
            ups_milli: u64::from(ups_milli),
            ms: 0,
            ticks: 0,
        }
    }

    /// The ticks a wait of `ms` adds.
    pub(crate) fn wait(&mut self, ms: u32) -> u32 {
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
pub(crate) enum Op {
    Wait(u32),
    KeyDown(String),
    KeyUp(String),
    Tap(String, u32),
    /// The pointer moves to this pixel of the game's screen.
    MouseMove(i32, i32),
    /// A pointer button goes down (`true`) or up.
    MouseButton(MouseButton, bool),
    Checkpoint(CheckpointSpec),
    /// Compare the engine's V / S with the `.sav` Game.exe wrote (replay-only).
    Oracle(String),
}

/// A screen region `(x, y, width, height)` in presentation pixels.
pub(crate) type Region = (u32, u32, u32, u32);

/// A checkpoint and its labels. `class` names what the scene shows and `masks` are regions
/// (`mask = "x,y,w,h;x,y,w,h"`) the `--masks` diagnostics count the misses in; the verdict
/// uses neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckpointSpec {
    pub(crate) name: String,
    pub(crate) class: SceneClass,
    pub(crate) masks: Vec<Region>,
    /// This checkpoint's own `settle_ms`; `None` takes the script's.
    pub(crate) settle_ms: Option<u32>,
}

/// The regions of a `mask = "x,y,w,h;..."` value.
pub(crate) fn parse_masks(raw: &str) -> Result<Vec<Region>, String> {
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
pub(crate) fn is_masked(masks: &[Region], x: u32, y: u32) -> bool {
    masks
        .iter()
        .any(|&(mx, my, w, h)| x >= mx && y >= my && x - mx < w && y - my < h)
}

#[derive(Debug)]
pub(crate) struct Script {
    pub(crate) steps: Vec<Op>,
    /// `native_ups` in thousandths of an update per second (default 60.0).
    pub(crate) ups_milli: u32,
    /// Game time the native game ran during each `PrintWindow` checkpoint grab, in milliseconds.
    pub(crate) grab_ms: u32,
    /// The same for a checkpoint taken through the Present hook, in milliseconds.
    pub(crate) hook_grab_ms: u32,
    /// The time a static or text scene must have been unchanged at the request (default 500).
    pub(crate) settle_ms: u32,
    /// How the goldens on disk were captured; `None` for goldens older than the method line.
    pub(crate) captured_with: Option<CaptureMethod>,
    /// `seed_save`: the folder, relative to the target's, whose `Save/` the run starts with.
    pub(crate) seed_save: Option<String>,
    /// `goldens_dir`: the folder beside `goldens/` this script's goldens live in.
    pub(crate) goldens_dir: Option<String>,
    /// `release_latency_ticks`: ticks the game still sees a key down after the script's `key_up`.
    pub(crate) release_latency_ticks: u32,
}

/// How a golden was captured, from the `captured_with` line `promote` writes into `goldens/script.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureMethod {
    Hook,
    PrintWindow,
}

impl Script {
    /// The milliseconds `spec`'s scene must have been settled: its own `settle_ms`, else the script's.
    pub(crate) fn settle_ms_of(&self, spec: &CheckpointSpec) -> u32 {
        spec.settle_ms.unwrap_or(self.settle_ms)
    }

    /// Game time one checkpoint costs: `hook_grab_ms` for hooked goldens, `grab_ms` otherwise.
    pub(crate) fn checkpoint_ms(&self) -> u32 {
        match self.captured_with {
            Some(CaptureMethod::Hook) => self.hook_grab_ms,
            Some(CaptureMethod::PrintWindow) | None => self.grab_ms,
        }
    }

    /// Reads the capture method from the goldens' copy of the script (`None` when the folder has no copy).
    pub(crate) fn captured_with_goldens(mut self, goldens_script: Option<&str>) -> Step<Self> {
        self.captured_with = match goldens_script {
            Some(text) => parse_capture_method(text)?,
            None => None,
        };
        Ok(self)
    }
}

/// The `captured_with` line among a script's top-level keys (before the first `[[step]]`).
pub(crate) fn parse_capture_method(text: &str) -> Step<Option<CaptureMethod>> {
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line == "[[step]]" {
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "captured_with" {
            continue;
        }
        return match parse_value(value) {
            Ok(Value::Str(method)) if method == "hook" => Ok(Some(CaptureMethod::Hook)),
            Ok(Value::Str(method)) if method == "printwindow" => {
                Ok(Some(CaptureMethod::PrintWindow))
            }
            _ => Err(format!(
                "line {}: captured_with must be \"hook\" or \"printwindow\"",
                n + 1
            )),
        };
    }
    Ok(None)
}

/// A pointer button a script holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }
}

/// One `key = value` pair of the script's TOML subset: strings, integers,
/// pairs of integers, decimals (kept in thousandths) and the booleans the capture driver reads (`expect_change`).
pub(crate) fn parse_value(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('"') {
        let end = inner.find('"').ok_or("unterminated string")?;
        return Ok(Value::Str(inner[..end].to_owned()));
    }
    let number = raw.split('#').next().unwrap_or("").trim();
    if let Some(list) = number.strip_prefix('[') {
        let pair = list
            .strip_suffix(']')
            .and_then(|inner| inner.split_once(','))
            .and_then(|(x, y)| {
                let number = |text: &str| i32::try_from(text.trim().parse::<u32>().ok()?).ok();
                Some((number(x)?, number(y)?))
            });
        return pair
            .map(|(x, y)| Value::Pair(x, y))
            .ok_or_else(|| format!("unsupported value {raw:?}"));
    }
    match number {
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        _ => {}
    }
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
pub(crate) enum Value {
    Str(String),
    Int(u32),
    /// Two integers, `[x, y]`.
    Pair(i32, i32),
    /// A decimal number in thousandths.
    Milli(u32),
    /// Read by the capture driver only; the replay keeps it parsed and unused.
    Bool(bool),
}

/// Parses the capture scripts: top-level keys, then `[[step]]` tables with one
/// operation each (`wait_ms`, `key_down`, `key_up`, `tap`, `mouse_move`, `mouse_down`,
/// `mouse_up`, `oracle`, `checkpoint`).
pub(crate) fn parse_script(text: &str) -> Step<Script> {
    let mut tap_hold_ms = DEFAULT_TAP_HOLD_MS;
    let mut ups_milli = u32::try_from(TICK_HZ * 1000).unwrap_or(u32::MAX);
    let mut grab_ms = 0;
    let mut hook_grab_ms = 0;
    let mut settle_ms = DEFAULT_SETTLE_MS;
    let mut seed_save = None;
    let mut goldens_dir = None;
    let mut release_latency_ticks = 0;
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
            None if key.trim() == "hook_grab_ms" => {
                if let Value::Int(ms) = value {
                    hook_grab_ms = ms;
                }
            }
            // Read and ignored since stage B3 (the native side of a burst is the golden alone); the
            // value is still checked, as the capture driver does.
            None if key.trim() == "score_ms" => {
                score_ms_of_value(&value).map_err(|why| format!("line {}: {why}", n + 1))?;
            }
            None if key.trim() == "settle_ms" => {
                settle_ms =
                    settle_ms_of_value(&value).map_err(|why| format!("line {}: {why}", n + 1))?;
            }
            None if key.trim() == "seed_save" => {
                seed_save = Some(
                    folder_of_value("seed_save", &value, false)
                        .map_err(|why| format!("line {}: {why}", n + 1))?,
                );
            }
            None if key.trim() == "goldens_dir" => {
                goldens_dir = Some(
                    folder_of_value("goldens_dir", &value, true)
                        .map_err(|why| format!("line {}: {why}", n + 1))?,
                );
            }
            None if key.trim() == "release_latency_ticks" => {
                release_latency_ticks = release_latency_of_value(&value)
                    .map_err(|why| format!("line {}: {why}", n + 1))?;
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
        } else if let Some(value) = get("mouse_move") {
            let Value::Pair(x, y) = value else {
                return Err(format!("step {}: mouse_move needs [x, y]", index + 1));
            };
            Op::MouseMove(*x, *y)
        } else if let Some((value, held)) = get("mouse_down")
            .map(|value| (value, true))
            .or_else(|| get("mouse_up").map(|value| (value, false)))
        {
            let button = match value {
                Value::Str(name) => MouseButton::parse(name),
                _ => None,
            }
            .ok_or_else(|| format!("step {}: unknown mouse button", index + 1))?;
            Op::MouseButton(button, held)
        } else if let Some(file) = text_of("oracle") {
            Op::Oracle(file)
        } else if let Some(name) = text_of("checkpoint") {
            let class = text_of("class").unwrap_or_else(|| "static".to_owned());
            let class = SceneClass::parse(&class)
                .ok_or_else(|| format!("step {}: unknown class {class:?}", index + 1))?;
            let masks = match text_of("mask") {
                Some(raw) => {
                    parse_masks(&raw).map_err(|why| format!("step {}: {why}", index + 1))?
                }
                None => Vec::new(),
            };
            if let Some(value) = get("score_ms") {
                score_ms_of_value(value).map_err(|why| format!("step {}: {why}", index + 1))?;
            }
            let settle_ms = match get("settle_ms") {
                Some(value) => Some(
                    settle_ms_of_value(value)
                        .map_err(|why| format!("step {}: {why}", index + 1))?,
                ),
                None => None,
            };
            Op::Checkpoint(CheckpointSpec {
                name,
                class,
                masks,
                settle_ms,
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
        hook_grab_ms,
        settle_ms,
        captured_with: None,
        seed_save,
        goldens_dir,
        release_latency_ticks,
    })
}

/// The most ticks a script may declare for `release_latency_ticks`, as the capture driver checks it.
pub(crate) const MAX_RELEASE_LATENCY_TICKS: u32 = 8;

/// A `release_latency_ticks` value: an integer from 0 to [`MAX_RELEASE_LATENCY_TICKS`].
pub(crate) fn release_latency_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ticks) if *ticks <= MAX_RELEASE_LATENCY_TICKS => Ok(*ticks),
        _ => Err(format!(
            "release_latency_ticks needs an integer in 0..={MAX_RELEASE_LATENCY_TICKS}"
        )),
    }
}

/// A folder key of a script (`seed_save`, `goldens_dir`), checked as the capture driver checks it: a string, relative,
/// without `..`, `.`, empty parts, backslashes or drives; `single` = one path component starting with `goldens`.
pub(crate) fn folder_of_value(key: &str, value: &Value, single: bool) -> Step<String> {
    let Value::Str(folder) = value else {
        return Err(format!("{key} must be a string"));
    };
    let parts: Vec<&str> = folder.split('/').collect();
    if folder.contains(['\\', ':'])
        || parts.iter().any(|part| matches!(*part, "" | "." | ".."))
        || (single && (parts.len() != 1 || !folder.starts_with("goldens")))
    {
        return Err(format!(
            "{key} must be a {} inside the target's folder, got {folder:?}",
            if single {
                "folder name starting with \"goldens\""
            } else {
                "relative folder path"
            }
        ));
    }
    Ok(folder.clone())
}

/// A `settle_ms` value: an integer of 0..=30000 milliseconds, where 0 switches the unsettled flag off.
pub(crate) fn settle_ms_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ms) if (0..=30000).contains(ms) => Ok(*ms),
        _ => Err("settle_ms must be an integer in 0..30000".to_owned()),
    }
}

/// A `score_ms` value: an integer of 1..=30000 milliseconds.
pub(crate) fn score_ms_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ms) if (1..=30000).contains(ms) => Ok(*ms),
        _ => Err("score_ms must be an integer in 1..30000".to_owned()),
    }
}

/// The plan as `(tick, text)` rows: the capture driver's `ticks` output.
pub(crate) fn plan_rows(script: &Script) -> Vec<(u32, String)> {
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
                tick += clock.wait(script.checkpoint_ms());
            }
            Op::Oracle(file) => rows.push((tick, format!("oracle {file}"))),
            Op::KeyDown(key) => rows.push((tick, format!("key_down {key}"))),
            Op::KeyUp(key) => rows.push((tick, format!("key_up {key}"))),
            Op::MouseMove(x, y) => rows.push((tick, format!("mouse_move {x} {y}"))),
            Op::MouseButton(button, held) => {
                let way = if *held { "down" } else { "up" };
                rows.push((tick, format!("mouse_{way} {}", button.name())));
            }
        }
    }
    rows.push((tick, "end".to_owned()));
    rows
}

/// The ticks a wait must keep after the checkpoint's input is held: a wait this long (more than
/// the slack) can give the held ticks back.
pub(crate) const HOLD_WAIT_MARGIN: u32 = 20;

/// The input a checkpoint's native burst never saw: the frames the engine renders after the plan
/// tick (up to `slack` of them) must come from the state at the request, but the script's next
/// tap already runs there. A checkpoint with a burst whose next ops are taps, then a wait longer
/// than `slack` plus [`HOLD_WAIT_MARGIN`] ticks, holds the taps for `slack` ticks; that wait gives
/// the ticks back, so every later checkpoint stays on its plan tick.
///
/// Returns the checkpoint ops (indices into `script.steps`) that hold, and the ticks each wait
/// op gives back.
pub(crate) fn input_holds(
    script: &Script,
    has_burst: impl Fn(&str) -> bool,
    slack: u32,
) -> (BTreeSet<usize>, std::collections::BTreeMap<usize, u32>) {
    let (mut holds, mut gives) = (BTreeSet::new(), std::collections::BTreeMap::new());
    let mut clock = WaitClock::new(script.ups_milli);
    for (index, op) in script.steps.iter().enumerate() {
        match op {
            Op::Wait(ms) => {
                clock.wait(*ms);
            }
            Op::Tap(_, hold) => {
                clock.wait(*hold);
            }
            Op::Checkpoint(spec) => {
                clock.wait(script.checkpoint_ms());
                if !has_burst(&spec.name) {
                    continue;
                }
                let mut ahead = clock;
                let mut next = index + 1;
                while let Some(Op::Tap(_, hold)) = script.steps.get(next) {
                    ahead.wait(*hold);
                    next += 1;
                }
                if next == index + 1 {
                    continue;
                }
                if let Some(Op::Wait(ms)) = script.steps.get(next)
                    && ahead.wait(*ms) >= slack.saturating_add(HOLD_WAIT_MARGIN)
                {
                    holds.insert(index);
                    gives.insert(next, slack);
                }
            }
            Op::Oracle(_)
            | Op::KeyDown(_)
            | Op::KeyUp(_)
            | Op::MouseMove(..)
            | Op::MouseButton(..) => {}
        }
    }
    (holds, gives)
}

/// The plan tick of every checkpoint, in script order (what [`plan_rows`] prints for them).
pub(crate) fn checkpoint_ticks(script: &Script) -> Vec<u64> {
    let mut ticks = Vec::new();
    let mut tick = 0u64;
    let mut clock = WaitClock::new(script.ups_milli);
    for op in &script.steps {
        match op {
            Op::Wait(ms) => tick += u64::from(clock.wait(*ms)),
            Op::Tap(_, hold) => tick += u64::from(clock.wait(*hold)),
            Op::Checkpoint(_) => {
                ticks.push(tick);
                tick += u64::from(clock.wait(script.checkpoint_ms()));
            }
            Op::Oracle(_)
            | Op::KeyDown(_)
            | Op::KeyUp(_)
            | Op::MouseMove(..)
            | Op::MouseButton(..) => {}
        }
    }
    ticks
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------
