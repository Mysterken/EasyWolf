//! Gold-master comparison: replays a capture script headlessly and diffs the
//! engine's frames against the goldens the native Windows `Game.exe` produced
//! for the same script.
//!
//! ```text
//! cargo run -p wolf-tools --bin golden_compare -- [--target sample|v200|v3|v300_utf8]...
//!     [--script FILE] [--goldens DIR] [--print-plan] [--tick-sweep NAME:FIRST:LAST]
//!     [--shift-clusters NAME[,NAME]] [--strict] [--json PATH] [--against PATH]
//!     [--trace-message FIRST:LAST:EVERY] [--trace-font] [--engine-only] [--compare-gpu] [--save-goldens TARGET]...
//!     [--game-dir DIR] [--render-dir DIR] [--rng-tape FILE] [--state-json FILE]
//!     [--audio-json FILE] [--clock-tape FILE]
//! ```
//!
//! Every checkpoint is scored by similarity (`golden_support::score`): the share of judged pixels that match the golden, where pixels the
//! repeat native captures (`goldens/runs/run*`) disagree on are not judged and a differing pixel
//! in a 4x4 block that holds the same amount of colour is forgiven as glyph rasterisation. One
//! rule for every game and scene: `pass` at 98.0 % or more, `fail` below, `inconclusive` when
//! under half the frame could be judged. A checkpoint's `class` is a label and its `mask`
//! regions only feed `--masks` diagnostics; neither changes the verdict. The oracle's
//! run-dependent variables (`V[0..3]` and `V[44]`) are listed as such and are not failures.
//!
//! The engine runs as the machine the goldens came from: the host named by the `host_stamp.json` a capture wrote beside
//! its native run (ANSI code page 932 is a Japanese host, 1252 an English one), else an English Windows host
//! (`golden_support::GOLDEN_HOST_LOCALE`): a game built before v2.20 that names its font in Japanese draws Courier New
//! there, as the native frames show. `--host-locale en|ja` overrides the stamp for a run; each target prints a `[host]`
//! line with the host it ran as and why. The player-facing default is a Japanese host (`--host-locale` of the desktop
//! player).
//!
//! `--game-dir DIR` replays the game in any folder (only read) as the target `game`, with `--script`; `--render-dir DIR`
//! sends the renders elsewhere than beside the game, so a folder that must stay untouched can be scored against
//! `--native-dir` bursts.
//!
//! A keyboard input opens the input box and waits, as in the window. Script keys do not
//! type into it, as the keys the capture driver sends leave the native box's text alone.
//!
//! Without `--target` all four reference games run. A target whose reference-games
//! folder, goldens or script is missing is skipped, so the recipe passes on a
//! checkout without the games. A script `<name>.toml` is looked up in
//! `tools/golden_capture/scripts/` (the `sample*.toml` ones and `typography_calibration.toml`), then in
//! the private scripts folder beside the checkout (the other games' scripts), or the folder
//! `EASYWOLF_PRIVATE_SCRIPTS_DIR` names. Exits 1 if a checkpoint cannot be compared (no golden frame, frames
//! of different sizes), the state oracle finds a mismatch, `--against` finds a regression, or
//! with `--strict` any checkpoint fails.
//!
//! A burst whose frames differ in size from the engine's but share the aspect ratio
//! (`golden_support::ASPECT_TOLERANCE`) is scored at the smaller of the two sizes, the larger side
//! resampled (`golden_support::resample`); the results carry `native_scale` and `engine_scale`.
//!
//! A checkpoint whose golden has a burst (`NAME/burst.json`) is scored against one fixed native
//! frame, the golden `NAME.png` (the burst's last frame), and the engine side absorbs the timing: the
//! verdict is the best engine tick of `[T_c - S, T_c + S]` (`S` = `--tick-slack`, default 45) around
//! the plan tick `T_c`. `score_ms` is still read from
//! scripts and ignored. The rest of the burst only feeds diagnostics: `settled_ms` (how long the scene
//! had been unchanged at the request, and `settled_kind`: `still` when unchanged for `settle_ms`, `cycle`
//! when the final frame recurs in a frame at least `settle_ms` older, else `no`, which flags a static or text
//! checkpoint `unsettled`; `settle_ms` defaults to 500, 0 = never, a script key and a per-checkpoint override) and the motion
//! agreement of the last second, whose engine frames are rendered `MOTION_MS` of ticks before the
//! search window so that none is skipped. `worst_tile` (the share of a 32 x 32 tile's judged pixels that still differ) is
//! measured for every checkpoint; no verdict reads it.
//!
//! The native burst ends at the request and the script's next tap follows it at once, so the engine
//! frames after the plan tick must come from the state at the request, not from the tap's. A
//! checkpoint with a burst, whose next ops are taps and then a wait of more than `S` ticks, takes
//! the ticks up to `T_c` from the main replay and those after from a shadow replay that holds
//! those taps for `S` ticks (the wait gives the ticks back, so later checkpoints keep their plan
//! ticks). Without it, the empty window of the next message, one tick after the tap, outscored the
//! engine's own text.
//!
//! `--trace-message FIRST:LAST:EVERY` prints the shown message, the interpreter, the typing speed
//! (system variable 9), the top row of each text line (the measure of the native line tops) and the
//! bright pixels of the native ink window (x 30..609, y 335..399, `min(r, g, b) > 200`) at those
//! script ticks (`TRACE_MESSAGE_PNG=DIR` also saves the frames; the option may be given again for
//! more ticks);
//! `TRACE_WINDOW_SCORES=1` prints the similarity of every distinct engine frame of a burst window.
//!
//! `--trace-font` prints, at every checkpoint, system variable 125 (Thick), the `lfWeight` it makes, the face
//! the engine loads and the face that weight would pick, and the codes of the shown message, choices and text
//! pictures with the style of their first glyphs.
//!
//! Environment diagnostics, for a frame that differs from the native one (they change nothing when unset):
//! `GOLDEN_HIDE_PICTURES=ID,ID` and `GOLDEN_HIDE_EVENTS=ID,ID` leave those pictures out of, and make those map events
//! transparent in, every checkpoint frame; `GOLDEN_PROBE_PX=X,Y` and `GOLDEN_PROBE_EVENT=ID,ID` list the tile, the actors and
//! the pictures under a frame pixel and the pages of map events at every checkpoint; `GOLDEN_WATCH_PICTURE=ID` and
//! `GOLDEN_WATCH_EVENT=ID` print the tick a picture appears or an event's page changes; with `--engine-only`,
//! `GOLDEN_RENDERS_DIR=DIR` writes the frames to `DIR/gold` instead of `renders*/gold` (`region_diff` counts a region's
//! differing pixels).
//!
//! `--json PATH` writes the results; `--against PATH` reads such a file and fails when a
//! checkpoint's similarity dropped by more than 0.5 point from it.
//!
//! `--rng-tape FILE` replays the random rolls a native run recorded (`rng_tape.json`, schema 1: `initial_seed` and
//! `rolls[].v`) instead of the engine's own generator, from the first tick of boot, in the main and the shadow replay
//! alike. Past the last roll a generator seeded with `initial_seed` goes on, and the draws it makes are counted as
//! fallbacks, printed with the rolls consumed and written to `--json` as `rng_tape`. A tape belongs to one native run,
//! so it takes exactly one target.
//! The tape's order can start late: the recorder attaches to a game that already runs. When the run folder's
//! `hook_ready.json` (`hook_latency_ms`) and `hook_presents.json` (`ms`) show that the first recorded roll (`p`, its
//! present) came after the recorder's attach time, the replay's rolls of that first stretch take nothing from the tape.
//! A load that restores a saved state moves the tape to the entry that follows the state, when the tape holds it.
//! Both are printed; without that evidence the tape is taken in order.
//!
//! `--clock-tape FILE` gives a read of system variables 28 to 31 the value a native run recorded (`clock_tape.json`,
//! schema 1: `reads[]` with the update `c` and present `p`, the variable `s`, its value `v` and the rolls `n` made
//! before the read). Reads are taken in order, and each must match its entry's variable, roll count (with
//! `--rng-tape`) and grouping into updates. At the first that does not, the run says so and the engine's own clock is
//! read from there on. A tape with no read is not the same as no tape: any read then parts from it.
//!
//! A key the script presses goes to the open input box, as in the desktop player: Enter answers it, Esc cancels it,
//! Backspace, Left and Right edit it; the game does not see that press. Nothing is typed: a script holds the game's keys,
//! not the characters a keyboard would send with them.
//!
//! `--state-json FILE` writes the engine's state at every checkpoint's plan tick (schema 1, `source` = `easywolf`):
//! the map, the hero's position, up to 256 pictures, the parallel common events, a hash and the non-zero entries of
//! `V[0]` to `V[99]`, and the variable database's row counts. It takes exactly one target.
//!
//! `--audio-json FILE` writes every sound, BGM and BGS play and stop of the main replay in call order (schema 1,
//! `source` = `easywolf`), stamped with the script tick (0 before the script starts). Volume, pitch and pan are turned
//! back into percentages and `-255..=255`, to within rounding; level fades are left out. It takes exactly one target.
//!
//! Tick mapping, shared with the capture driver: the game runs at 60 Hz by
//! default, and a `tap` holds its key `hold_ms` (default `tap_hold_ms`, 100)
//! and releases it. The script's clock starts `--pre-ticks` updates after the replay's first picture; without the
//! flag, at the update count the `--native-dir` recording shows for it when its recorder watched the boot, else
//! 15 updates after the first picture.
//!
//! `key_down`, `key_up` and `tap` take `up`, `down`, `left`, `right`, `z`, `x`, `c`, `enter`, `space`, `esc`,
//! `shift`, `ctrl`, `alt`, `tab`, `backspace`, `a`, `s`, `d`, `q`, `w`, `e` and `f`. The pointer is driven by
//! `mouse_move = [x, y]` (pixels of the game's screen) and by `mouse_down` / `mouse_up` with `"left"`,
//! `"right"` or `"middle"`; it is outside the game until a script's first mouse step.
//!
//! A script may start from a saved game: `seed_save = "load_seed"` names a folder (relative to the target's)
//! whose `Save/` holds the `*.sav` files Game.exe starts with (`SaveData*.sav`, `System.sav` and any other); the
//! replay writes the same files into its in-memory saves before the first tick, and its `oracle` steps compare the engine's live variables with
//! them. `goldens_dir = "goldens_load"` keeps the script's goldens (and, as `renders_load/`, its renders) apart
//! from `goldens/`. Such a script is a `--target` of its own (`sample_load`, `v3_load`, `v300_utf8_load`, `v300_utf8_load_z`) that the default run
//! leaves out, so `just golden-all` scores the same checkpoints as before; `just golden-load` runs them. The `*_load_eng`
//! scripts start from engine-written seeds (`seed_save = "seeds_engine"`) and have no goldens until the owner captures them
//! natively; `--engine-only` replays a script without looking at any goldens (the capture method is taken as `hook`, the
//! driver's default) and lists, per checkpoint, the engine frame's tick, mean level and hash, writes the frames to the
//! renders folder and prints the oracle: `just golden-load-eng`. The `*_load_xfer` scripts do the same from seeds the engine wrote
//! after a map transfer (`seed_save = "seeds_xfer"`, `just golden-load-xfer`).
//!
//! `--compare-gpu` also draws each checkpoint's state on a headless `wgpu` device (a GPU, else a software adapter) and
//! prints `[sw_vs_gpu]` with the share of pixels that differ from the CPU frame, over every RGBA byte with no tolerance;
//! where they differ, both frames and a mask go to `<renders>/sw_vs_gpu/`. It changes no score and no verdict. The
//! renderer is attached at the checkpoint only, so what it would keep from earlier frames is not exercised.
//!
//! A save-state catalog replaces a script: every folder
//! `<game>/save_goldens/<checkpoint>/` holds the `SaveData01.sav` and `System.sav` saved by the native runtime
//! and the native burst of the load (`<checkpoint>.png`, `<checkpoint>/burst.json`, the layout of a `goldens/` folder).
//! `--save-goldens <game>` (an alias such as `sample`, or the reference-games folder name) runs every checkpoint of the
//! catalog; `--target <checkpoint>` (or `<game>/<checkpoint>`, when two games share a name) runs one, resolved
//! when the run starts, so no checkpoint is registered at compile time. The replay seeds its in-memory saves with the two
//! files, takes the game's load path (title, Continue, Data 1) and scores the frame it settles on against the burst; the
//! game's `<alias>_load.toml` (else `<alias>.toml`) gives the timing keys, the first wait and the tap hold. The frames
//! are written to `renders_save/<checkpoint>/`. A catalog is never part of the default run.
//!
//! `--emit-plan` (with `--target <game>/<checkpoint>`, repeatable) prints, one line of JSON per checkpoint, the plan the
//! native capture plays (`{"target", "checkpoint", "steps"}`): the same taps, hold and action as the replay's script, but
//! with the title, the slot list and the map load awaited in the frames (`wait_settle`, `wait_transition`) instead of
//! slept. The native capture plays it (`--rust-plan`), so the timing lives here and nowhere else.
//!
//! A script may declare `native_ups = 45.0`, the logic updates per wall second
//! the native game ran at while the goldens were captured. Its `wait_ms` steps
//! and tap holds then convert at that rate (`ticks = ms * native_ups / 1000`,
//! rounded on the running total of milliseconds so the sum does not drift).
//!
//! A script may declare `release_latency_ticks = 1` (default 0, at most 8): the ticks the game still sees a
//! key down after the script's `key_up`, which a script whose native evidence shows the release arriving late
//! sets (a `tap` is not delayed). The capture driver checks the key and the native capture ignores it.
//!
//! A script may also declare `grab_ms`: the capture driver's grab (`PrintWindow`)
//! takes that long while the native game keeps updating, so after every
//! `checkpoint` the plan advances `grab_ms` of game time, converted like a wait.
//! Goldens captured through the in-process Present hook cost less: `hook_grab_ms`
//! (default 0) replaces `grab_ms` when the goldens' own `script.toml` (the copy
//! `promote` writes) says `captured_with = "hook"`. A copy without that line, or
//! with `"printwindow"`, keeps `grab_ms`.

mod clusters;
mod collect;
mod game;
mod keys;
mod options;
mod oracle;
mod replay;
mod results;
mod run;
mod save_golden;
mod script;
mod state;
mod tapes;
mod targets;
#[cfg(test)]
mod tests;
mod timeline;
mod trace;

use crate::options::{Options, parse_options};
use crate::oracle::print_oracle;
use crate::results::{baseline, print_outcomes, regressions, results_json};
use crate::run::{TargetRun, run_target};
use crate::save_golden::{
    expand_save_goldens, find_save_golden, save_golden_plan_json, save_golden_script,
};
use crate::script::{CaptureMethod, parse_script, plan_rows};
use crate::state::state_json;
use crate::tapes::{TapeReport, alignment_lines, clock_lines, load_clock_tape, load_rng_tape};
use crate::targets::{TARGETS_DIR, find_script, script_dirs, target_folder};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;
use wolf_tools::golden_support::Verdict;

pub(crate) const TICK_HZ: u64 = 60;

pub(crate) const DEFAULT_TAP_HOLD_MS: u32 = 100;

/// A static or text checkpoint is flagged `unsettled` when its scene had neither been unchanged for
/// `settle_ms` (a script key and a per-checkpoint override) at the request nor recurs; 0 never flags
/// (its kind is then judged at this default).
pub(crate) const DEFAULT_SETTLE_MS: u32 = 500;

/// `--plan-only`: the tick plan of every target's script, no game needed.
pub(crate) fn print_plans(options: &Options) -> ExitCode {
    for alias in &options.targets {
        let mut path = options
            .script
            .clone()
            .unwrap_or_else(|| find_script(&script_dirs(), alias));
        let save = match target_folder(alias) {
            Some(_) => Ok(None),
            None => find_save_golden(Path::new(TARGETS_DIR), alias),
        };
        let script = match (save, &options.script) {
            (Err(why), _) => Err(why),
            (Ok(Some(save)), None) => {
                path = save.dir.clone();
                save_golden_script(&save, &script_dirs())
            }
            _ => std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| parse_script(&text)),
        };
        match script {
            Ok(mut script) => {
                script.captured_with = Some(options.captured_with.unwrap_or(CaptureMethod::Hook));
                println!("[{alias}]");
                for (tick, row) in plan_rows(&script) {
                    println!("{tick:>7}  {row}");
                }
            }
            Err(why) => {
                eprintln!("{}: {why}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

/// `--emit-plan`: the native capture plan of every `--target` that is a catalog checkpoint, one JSON line each
/// (the single source of the plan the native capture plays with `--rust-plan`).
pub(crate) fn emit_plans(options: &Options) -> ExitCode {
    for alias in &options.targets {
        let plan = find_save_golden(Path::new(TARGETS_DIR), alias).and_then(|found| {
            let save = found.ok_or_else(|| "not a checkpoint of any catalog".to_owned())?;
            save_golden_plan_json(&save, &script_dirs())
        });
        match plan {
            Ok(json) => println!("{json}"),
            Err(why) => {
                eprintln!("{alias}: {why}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = match parse_options(&args) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let mut skipped = BTreeSet::new();
    match expand_save_goldens(Path::new(TARGETS_DIR), &mut options) {
        Ok(notes) => {
            for (what, why) in notes {
                println!("[SKIP] {what}: {why}");
                skipped.insert(what);
            }
        }
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    }
    let per_run = [
        ("--rng-tape", &options.rng_tape),
        ("--clock-tape", &options.clock_tape),
        ("--state-json", &options.state_json),
        ("--audio-json", &options.audio_json),
    ];
    if let Some((flag, _)) = per_run.iter().find(|(_, path)| path.is_some())
        && options.targets.len() != 1
    {
        eprintln!("{flag} takes exactly one target: its file belongs to one run");
        return ExitCode::from(2);
    }
    if let Some(path) = &options.rng_tape {
        options.tape = match load_rng_tape(path) {
            Ok(tape) => Some(tape),
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::from(2);
            }
        };
    }
    if let Some(path) = &options.clock_tape {
        options.clock = match load_clock_tape(path) {
            Ok(clock) => Some(clock),
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::from(2);
            }
        };
    }
    if options.plan_only {
        return print_plans(&options);
    }
    if options.emit_plan {
        return emit_plans(&options);
    }
    let mut outcomes = Vec::new();
    let mut errors = 0;
    let mut oracle_failures = 0;
    let mut tape_report = None;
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
                if let Some(stats) = &replayed.clock {
                    for line in clock_lines(stats) {
                        println!("[{alias}] clock_tape: {line}");
                    }
                }
                if let (Some(path), Some(tape), Some((consumed, total, fallbacks))) =
                    (&options.rng_tape, &options.tape, replayed.tape)
                {
                    let seed = tape
                        .initial_seed
                        .map_or_else(|| "none".to_owned(), |seed| seed.to_string());
                    println!(
                        "[{alias}] rng_tape: consumed {consumed}/{total} roll(s), {fallbacks} fallback(s), initial_seed={seed}"
                    );
                    // A tape with no roll has no place to report.
                    let alignment = replayed.alignment.as_ref().filter(|_| total > 0);
                    for line in alignment_lines(&tape.start, alignment) {
                        println!("[{alias}] rng_tape: {line}");
                    }
                    tape_report = Some(TapeReport {
                        path: path.clone(),
                        consumed,
                        total,
                        fallbacks,
                    });
                }
                if let Some(path) = &options.state_json {
                    errors += write_file(path, state_json(&replayed.states));
                }
                if let Some((path, audio)) =
                    options.audio_json.as_ref().zip(replayed.audio.as_ref())
                {
                    errors += write_file(path, audio.to_json());
                }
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
    let count = |verdict: Verdict| outcomes.iter().filter(|o| o.scored(verdict)).count();
    let failed = count(Verdict::Fail);
    let uncomparable = outcomes.iter().filter(|o| o.result.is_err()).count();
    if let Some(path) = &options.json {
        let json = results_json(&outcomes, options.tick_slack, tape_report.as_ref());
        errors += write_file(path, json);
    }
    let mut regressed = 0;
    if let Some(path) = &options.against {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let found = regressions(&baseline(&text), &outcomes);
                for line in &found {
                    println!("[REGRESSION] {line}");
                }
                regressed = found.len();
            }
            Err(error) => {
                eprintln!("{}: {error}", path.display());
                errors += 1;
            }
        }
    }
    println!(
        "\n{} pass, {failed} fail, {} inconclusive, {uncomparable} uncomparable, {regressed} regression(s), {oracle_failures} oracle failure(s), {} skipped target(s), {errors} error(s)",
        count(Verdict::Pass),
        count(Verdict::Inconclusive),
        skipped.len()
    );
    let strict_failure = options.strict && failed > 0;
    if uncomparable == 0 && regressed == 0 && errors == 0 && oracle_failures == 0 && !strict_failure
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Writes a results file; the number of errors this made.
pub(crate) fn write_file(path: &Path, text: String) -> u32 {
    match std::fs::write(path, text) {
        Ok(()) => {
            println!("results written to {}", path.display());
            0
        }
        Err(error) => {
            eprintln!("{}: {error}", path.display());
            1
        }
    }
}
