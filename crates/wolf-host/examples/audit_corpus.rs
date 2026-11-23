//! Corpus-wide verification: finds every playable game under a folder and runs
//! the three autonomous tools on each, several games at a time, then prints one
//! table and, on request, writes it as JSON and as a Markdown dashboard.
//!
//! ```text
//! cargo run -p wolf-host --profile audit --example audit_corpus -- [--dir DIR] [--filter SUBSTR]
//!     [--explore-ticks N] [--sweep-ticks N] [--jobs N] [--timeout SECS] [--json FILE]
//!     [--markdown FILE] [--strict-static] [--no-build]
//! ```
//!
//! Per game the stages are
//!
//! - A. `audit_game_static`: commands, unknown opcodes, assets and database
//!   cells that are missing or out of range;
//! - B. `sweep_maps --continue-on-error`: every map entered and run for
//!   `--sweep-ticks` ticks (default 30): panics, missing assets, skipped
//!   opcodes, runaway loops;
//! - C. `explore_game --fast-sim --branch-snapshots 8`: the bot plays up to
//!   `--explore-ticks` ticks (default 2000) over at most 5 maps: messages
//!   read, choices answered, faults.
//!
//! Without `--dir` the games are those of `.targets/woditor_games/*` and
//! `.targets/*`; with it, those of `DIR/*` (or `DIR` itself, when it is a game).
//! A game is a folder holding `Data/` with game data in it, `Data.wolf` or
//! `BasicData.wolf`. A Pro game (`GamePro.exe`, or `.wolfx` files other than wrapped
//! fonts) with readable data is audited like any other; it is only labelled "Pro" in the report.
//!
//! The tools are the examples beside this one; they are built first (in the profile
//! this is built in) unless `--no-build`. The exit code is 1 when a game panics,
//! skips an opcode, meets an engine fault or fails a sweep; `--strict-static`
//! also fails it on static errors.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

#[allow(dead_code)]
#[path = "verify_support/mod.rs"]
mod verify_support;
use verify_support::{Args, write_json};

const USAGE: &str = "usage: audit_corpus [--dir DIR] [--filter SUBSTR] [--explore-ticks N] \
                     [--sweep-ticks N] [--jobs N] [--timeout SECS] [--json FILE] \
                     [--markdown FILE] [--strict-static] [--no-build]";

/// Where the games are looked for without `--dir`.
const DEFAULT_DIRS: [&str; 2] = [".targets/woditor_games", ".targets"];
const DEFAULT_EXPLORE_TICKS: u64 = 2000;
const DEFAULT_SWEEP_TICKS: u32 = 30;
/// Seconds a tool may run on one game before it is killed.
const DEFAULT_TIMEOUT_SECS: u64 = 600;
const EXPLORE_MAPS: usize = 5;
const EXPLORE_SNAPSHOTS: usize = 8;
/// The tools this runs, examples of this crate.
const TOOLS: [&str; 3] = ["audit_game_static", "sweep_maps", "explore_game"];

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// How a game's data is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum Format {
    /// Loose files in `Data/`.
    DataFolder,
    /// `Data.wolf` and the other archives beside it.
    Archive,
    /// `Data/` holding `BasicData.wolf` and the other archives of a split game.
    SplitArchive,
    /// A Pro game (`GamePro.exe`, `.wolfx` files other than wrapped fonts): its data is laid out as one
    /// of the above and is audited the same way; the label is for the report.
    Pro,
}

impl Format {
    fn label(self) -> &'static str {
        match self {
            Self::DataFolder => "Data folder",
            Self::Archive => "Archive",
            Self::SplitArchive => "Split archives",
            Self::Pro => "Pro",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Game {
    /// The game's folder name.
    name: String,
    folder: PathBuf,
    /// What the tools are given as `--data-dir`.
    data_dir: PathBuf,
    format: Format,
}

fn has_entry(dir: &Path, wanted: impl Fn(&str) -> bool) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| wanted(&entry.file_name().to_string_lossy().to_lowercase()))
}

/// Whether the (lower-case) file name `entry` is a per-file protected `.wolfx` file that does not
/// wrap a font.
fn is_wrapped_non_font(entry: &str) -> bool {
    entry.ends_with(".wolfx") && !wolf_parsers::protection::is_wolfx_font_name(entry)
}

/// `folder` as a game, if it is one.
fn classify(folder: &Path) -> Option<Game> {
    let name = folder.file_name()?.to_string_lossy().into_owned();
    let data = folder.join("Data");
    let loose = data.join("BasicData").is_dir() || data.join("basicdata").is_dir();
    let archive = has_entry(folder, |entry| {
        entry == "data.wolf" || entry == "basicdata.wolf"
    }) || has_entry(&data, |entry| entry == "basicdata.wolf");
    let pro = has_entry(folder, |entry| {
        // A wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) is no mark of the Pro
        // protection: a keyless wrapped font is decoded only in memory for text and never
        // written out, while any other wrapped file stays refused.
        entry == "gamepro.exe" || is_wrapped_non_font(entry)
    });
    let (data_dir, layout) = if loose {
        (data, Format::DataFolder)
    } else if has_entry(&data, |entry| entry == "basicdata.wolf") {
        (data, Format::SplitArchive)
    } else if archive {
        (folder.to_path_buf(), Format::Archive)
    } else {
        return None;
    };
    let format = if pro { Format::Pro } else { layout };
    Some(Game {
        name,
        folder: folder.to_path_buf(),
        data_dir,
        format,
    })
}

/// The games under `dirs`: each folder is one if it holds a game, and its
/// children are looked at too. Sorted by name, a folder met twice once.
fn discover(dirs: &[PathBuf], filter: Option<&str>) -> Vec<Game> {
    let mut seen = BTreeSet::new();
    let mut games = Vec::new();
    for dir in dirs {
        let mut folders = vec![dir.clone()];
        if let Ok(children) = std::fs::read_dir(dir) {
            let mut children: Vec<PathBuf> = children
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            children.sort();
            folders.extend(children);
        }
        for folder in folders {
            let key = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
            if let Some(game) = classify(&folder)
                && seen.insert(key)
            {
                games.push(game);
            }
        }
    }
    if let Some(filter) = filter {
        let filter = filter.to_lowercase();
        games.retain(|game| {
            game.name.to_lowercase().contains(&filter)
                || game
                    .folder
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
        });
    }
    games.sort_by_key(|game| game.name.to_lowercase());
    games
}

// ---------------------------------------------------------------------------
// The stages' results
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, serde::Serialize)]
struct StaticSummary {
    commands: u64,
    errors: usize,
    warnings: usize,
    unknown_opcodes: usize,
    missing_assets: usize,
    database_out_of_bounds: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
struct SweepSummary {
    maps_swept: usize,
    maps_failed: usize,
    panics: usize,
    operation_guards: usize,
    skipped_opcodes: usize,
    /// Behavior anomalies by kind (informational: they fail nothing).
    anomalies: BTreeMap<String, u64>,
    /// Issues of every other kind.
    other_faults: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
struct ExploreSummary {
    maps_visited: usize,
    messages_read: usize,
    choices_answered: usize,
    fps: f64,
    skipped_opcodes: usize,
    /// Behavior anomalies by kind (informational: they fail nothing).
    anomalies: BTreeMap<String, u64>,
    unique_faults: usize,
    backtracks: usize,
    /// The tool crashed (a panic or a signal).
    crashed: bool,
    /// A native save written at the end of the run (an in-memory slot) loaded back cleanly.
    native_save_ok: bool,
    /// Why that save fell back to the engine's own snapshot (`None`: it did not, or the explorer
    /// did not say).
    native_save_skip: Option<String>,
}

/// A stage that did not produce its report.
#[derive(Debug, Clone, serde::Serialize)]
struct StageError {
    stage: &'static str,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum Status {
    Pass,
    Fail,
    Skip,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct GameReport {
    name: String,
    folder: String,
    format: Format,
    title: String,
    status: Status,
    /// Why the game fails or is skipped.
    reasons: Vec<String>,
    /// What is worth a look but fails nothing (a native save that fell back to the snapshot).
    warnings: Vec<String>,
    static_audit: Option<StaticSummary>,
    sweep: Option<SweepSummary>,
    explore: Option<ExploreSummary>,
    stage_errors: Vec<StageError>,
    duration_ms: u64,
}

impl GameReport {
    /// Panics, skipped opcodes and engine faults over every stage.
    fn faults(&self) -> usize {
        let sweep = self
            .sweep
            .as_ref()
            .map_or(0, |s| s.panics + s.skipped_opcodes + s.other_faults);
        let explore = self.explore.as_ref().map_or(0, |e| {
            e.unique_faults + e.skipped_opcodes + usize::from(e.crashed)
        });
        sweep + explore
    }

    /// The behavior anomalies of the sweep and the exploration, by kind.
    fn anomalies(&self) -> BTreeMap<String, u64> {
        let mut all = BTreeMap::new();
        let stages = self
            .sweep
            .iter()
            .map(|s| &s.anomalies)
            .chain(self.explore.iter().map(|e| &e.anomalies));
        for stage in stages {
            for (name, count) in stage {
                let slot: &mut u64 = all.entry(name.clone()).or_insert(0);
                *slot = slot.saturating_add(*count);
            }
        }
        all
    }
}

/// `Kind=n, Kind=n` for a printed line.
fn format_anomalies(map: &BTreeMap<String, u64>) -> String {
    map.iter()
        .map(|(name, count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The behavior anomalies of every game with any, one line each; empty when none.
fn render_anomalies(reports: &[GameReport]) -> String {
    reports
        .iter()
        .filter_map(|report| {
            let anomalies = report.anomalies();
            (!anomalies.is_empty())
                .then(|| format!("  {}: {}\n", report.title, format_anomalies(&anomalies)))
        })
        .collect()
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn count(value: &Value, key: &str) -> usize {
    usize::try_from(number(value, key)).unwrap_or(usize::MAX)
}

/// The `anomalies` object of a tool's report: kind name to count.
fn anomalies_of(report: &Value) -> BTreeMap<String, u64> {
    report
        .get("anomalies")
        .and_then(Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter_map(|(name, count)| Some((name.clone(), count.as_u64()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// The summary of `audit_game_static`'s report.
fn summarize_static(report: &Value) -> StaticSummary {
    let mut summary = StaticSummary {
        commands: number(report, "total_commands"),
        ..StaticSummary::default()
    };
    let findings = report
        .get("findings")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    for finding in findings {
        let severity = finding.get("severity").and_then(Value::as_str);
        let category = finding.get("category").and_then(Value::as_str);
        match severity {
            Some("Error") => summary.errors += 1,
            Some("Warning") => summary.warnings += 1,
            _ => {}
        }
        match category {
            Some("UnknownOpcode") => summary.unknown_opcodes += 1,
            Some("MissingAsset") if severity == Some("Error") => summary.missing_assets += 1,
            Some("DatabaseOutOfBounds") if severity == Some("Error") => {
                summary.database_out_of_bounds += 1;
            }
            _ => {}
        }
    }
    summary
}

/// The summary of `sweep_maps`' report.
fn summarize_sweep(report: &Value) -> SweepSummary {
    let mut summary = SweepSummary {
        maps_swept: count(report, "maps_swept"),
        maps_failed: count(report, "maps_failed"),
        anomalies: anomalies_of(report),
        ..SweepSummary::default()
    };
    let results = report
        .get("results")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    for issue in results
        .iter()
        .filter_map(|result| result.get("issues").and_then(Value::as_array))
        .flatten()
    {
        let message = issue.get("message").and_then(Value::as_str).unwrap_or("");
        match issue.get("kind").and_then(Value::as_str) {
            Some("Panic") => summary.panics += 1,
            Some("OperationGuard") => summary.operation_guards += 1,
            _ if message.contains("SkippedOpcode") => summary.skipped_opcodes += 1,
            _ => summary.other_faults += 1,
        }
    }
    summary
}

/// The summary of `explore_game`'s report.
fn summarize_explore(report: &Value) -> ExploreSummary {
    ExploreSummary {
        maps_visited: count(report, "maps_visited"),
        messages_read: count(report, "messages_read"),
        choices_answered: count(report, "choices_answered"),
        fps: report.get("fps").and_then(Value::as_f64).unwrap_or(0.0),
        skipped_opcodes: count(report, "skipped_opcodes"),
        anomalies: anomalies_of(report),
        unique_faults: count(report, "unique_faults"),
        backtracks: count(report, "backtracks"),
        crashed: false,
        native_save_ok: report
            .get("native_save_ok")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        native_save_skip: report
            .get("native_save_skip")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// Decides a game's status and says why it fails.
fn judge(report: &mut GameReport, strict_static: bool) {
    let mut reasons = Vec::new();
    for error in &report.stage_errors {
        reasons.push(format!("{}: {}", error.stage, error.message));
    }
    if let Some(audit) = &report.static_audit {
        if audit.unknown_opcodes > 0 {
            reasons.push(format!("{} unknown opcode(s)", audit.unknown_opcodes));
        }
        if strict_static && audit.errors > 0 {
            reasons.push(format!("{} static error(s)", audit.errors));
        }
    }
    if let Some(sweep) = &report.sweep {
        if sweep.panics > 0 {
            reasons.push(format!("{} sweep panic(s)", sweep.panics));
        }
        if sweep.skipped_opcodes > 0 {
            reasons.push(format!(
                "{} skipped opcode(s) in the sweep",
                sweep.skipped_opcodes
            ));
        }
        if sweep.maps_failed > 0 {
            reasons.push(format!(
                "{} of {} map(s) failed the sweep",
                sweep.maps_failed, sweep.maps_swept
            ));
        }
    }
    if let Some(explore) = &report.explore {
        if explore.crashed {
            reasons.push("the explorer crashed".to_owned());
        }
        if explore.skipped_opcodes > 0 {
            reasons.push(format!(
                "{} skipped opcode(s) while exploring",
                explore.skipped_opcodes
            ));
        }
        if explore.unique_faults > 0 {
            reasons.push(format!(
                "{} unique fault(s) while exploring",
                explore.unique_faults
            ));
        }
    }
    report.status = if reasons.is_empty() {
        Status::Pass
    } else {
        Status::Fail
    };
    report.reasons = reasons;
    report.warnings = report
        .explore
        .iter()
        .filter_map(|explore| explore.native_save_skip.as_ref())
        .map(|why| format!("native save fell back to the engine snapshot: {why}"))
        .collect();
}

// ---------------------------------------------------------------------------
// Running the tools
// ---------------------------------------------------------------------------

struct Settings {
    explore_ticks: u64,
    sweep_ticks: u32,
    timeout: Duration,
    strict_static: bool,
    /// The folder of the tools' binaries.
    tools: PathBuf,
    /// Where the tools write their reports.
    work: PathBuf,
    /// Threads each sweep uses.
    sweep_jobs: usize,
}

fn tool_path(settings: &Settings, tool: &str) -> PathBuf {
    settings
        .tools
        .join(format!("{tool}{}", std::env::consts::EXE_SUFFIX))
}

/// Runs `tool` with `args`; its stdout is dropped and its stderr kept in
/// `stderr_file`. Returns the exit code (`None`: killed by a signal or the
/// timeout) and whether the timeout fired.
fn run_tool(
    settings: &Settings,
    tool: &str,
    args: &[String],
    stderr_file: &Path,
) -> Result<(Option<i32>, bool), String> {
    let stderr = std::fs::File::create(stderr_file).map_err(|error| error.to_string())?;
    let mut child = Command::new(tool_path(settings, tool))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|error| format!("cannot start {tool}: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok((status.code(), false)),
            Ok(None) if started.elapsed() > settings.timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((None, true));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// The first line of the file the tool's stderr went to.
fn first_line(file: &Path) -> String {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| {
            text.lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// One stage: runs the tool with `--json` and reads the report it wrote. Exit
/// codes 0 and 1 are verdicts (the report has the details); anything else is
/// a failure of the tool, returned as the stage error and the exit code.
fn run_stage(
    settings: &Settings,
    game: &Game,
    tool: &'static str,
    extra: &[String],
) -> Result<Value, (StageError, Option<i32>)> {
    let report = settings.work.join(format!("{}.{tool}.json", game.name));
    let stderr = settings.work.join(format!("{}.{tool}.err", game.name));
    let _ = std::fs::remove_file(&report);
    let mut args = vec![
        "--data-dir".to_owned(),
        game.data_dir.to_string_lossy().into_owned(),
    ];
    args.extend_from_slice(extra);
    args.push("--json".to_owned());
    args.push(report.to_string_lossy().into_owned());
    let fail = |message: String, code| -> Result<Value, (StageError, Option<i32>)> {
        Err((
            StageError {
                stage: tool,
                message,
            },
            code,
        ))
    };
    let (code, timed_out) = match run_tool(settings, tool, &args, &stderr) {
        Ok(result) => result,
        Err(message) => return fail(message, None),
    };
    if timed_out {
        return fail(
            format!("timed out after {}s", settings.timeout.as_secs()),
            None,
        );
    }
    let text = std::fs::read_to_string(&report).ok();
    match (code, text) {
        (Some(0 | 1), Some(text)) => match serde_json::from_str(&text) {
            Ok(value) => Ok(value),
            Err(error) => fail(format!("unreadable report: {error}"), code),
        },
        (Some(code @ 2..), _) => {
            let why = first_line(&stderr);
            fail(format!("exit {code}: {why}"), Some(code))
        }
        (None, _) => fail(format!("killed: {}", first_line(&stderr)), None),
        (Some(code), _) => fail(format!("exit {code}, no report"), Some(code)),
    }
}

fn game_title(game: &Game) -> String {
    let files = wolf_host::open_dir_files(&game.data_dir);
    wolf_host::game_title(files.as_ref())
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| game.name.clone())
}

/// Keeps `report` as the result of game `at` (none: a game not in the list).
fn store_report(results: &Mutex<Vec<Option<GameReport>>>, at: Option<usize>, report: GameReport) {
    if let (Ok(mut results), Some(at)) = (results.lock(), at) {
        results[at] = Some(report);
    }
}

/// All three stages on `game`.
fn audit_game(settings: &Settings, game: &Game) -> GameReport {
    let started = Instant::now();
    let mut report = GameReport {
        name: game.name.clone(),
        folder: game.folder.display().to_string(),
        format: game.format,
        title: game_title(game),
        status: Status::Pass,
        reasons: Vec::new(),
        warnings: Vec::new(),
        static_audit: None,
        sweep: None,
        explore: None,
        stage_errors: Vec::new(),
        duration_ms: 0,
    };
    match run_stage(settings, game, "audit_game_static", &[]) {
        Ok(value) => report.static_audit = Some(summarize_static(&value)),
        Err((error, _)) => report.stage_errors.push(error),
    }
    let sweep_args = [
        "--ticks".to_owned(),
        settings.sweep_ticks.to_string(),
        "--continue-on-error".to_owned(),
        "--jobs".to_owned(),
        settings.sweep_jobs.to_string(),
    ];
    match run_stage(settings, game, "sweep_maps", &sweep_args) {
        Ok(value) => report.sweep = Some(summarize_sweep(&value)),
        Err((error, _)) => report.stage_errors.push(error),
    }
    let explore_args = [
        "--fast-sim".to_owned(),
        "--branch-snapshots".to_owned(),
        EXPLORE_SNAPSHOTS.to_string(),
        "--max-ticks".to_owned(),
        settings.explore_ticks.to_string(),
        "--max-maps".to_owned(),
        EXPLORE_MAPS.to_string(),
    ];
    match run_stage(settings, game, "explore_game", &explore_args) {
        Ok(value) => report.explore = Some(summarize_explore(&value)),
        // A panic exits 101: the explorer crashed, not a stage that failed to run.
        Err((error, Some(101))) => {
            report.explore = Some(ExploreSummary {
                crashed: true,
                ..ExploreSummary::default()
            });
            report.stage_errors.push(error);
        }
        Err((error, _)) => report.stage_errors.push(error),
    }
    judge(&mut report, settings.strict_static);
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

fn static_cell(report: &GameReport) -> String {
    report
        .static_audit
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| format!("{} err", s.errors))
}

fn sweep_cell(report: &GameReport) -> String {
    report.sweep.as_ref().map_or_else(
        || "-".to_owned(),
        |s| {
            format!(
                "{}/{} {}",
                s.maps_swept - s.maps_failed.min(s.maps_swept),
                s.maps_swept,
                if s.maps_failed == 0 { "PASS" } else { "FAIL" }
            )
        },
    )
}

fn explore_cell(report: &GameReport) -> String {
    report.explore.as_ref().map_or_else(
        || "-".to_owned(),
        |e| {
            if e.crashed {
                "crashed".to_owned()
            } else {
                let save = if e.native_save_skip.is_some() {
                    ", save fallback"
                } else {
                    ""
                };
                format!(
                    "{} maps, {} msgs, {:.0} FPS{save}",
                    e.maps_visited, e.messages_read, e.fps
                )
            }
        },
    )
}

fn format_cell(report: &GameReport) -> &'static str {
    report.format.label()
}

/// The consolidated table, one row a game.
fn render_table(reports: &[GameReport]) -> String {
    let rows: Vec<[String; 7]> = reports
        .iter()
        .map(|report| {
            [
                report.title.chars().take(28).collect(),
                format_cell(report).to_owned(),
                static_cell(report),
                sweep_cell(report),
                explore_cell(report),
                report.faults().to_string(),
                report.status.label().to_owned(),
            ]
        })
        .collect();
    let header = [
        "Game",
        "Format",
        "Static",
        "Sweep (Maps)",
        "Explore (Maps/Msgs/FPS)",
        "Faults",
        "Status",
    ]
    .map(str::to_owned);
    let mut widths = header.each_ref().map(|cell| cell.chars().count());
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |row: &[String; 7]| {
        row.iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    let mut out = line(&header);
    out.push('\n');
    out.push_str(&"-".repeat(widths.iter().sum::<usize>() + 2 * (widths.len() - 1)));
    for row in &rows {
        out.push('\n');
        out.push_str(&line(row));
    }
    out
}

fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The GitHub-Flavored Markdown dashboard.
fn render_markdown(reports: &[GameReport]) -> String {
    let mut out = String::from("# Corpus verification\n\n");
    let passed = reports.iter().filter(|r| r.status == Status::Pass).count();
    let failed = reports.iter().filter(|r| r.status == Status::Fail).count();
    let skipped = reports.iter().filter(|r| r.status == Status::Skip).count();
    let _ = writeln!(
        out,
        "{} game(s): {passed} passed, {failed} failed, {skipped} skipped.\n",
        reports.len()
    );
    out.push_str(
        "| Game | Format | Static | Sweep (Maps) | Explore (Maps/Msgs/FPS) | Faults | Status |\n",
    );
    out.push_str("| --- | --- | --- | --- | --- | ---: | --- |\n");
    for report in reports {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            escape_cell(&report.title),
            format_cell(report),
            static_cell(report),
            sweep_cell(report),
            escape_cell(&explore_cell(report)),
            report.faults(),
            report.status.label(),
        );
    }
    let anomalies: Vec<(&GameReport, BTreeMap<String, u64>)> = reports
        .iter()
        .map(|report| (report, report.anomalies()))
        .filter(|(_, anomalies)| !anomalies.is_empty())
        .collect();
    if !anomalies.is_empty() {
        out.push_str("\n## Behavior anomalies\n\n");
        for (report, counts) in &anomalies {
            let _ = writeln!(
                out,
                "- **{}**: {}",
                escape_cell(&report.title),
                format_anomalies(counts)
            );
        }
    }
    let notable: Vec<&GameReport> = reports
        .iter()
        .filter(|report| !report.reasons.is_empty() || !report.warnings.is_empty())
        .collect();
    if !notable.is_empty() {
        out.push_str("\n## Details\n\n");
        for report in notable {
            let _ = writeln!(
                out,
                "- **{}** ({}):",
                escape_cell(&report.title),
                report.status.label()
            );
            for reason in &report.reasons {
                let _ = writeln!(out, "  - {}", escape_cell(reason));
            }
            for warning in &report.warnings {
                let _ = writeln!(out, "  - warning: {}", escape_cell(warning));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

/// The Cargo profile this binary was built in, read from `target/<profile>/examples/`; the tools are
/// built in the same one.
fn own_profile() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let profile = exe.parent()?.parent()?.file_name()?.to_str()?;
    Some(profile.to_owned())
}

/// Builds the tools, in the profile this binary was built in.
fn build_tools() -> Result<(), String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut command = Command::new(cargo);
    command.args(["build", "-p", "wolf-host"]);
    match own_profile().as_deref() {
        Some("debug") => {}
        Some("release") => {
            command.arg("--release");
        }
        Some(other) => {
            command.args(["--profile", other]);
        }
        None if !cfg!(debug_assertions) => {
            command.arg("--release");
        }
        None => {}
    }
    for tool in TOOLS {
        command.args(["--example", tool]);
    }
    let status = command
        .status()
        .map_err(|error| format!("cannot run cargo: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("building the tools failed".to_owned())
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let parsed = Args::parse(
        &raw,
        &[
            "--dir",
            "--filter",
            "--explore-ticks",
            "--sweep-ticks",
            "--jobs",
            "--timeout",
            "--json",
            "--markdown",
        ],
        &["--strict-static", "--no-build"],
        USAGE,
    )
    .and_then(|args| {
        let explore_ticks = args.number("--explore-ticks", DEFAULT_EXPLORE_TICKS)?;
        let sweep_ticks = args.number("--sweep-ticks", DEFAULT_SWEEP_TICKS)?;
        let timeout = args.number("--timeout", DEFAULT_TIMEOUT_SECS)?;
        let jobs = args.number(
            "--jobs",
            std::thread::available_parallelism().map_or(4, usize::from),
        )?;
        Ok((args, explore_ticks, sweep_ticks, timeout, jobs.max(1)))
    });
    let (args, explore_ticks, sweep_ticks, timeout, jobs) = match parsed {
        Ok(parsed) => parsed,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let dirs: Vec<PathBuf> = match args.value("--dir") {
        Some(dir) => vec![PathBuf::from(dir)],
        None => DEFAULT_DIRS.iter().map(PathBuf::from).collect(),
    };
    let games = discover(&dirs, args.value("--filter"));
    if games.is_empty() {
        eprintln!(
            "no game found under {}",
            dirs.iter()
                .map(|dir| dir.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        return ExitCode::from(2);
    }
    if !args.has("--no-build")
        && let Err(why) = build_tools()
    {
        eprintln!("{why}");
        return ExitCode::from(2);
    }
    let Some(tools) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        eprintln!("cannot find the folder of the tools");
        return ExitCode::from(2);
    };
    let work = std::env::temp_dir().join(format!("easywolf_audit_corpus_{}", std::process::id()));
    if let Err(error) = std::fs::create_dir_all(&work) {
        eprintln!("{}: {error}", work.display());
        return ExitCode::from(2);
    }
    let workers = jobs.min(games.len());
    let settings = Settings {
        explore_ticks,
        sweep_ticks,
        timeout: Duration::from_secs(timeout),
        strict_static: args.has("--strict-static"),
        tools,
        work: work.clone(),
        sweep_jobs: (jobs / workers).max(1),
    };
    for tool in TOOLS {
        if !tool_path(&settings, tool).is_file() {
            eprintln!(
                "{} is not built beside this tool (run without --no-build)",
                tool_path(&settings, tool).display()
            );
            return ExitCode::from(2);
        }
    }

    println!(
        "== audit_corpus: {} game(s), {workers} at a time, {explore_ticks} explore ticks, {sweep_ticks} sweep ticks ==",
        games.len()
    );
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let finished = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<GameReport>>> = Mutex::new(games.iter().map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(game) = games.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let report = audit_game(&settings, game);
                    let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
                    println!(
                        "[{done}/{}] {:<28} {} ({:.1}s){}",
                        games.len(),
                        report.title.chars().take(28).collect::<String>(),
                        report.status.label(),
                        report.duration_ms as f64 / 1000.0,
                        report
                            .reasons
                            .first()
                            .map_or_else(String::new, |why| format!(" - {why}"))
                    );
                    let at = games.iter().position(|g| g.folder == game.folder);
                    store_report(&results, at, report);
                }
            });
        }
    });
    let reports: Vec<GameReport> = results
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .into_iter()
        .flatten()
        .collect();
    let _ = std::fs::remove_dir_all(&work);

    println!("\n{}", render_table(&reports));
    let anomalies = render_anomalies(&reports);
    if !anomalies.is_empty() {
        println!("\nbehavior anomalies (informational):\n{anomalies}");
    }
    let failed = reports.iter().filter(|r| r.status == Status::Fail).count();
    let skipped = reports.iter().filter(|r| r.status == Status::Skip).count();
    println!(
        "\n{} game(s): {} passed, {failed} failed, {skipped} skipped, in {:.0}s",
        reports.len(),
        reports.len() - failed - skipped,
        started.elapsed().as_secs_f64()
    );
    for report in reports.iter().filter(|r| r.status == Status::Fail) {
        println!("  FAIL {}:", report.title);
        for reason in &report.reasons {
            println!("    - {reason}");
        }
    }
    for report in reports.iter().filter(|r| !r.warnings.is_empty()) {
        println!("  WARN {}:", report.title);
        for warning in &report.warnings {
            println!("    - {warning}");
        }
    }
    if let Some(file) = args.value("--json")
        && let Err(why) = write_json(Path::new(file), &reports)
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    if let Some(file) = args.value("--markdown")
        && let Err(why) = std::fs::write(file, render_markdown(&reports))
    {
        eprintln!("--markdown: {file}: {why}");
        return ExitCode::from(2);
    }
    ExitCode::from(u8::from(failed > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(name: &str) -> GameReport {
        GameReport {
            name: name.to_owned(),
            folder: format!("games/{name}"),
            format: Format::DataFolder,
            title: name.to_owned(),
            status: Status::Pass,
            reasons: Vec::new(),
            warnings: Vec::new(),
            static_audit: Some(StaticSummary::default()),
            sweep: Some(SweepSummary {
                maps_swept: 4,
                ..SweepSummary::default()
            }),
            explore: Some(ExploreSummary {
                maps_visited: 5,
                messages_read: 22,
                fps: 480.4,
                ..ExploreSummary::default()
            }),
            stage_errors: Vec::new(),
            duration_ms: 1500,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("audit_corpus_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn games_are_found_by_their_data() {
        let root = scratch("discover");
        let make = |path: &str| std::fs::create_dir_all(root.join(path)).unwrap();
        let touch = |path: &str| std::fs::write(root.join(path), b"x").unwrap();
        make("Loose/Data/BasicData");
        make("Packed");
        touch("Packed/Data.wolf");
        // Fonts in Data/ beside a Data.wolf: the archive is the game.
        make("Both/Data");
        touch("Both/Data/font.ttf");
        touch("Both/Data.wolf");
        make("Split/Data");
        touch("Split/Data/BasicData.wolf");
        make("ProGame");
        touch("ProGame/Data.wolf");
        touch("ProGame/GamePro.exe");
        // A Pro game with loose data is audited from its Data folder.
        make("ProLoose/Data/BasicData");
        touch("ProLoose/GamePro.exe");
        make("NotAGame/renders");

        let games = discover(std::slice::from_ref(&root), None);
        let found: Vec<(&str, Format)> =
            games.iter().map(|g| (g.name.as_str(), g.format)).collect();
        assert_eq!(
            found,
            [
                ("Both", Format::Archive),
                ("Loose", Format::DataFolder),
                ("Packed", Format::Archive),
                ("ProGame", Format::Pro),
                ("ProLoose", Format::Pro),
                ("Split", Format::SplitArchive),
            ]
        );
        let data_dir = |name: &str| {
            let game = games.iter().find(|g| g.name == name).unwrap();
            game.data_dir.strip_prefix(&root).unwrap().to_path_buf()
        };
        assert_eq!(data_dir("Loose"), Path::new("Loose/Data"));
        assert_eq!(data_dir("Both"), Path::new("Both"));
        assert_eq!(data_dir("Split"), Path::new("Split/Data"));
        assert_eq!(data_dir("ProGame"), Path::new("ProGame"));
        assert_eq!(data_dir("ProLoose"), Path::new("ProLoose/Data"));
        // The filter matches the folder name in any case.
        let only = discover(std::slice::from_ref(&root), Some("pack"));
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].name, "Packed");
        // A game folder given itself, and the same folder met twice.
        let twice = discover(&[root.join("Loose"), root.join("Loose")], None);
        assert_eq!(twice.len(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_static_report_is_counted_by_severity_and_category() {
        let finding = |severity, category| json!({"severity": severity, "category": category});
        let summary = summarize_static(&json!({
            "total_commands": 120,
            "findings": [
                finding("Error", "UnknownOpcode"),
                finding("Error", "MissingAsset"),
                finding("Warning", "MissingAsset"),
                finding("Error", "DatabaseOutOfBounds"),
                finding("Warning", "InvalidFlag"),
                finding("Info", "DeadCode"),
            ],
        }));
        assert_eq!(
            (
                summary.commands,
                summary.errors,
                summary.warnings,
                summary.unknown_opcodes,
                summary.missing_assets,
                summary.database_out_of_bounds
            ),
            (120, 3, 2, 1, 1, 1)
        );
        assert_eq!(summarize_static(&json!({})).errors, 0);
    }

    #[test]
    fn the_sweep_report_separates_panics_skips_and_guards() {
        let issue = |kind, message| json!({"kind": kind, "message": message});
        let summary = summarize_sweep(&json!({
            "maps_swept": 3,
            "maps_failed": 2,
            "results": [
                {"issues": [issue("Panic", "boom"), issue("OperationGuard", "loop")]},
                {"issues": [
                    issue("EngineFault", "SkippedOpcode: skipped command 9"),
                    issue("EngineFault", "MissingPicture: a.png"),
                ]},
                {"issues": []},
            ],
        }));
        assert_eq!(
            (
                summary.maps_swept,
                summary.maps_failed,
                summary.panics,
                summary.operation_guards,
                summary.skipped_opcodes,
                summary.other_faults
            ),
            (3, 2, 1, 1, 1, 1)
        );
    }

    #[test]
    fn a_game_fails_for_a_panic_a_skipped_opcode_or_a_fault() {
        let mut clean = report("Clean");
        judge(&mut clean, false);
        assert_eq!((clean.status, clean.faults()), (Status::Pass, 0));

        let mut panicked = report("Panicked");
        panicked.sweep.as_mut().unwrap().panics = 1;
        panicked.sweep.as_mut().unwrap().maps_failed = 1;
        judge(&mut panicked, false);
        assert_eq!(panicked.status, Status::Fail);
        assert!(panicked.reasons.iter().any(|r| r.contains("panic")));

        let mut skipping = report("Skipping");
        skipping.explore.as_mut().unwrap().skipped_opcodes = 2;
        judge(&mut skipping, false);
        assert_eq!((skipping.status, skipping.faults()), (Status::Fail, 2));

        let mut faulty = report("Faulty");
        faulty.explore.as_mut().unwrap().unique_faults = 1;
        judge(&mut faulty, false);
        assert_eq!(faulty.status, Status::Fail);

        let mut broken = report("Broken");
        broken.stage_errors.push(StageError {
            stage: "sweep_maps",
            message: "timed out".to_owned(),
        });
        judge(&mut broken, false);
        assert_eq!(broken.status, Status::Fail);
        assert_eq!(broken.reasons, ["sweep_maps: timed out"]);
    }

    #[test]
    fn static_errors_fail_a_game_only_when_strict() {
        let mut noisy = report("Noisy");
        noisy.static_audit.as_mut().unwrap().errors = 7;
        judge(&mut noisy, false);
        assert_eq!(noisy.status, Status::Pass);
        judge(&mut noisy, true);
        assert_eq!(noisy.status, Status::Fail);
        // An unknown opcode is the engine's gap, strict or not.
        let mut unknown = report("Unknown");
        unknown.static_audit.as_mut().unwrap().unknown_opcodes = 1;
        judge(&mut unknown, false);
        assert_eq!(unknown.status, Status::Fail);
    }

    #[test]
    fn the_table_and_the_dashboard_list_every_game() {
        let mut failing = report("Bad | Game");
        failing.sweep.as_mut().unwrap().maps_failed = 1;
        failing.sweep.as_mut().unwrap().panics = 1;
        judge(&mut failing, false);
        let mut skipped = report("Pro");
        skipped.status = Status::Skip;
        skipped.static_audit = None;
        skipped.sweep = None;
        skipped.explore = None;
        skipped.reasons = vec!["Pro game".to_owned()];
        let reports = [report("Fine"), failing, skipped];

        let table = render_table(&reports);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 2 + reports.len());
        assert!(lines[0].starts_with("Game"));
        assert!(lines[2].contains("0 err") && lines[2].contains("4/4 PASS"));
        assert!(lines[2].contains("5 maps, 22 msgs, 480 FPS") && lines[2].ends_with("PASS"));
        assert!(lines[3].contains("3/4 FAIL") && lines[3].ends_with("FAIL"));
        assert!(lines[4].ends_with("SKIP"));

        let markdown = render_markdown(&reports);
        assert!(markdown.contains("3 game(s): 1 passed, 1 failed, 1 skipped."));
        assert!(markdown.contains("| Fine | Data folder | 0 err | 4/4 PASS |"));
        assert!(markdown.contains("Bad \\| Game"), "pipes are escaped");
        assert!(markdown.contains("## Details"));
        assert!(markdown.contains("1 sweep panic(s)"));
    }

    #[test]
    fn the_options_are_known() {
        let parse = |args: &[&str]| {
            let raw: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            Args::parse(
                &raw,
                &["--dir", "--filter", "--explore-ticks", "--jobs"],
                &["--no-build"],
                USAGE,
            )
        };
        let args = parse(&["--dir", "x", "--explore-ticks", "9", "--no-build"]).unwrap();
        assert_eq!(args.value("--dir"), Some("x"));
        assert_eq!(args.number("--explore-ticks", 0_u64), Ok(9));
        assert!(args.has("--no-build"));
        assert!(parse(&["--nope"]).is_err());
    }
}
