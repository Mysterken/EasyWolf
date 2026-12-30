//! Recorded random rolls and clock readings, and how a replay lines up with them.

use crate::game::NATIVE_SYNC_LAG_TICKS;
use crate::options::Options;
use crate::script::Step;
use std::path::{Path, PathBuf};
use wolf_core::clock_tape::{ClockReading, ClockTape, ClockTapeStats};
use wolf_core::{SeededRandom, TapeAlignment, TapeRandom, TapeRestore};

/// The parts of a `rng_tape.json` a replay reads; its other fields are diagnostics.
#[derive(serde::Deserialize)]
pub(crate) struct RngTapeFile {
    pub(crate) schema_version: u32,
    pub(crate) initial_seed: Option<u32>,
    pub(crate) rolls: Vec<RngRoll>,
}

#[derive(serde::Deserialize)]
pub(crate) struct RngRoll {
    pub(crate) v: u32,
    /// The recorder's present the roll was made at, counted from its first one.
    pub(crate) p: Option<usize>,
}

/// A loaded tape.
#[derive(Debug)]
pub(crate) struct RngTape {
    pub(crate) rolls: Vec<u32>,
    /// `None` when the recorded run never rolled.
    pub(crate) initial_seed: Option<u32>,
    /// The recorder's attach time, when the first roll it saw came later than that: the
    /// rolls a replay makes in that first stretch were not recorded.
    pub(crate) held_ms: Option<u32>,
    /// Why the tape starts where it does, for the replay's report.
    pub(crate) start: String,
}

impl RngTape {
    /// The script ticks, at `ups_milli`, whose rolls take nothing from the tape.
    pub(crate) fn held_ticks(&self, ups_milli: u32) -> u64 {
        self.held_ms.map_or(0, |ms| {
            (u64::from(ms) * u64::from(ups_milli)).div_ceil(1_000_000)
        })
    }

    pub(crate) fn random(&self) -> TapeRandom {
        let seed = self.initial_seed.unwrap_or(SeededRandom::DEFAULT_SEED);
        TapeRandom::new(self.rolls.clone(), seed)
    }
}

pub(crate) fn load_rng_tape(path: &Path) -> Step<RngTape> {
    let fail = |why: &dyn std::fmt::Display| format!("{}: {why}", path.display());
    let text = std::fs::read_to_string(path).map_err(|error| fail(&error))?;
    let file: RngTapeFile = serde_json::from_str(&text).map_err(|error| fail(&error))?;
    if file.schema_version != 1 {
        return Err(fail(&format_args!(
            "rng tape schema_version {} is not 1",
            file.schema_version
        )));
    }
    let (held_ms, start) = tape_start(
        path.parent().unwrap_or_else(|| Path::new("")),
        file.rolls.first().and_then(|roll| roll.p),
    );
    Ok(RngTape {
        rolls: file.rolls.iter().map(|roll| roll.v).collect(),
        initial_seed: file.initial_seed,
        held_ms,
        start,
    })
}

/// The parts of a `clock_tape.json` a replay reads; its other fields are diagnostics.
#[derive(serde::Deserialize)]
pub(crate) struct ClockTapeFile {
    pub(crate) schema_version: u32,
    pub(crate) reads: Vec<ClockRead>,
}

#[derive(serde::Deserialize)]
pub(crate) struct ClockRead {
    /// The recorded run's update counter, -1 when its engine has none.
    pub(crate) c: i64,
    /// The recorder's present.
    pub(crate) p: u64,
    /// The system variable and what it held.
    pub(crate) s: u32,
    pub(crate) v: i32,
    /// The rolls made before the read.
    pub(crate) n: u64,
}

pub(crate) fn load_clock_tape(path: &Path) -> Step<ClockTape> {
    let fail = |why: &dyn std::fmt::Display| format!("{}: {why}", path.display());
    let text = std::fs::read_to_string(path).map_err(|error| fail(&error))?;
    let file: ClockTapeFile = serde_json::from_str(&text).map_err(|error| fail(&error))?;
    if file.schema_version != 1 {
        return Err(fail(&format_args!(
            "clock tape schema_version {} is not 1",
            file.schema_version
        )));
    }
    let reading = |read: &ClockRead| ClockReading {
        variable: read.s,
        value: read.v,
        rolls_before: read.n,
        update: (read.c, read.p),
    };
    Ok(ClockTape::new(file.reads.iter().map(reading).collect()))
}

/// The report's lines on how far a replay got through its clock tape.
pub(crate) fn clock_lines(stats: &ClockTapeStats) -> Vec<String> {
    let mut lines = vec![format!("used {}/{} reading(s)", stats.used, stats.total)];
    if let Some(why) = &stats.parted {
        lines.push(format!(
            "the replay left the recording at {why}; from there its own clock was read"
        ));
    }
    lines
}

#[derive(serde::Deserialize)]
pub(crate) struct HookReady {
    pub(crate) hook_latency_ms: u32,
}

#[derive(serde::Deserialize)]
pub(crate) struct HookPresents {
    pub(crate) ms: Vec<u64>,
    /// The game's update count at each present; -1 where the recorder could not read it.
    #[serde(default)]
    pub(crate) counter: Vec<i64>,
}

#[derive(serde::Deserialize)]
pub(crate) struct FirstFrame {
    pub(crate) present: usize,
}

/// The update the script's clock started at, as the run folder `dir` records it: the game's update count at the
/// first picture (`first_frame.json`). Only a recorder that was watching as that picture was drawn proves it: it
/// saw presents before it, or saw the game's first update. One that attached to a running game does not.
pub(crate) fn recorded_start(dir: &Path) -> Option<u32> {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let first: FirstFrame = serde_json::from_str(&read("first_frame.json")?).ok()?;
    let presents: HookPresents = serde_json::from_str(&read("hook_presents.json")?).ok()?;
    let attached_at = *presents.counter.first()?;
    let counts = *presents.counter.last()? > attached_at;
    let watched = first.present > 0 || attached_at <= 1;
    (counts && watched)
        .then(|| presents.counter.get(first.present))?
        .and_then(|&count| u32::try_from(count).ok())
}

/// The updates the replay runs between its first picture, drawn at update `sync`, and the script's clock.
pub(crate) fn lead_ticks(options: &Options, sync: u32) -> u32 {
    options.pre_ticks.unwrap_or_else(|| {
        options
            .native_dir
            .as_deref()
            .and_then(recorded_start)
            .map_or(NATIVE_SYNC_LAG_TICKS, |start| start.saturating_sub(sync))
    })
}

/// What the run folder `dir` says about where a tape whose first roll was made at
/// `first_present` starts ([`RngTape::held_ms`], [`RngTape::start`]).
pub(crate) fn tape_start(dir: &Path, first_present: Option<usize>) -> (Option<u32>, String) {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let in_order = |why: &str| (None, format!("taken in order from the start: {why}"));
    let Some(ready) =
        read("hook_ready.json").and_then(|text| serde_json::from_str::<HookReady>(&text).ok())
    else {
        return in_order("no attach time (hook_ready.json) beside the tape");
    };
    let presents = read("hook_presents.json")
        .and_then(|text| serde_json::from_str::<HookPresents>(&text).ok());
    if first_present.is_none() {
        return in_order("it holds no roll with a present");
    }
    let first_ms = first_present.zip(presents).and_then(|(present, presents)| {
        Some(
            presents
                .ms
                .get(present)?
                .saturating_sub(*presents.ms.first()?),
        )
    });
    let Some(first_ms) = first_ms else {
        return in_order("the time of its first roll is not recorded");
    };
    let attach = ready.hook_latency_ms;
    if first_ms <= u64::from(attach) {
        return in_order(&format!(
            "its first roll, {first_ms} ms after the recorder attached, is within the {attach} ms it took to attach"
        ));
    }
    (
        Some(attach),
        format!(
            "rolls made in the first {attach} ms take nothing from it: the recorder took {attach} ms to attach and saw its first roll {first_ms} ms later"
        ),
    )
}

/// The report of where a tape started and what moved its place.
pub(crate) fn alignment_lines(start: &str, alignment: Option<&TapeAlignment>) -> Vec<String> {
    let mut lines = vec![start.to_owned()];
    let Some(alignment) = alignment else {
        return lines;
    };
    if alignment.held_rolls > 0 {
        lines.push(format!(
            "{} roll(s) took nothing: made before the recorder attached",
            alignment.held_rolls
        ));
    }
    for &TapeRestore { from, to } in &alignment.restores {
        lines.push(match to {
            Some(to) if to > from => format!(
                "a load went on at entry {to}: {} entry(ies) after entry {from} left out",
                to.saturating_sub(from)
            ),
            Some(to) if to < from => {
                format!("a load went back from entry {from} to entry {to}")
            }
            Some(to) => format!("a load went on at entry {to}, its place"),
            None => format!(
                "a load's state does not lead into the tape: its order stays at entry {from}"
            ),
        });
    }
    lines
}

/// How much of a tape the main replay drew.
pub(crate) struct TapeReport {
    pub(crate) path: PathBuf,
    pub(crate) consumed: usize,
    pub(crate) total: usize,
    pub(crate) fallbacks: usize,
}
