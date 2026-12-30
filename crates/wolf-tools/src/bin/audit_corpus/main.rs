//! Corpus-wide verification: finds every playable game under a folder, at any depth, and runs
//! the headless tools on each, several games at a time, then prints one table and, on request,
//! writes it as JSON and as a Markdown dashboard.
//!
//! ```text
//! cargo run -p wolf-tools --profile audit --bin audit_corpus -- [--dir DIR] [--filter SUBSTR]
//!     [--explore-ticks N] [--explore-maps N] [--sweep-ticks N] [--jobs N] [--timeout SECS]
//!     [--json FILE] [--markdown FILE] [--strict-static] [--strict-assets] [--freeze-saves DIR]
//!     [--no-build]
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
//!   `--explore-ticks` ticks (default 2000) over at most `--explore-maps` maps (default 5):
//!   messages read, choices answered, faults.
//!
//! After the games, every native `.sav` file under the folders searched is loaded with
//! `check_saves`; the report counts them per save version (container and header magic), and
//! `--freeze-saves DIR` copies one save of each version there.
//!
//! Without `--dir` the games are those of the editor-release folders and the other reference
//! games; with it, those under `DIR`. A folder is a game when it holds `Data/` with game data in
//! it, `Data.wolf` or `BasicData.wolf`; the search goes down through the other folders and stops
//! at a game. A game whose `Data/` holds only per-file protected `.data` containers, or whose
//! static stage fails with a message about a key or protection, is reported `locked`: it needs
//! an unlock path, and the run does not count it as a failure. A Pro game (`GamePro.exe`, or
//! `.wolfx` files other than wrapped fonts) with readable data is audited like any other; it is
//! only labelled "Pro" in the report.
//!
//! The sweep and the exploration run with `--lenient`: a map whose tileset image the game lacks
//! is skipped and counted (`maps_skipped`) instead of refusing the game. `--strict-assets`
//! restores the refusal; such a game is then reported `incomplete`.
//!
//! The tools are the binaries beside this one; they are built first (in the profile
//! this is built in) unless `--no-build`. At most `--jobs` games run at once (default 3). The
//! exit code is 1 when a game fails (a panic, a skipped opcode, an engine fault, a failed boot
//! or sweep); `--strict-static` also fails it on static errors.

mod discover;
mod markdown;
mod saves;
#[cfg(test)]
mod tests;

use crate::discover::{Format, Game, discover};
use crate::markdown::{render_counts, render_markdown, render_table};
use crate::saves::{SaveReport, check_saves, freeze_saves, render_saves};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wolf_tools::verify_support::{Args, write_json};

pub(crate) const USAGE: &str = "usage: audit_corpus [--dir DIR] [--filter SUBSTR] [--explore-ticks N] \
                     [--explore-maps N] [--sweep-ticks N] [--jobs N] [--timeout SECS] \
                     [--json FILE] [--markdown FILE] [--strict-static] [--strict-assets] \
                     [--freeze-saves DIR] [--no-build]";

/// Where the games are looked for without `--dir`.
pub(crate) const DEFAULT_DIRS: [&str; 2] = [".targets/woditor_games", ".targets"];

pub(crate) const DEFAULT_EXPLORE_TICKS: u64 = 2000;

pub(crate) const DEFAULT_SWEEP_TICKS: u32 = 30;

/// Seconds a tool may run on one game before it is killed.
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 600;

pub(crate) const DEFAULT_EXPLORE_MAPS: usize = 5;

pub(crate) const EXPLORE_SNAPSHOTS: usize = 8;

/// Games run at once unless `--jobs` says otherwise: each one holds a loaded game and a renderer.
pub(crate) const DEFAULT_JOBS: usize = 3;

/// Folders a search goes down below its starting folder.
pub(crate) const MAX_DEPTH: usize = 8;

/// Save files handed to one `check_saves` run.
pub(crate) const SAVE_BATCH: usize = 40;

/// What `sweep_maps` and `explore_game` say of a game with a stand-in graphic (strict assets).
pub(crate) const STAND_IN: &str = "synthetic stand-ins for";

/// The tools this runs, binaries of this crate.
pub(crate) const TOOLS: [&str; 4] = [
    "audit_game_static",
    "sweep_maps",
    "explore_game",
    "check_saves",
];

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct StaticSummary {
    pub(crate) commands: u64,
    pub(crate) errors: usize,
    pub(crate) warnings: usize,
    pub(crate) unknown_opcodes: usize,
    pub(crate) missing_assets: usize,
    pub(crate) database_out_of_bounds: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct SweepSummary {
    pub(crate) maps_swept: usize,
    pub(crate) maps_failed: usize,
    /// Maps left out for want of a tileset image (lenient assets).
    pub(crate) maps_skipped: usize,
    pub(crate) panics: usize,
    pub(crate) operation_guards: usize,
    pub(crate) skipped_opcodes: usize,
    /// Behavior anomalies by kind (informational: they fail nothing).
    pub(crate) anomalies: BTreeMap<String, u64>,
    /// Issues of every other kind.
    pub(crate) other_faults: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct ExploreSummary {
    pub(crate) maps_visited: usize,
    /// Maps entered without their tileset image (lenient assets).
    pub(crate) maps_skipped: usize,
    pub(crate) messages_read: usize,
    pub(crate) choices_answered: usize,
    /// Engine ticks played.
    pub(crate) ticks: u64,
    /// Why the explorer stopped.
    pub(crate) stop: String,
    /// Why the game did not boot or play on, when the explorer says.
    pub(crate) failure: Option<String>,
    pub(crate) fps: f64,
    pub(crate) skipped_opcodes: usize,
    /// Behavior anomalies by kind (informational: they fail nothing).
    pub(crate) anomalies: BTreeMap<String, u64>,
    pub(crate) unique_faults: usize,
    pub(crate) backtracks: usize,
    /// The tool crashed (a panic or a signal).
    pub(crate) crashed: bool,
    /// A native save written at the end of the run (an in-memory slot) loaded back cleanly.
    pub(crate) native_save_ok: bool,
    /// Why that save fell back to the engine's own snapshot (`None`: it did not, or the explorer
    /// did not say).
    pub(crate) native_save_skip: Option<String>,
}

/// A stage that did not produce its report.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct StageError {
    pub(crate) stage: &'static str,
    pub(crate) message: String,
    /// The tool panicked (exit code 101).
    pub(crate) panicked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Pass,
    Fail,
    Skip,
    /// The data needs a key or an unlock path; the game is not run and fails nothing.
    Locked,
    /// Strict assets: a tileset image is missing, the game is refused; fails nothing.
    Incomplete,
    /// The game's folder vanished during the run.
    Missing,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
            Self::Locked => "LOCKED",
            Self::Incomplete => "INCOMPLETE",
            Self::Missing => "MISSING",
        }
    }
}

/// The flat columns of a game's line in the results files, kept as they were when the corpus
/// check wrote them (new columns go at the end of the CSV).
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct Row {
    /// `ok`, `fail`, `locked`, `missing` or empty.
    pub(crate) parse: String,
    pub(crate) parse_error: String,
    /// `ok`, `fail` or `skipped`.
    pub(crate) boot: String,
    pub(crate) boot_error: String,
    pub(crate) ticks: u64,
    pub(crate) stop: String,
    pub(crate) maps_swept: usize,
    pub(crate) maps_failed: usize,
    pub(crate) maps_skipped: usize,
    pub(crate) panics: usize,
    pub(crate) skipped_opcodes: usize,
    pub(crate) faults: usize,
    pub(crate) seconds: f64,
    pub(crate) note: String,
    // The columns below were added later; they stay at the end.
    pub(crate) title: String,
    pub(crate) format: String,
    pub(crate) static_errors: usize,
    pub(crate) unknown_opcodes: usize,
    pub(crate) missing_assets: usize,
    pub(crate) database_out_of_bounds: usize,
    /// `Kind=n, Kind=n`, or empty.
    pub(crate) anomalies: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GameReport {
    /// The folder's path below the folder searched.
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) format: Format,
    pub(crate) layout: &'static str,
    pub(crate) pro: bool,
    pub(crate) title: String,
    #[serde(rename = "state")]
    pub(crate) status: Status,
    #[serde(flatten)]
    pub(crate) row: Row,
    /// Why the game fails or is skipped.
    pub(crate) reasons: Vec<String>,
    /// What is worth a look but fails nothing (a native save that fell back to the snapshot).
    pub(crate) warnings: Vec<String>,
    pub(crate) static_audit: Option<StaticSummary>,
    pub(crate) sweep: Option<SweepSummary>,
    pub(crate) explore: Option<ExploreSummary>,
    pub(crate) stage_errors: Vec<StageError>,
    pub(crate) duration_ms: u64,
}

impl GameReport {
    pub(crate) fn new(game: &Game, title: String) -> Self {
        Self {
            id: game.id.clone(),
            name: game.name.clone(),
            folder: game.folder.display().to_string(),
            format: game.format,
            layout: game.format.layout(),
            pro: game.pro,
            title,
            status: Status::Pass,
            row: Row::default(),
            reasons: Vec::new(),
            warnings: Vec::new(),
            static_audit: None,
            sweep: None,
            explore: None,
            stage_errors: Vec::new(),
            duration_ms: 0,
        }
    }

    pub(crate) fn format_label(&self) -> &'static str {
        if self.pro { "Pro" } else { self.format.label() }
    }

    /// Panics, skipped opcodes and engine faults over every stage.
    pub(crate) fn faults(&self) -> usize {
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
    pub(crate) fn anomalies(&self) -> BTreeMap<String, u64> {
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

    /// Fills the flat columns from the stages' summaries.
    pub(crate) fn fill_row(&mut self) {
        let stage_error = |stage: &str| {
            self.stage_errors
                .iter()
                .find(|error| error.stage == stage)
                .map(|error| error.message.clone())
        };
        let static_error = stage_error("audit_game_static");
        let explore_error = stage_error("explore_game");
        let first_reason = self.reasons.first().cloned().unwrap_or_default();
        let (parse, parse_error) = match self.status {
            Status::Missing => ("missing", first_reason),
            Status::Locked => ("locked", static_error.unwrap_or(first_reason)),
            _ => match (&self.static_audit, static_error) {
                (Some(_), _) => ("ok", String::new()),
                (None, Some(message)) => ("fail", message),
                (None, None) => ("", String::new()),
            },
        };
        let explore = self.explore.as_ref();
        let (boot, boot_error) = match (self.status, explore, explore_error) {
            (Status::Locked | Status::Missing, ..) => ("skipped", String::new()),
            (_, Some(e), error) if !e.crashed => match &e.failure {
                Some(why) => ("fail", why.clone()),
                None => ("ok", error.unwrap_or_default()),
            },
            (_, _, error) => (
                "fail",
                error.unwrap_or_else(|| "the explorer crashed".to_owned()),
            ),
        };
        let boot_error = boot_error.chars().take(300).collect();
        let panics = self.stage_errors.iter().filter(|e| e.panicked).count()
            + self.sweep.as_ref().map_or(0, |s| s.panics);
        let maps_skipped = match (&self.sweep, explore) {
            (Some(sweep), _) => sweep.maps_skipped,
            (None, Some(explore)) => explore.maps_skipped,
            (None, None) => 0,
        };
        let note = std::mem::take(&mut self.row.note);
        let static_audit = self.static_audit.as_ref();
        self.row = Row {
            parse: parse.to_owned(),
            parse_error: parse_error.chars().take(300).collect(),
            boot: boot.to_owned(),
            boot_error,
            ticks: explore.map_or(0, |e| e.ticks),
            stop: explore.map_or_else(String::new, |e| e.stop.clone()),
            maps_swept: self.sweep.as_ref().map_or(0, |s| s.maps_swept),
            maps_failed: self.sweep.as_ref().map_or(0, |s| s.maps_failed),
            maps_skipped,
            panics,
            skipped_opcodes: self.sweep.as_ref().map_or(0, |s| s.skipped_opcodes)
                + explore.map_or(0, |e| e.skipped_opcodes),
            faults: explore.map_or(0, |e| e.unique_faults),
            seconds: (self.duration_ms as f64 / 1000.0 * 100.0).round() / 100.0,
            note,
            title: self.title.clone(),
            format: self.format_label().to_owned(),
            static_errors: static_audit.map_or(0, |a| a.errors),
            unknown_opcodes: static_audit.map_or(0, |a| a.unknown_opcodes),
            missing_assets: static_audit.map_or(0, |a| a.missing_assets),
            database_out_of_bounds: static_audit.map_or(0, |a| a.database_out_of_bounds),
            anomalies: format_anomalies(&self.anomalies()),
        };
    }
}

/// `Kind=n, Kind=n` for a printed line.
pub(crate) fn format_anomalies(map: &BTreeMap<String, u64>) -> String {
    map.iter()
        .map(|(name, count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The behavior anomalies of every game with any, one line each; empty when none.
pub(crate) fn render_anomalies(reports: &[GameReport]) -> String {
    reports
        .iter()
        .filter_map(|report| {
            let anomalies = report.anomalies();
            (!anomalies.is_empty())
                .then(|| format!("  {}: {}\n", report.title, format_anomalies(&anomalies)))
        })
        .collect()
}

pub(crate) fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn count(value: &Value, key: &str) -> usize {
    usize::try_from(number(value, key)).unwrap_or(usize::MAX)
}

/// The `anomalies` object of a tool's report: kind name to count.
pub(crate) fn anomalies_of(report: &Value) -> BTreeMap<String, u64> {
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
pub(crate) fn summarize_static(report: &Value) -> StaticSummary {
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
pub(crate) fn summarize_sweep(report: &Value) -> SweepSummary {
    let mut summary = SweepSummary {
        maps_swept: count(report, "maps_swept"),
        maps_failed: count(report, "maps_failed"),
        maps_skipped: count(report, "maps_skipped"),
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
pub(crate) fn summarize_explore(report: &Value) -> ExploreSummary {
    ExploreSummary {
        maps_visited: count(report, "maps_visited"),
        maps_skipped: count(report, "maps_skipped"),
        ticks: number(report, "ticks"),
        stop: report
            .get("stop")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        failure: report
            .get("failure")
            .and_then(Value::as_str)
            .filter(|why| !why.is_empty())
            .map(str::to_owned),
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

/// Whether a stage's error says the data needs a key or an unlock path rather than being broken.
pub(crate) fn looks_locked(message: &str) -> bool {
    let lower = message.to_lowercase();
    ["encrypt", "protect", "wolfx", "locked", "decrypt", "unlock"]
        .iter()
        .any(|word| lower.contains(word))
        || lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "key")
}

/// Decides a game's status and says why it fails.
pub(crate) fn judge(report: &mut GameReport, strict_static: bool) {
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
        if let Some(why) = &explore.failure {
            reasons.push(format!("boot failed: {why}"));
        }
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
    // Strict assets: a game refused only for a missing tileset image is incomplete, not failing.
    let only_stand_in = !reasons.is_empty()
        && report.stage_errors.iter().all(|error| !error.panicked)
        && reasons.iter().all(|reason| reason.contains(STAND_IN));
    report.status = if only_stand_in {
        report.row.note = "stand-in graphic: tileset image missing".to_owned();
        Status::Incomplete
    } else if reasons.is_empty() {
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

pub(crate) struct Settings {
    pub(crate) explore_ticks: u64,
    pub(crate) explore_maps: usize,
    /// Run the sweep and the exploration with `--lenient`.
    pub(crate) lenient: bool,
    pub(crate) sweep_ticks: u32,
    pub(crate) timeout: Duration,
    pub(crate) strict_static: bool,
    /// The folder of the tools' binaries.
    pub(crate) tools: PathBuf,
    /// Where the tools write their reports.
    pub(crate) work: PathBuf,
    /// Threads each sweep uses.
    pub(crate) sweep_jobs: usize,
}

pub(crate) fn tool_path(settings: &Settings, tool: &str) -> PathBuf {
    settings
        .tools
        .join(format!("{tool}{}", std::env::consts::EXE_SUFFIX))
}

/// Runs `tool` with `args`; its stdout is dropped and its stderr kept in
/// `stderr_file`. Returns the exit code (`None`: killed by a signal or the
/// timeout) and whether the timeout fired.
pub(crate) fn run_tool(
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
pub(crate) fn first_line(file: &Path) -> String {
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
pub(crate) fn run_stage(
    settings: &Settings,
    game: &Game,
    tool: &'static str,
    extra: &[String],
) -> Result<Value, (StageError, Option<i32>)> {
    let stem = file_stem(&game.id);
    let report = settings.work.join(format!("{stem}.{tool}.json"));
    let stderr = settings.work.join(format!("{stem}.{tool}.err"));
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
                panicked: code == Some(101),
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

/// A file name made of `id`.
pub(crate) fn file_stem(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(crate) fn game_title(game: &Game) -> String {
    let files = wolf_host::open_dir_files(&game.data_dir);
    wolf_host::game_title(files.as_ref())
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| game.name.clone())
}

/// Keeps `report` as the result of game `at` (none: a game not in the list).
pub(crate) fn store_report(
    results: &Mutex<Vec<Option<GameReport>>>,
    at: Option<usize>,
    report: GameReport,
) {
    if let (Ok(mut results), Some(at)) = (results.lock(), at) {
        results[at] = Some(report);
    }
}

/// The stages on `game`.
pub(crate) fn audit_game(settings: &Settings, game: &Game) -> GameReport {
    let started = Instant::now();
    let mut report = GameReport::new(game, game_title(game));
    run_stages(settings, game, &mut report);
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.fill_row();
    report
}

pub(crate) fn run_stages(settings: &Settings, game: &Game, report: &mut GameReport) {
    if !game.folder.is_dir() {
        // Renamed or removed while the run was going.
        report.status = Status::Missing;
        report.reasons = vec!["game folder is gone".to_owned()];
        return;
    }
    if game.format == Format::Locked {
        report.status = Status::Locked;
        report.reasons = vec!["protected .data files".to_owned()];
        return;
    }
    match run_stage(settings, game, "audit_game_static", &[]) {
        Ok(value) => report.static_audit = Some(summarize_static(&value)),
        Err((error, _)) => {
            if looks_locked(&error.message) {
                report.reasons = vec![error.message.clone()];
                report.stage_errors.push(error);
                report.status = Status::Locked;
                return;
            }
            report.stage_errors.push(error);
        }
    }
    let lenient: Vec<String> = if settings.lenient {
        vec!["--lenient".to_owned()]
    } else {
        Vec::new()
    };
    let mut sweep_args = vec![
        "--ticks".to_owned(),
        settings.sweep_ticks.to_string(),
        "--continue-on-error".to_owned(),
        "--jobs".to_owned(),
        settings.sweep_jobs.to_string(),
    ];
    sweep_args.extend_from_slice(&lenient);
    match run_stage(settings, game, "sweep_maps", &sweep_args) {
        Ok(value) => report.sweep = Some(summarize_sweep(&value)),
        Err((error, _)) => report.stage_errors.push(error),
    }
    let mut explore_args = vec![
        "--fast-sim".to_owned(),
        "--branch-snapshots".to_owned(),
        EXPLORE_SNAPSHOTS.to_string(),
        "--max-ticks".to_owned(),
        settings.explore_ticks.to_string(),
        "--max-maps".to_owned(),
        settings.explore_maps.to_string(),
    ];
    explore_args.extend_from_slice(&lenient);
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
    judge(report, settings.strict_static);
}

// ---------------------------------------------------------------------------
// Saves
// ---------------------------------------------------------------------------

/// The Cargo profile this binary was built in, read from `target/<profile>/`; the tools are
/// built in the same one.
pub(crate) fn own_profile() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let profile = exe.parent()?.file_name()?.to_str()?;
    Some(profile.to_owned())
}

/// Builds the tools, in the profile this binary was built in.
pub(crate) fn build_tools() -> Result<(), String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut command = Command::new(cargo);
    command.args(["build", "-p", "wolf-tools"]);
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
        command.args(["--bin", tool]);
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

/// One worker: audits the games nobody has taken yet until none is left.
pub(crate) fn audit_worker(
    settings: &Settings,
    games: &[Game],
    next: &AtomicUsize,
    finished: &AtomicUsize,
    results: &Mutex<Vec<Option<GameReport>>>,
) {
    loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some(game) = games.get(at) else {
            break;
        };
        let report = audit_game(settings, game);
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
        store_report(results, Some(at), report);
    }
}

/// What `--json` writes.
#[derive(serde::Serialize)]
pub(crate) struct CorpusReport<'a> {
    pub(crate) explore_ticks: u64,
    pub(crate) sweep_ticks: u32,
    pub(crate) jobs: usize,
    pub(crate) lenient: bool,
    pub(crate) total_seconds: f64,
    pub(crate) games: &'a [GameReport],
    pub(crate) saves: &'a SaveReport,
}

/// The options of a run, parsed.
pub(crate) struct Options {
    pub(crate) explore_ticks: u64,
    pub(crate) explore_maps: usize,
    pub(crate) sweep_ticks: u32,
    pub(crate) timeout: u64,
    pub(crate) jobs: usize,
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let parsed = Args::parse(
        &raw,
        &[
            "--dir",
            "--filter",
            "--explore-ticks",
            "--explore-maps",
            "--sweep-ticks",
            "--jobs",
            "--timeout",
            "--json",
            "--markdown",
            "--freeze-saves",
        ],
        &["--strict-static", "--strict-assets", "--no-build"],
        USAGE,
    )
    .and_then(|args| {
        let options = Options {
            explore_ticks: args.number("--explore-ticks", DEFAULT_EXPLORE_TICKS)?,
            explore_maps: args.number("--explore-maps", DEFAULT_EXPLORE_MAPS)?,
            sweep_ticks: args.number("--sweep-ticks", DEFAULT_SWEEP_TICKS)?,
            timeout: args.number("--timeout", DEFAULT_TIMEOUT_SECS)?,
            jobs: args.number(
                "--jobs",
                std::thread::available_parallelism()
                    .map_or(DEFAULT_JOBS, |n| usize::from(n).min(DEFAULT_JOBS)),
            )?,
        };
        Ok((args, options))
    });
    let (args, options) = match parsed {
        Ok(parsed) => parsed,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let jobs = options.jobs.max(1);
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
        explore_ticks: options.explore_ticks,
        explore_maps: options.explore_maps,
        lenient: !args.has("--strict-assets"),
        sweep_ticks: options.sweep_ticks,
        timeout: Duration::from_secs(options.timeout),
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
        "== audit_corpus: {} game(s), {workers} at a time, {} explore ticks, {} sweep ticks{} ==",
        games.len(),
        options.explore_ticks,
        options.sweep_ticks,
        if settings.lenient {
            ""
        } else {
            ", strict assets"
        }
    );
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let finished = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<GameReport>>> = Mutex::new(games.iter().map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| audit_worker(&settings, &games, &next, &finished, &results));
        }
    });
    let reports: Vec<GameReport> = results
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .into_iter()
        .flatten()
        .collect();
    let _ = std::fs::remove_dir_all(&work);

    // The saves of the games asked for (a filter), else every one under the folders searched.
    let save_roots: Vec<PathBuf> = if args.value("--filter").is_some() {
        games.iter().map(|game| game.folder.clone()).collect()
    } else {
        dirs.clone()
    };
    let saves = check_saves(&settings, &save_roots);
    if let Some(dir) = args.value("--freeze-saves") {
        match freeze_saves(&saves, Path::new(dir)) {
            Ok(copied) => println!("\nfroze {copied} save(s) into {dir}"),
            Err(why) => {
                eprintln!("--freeze-saves: {why}");
                return ExitCode::from(2);
            }
        }
    }

    println!("\n{}", render_table(&reports));
    let anomalies = render_anomalies(&reports);
    if !anomalies.is_empty() {
        println!("\nbehavior anomalies (informational):\n{anomalies}");
    }
    let failed = reports.iter().filter(|r| r.status == Status::Fail).count();
    let total_seconds = started.elapsed().as_secs_f64();
    println!(
        "\n{}, in {total_seconds:.0}s\n{}",
        render_counts(&reports),
        render_saves(&saves)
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
        && let Err(why) = write_json(
            Path::new(file),
            &CorpusReport {
                explore_ticks: options.explore_ticks,
                sweep_ticks: options.sweep_ticks,
                jobs: workers,
                lenient: settings.lenient,
                total_seconds: (total_seconds * 10.0).round() / 10.0,
                games: &reports,
                saves: &saves,
            },
        )
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    if let Some(file) = args.value("--markdown")
        && let Err(why) = std::fs::write(file, render_markdown(&reports, &saves))
    {
        eprintln!("--markdown: {file}: {why}");
        return ExitCode::from(2);
    }
    ExitCode::from(u8::from(failed > 0))
}
