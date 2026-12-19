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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use wolf_tools::verify_support::{Args, write_json};

const USAGE: &str = "usage: audit_corpus [--dir DIR] [--filter SUBSTR] [--explore-ticks N] \
                     [--explore-maps N] [--sweep-ticks N] [--jobs N] [--timeout SECS] \
                     [--json FILE] [--markdown FILE] [--strict-static] [--strict-assets] \
                     [--freeze-saves DIR] [--no-build]";

/// Where the games are looked for without `--dir`.
const DEFAULT_DIRS: [&str; 2] = [".targets/woditor_games", ".targets"];
const DEFAULT_EXPLORE_TICKS: u64 = 2000;
const DEFAULT_SWEEP_TICKS: u32 = 30;
/// Seconds a tool may run on one game before it is killed.
const DEFAULT_TIMEOUT_SECS: u64 = 600;
const DEFAULT_EXPLORE_MAPS: usize = 5;
const EXPLORE_SNAPSHOTS: usize = 8;
/// Games run at once unless `--jobs` says otherwise: each one holds a loaded game and a renderer.
const DEFAULT_JOBS: usize = 3;
/// Folders a search goes down below its starting folder.
const MAX_DEPTH: usize = 8;
/// Save files handed to one `check_saves` run.
const SAVE_BATCH: usize = 40;
/// What `sweep_maps` and `explore_game` say of a game with a stand-in graphic (strict assets).
const STAND_IN: &str = "synthetic stand-ins for";
/// The tools this runs, binaries of this crate.
const TOOLS: [&str; 4] = [
    "audit_game_static",
    "sweep_maps",
    "explore_game",
    "check_saves",
];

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
    /// `Data/` holding only per-file protected `.data` containers: it needs the unlock path and
    /// is not run.
    Locked,
}

impl Format {
    fn label(self) -> &'static str {
        match self {
            Self::DataFolder => "Data folder",
            Self::Archive => "Archive",
            Self::SplitArchive => "Split archives",
            Self::Locked => "Protected data",
        }
    }

    /// The name of the layout in the results files.
    fn layout(self) -> &'static str {
        match self {
            Self::DataFolder => "data-folder",
            Self::Archive => "archive",
            Self::SplitArchive => "split-archive",
            Self::Locked => "locked-data",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Game {
    /// The folder's path below the folder searched, `/`-separated: tells two games of the same
    /// name apart.
    id: String,
    /// The game's folder name.
    name: String,
    folder: PathBuf,
    /// What the tools are given as `--data-dir`.
    data_dir: PathBuf,
    format: Format,
    /// A Pro game: its data is laid out as `format` says and is audited the same way; the flag is
    /// for the report.
    pro: bool,
}

fn has_entry(dir: &Path, wanted: impl Fn(&str) -> bool) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| wanted(&entry.file_name().to_string_lossy().to_lowercase()))
}

/// The entry of `dir` named `lower` in any letter case.
fn entry_named(dir: &Path, lower: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().to_lowercase() == lower)
        .map(|entry| entry.path())
}

/// Whether the (lower-case) file name `entry` is a per-file protected `.wolfx` file that does not
/// wrap a font.
fn is_wrapped_non_font(entry: &str) -> bool {
    entry.ends_with(".wolfx") && !wolf_parsers::protection::is_wolfx_font_name(entry)
}

/// `folder` as a game, if it is one.
fn classify(folder: &Path) -> Option<Game> {
    let name = folder.file_name()?.to_string_lossy().into_owned();
    let data = entry_named(folder, "data").unwrap_or_else(|| folder.join("Data"));
    let loose = entry_named(&data, "basicdata").is_some_and(|path| path.is_dir());
    let archive = has_entry(folder, |entry| {
        entry == "data.wolf" || entry == "basicdata.wolf"
    }) || has_entry(&data, |entry| entry == "basicdata.wolf");
    let pro = has_entry(folder, |entry| {
        // A wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) is no mark of the Pro
        // protection: a keyless wrapped font is decoded only in memory for text and never
        // written out, while any other wrapped file stays refused.
        entry == "gamepro.exe" || is_wrapped_non_font(entry)
    });
    let (data_dir, format) = if loose {
        (data, Format::DataFolder)
    } else if has_entry(&data, |entry| entry == "basicdata.wolf") {
        (data, Format::SplitArchive)
    } else if archive {
        (folder.to_path_buf(), Format::Archive)
    } else if has_entry(&data, |entry| {
        entry == "basicdata.data" || entry == "game.data"
    }) {
        (data, Format::Locked)
    } else {
        return None;
    };
    Some(Game {
        id: name.clone(),
        name,
        folder: folder.to_path_buf(),
        data_dir,
        format,
        pro,
    })
}

/// The games at or below `folder`: it is one when it holds a game, else its sub-folders are
/// looked at in name order. The search stops at a game and at `MAX_DEPTH`.
fn walk(folder: &Path, root: &Path, depth: usize, games: &mut Vec<Game>) {
    if let Some(mut game) = classify(folder) {
        let relative = folder
            .strip_prefix(root)
            .unwrap_or(folder)
            .to_string_lossy()
            .replace('\\', "/");
        if !relative.is_empty() {
            game.id = relative;
        }
        games.push(game);
        return;
    }
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(children) = std::fs::read_dir(folder) else {
        return;
    };
    let mut children: Vec<PathBuf> = children
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    children.sort();
    for child in children {
        walk(&child, root, depth + 1, games);
    }
}

/// The games under `dirs`, at any depth: a folder is one if it holds a game, else its children are
/// searched. Sorted by id, a folder met twice once.
fn discover(dirs: &[PathBuf], filter: Option<&str>) -> Vec<Game> {
    let mut seen = BTreeSet::new();
    let mut games = Vec::new();
    for dir in dirs {
        let mut found = Vec::new();
        walk(dir, dir, 0, &mut found);
        for game in found {
            let key = std::fs::canonicalize(&game.folder).unwrap_or_else(|_| game.folder.clone());
            if seen.insert(key) {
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
    games.sort_by_key(|game| game.id.to_lowercase());
    // The same id under two searched folders stays two games; their files must not clash.
    let mut used = BTreeSet::new();
    for game in &mut games {
        let base = game.id.clone();
        let mut n = 1;
        while !used.insert(game.id.to_lowercase()) {
            n += 1;
            game.id = format!("{base}~{n}");
        }
    }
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
    /// Maps left out for want of a tileset image (lenient assets).
    maps_skipped: usize,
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
    /// Maps entered without their tileset image (lenient assets).
    maps_skipped: usize,
    messages_read: usize,
    choices_answered: usize,
    /// Engine ticks played.
    ticks: u64,
    /// Why the explorer stopped.
    stop: String,
    /// Why the game did not boot or play on, when the explorer says.
    failure: Option<String>,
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
    /// The tool panicked (exit code 101).
    panicked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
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
    fn label(self) -> &'static str {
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
struct Row {
    /// `ok`, `fail`, `locked`, `missing` or empty.
    parse: String,
    parse_error: String,
    /// `ok`, `fail` or `skipped`.
    boot: String,
    boot_error: String,
    ticks: u64,
    stop: String,
    maps_swept: usize,
    maps_failed: usize,
    maps_skipped: usize,
    panics: usize,
    skipped_opcodes: usize,
    faults: usize,
    seconds: f64,
    note: String,
    // The columns below were added later; they stay at the end.
    title: String,
    format: String,
    static_errors: usize,
    unknown_opcodes: usize,
    missing_assets: usize,
    database_out_of_bounds: usize,
    /// `Kind=n, Kind=n`, or empty.
    anomalies: String,
}

#[derive(Debug, Clone, serde::Serialize)]
struct GameReport {
    /// The folder's path below the folder searched.
    id: String,
    name: String,
    folder: String,
    format: Format,
    layout: &'static str,
    pro: bool,
    title: String,
    #[serde(rename = "state")]
    status: Status,
    #[serde(flatten)]
    row: Row,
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
    fn new(game: &Game, title: String) -> Self {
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

    fn format_label(&self) -> &'static str {
        if self.pro { "Pro" } else { self.format.label() }
    }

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

    /// Fills the flat columns from the stages' summaries.
    fn fill_row(&mut self) {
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
fn summarize_explore(report: &Value) -> ExploreSummary {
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
fn looks_locked(message: &str) -> bool {
    let lower = message.to_lowercase();
    ["encrypt", "protect", "wolfx", "locked", "decrypt", "unlock"]
        .iter()
        .any(|word| lower.contains(word))
        || lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "key")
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

struct Settings {
    explore_ticks: u64,
    explore_maps: usize,
    /// Run the sweep and the exploration with `--lenient`.
    lenient: bool,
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
fn file_stem(id: &str) -> String {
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

/// The stages on `game`.
fn audit_game(settings: &Settings, game: &Game) -> GameReport {
    let started = Instant::now();
    let mut report = GameReport::new(game, game_title(game));
    run_stages(settings, game, &mut report);
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.fill_row();
    report
}

fn run_stages(settings: &Settings, game: &Game, report: &mut GameReport) {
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

/// One save of a version, kept as its example.
#[derive(Debug, Clone, serde::Serialize)]
struct SaveExample {
    /// Below the folder searched, `/`-separated.
    path: String,
    size: u64,
    #[serde(skip)]
    absolute: PathBuf,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
struct SaveVersion {
    count: usize,
    loaded: usize,
    /// The first save of the version that loaded.
    example: Option<SaveExample>,
    /// Up to three saves of the version that did not.
    failures: Vec<Value>,
}

/// The native saves found, by `<container>/<version magic>`.
#[derive(Debug, Clone, Default, serde::Serialize)]
struct SaveReport {
    files: usize,
    versions: BTreeMap<String, SaveVersion>,
}

/// Every `.sav` file at or below `dir`, in name order.
fn find_saves(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            find_saves(&path, out);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

/// `path` below the first of `roots` that holds it, `/`-separated.
fn below_roots(path: &Path, roots: &[PathBuf]) -> String {
    let relative = roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Groups the lines `check_saves` printed by save version.
fn summarize_saves(lines: &[Value], roots: &[PathBuf]) -> SaveReport {
    let mut report = SaveReport {
        files: lines.len(),
        ..SaveReport::default()
    };
    for line in lines {
        let text = |key: &str, default: &str| {
            line.get(key).map_or_else(
                || default.to_owned(),
                |v| match v.as_str() {
                    Some(text) => text.to_owned(),
                    None => v.to_string(),
                },
            )
        };
        let key = format!(
            "{}/{}",
            text("container", "unreadable"),
            text("version_magic", "-")
        );
        let entry = report.versions.entry(key).or_default();
        entry.count += 1;
        let file = PathBuf::from(text("file", ""));
        if line.get("ok").and_then(Value::as_bool) == Some(true) {
            entry.loaded += 1;
            if entry.example.is_none() {
                entry.example = Some(SaveExample {
                    path: below_roots(&file, roots),
                    size: number(line, "size"),
                    absolute: file,
                });
            }
        } else if entry.failures.len() < 3 {
            entry.failures.push(serde_json::json!({
                "file": below_roots(&file, roots),
                "error": text("error", "round trip differs"),
            }));
        }
    }
    report
}

/// Loads every `.sav` file under `roots` with `check_saves`.
fn check_saves(settings: &Settings, roots: &[PathBuf]) -> SaveReport {
    let mut files = Vec::new();
    for root in roots {
        find_saves(root, &mut files);
    }
    let mut lines = Vec::new();
    for batch in files.chunks(SAVE_BATCH) {
        let output = Command::new(tool_path(settings, "check_saves"))
            .args(batch)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(output) = output {
            lines.extend(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok()),
            );
        }
    }
    summarize_saves(&lines, roots)
}

/// Copies one loadable save of each version into `dir`, named after the version.
fn freeze_saves(report: &SaveReport, dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut copied = 0;
    for (key, version) in &report.versions {
        if let Some(example) = &version.example {
            let name = format!("{}.sav", key.replace('/', "_"));
            std::fs::copy(&example.absolute, dir.join(name))
                .map_err(|error| format!("{}: {error}", example.absolute.display()))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// The one-line summary of the saves.
fn render_saves(report: &SaveReport) -> String {
    let versions: Vec<String> = report
        .versions
        .iter()
        .map(|(key, v)| format!("{key} x{} ({} load)", v.count, v.loaded))
        .collect();
    format!(
        "saves: {} file(s), {}",
        report.files,
        if versions.is_empty() {
            "none".to_owned()
        } else {
            versions.join(", ")
        }
    )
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
    report.format_label()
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

/// `N game(s): a passed, b failed, ...`; the states nobody is in are left out.
fn render_counts(reports: &[GameReport]) -> String {
    let of = |status| reports.iter().filter(|r| r.status == status).count();
    let mut line = format!(
        "{} game(s): {} passed, {} failed",
        reports.len(),
        of(Status::Pass),
        of(Status::Fail)
    );
    for (status, word) in [
        (Status::Locked, "locked"),
        (Status::Incomplete, "incomplete"),
        (Status::Missing, "missing"),
        (Status::Skip, "skipped"),
    ] {
        if of(status) > 0 {
            let _ = write!(line, ", {} {word}", of(status));
        }
    }
    line
}

/// The GitHub-Flavored Markdown dashboard.
fn render_markdown(reports: &[GameReport], saves: &SaveReport) -> String {
    let mut out = String::from("# Corpus verification\n\n");
    let _ = writeln!(out, "{}.\n", render_counts(reports));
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
    let _ = write!(
        out,
        "
## Saves

{}
",
        render_saves(saves)
    );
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

/// The Cargo profile this binary was built in, read from `target/<profile>/`; the tools are
/// built in the same one.
fn own_profile() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let profile = exe.parent()?.file_name()?.to_str()?;
    Some(profile.to_owned())
}

/// Builds the tools, in the profile this binary was built in.
fn build_tools() -> Result<(), String> {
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
fn audit_worker(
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
struct CorpusReport<'a> {
    explore_ticks: u64,
    sweep_ticks: u32,
    jobs: usize,
    lenient: bool,
    total_seconds: f64,
    games: &'a [GameReport],
    saves: &'a SaveReport,
}

/// The options of a run, parsed.
struct Options {
    explore_ticks: u64,
    explore_maps: usize,
    sweep_ticks: u32,
    timeout: u64,
    jobs: usize,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(name: &str) -> GameReport {
        let game = Game {
            id: name.to_owned(),
            name: name.to_owned(),
            folder: PathBuf::from(format!("games/{name}")),
            data_dir: PathBuf::from(format!("games/{name}/Data")),
            format: Format::DataFolder,
            pro: false,
        };
        let mut report = GameReport::new(&game, name.to_owned());
        report.static_audit = Some(StaticSummary::default());
        report.sweep = Some(SweepSummary {
            maps_swept: 4,
            ..SweepSummary::default()
        });
        report.explore = Some(ExploreSummary {
            maps_visited: 5,
            messages_read: 22,
            ticks: 600,
            stop: "OutOfTicks".to_owned(),
            fps: 480.4,
            ..ExploreSummary::default()
        });
        report.duration_ms = 1500;
        report
    }

    fn stage_error(stage: &'static str, message: &str, panicked: bool) -> StageError {
        StageError {
            stage,
            message: message.to_owned(),
            panicked,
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
        // Per-file protected containers: a game, but one that is not run.
        make("Sealed/Data");
        touch("Sealed/Data/BasicData.data");
        make("NotAGame/renders");

        let games = discover(std::slice::from_ref(&root), None);
        let found: Vec<(&str, Format, bool)> = games
            .iter()
            .map(|g| (g.name.as_str(), g.format, g.pro))
            .collect();
        assert_eq!(
            found,
            [
                ("Both", Format::Archive, false),
                ("Loose", Format::DataFolder, false),
                ("Packed", Format::Archive, false),
                ("ProGame", Format::Archive, true),
                ("ProLoose", Format::DataFolder, true),
                ("Sealed", Format::Locked, false),
                ("Split", Format::SplitArchive, false),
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
        assert_eq!(data_dir("Sealed"), Path::new("Sealed/Data"));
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
    fn games_are_found_at_any_depth_and_the_search_stops_at_a_game() {
        let root = scratch("nested");
        let make = |path: &str| std::fs::create_dir_all(root.join(path)).unwrap();
        let touch = |path: &str| std::fs::write(root.join(path), b"x").unwrap();
        make("a/b/c/Game One/Data/BasicData");
        make("a/b/Game Two");
        touch("a/b/Game Two/Data.wolf");
        make("shelf/Game Two");
        touch("shelf/Game Two/Data.wolf");
        // A game inside a game's own folder is not looked for.
        make("Outer/Data/BasicData");
        make("Outer/extras/Inner/Data/BasicData");
        make("deep/1/2/3/4/5/6/7/8/9/Too Deep");
        touch("deep/1/2/3/4/5/6/7/8/9/Too Deep/Data.wolf");
        // The upper-case spelling of the folders is a game on every file system.
        make("Caps/DATA/BASICDATA");

        let games = discover(std::slice::from_ref(&root), None);
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "a/b/c/Game One",
                "a/b/Game Two",
                "Caps",
                "Outer",
                "shelf/Game Two"
            ]
        );
        // Two games of one name are told apart by their ids; their report files cannot clash.
        let stems: BTreeSet<String> = games.iter().map(|g| file_stem(&g.id)).collect();
        assert_eq!(stems.len(), games.len());
        assert_eq!(file_stem("a/b/Game Two"), "a_b_Game_Two");
        // A game folder given as the root is its own id.
        let alone = discover(&[root.join("Outer")], None);
        assert_eq!(alone.len(), 1);
        assert_eq!(alone[0].id, "Outer");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_id_under_two_folders_stays_two_games() {
        let first = scratch("twice_a");
        let second = scratch("twice_b");
        for root in [&first, &second] {
            std::fs::create_dir_all(root.join("G/Data/BasicData")).unwrap();
        }
        let games = discover(&[first.clone(), second.clone()], None);
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["G", "G~2"]);
        std::fs::remove_dir_all(&first).unwrap();
        std::fs::remove_dir_all(&second).unwrap();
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
        broken
            .stage_errors
            .push(stage_error("sweep_maps", "timed out", false));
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
        let mut skipped = report("Seen");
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

        let markdown = render_markdown(&reports, &SaveReport::default());
        assert!(markdown.contains("3 game(s): 1 passed, 1 failed, 1 skipped."));
        assert!(markdown.contains("## Saves"));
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
                &["--no-build", "--strict-assets"],
                USAGE,
            )
        };
        let args = parse(&["--dir", "x", "--explore-ticks", "9", "--no-build"]).unwrap();
        assert_eq!(args.value("--dir"), Some("x"));
        assert_eq!(args.number("--explore-ticks", 0_u64), Ok(9));
        assert!(args.has("--no-build"));
        assert!(!args.has("--strict-assets"));
        assert!(parse(&["--strict-assets"]).unwrap().has("--strict-assets"));
        assert!(parse(&["--nope"]).is_err());
    }

    #[test]
    fn a_key_or_protection_message_is_locked_not_broken() {
        assert!(looks_locked("exit 2: data is encrypted, key missing"));
        assert!(looks_locked("the Game.dat is protected"));
        assert!(looks_locked("no key"));
        assert!(!looks_locked("unexpected end of file"));
        assert!(!looks_locked("monkey business"));
    }

    #[test]
    fn a_game_with_sealed_data_is_locked_and_not_run() {
        let settings = Settings {
            explore_ticks: 1,
            explore_maps: 1,
            lenient: true,
            sweep_ticks: 1,
            timeout: Duration::from_secs(1),
            strict_static: false,
            tools: PathBuf::from("nowhere"),
            work: PathBuf::from("nowhere"),
            sweep_jobs: 1,
        };
        let root = scratch("sealed");
        std::fs::create_dir_all(root.join("Sealed/Data")).unwrap();
        std::fs::write(root.join("Sealed/Data/BasicData.data"), b"x").unwrap();
        let game = classify(&root.join("Sealed")).unwrap();
        let mut report = GameReport::new(&game, "Sealed".to_owned());
        run_stages(&settings, &game, &mut report);
        report.fill_row();
        assert_eq!(report.status, Status::Locked);
        assert_eq!(
            (report.row.parse.as_str(), report.row.boot.as_str()),
            ("locked", "skipped")
        );
        assert_eq!(report.row.parse_error, "protected .data files");
        assert!(report.static_audit.is_none() && report.sweep.is_none());
        // A folder that vanished is `missing`.
        std::fs::remove_dir_all(&root).unwrap();
        let mut gone = GameReport::new(&game, "Sealed".to_owned());
        run_stages(&settings, &game, &mut gone);
        assert_eq!(gone.status, Status::Missing);
    }

    #[test]
    fn a_boot_failure_fails_the_game_and_fills_the_columns() {
        let mut booted = report("Booted");
        booted.explore.as_mut().unwrap().failure = Some("tick 3: SkippedOpcode".to_owned());
        judge(&mut booted, false);
        booted.fill_row();
        assert_eq!(booted.status, Status::Fail);
        assert_eq!(booted.row.boot, "fail");
        assert_eq!(booted.row.boot_error, "tick 3: SkippedOpcode");
        assert_eq!((booted.row.parse.as_str(), booted.row.ticks), ("ok", 600));
    }

    #[test]
    fn the_flat_columns_come_from_the_stages() {
        let mut busy = report("Busy");
        busy.sweep = Some(SweepSummary {
            maps_swept: 6,
            maps_failed: 2,
            maps_skipped: 3,
            panics: 1,
            skipped_opcodes: 4,
            ..SweepSummary::default()
        });
        busy.explore.as_mut().unwrap().skipped_opcodes = 1;
        busy.explore.as_mut().unwrap().unique_faults = 2;
        busy.stage_errors
            .push(stage_error("audit_game_static", "exit 101: boom", true));
        busy.static_audit = None;
        judge(&mut busy, false);
        busy.fill_row();
        let row = &busy.row;
        assert_eq!(
            (row.parse.as_str(), row.parse_error.as_str()),
            ("fail", "exit 101: boom")
        );
        assert_eq!(
            (row.maps_swept, row.maps_failed, row.maps_skipped),
            (6, 2, 3)
        );
        assert_eq!((row.panics, row.skipped_opcodes, row.faults), (2, 5, 2));
        assert_eq!((row.stop.as_str(), row.seconds), ("OutOfTicks", 1.5));
        // The results file keeps the names the corpus check always wrote.
        let value = serde_json::to_value(&busy).unwrap();
        for key in [
            "id",
            "layout",
            "state",
            "parse",
            "parse_error",
            "boot",
            "boot_error",
            "ticks",
            "stop",
            "maps_swept",
            "maps_failed",
            "maps_skipped",
            "panics",
            "skipped_opcodes",
            "faults",
            "seconds",
            "note",
        ] {
            assert!(value.get(key).is_some(), "{key}");
        }
        assert_eq!(value["state"], "fail");
        assert_eq!(value["layout"], "data-folder");
    }

    #[test]
    fn strict_assets_make_a_stand_in_game_incomplete_not_failing() {
        let mut refused = report("Refused");
        let why = format!("exit 2: the game uses {STAND_IN} a tileset image");
        refused
            .stage_errors
            .push(stage_error("sweep_maps", &why, false));
        refused
            .stage_errors
            .push(stage_error("explore_game", &why, false));
        refused.explore = None;
        refused.sweep = None;
        judge(&mut refused, false);
        refused.fill_row();
        assert_eq!(refused.status, Status::Incomplete);
        assert_eq!(refused.row.note, "stand-in graphic: tileset image missing");
        // A panic on top of it is a failure.
        let mut crashed = report("Crashed");
        crashed
            .stage_errors
            .push(stage_error("sweep_maps", &why, false));
        crashed
            .stage_errors
            .push(stage_error("explore_game", "exit 101: x", true));
        judge(&mut crashed, false);
        assert_eq!(crashed.status, Status::Fail);
    }

    #[test]
    fn saves_are_grouped_by_version_with_one_example_and_a_few_failures() {
        let root = PathBuf::from("corpus");
        let line = |file: &str, ok: bool, container: &str, magic: u64| {
            if ok {
                json!({"file": format!("corpus/{file}"), "ok": true, "size": 10,
                       "container": container, "version_magic": magic})
            } else {
                json!({"file": format!("corpus/{file}"), "ok": false, "container": container,
                       "version_magic": magic, "error": "bad"})
            }
        };
        let lines = [
            line("g/a.sav", true, "V3", 7),
            line("g/b.sav", true, "V3", 7),
            line("h/c.sav", false, "V3", 7),
            line("h/d.sav", false, "V3", 7),
            line("h/e.sav", false, "V3", 7),
            line("h/f.sav", false, "V3", 7),
            line("x.sav", true, "V2", 1),
            json!({"file": "corpus/broken.sav", "ok": false, "error": "short"}),
        ];
        let report = summarize_saves(&lines, std::slice::from_ref(&root));
        assert_eq!(report.files, 8);
        let v3 = &report.versions["V3/7"];
        assert_eq!((v3.count, v3.loaded, v3.failures.len()), (6, 2, 3));
        assert_eq!(v3.example.as_ref().unwrap().path, "g/a.sav");
        assert_eq!(report.versions["V2/1"].example.as_ref().unwrap().size, 10);
        let unreadable = &report.versions["unreadable/-"];
        assert_eq!((unreadable.count, unreadable.loaded), (1, 0));
        assert!(render_saves(&report).starts_with("saves: 8 file(s), V2/1 x1 (1 load)"));
        assert_eq!(
            render_saves(&SaveReport::default()),
            "saves: 0 file(s), none"
        );
    }

    #[test]
    fn saves_are_found_in_nested_folders_and_frozen_once_per_version() {
        let root = scratch("saves");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/Save01.SAV"), b"one").unwrap();
        std::fs::write(root.join("a/note.txt"), b"x").unwrap();
        std::fs::write(root.join("top.sav"), b"two").unwrap();
        let mut found = Vec::new();
        find_saves(&root, &mut found);
        assert_eq!(found.len(), 2);

        let lines = [
            json!({"file": root.join("top.sav").to_string_lossy(), "ok": true, "size": 3,
                   "container": "V2", "version_magic": 5}),
            json!({"file": root.join("a/b/Save01.SAV").to_string_lossy(), "ok": true, "size": 3,
                   "container": "V2", "version_magic": 5}),
        ];
        let report = summarize_saves(&lines, std::slice::from_ref(&root));
        let frozen = root.join("frozen");
        assert_eq!(freeze_saves(&report, &frozen).unwrap(), 1);
        assert_eq!(std::fs::read(frozen.join("V2_5.sav")).unwrap(), b"two");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_counts_name_only_the_states_that_occur() {
        let mut locked = report("Sealed");
        locked.status = Status::Locked;
        let reports = [report("Fine"), locked];
        assert_eq!(
            render_counts(&reports),
            "2 game(s): 1 passed, 0 failed, 1 locked"
        );
    }
}
