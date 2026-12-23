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
//! script ticks (`TRACE_MESSAGE_PNG=DIR` also saves the frames);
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

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use wolf_core::clock_tape::{ClockReading, ClockTape, ClockTapeStats};
use wolf_core::{
    AudioEngine, BgmTrack, InputSnapshot, MemorySaves, RecordingAudio, SaveData, SaveFiles,
    SeededRandom, SoundEffect, TapeAlignment, TapeRandom, TapeRestore, VariableStore, VideoAudio,
    VideoAudioState,
};
use wolf_host::library::load_game_fonts;
use wolf_host::{AssetLoader, EngineHost, EntryKey, MemoryGameFolder, open_dir_files};
use wolf_parsers::WolfEncoding;

use wolf_tools::game_data;
use wolf_tools::golden_support;
use wolf_tools::golden_support::gpu_parity::{GpuParity, Parity, exact_mask};
use wolf_tools::golden_support::{
    BurstInfo, DistinctFrames, Judge, MOTION_MS, SceneClass, Score, SettledKind, Verdict,
    WorstTile, best_pair, class_indices, diff_images, frame_hash, frame_image, load_burst_frames,
    native_runs, read_burst_info, save_image, score_with, settledness, volatile_mask, worst_tile,
};
use wolf_tools::png_out;

/// The share of differing pixels above which `--compare-gpu` marks a checkpoint.
const PARITY_REPORT_PERCENT: f64 = 0.1;
const TARGETS_DIR: &str = ".targets";
/// The capture scripts shipped in this repository (`sample*.toml`, `typography_calibration.toml`).
const SCRIPTS_DIR: &str = "tools/golden_capture/scripts";
/// Where the scripts of the other reference games live, beside this checkout (looked up after [`SCRIPTS_DIR`]).
const PRIVATE_SCRIPTS_DIR: &str = "golden_scripts";
/// Names another folder to look in instead of [`PRIVATE_SCRIPTS_DIR`].
const PRIVATE_SCRIPTS_ENV: &str = "EASYWOLF_PRIVATE_SCRIPTS_DIR";

/// The folders a script is looked up in, in order: the public one, then the private one
/// (`EASYWOLF_PRIVATE_SCRIPTS_DIR` when set and not empty, else [`PRIVATE_SCRIPTS_DIR`]).
fn script_dirs() -> Vec<PathBuf> {
    let private = std::env::var_os(PRIVATE_SCRIPTS_ENV)
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from(PRIVATE_SCRIPTS_DIR), PathBuf::from);
    vec![PathBuf::from(SCRIPTS_DIR), private]
}

/// The first `<name>.toml` that exists in `dirs`; when none does, the path in the first folder, so an error
/// names the public location.
fn find_script(dirs: &[PathBuf], name: &str) -> PathBuf {
    let file = format!("{name}.toml");
    dirs.iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            dirs.first()
                .map_or_else(|| PathBuf::from(&file), |dir| dir.join(&file))
        })
}

/// Reference games: the alias and the reference-games folder.
const TARGETS: [(&str, &str); 4] = [
    ("sample", "wolf_game"),
    ("v200", "v200"),
    ("v3", "wolf_game_v3"),
    ("v300_utf8", "v300_utf8"),
];
/// Reference games named on request and left out of the default run: they have no goldens yet
/// (v3.735 is kept beside v3.733 to diff the two builds; `sample_ja` is the official v3.736 Japanese sample).
const OPT_IN_TARGETS: [(&str, &str); 2] = [
    ("v3735", "wolf_game_v3735_ja"),
    ("sample_ja", "sample_ja_raw"),
];
/// Scripts that start from a loaded save: the alias, the reference-games folder and the capture driver's target.
/// `--target` accepts them; the default run (no `--target`) does not include them.
const SCRIPT_TARGETS: [(&str, &str, &str); 10] = [
    ("sample_load", "wolf_game", "sample"),
    ("v3_load", "wolf_game_v3", "v3"),
    ("v300_utf8_load", "v300_utf8", "v300_utf8"),
    ("v300_utf8_load_z", "v300_utf8", "v300_utf8"),
    // The same scripts started from the engine-written seeds (`just write-seed`, `seeds_engine/`).
    ("sample_load_eng", "wolf_game", "sample"),
    ("v3_load_eng", "wolf_game_v3", "v3"),
    ("v300_utf8_load_eng", "v300_utf8", "v300_utf8"),
    // The seeds written after a map transfer (`just write-seed --map`, `seeds_xfer/`): the load lands on another map.
    ("sample_load_xfer", "wolf_game", "sample"),
    ("v3_load_xfer", "wolf_game_v3", "v3"),
    ("v300_utf8_load_xfer", "v300_utf8", "v300_utf8"),
];
const TICK_HZ: u64 = 60;
const DEFAULT_TAP_HOLD_MS: u32 = 100;
/// A static or text checkpoint is flagged `unsettled` when its scene had neither been unchanged for
/// `settle_ms` (a script key and a per-checkpoint override) at the request nor recurs; 0 never flags
/// (its kind is then judged at this default).
const DEFAULT_SETTLE_MS: u32 = 500;
/// Ticks of slack on each side of the plan tick (`--tick-slack`): about a second at 45 updates per second.
const DEFAULT_TICK_SLACK: u32 = 45;
/// The most ticks the replay waits for a first picture.
const SYNC_LIMIT: u32 = 600;
/// Ticks the replay runs after its first picture before the script's clock starts.
/// The native clock starts when the capture driver's polling sees the window's first
/// picture, a few frames after it is drawn; the animation counters (water autotiles)
/// had run that much longer. A sweep (`--pre-ticks`) found 10..=20 ticks make the Sample
/// Game's and the v3 sample's first map match the native frame exactly (0 px), and 0..=6
/// and 30..=90 not; 15 is the middle. It moves no checkpoint of the v2 game (map-bound
/// animations start on arrival) and the UTF-8 3.x game's static scenes. A recording that
/// saw the game boot says where its clock starts instead ([`recorded_start`]).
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
    /// The pointer moves to this pixel of the game's screen.
    MouseMove(i32, i32),
    /// A pointer button goes down (`true`) or up.
    MouseButton(MouseButton, bool),
    Checkpoint(CheckpointSpec),
    /// Compare the engine's V / S with the `.sav` Game.exe wrote (replay-only).
    Oracle(String),
}

/// A screen region `(x, y, width, height)` in presentation pixels.
type Region = (u32, u32, u32, u32);

/// A checkpoint and its labels. `class` names what the scene shows and `masks` are regions
/// (`mask = "x,y,w,h;x,y,w,h"`) the `--masks` diagnostics count the misses in; the verdict
/// uses neither.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CheckpointSpec {
    name: String,
    class: SceneClass,
    masks: Vec<Region>,
    /// This checkpoint's own `settle_ms`; `None` takes the script's.
    settle_ms: Option<u32>,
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
    /// Game time the native game ran during each `PrintWindow` checkpoint grab, in milliseconds.
    grab_ms: u32,
    /// The same for a checkpoint taken through the Present hook, in milliseconds.
    hook_grab_ms: u32,
    /// The time a static or text scene must have been unchanged at the request (default 500).
    settle_ms: u32,
    /// How the goldens on disk were captured; `None` for goldens older than the method line.
    captured_with: Option<CaptureMethod>,
    /// `seed_save`: the folder, relative to the target's, whose `Save/` the run starts with.
    seed_save: Option<String>,
    /// `goldens_dir`: the folder beside `goldens/` this script's goldens live in.
    goldens_dir: Option<String>,
    /// `release_latency_ticks`: ticks the game still sees a key down after the script's `key_up`.
    release_latency_ticks: u32,
}

/// How a golden was captured, from the `captured_with` line `promote` writes into `goldens/script.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureMethod {
    Hook,
    PrintWindow,
}

impl Script {
    /// The milliseconds `spec`'s scene must have been settled: its own `settle_ms`, else the script's.
    fn settle_ms_of(&self, spec: &CheckpointSpec) -> u32 {
        spec.settle_ms.unwrap_or(self.settle_ms)
    }

    /// Game time one checkpoint costs: `hook_grab_ms` for hooked goldens, `grab_ms` otherwise.
    fn checkpoint_ms(&self) -> u32 {
        match self.captured_with {
            Some(CaptureMethod::Hook) => self.hook_grab_ms,
            Some(CaptureMethod::PrintWindow) | None => self.grab_ms,
        }
    }

    /// Reads the capture method from the goldens' copy of the script (`None` when the folder has no copy).
    fn captured_with_goldens(mut self, goldens_script: Option<&str>) -> Step<Self> {
        self.captured_with = match goldens_script {
            Some(text) => parse_capture_method(text)?,
            None => None,
        };
        Ok(self)
    }
}

/// The `captured_with` line among a script's top-level keys (before the first `[[step]]`).
fn parse_capture_method(text: &str) -> Step<Option<CaptureMethod>> {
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
enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }
}

/// One `key = value` pair of the script's TOML subset: strings, integers,
/// pairs of integers, decimals (kept in thousandths) and the booleans the capture driver reads (`expect_change`).
fn parse_value(raw: &str) -> Result<Value, String> {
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
enum Value {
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
fn parse_script(text: &str) -> Step<Script> {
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
const MAX_RELEASE_LATENCY_TICKS: u32 = 8;

/// A `release_latency_ticks` value: an integer from 0 to [`MAX_RELEASE_LATENCY_TICKS`].
fn release_latency_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ticks) if *ticks <= MAX_RELEASE_LATENCY_TICKS => Ok(*ticks),
        _ => Err(format!(
            "release_latency_ticks needs an integer in 0..={MAX_RELEASE_LATENCY_TICKS}"
        )),
    }
}

/// A folder key of a script (`seed_save`, `goldens_dir`), checked as the capture driver checks it: a string, relative,
/// without `..`, `.`, empty parts, backslashes or drives; `single` = one path component starting with `goldens`.
fn folder_of_value(key: &str, value: &Value, single: bool) -> Step<String> {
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
fn settle_ms_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ms) if (0..=30000).contains(ms) => Ok(*ms),
        _ => Err("settle_ms must be an integer in 0..30000".to_owned()),
    }
}

/// A `score_ms` value: an integer of 1..=30000 milliseconds.
fn score_ms_of_value(value: &Value) -> Step<u32> {
    match value {
        Value::Int(ms) if (1..=30000).contains(ms) => Ok(*ms),
        _ => Err("score_ms must be an integer in 1..30000".to_owned()),
    }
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
        "ctrl" => "ControlLeft",
        "alt" => "AltLeft",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "a" => "KeyA",
        "s" => "KeyS",
        "d" => "KeyD",
        "q" => "KeyQ",
        "w" => "KeyW",
        "e" => "KeyE",
        "f" => "KeyF",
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
        "x" | "esc" | "backspace" => &mut input.cancel,
        "c" | "shift" => &mut input.sub,
        // The rest are keyboard keys alone.
        _ => return Ok(()),
    };
    *field = held;
    Ok(())
}

/// The keys the replay holds for the engine: the snapshot of the tick, and the keys the harness
/// has released that the game still sees down, with the ticks left.
///
/// A `key_up` reaches the game `release_latency` ticks late. That is a property of a script's
/// native evidence, not a game rule (the menu repeat and walking share one input function). No
/// script sets it now: the UTF-8 3.x game's load scripts did, to reach a repeat after 16 ticks from a 354 ms
/// hold, but the save they load holds a key repeat of 14 and 8 (system variables 15 and 16), which
/// the hold reaches, and the goldens score the same with 0 and 1. A `tap` keeps its plain hold
/// (see [`Keys::tap_up`]).
#[derive(Default)]
struct Keys {
    input: InputSnapshot,
    releasing: Vec<(String, u32)>,
    release_latency: u32,
}

impl Keys {
    fn new(release_latency: u32) -> Self {
        Self {
            release_latency,
            ..Self::default()
        }
    }

    fn down(&mut self, key: &str) -> Step {
        self.releasing.retain(|(late, _)| late != key);
        set_key(&mut self.input, key, true)
    }

    /// A `key_up`: the game sees the key down for the release latency more ticks.
    fn up(&mut self, key: &str) -> Step {
        if self.release_latency == 0 {
            return set_key(&mut self.input, key, false);
        }
        self.releasing.retain(|(late, _)| late != key);
        self.releasing.push((key.to_owned(), self.release_latency));
        Ok(())
    }

    /// The release that ends a `tap`: seen at once.
    fn tap_up(&mut self, key: &str) -> Step {
        self.releasing.retain(|(late, _)| late != key);
        set_key(&mut self.input, key, false)
    }

    /// Lets go of every key and button, as the desktop player does when an input box opens.
    fn release_all(&mut self) {
        let mouse = &mut self.input.mouse;
        (mouse.left, mouse.right, mouse.middle) = (false, false, false);
        self.input = InputSnapshot {
            mouse: self.input.mouse,
            ..InputSnapshot::default()
        };
        self.releasing.clear();
    }

    /// A `mouse_move`: the movement adds up until the next tick has seen it.
    fn move_to(&mut self, x: i32, y: i32) {
        let mouse = &mut self.input.mouse;
        mouse.dx = mouse.dx.saturating_add(x.saturating_sub(mouse.x));
        mouse.dy = mouse.dy.saturating_add(y.saturating_sub(mouse.y));
        (mouse.x, mouse.y, mouse.inside) = (x, y, true);
    }

    /// A `mouse_down` (`held`) or `mouse_up`.
    fn button(&mut self, button: MouseButton, held: bool) {
        let mouse = &mut self.input.mouse;
        mouse.inside = true;
        *match button {
            MouseButton::Left => &mut mouse.left,
            MouseButton::Right => &mut mouse.right,
            MouseButton::Middle => &mut mouse.middle,
        } = held;
    }

    /// After a tick: the movement it saw is spent and the late releases come due.
    fn tick(&mut self) {
        (self.input.mouse.dx, self.input.mouse.dy) = (0, 0);
        let mut due = Vec::new();
        self.releasing.retain_mut(|(key, left)| {
            *left -= 1;
            if *left == 0 {
                due.push(key.clone());
            }
            *left > 0
        });
        for key in due {
            let _ = set_key(&mut self.input, &key, false);
        }
    }
}

/// The edit a press of `key` makes in the input box. Letters and Space make none: a script holds
/// the game's keys, not the characters a keyboard would send, and the captured runs typed none.
fn box_edit(key: &str) -> Option<EntryKey> {
    match key {
        "enter" => Some(EntryKey::Submit),
        "esc" => Some(EntryKey::Cancel),
        "backspace" => Some(EntryKey::Backspace),
        "left" => Some(EntryKey::Left),
        "right" => Some(EntryKey::Right),
        _ => None,
    }
}

/// A key the script presses: the open input box takes it, else the game holds it.
fn press(host: &mut EngineHost, keys: &mut Keys, key: &str) -> Step {
    if host.text_entry.is_none() {
        return keys.down(key);
    }
    // An unknown name fails here as it does for the game.
    set_key(&mut InputSnapshot::default(), key, true)?;
    if let Some(edit) = box_edit(key) {
        host.text_entry_key(edit);
    }
    Ok(())
}

/// One tick of the engine with the script's held input.
fn step_with_keys(host: &mut EngineHost, keys: &mut Keys) {
    let was_typing = host.text_entry.is_some();
    host.input = keys.input;
    host.step();
    keys.tick();
    if !was_typing && host.text_entry.is_some() {
        keys.release_all();
    }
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
const HOLD_WAIT_MARGIN: u32 = 20;

/// The input a checkpoint's native burst never saw: the frames the engine renders after the plan
/// tick (up to `slack` of them) must come from the state at the request, but the script's next
/// tap already runs there. A checkpoint with a burst whose next ops are taps, then a wait longer
/// than `slack` plus [`HOLD_WAIT_MARGIN`] ticks, holds the taps for `slack` ticks; that wait gives
/// the ticks back, so every later checkpoint stays on its plan tick.
///
/// Returns the checkpoint ops (indices into `script.steps`) that hold, and the ticks each wait
/// op gives back.
fn input_holds(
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
fn checkpoint_ticks(script: &Script) -> Vec<u64> {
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

struct Options {
    targets: Vec<String>,
    /// `--save-goldens`: games whose whole save-state catalog is run, after the `--target`s.
    save_goldens: Vec<String>,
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
    /// Lists the bounding boxes of each checkpoint's red clusters (the diff masks are always written).
    masks: bool,
    /// Exits 1 when any checkpoint fails.
    strict: bool,
    /// Replays without goldens (`--engine-only`): the frames and the oracle, no scores.
    engine_only: bool,
    /// Draw each checkpoint on a headless GPU too and report the pixels that differ.
    compare_gpu: bool,
    /// Reads the native side (`NAME.png`, `NAME/burst.json` and its frames) from this folder
    /// instead of the goldens, and writes the renders to `renders/scratch/`.
    native_dir: Option<PathBuf>,
    /// `--host-locale en|ja`: the host the engine runs as whatever the goldens' host stamp says.
    host_locale: Option<wolf_core::HostLocale>,
    /// The host the target being replayed runs as, resolved per target from its goldens
    /// ([`golden_support::resolve_golden_host`]); English until one is.
    host: std::cell::Cell<wolf_core::HostLocale>,
    /// Replays the game in this folder (`--game-dir`) under the target name `game`, with the script of `--script`; the
    /// folder is only read.
    game_dir: Option<PathBuf>,
    /// Where the renders go (`--render-dir`), instead of beside the game.
    render_dir: Option<PathBuf>,
    /// Ticks added on each side of a burst's window (`--tick-slack`).
    tick_slack: u32,
    /// Prints the tick plan of each target's script and exits (`--plan-only`), with the checkpoint
    /// cost of `--captured-with` (default `hook`); the native capture's tick plan must be the same.
    plan_only: bool,
    /// Prints the native capture plan of each `--target` checkpoint as a line of JSON and exits (`--emit-plan`).
    emit_plan: bool,
    captured_with: Option<CaptureMethod>,
    /// Writes the results here (`--json`).
    json: Option<PathBuf>,
    /// Fails when a checkpoint's similarity dropped more than [`MAX_DROP`] from this results file.
    against: Option<PathBuf>,
    /// Ticks run after the first picture before the script's clock starts
    /// (the flag probes other offsets; without it, [`lead_ticks`] decides).
    pre_ticks: Option<u32>,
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
    /// Prints, at every checkpoint, the font weight state ([`print_font_state`]).
    trace_font: bool,
    /// `(first, last, every)`: prints the message, interpreter and ink state at these script
    /// ticks (diagnosing a missing message text).
    trace_message: Option<(u64, u64, u64)>,
    /// How picture text is rasterised on the logical layer (`vector[:THRESHOLD]` or
    /// `strike[:EXTRA_PITCH[:ADVANCE_FROM_PPEM[:THRESHOLD]]]`); the engine's default when absent.
    picture_text: Option<wolf_render::PictureText>,
    /// The recorded rolls to replay (`--rng-tape`).
    rng_tape: Option<PathBuf>,
    /// The content of [`Self::rng_tape`], read once before the first replay.
    tape: Option<RngTape>,
    /// The recorded clock readings to replay (`--clock-tape`).
    clock_tape: Option<PathBuf>,
    /// The content of [`Self::clock_tape`], read once before the first replay.
    clock: Option<ClockTape>,
    /// Where the checkpoints' state goes (`--state-json`).
    state_json: Option<PathBuf>,
    /// Where the audio calls go (`--audio-json`).
    audio_json: Option<PathBuf>,
}

/// The parts of a `rng_tape.json` a replay reads; its other fields are diagnostics.
#[derive(serde::Deserialize)]
struct RngTapeFile {
    schema_version: u32,
    initial_seed: Option<u32>,
    rolls: Vec<RngRoll>,
}

#[derive(serde::Deserialize)]
struct RngRoll {
    v: u32,
    /// The recorder's present the roll was made at, counted from its first one.
    p: Option<usize>,
}

/// A loaded tape.
#[derive(Debug)]
struct RngTape {
    rolls: Vec<u32>,
    /// `None` when the recorded run never rolled.
    initial_seed: Option<u32>,
    /// The recorder's attach time, when the first roll it saw came later than that: the
    /// rolls a replay makes in that first stretch were not recorded.
    held_ms: Option<u32>,
    /// Why the tape starts where it does, for the replay's report.
    start: String,
}

impl RngTape {
    /// The script ticks, at `ups_milli`, whose rolls take nothing from the tape.
    fn held_ticks(&self, ups_milli: u32) -> u64 {
        self.held_ms.map_or(0, |ms| {
            (u64::from(ms) * u64::from(ups_milli)).div_ceil(1_000_000)
        })
    }

    fn random(&self) -> TapeRandom {
        let seed = self.initial_seed.unwrap_or(SeededRandom::DEFAULT_SEED);
        TapeRandom::new(self.rolls.clone(), seed)
    }
}

/// The most pictures a checkpoint snapshot lists, lowest IDs first.
const MAX_STATE_PICTURES: usize = 256;

/// One checkpoint of `--state-json`, in the schema the native capture writes. `counter` and
/// `present` are the native run's clocks, which the engine has none of.
#[derive(Debug, Clone, serde::Serialize)]
struct StateCheckpoint {
    name: String,
    counter: Option<i64>,
    present: Option<u64>,
    tick: Option<u64>,
    map_id: Option<u32>,
    player: Option<PlayerState>,
    pictures: Option<Vec<PictureState>>,
    parallel_ces: Option<Vec<u32>>,
    vars_v0_99_fnv1a: Option<String>,
    vars_v0_99_nonzero: Option<BTreeMap<u32, i32>>,
    cdb_row_counts: Option<Vec<usize>>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct PlayerState {
    tile_x: i32,
    tile_y: i32,
    half_x: i32,
    half_y: i32,
    px_x: i32,
    px_y: i32,
    facing: u8,
}

#[derive(Debug, Clone, serde::Serialize)]
struct PictureState {
    id: i32,
    x: i32,
    y: i32,
    w: Option<i32>,
    h: Option<i32>,
    opacity: i32,
    visible: bool,
}

/// FNV-1a (32-bit) over the values as little-endian `i32`s.
fn fnv1a_i32(values: &[i32]) -> String {
    let hash = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    format!("0x{hash:08x}")
}

fn capture_state(host: &EngineHost, name: &str, tick: u64) -> StateCheckpoint {
    let world = &host.events.world;
    let half = i32::try_from(host.tile_size / 2).unwrap_or(0);
    let at = host.player.position();
    #[allow(
        clippy::as_conversions,
        reason = "`Direction` is `repr(u8)` and its discriminants are the numpad digits"
    )]
    let facing = host.player.facing as u8;
    let globals: Vec<i32> = (0..100_u32)
        .map(|index| world.variables.globals.get(&index).copied().unwrap_or(0))
        .collect();
    StateCheckpoint {
        name: name.to_owned(),
        counter: None,
        present: None,
        tick: Some(tick),
        map_id: Some(host.events.map_id),
        player: Some(PlayerState {
            tile_x: host.player.tile_x,
            tile_y: host.player.tile_y,
            half_x: at.x,
            half_y: at.y,
            px_x: at.x.saturating_mul(half),
            px_y: at.y.saturating_mul(half),
            facing,
        }),
        pictures: Some(
            world
                .pictures
                .iter()
                .take(MAX_STATE_PICTURES)
                .map(|(id, picture)| PictureState {
                    id,
                    x: picture.look.x,
                    y: picture.look.y,
                    w: None,
                    h: None,
                    opacity: picture.look.opacity,
                    visible: true,
                })
                .collect(),
        ),
        parallel_ces: Some(host.events.parallel.running_ids()),
        vars_v0_99_fnv1a: Some(fnv1a_i32(&globals)),
        vars_v0_99_nonzero: Some(
            (0..)
                .zip(&globals)
                .filter(|&(_, &value)| value != 0)
                .map(|(index, &value)| (index, value))
                .collect(),
        ),
        cdb_row_counts: world.databases.variable.as_ref().map(|database| {
            database
                .types
                .iter()
                .map(|table| table.data.len())
                .collect()
        }),
    }
}

/// The `--state-json` file. The `null`s and the empty hash stand for what only a native
/// executable has.
fn state_json(checkpoints: &[StateCheckpoint]) -> String {
    #[derive(serde::Serialize)]
    struct File<'a> {
        schema_version: u32,
        source: &'a str,
        exe_sha256_12: &'a str,
        pic_id_off: Option<&'a str>,
        pic_stride: Option<&'a str>,
        checkpoints: &'a [StateCheckpoint],
    }
    let file = File {
        schema_version: 1,
        source: "easywolf",
        exe_sha256_12: "",
        pic_id_off: None,
        pic_stride: None,
        checkpoints,
    };
    // Only strings, numbers and maps keyed by numbers: serialisation cannot fail.
    serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
}

/// The most audio events `--audio-json` keeps, as the native capture.
const MAX_AUDIO_EVENTS: usize = 50_000;

/// One audio call, in the schema the native capture writes. `c` and `p` are the native run's
/// clocks and `num` its sound handle, which the engine has none of (`-1` on a stop, as there).
#[derive(Debug, Clone, serde::Serialize)]
struct AudioEvent {
    c: Option<i64>,
    p: Option<u64>,
    tick: u64,
    kind: &'static str,
    num: Option<i32>,
    name: Option<String>,
    volume: Option<i32>,
    pitch: Option<i32>,
    pan: Option<i32>,
    fade_or_delay: Option<u32>,
    start: Option<i32>,
    channel: i32,
}

#[derive(Debug, Default)]
struct Timeline {
    events: Vec<AudioEvent>,
    dropped: u64,
}

/// The host's audio output for `--audio-json`: a [`RecordingAudio`] that also lists the plays
/// and stops in order. Clones share the list and the tick.
#[derive(Debug, Clone, Default)]
struct TimelineAudio {
    inner: RecordingAudio,
    timeline: Rc<RefCell<Timeline>>,
    /// The script tick the calls are stamped with.
    tick: Rc<Cell<u64>>,
}

/// A factor as the whole number it came from, `scale` being that number at 1.0.
#[allow(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "the factors are clamped to a few units, so the product is small; a NaN becomes 0"
)]
fn rounded(factor: f32, scale: f32) -> i32 {
    (factor * scale).round() as i32
}

impl TimelineAudio {
    fn push(&self, event: AudioEvent) {
        let mut timeline = self.timeline.borrow_mut();
        if timeline.events.len() < MAX_AUDIO_EVENTS {
            timeline.events.push(event);
        } else {
            timeline.dropped = timeline.dropped.saturating_add(1);
        }
    }

    /// A play of `name`; `volume` is a gain on `DxLib`'s square-root curve.
    fn played(
        &self,
        kind: &'static str,
        name: &str,
        (volume, pitch, pan): (f32, f32, f32),
        fade_or_delay: Option<u32>,
        start: Option<i32>,
        channel: i32,
    ) {
        self.push(AudioEvent {
            c: None,
            p: None,
            tick: self.tick.get(),
            kind,
            num: None,
            name: Some(name.to_owned()),
            volume: Some(rounded(volume * volume, 100.0)),
            pitch: Some(rounded(pitch, 100.0)),
            pan: Some(rounded(pan, 255.0)),
            fade_or_delay,
            start,
            channel,
        });
    }

    fn stopped(&self, kind: &'static str, channel: i32) {
        self.push(AudioEvent {
            c: None,
            p: None,
            tick: self.tick.get(),
            kind,
            num: Some(-1),
            name: None,
            volume: None,
            pitch: None,
            pan: None,
            fade_or_delay: None,
            start: None,
            channel,
        });
    }

    /// The `--audio-json` file. The zero addresses and the era `none` stand for what only a
    /// native executable has.
    fn to_json(&self) -> String {
        #[derive(serde::Serialize)]
        struct File<'a> {
            schema_version: u32,
            source: &'a str,
            exe_sha256_12: &'a str,
            sound_play_va: &'a str,
            sound_register_va: &'a str,
            sound_obj_va: &'a str,
            audio_era: &'a str,
            dropped: u64,
            events: &'a [AudioEvent],
        }
        let timeline = self.timeline.borrow();
        let file = File {
            schema_version: 1,
            source: "easywolf",
            exe_sha256_12: "",
            sound_play_va: "0x0",
            sound_register_va: "0x0",
            sound_obj_va: "0x0",
            audio_era: "none",
            dropped: timeline.dropped,
            events: &timeline.events,
        };
        // Only strings and numbers: serialisation cannot fail.
        serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
    }
}

impl AudioEngine for TimelineAudio {
    fn play_sound(&self, sound: &SoundEffect) {
        self.played(
            "se_play",
            &sound.file,
            (sound.volume, sound.pitch, sound.pan),
            Some(sound.delay),
            None,
            sound.channel,
        );
        self.inner.play_sound(sound);
    }

    fn play_bgm(&self, bgm: &BgmTrack) {
        self.played(
            "bgm_play",
            &bgm.file,
            (bgm.volume, bgm.pitch, bgm.pan),
            None,
            Some(bgm.start),
            0,
        );
        self.inner.play_bgm(bgm);
    }

    fn stop_bgm(&self) {
        self.stopped("bgm_stop", 0);
        self.inner.stop_bgm();
    }

    fn set_bgm_level(&self, level: f32) {
        self.inner.set_bgm_level(level);
    }

    fn play_bgs(&self, channel: i32, bgs: &BgmTrack) {
        self.played(
            "bgs_play",
            &bgs.file,
            (bgs.volume, bgs.pitch, bgs.pan),
            None,
            Some(bgs.start),
            channel,
        );
        self.inner.play_bgs(channel, bgs);
    }

    fn set_bgs_level(&self, channel: i32, level: f32) {
        self.inner.set_bgs_level(channel, level);
    }

    fn stop_bgs(&self, channel: i32) {
        self.stopped("bgs_stop", channel);
        self.inner.stop_bgs(channel);
    }

    fn stop_sounds(&self, channel: Option<i32>) {
        self.stopped("se_stop", channel.unwrap_or(-1));
        self.inner.stop_sounds(channel);
    }

    fn play_video_audio(&self, video: &VideoAudio) {
        self.inner.play_video_audio(video);
    }

    fn set_video_audio_state(&self, file: &str, state: VideoAudioState) {
        self.inner.set_video_audio_state(file, state);
    }

    fn seek_video_audio(&self, file: &str, ms: u32) {
        self.inner.seek_video_audio(file, ms);
    }

    fn stop_video_audio(&self, file: &str) {
        self.inner.stop_video_audio(file);
    }
}

fn load_rng_tape(path: &Path) -> Step<RngTape> {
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
struct ClockTapeFile {
    schema_version: u32,
    reads: Vec<ClockRead>,
}

#[derive(serde::Deserialize)]
struct ClockRead {
    /// The recorded run's update counter, -1 when its engine has none.
    c: i64,
    /// The recorder's present.
    p: u64,
    /// The system variable and what it held.
    s: u32,
    v: i32,
    /// The rolls made before the read.
    n: u64,
}

fn load_clock_tape(path: &Path) -> Step<ClockTape> {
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
fn clock_lines(stats: &ClockTapeStats) -> Vec<String> {
    let mut lines = vec![format!("used {}/{} reading(s)", stats.used, stats.total)];
    if let Some(why) = &stats.parted {
        lines.push(format!(
            "the replay left the recording at {why}; from there its own clock was read"
        ));
    }
    lines
}

#[derive(serde::Deserialize)]
struct HookReady {
    hook_latency_ms: u32,
}

#[derive(serde::Deserialize)]
struct HookPresents {
    ms: Vec<u64>,
    /// The game's update count at each present; -1 where the recorder could not read it.
    #[serde(default)]
    counter: Vec<i64>,
}

#[derive(serde::Deserialize)]
struct FirstFrame {
    present: usize,
}

/// The update the script's clock started at, as the run folder `dir` records it: the game's update count at the
/// first picture (`first_frame.json`). Only a recorder that was watching as that picture was drawn proves it: it
/// saw presents before it, or saw the game's first update. One that attached to a running game does not.
fn recorded_start(dir: &Path) -> Option<u32> {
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
fn lead_ticks(options: &Options, sync: u32) -> u32 {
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
fn tape_start(dir: &Path, first_present: Option<usize>) -> (Option<u32>, String) {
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
fn alignment_lines(start: &str, alignment: Option<&TapeAlignment>) -> Vec<String> {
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
struct TapeReport {
    path: PathBuf,
    consumed: usize,
    total: usize,
    fallbacks: usize,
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
        save_goldens: Vec::new(),
        script: None,
        goldens: None,
        print_plan: false,
        pictures: false,
        masks: false,
        strict: false,
        engine_only: false,
        compare_gpu: false,
        native_dir: None,
        host_locale: None,
        host: std::cell::Cell::new(golden_support::GOLDEN_HOST_LOCALE),
        game_dir: None,
        render_dir: None,
        tick_slack: DEFAULT_TICK_SLACK,
        plan_only: false,
        emit_plan: false,
        captured_with: None,
        json: None,
        against: None,
        trace_map: None,
        trace_every: 60,
        run_clusters: Vec::new(),
        shift_clusters: Vec::new(),
        pre_ticks: None,
        idle_event: None,
        idle_sweep: None,
        tick_sweep: None,
        trace_font: false,
        trace_message: None,
        picture_text: None,
        rng_tape: None,
        tape: None,
        clock_tape: None,
        clock: None,
        state_json: None,
        audio_json: None,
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
            "--save-goldens" => options.save_goldens.push(value("--save-goldens")?),
            "--script" => options.script = Some(PathBuf::from(value("--script")?)),
            "--goldens" => options.goldens = Some(PathBuf::from(value("--goldens")?)),
            "--print-plan" => options.print_plan = true,
            "--pictures" => options.pictures = true,
            "--trace-font" => options.trace_font = true,
            "--masks" => options.masks = true,
            "--strict" => options.strict = true,
            "--engine-only" => options.engine_only = true,
            "--compare-gpu" => options.compare_gpu = true,
            "--plan-only" => options.plan_only = true,
            "--emit-plan" => options.emit_plan = true,
            "--captured-with" => {
                options.captured_with = Some(match value("--captured-with")?.as_str() {
                    "hook" => CaptureMethod::Hook,
                    "printwindow" => CaptureMethod::PrintWindow,
                    other => {
                        return Err(format!(
                            "--captured-with: {other:?} is not hook or printwindow"
                        ));
                    }
                });
            }
            "--native-dir" => options.native_dir = Some(PathBuf::from(value("--native-dir")?)),
            "--host-locale" => {
                let name = value("--host-locale")?;
                options.host_locale = Some(
                    wolf_core::HostLocale::from_name(&name)
                        .ok_or_else(|| format!("--host-locale: {name:?} is not en or ja"))?,
                );
            }
            "--game-dir" => options.game_dir = Some(PathBuf::from(value("--game-dir")?)),
            "--render-dir" => options.render_dir = Some(PathBuf::from(value("--render-dir")?)),
            "--tick-slack" => {
                options.tick_slack = value("--tick-slack")?
                    .parse()
                    .map_err(|_| "--tick-slack needs a tick count".to_owned())?;
            }
            "--rng-tape" => options.rng_tape = Some(PathBuf::from(value("--rng-tape")?)),
            "--clock-tape" => options.clock_tape = Some(PathBuf::from(value("--clock-tape")?)),
            "--state-json" => {
                options.state_json = Some(PathBuf::from(value("--state-json")?));
            }
            "--audio-json" => {
                options.audio_json = Some(PathBuf::from(value("--audio-json")?));
            }
            "--json" => options.json = Some(PathBuf::from(value("--json")?)),
            "--against" => options.against = Some(PathBuf::from(value("--against")?)),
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
            "--trace-message" => {
                let text = value("--trace-message")?;
                let numbers: Vec<u64> = text.split(':').filter_map(|n| n.parse().ok()).collect();
                let &[first, last, every] = numbers.as_slice() else {
                    return Err(format!("--trace-message: {text:?} is not FIRST:LAST:EVERY"));
                };
                options.trace_message = Some((first, last, every.max(1)));
            }
            "--picture-text" => {
                options.picture_text = Some(parse_picture_text(&value("--picture-text")?)?);
            }
            "--pre-ticks" => {
                options.pre_ticks = Some(
                    value("--pre-ticks")?
                        .parse()
                        .map_err(|_| "--pre-ticks needs a number".to_owned())?,
                );
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if options.game_dir.is_some() && options.targets.is_empty() {
        options.targets.push("game".to_owned());
    } else if options.targets.is_empty() && options.save_goldens.is_empty() {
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
        .chain(&OPT_IN_TARGETS)
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| *folder)
        .or_else(|| {
            SCRIPT_TARGETS
                .iter()
                .find(|(name, ..)| *name == alias)
                .map(|(_, folder, _)| *folder)
        })
}

/// The `just golden-capture` arguments that make an alias's goldens.
fn capture_command(alias: &str) -> String {
    SCRIPT_TARGETS
        .iter()
        .find(|(name, ..)| *name == alias)
        .map_or_else(
            || format!("just golden-capture {alias} {alias}"),
            |(name, _, capture)| format!("just golden-capture {capture} {name}"),
        )
}

// ---------------------------------------------------------------------------
// Save-state catalog
// ---------------------------------------------------------------------------

/// The folder of a game's catalog under its reference-games folder.
const SAVE_GOLDENS_DIR: &str = "save_goldens";
/// Where the renders of a catalog checkpoint go, one folder per checkpoint, under the game's folder.
const SAVE_GOLDEN_RENDERS: &str = "renders_save";
/// The wait before the title when the game's scripts have none to copy.
const SAVE_GOLDEN_BOOT_MS: u32 = 1200;
/// The wait for the slot list after Continue.
const SAVE_GOLDEN_SLOTS_MS: u32 = 800;
/// The wait after choosing Data 1 until the loaded map has settled (the load fade, then the map at rest);
/// the burst scoring absorbs the rest through `--tick-slack`.
const SAVE_GOLDEN_SETTLE_MS: u32 = 1800;

/// The native capture does not sleep through the load (`--emit-plan`): it waits in the frames. These are the
/// timeouts that only end a hang: the title (the UTF-8 3.x game's opening takes about 9 s), the slot list opening
/// (about 2.5 s) and the map load's fade out and in.
const SAVE_GOLDEN_TITLE_SETTLE_TIMEOUT_MS: u32 = 30_000;
const SAVE_GOLDEN_SLOTS_SETTLE_TIMEOUT_MS: u32 = 10_000;
const SAVE_GOLDEN_TRANSITION_TIMEOUT_MS: u32 = 15_000;
/// The length of the native burst a checkpoint cuts out of the frames before its request.
const SAVE_GOLDEN_BURST_MS: u32 = 350;

/// One checkpoint of a game's save-state catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SaveGolden {
    /// The checkpoint's folder name, which also names its checkpoint and its target.
    name: String,
    /// The game's reference-games folder.
    folder: String,
    /// `<folder>/save_goldens/<name>`: the saves and the native burst.
    dir: PathBuf,
}

/// A target name that is one path component: no separators, drives, `.` or `..`.
fn plain_name(name: &str) -> bool {
    !(name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', ':']))
}

/// The reference-games folder an alias, or a folder name, stands for: a reference game, a script of one,
/// else a folder of `targets` itself.
fn game_folder(targets: &Path, name: &str) -> Option<String> {
    target_folder(name)
        .map(str::to_owned)
        .or_else(|| (plain_name(name) && targets.join(name).is_dir()).then(|| name.to_owned()))
}

/// The reference game's alias whose reference-games folder is `folder`.
fn game_alias(folder: &str) -> Option<&'static str> {
    TARGETS
        .iter()
        .chain(&OPT_IN_TARGETS)
        .find(|(_, name)| *name == folder)
        .map(|(alias, _)| *alias)
}

/// Every checkpoint folder of `folder`'s catalog under `targets`, by name; none when it has no catalog.
fn catalog_of(targets: &Path, folder: &str) -> Vec<SaveGolden> {
    let dir = targets.join(folder).join(SAVE_GOLDENS_DIR);
    let mut found: Vec<SaveGolden> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| plain_name(name))
        .map(|name| SaveGolden {
            dir: dir.join(&name),
            folder: folder.to_owned(),
            name,
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The catalog checkpoint a `--target` names: `<checkpoint>` found in any game's catalog, or
/// `<game>/<checkpoint>`. `Ok(None)` when no catalog holds it, an error when two games do.
fn find_save_golden(targets: &Path, alias: &str) -> Step<Option<SaveGolden>> {
    let found: Vec<SaveGolden> = match alias.split_once('/') {
        Some((game, name)) => {
            if !plain_name(name) {
                return Err(format!("{alias:?} is not <game>/<checkpoint>"));
            }
            game_folder(targets, game)
                .into_iter()
                .flat_map(|folder| catalog_of(targets, &folder))
                .filter(|save| save.name == name)
                .collect()
        }
        None if plain_name(alias) => std::fs::read_dir(targets)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .flat_map(|entry| catalog_of(targets, &entry.file_name().to_string_lossy()))
            .filter(|save| save.name == alias)
            .collect(),
        None => Vec::new(),
    };
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        several => Err(format!(
            "checkpoint {alias:?} is in several catalogs ({}); name it <game>/<checkpoint>",
            several
                .iter()
                .map(|save| save.folder.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Replaces each `--save-goldens GAME` by the catalog's checkpoints (`<game folder>/<checkpoint>`, sorted)
/// at the end of the option list of targets. A game without checkpoints is returned as a skip note, not an error:
/// the recipe passes on a checkout without the games.
fn expand_save_goldens(targets: &Path, options: &mut Options) -> Step<Vec<(String, String)>> {
    let mut skipped = Vec::new();
    for game in std::mem::take(&mut options.save_goldens) {
        let folder = game_folder(targets, &game).ok_or_else(|| {
            format!(
                "--save-goldens {game:?}: not a reference game or a folder of {}",
                targets.display()
            )
        })?;
        let catalog = catalog_of(targets, &folder);
        if catalog.is_empty() {
            skipped.push((
                format!("--save-goldens {game}"),
                format!(
                    "no checkpoints in {}",
                    targets.join(&folder).join(SAVE_GOLDENS_DIR).display()
                ),
            ));
        }
        for save in catalog {
            let alias = format!("{}/{}", save.folder, save.name);
            if !options.targets.contains(&alias) {
                options.targets.push(alias);
            }
        }
    }
    Ok(skipped)
}

/// Whether `dir` holds a native frame (`NAME.png`) or burst (`NAME/burst.json`) for checkpoint `name`.
fn has_golden(dir: &Path, name: &str) -> bool {
    dir.join(format!("{name}.png")).is_file() || read_burst_info(dir, name).is_some()
}

/// What a checkpoint does after the load settles, named by its folder's suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveAction {
    /// `_static`, or no suffix: the idle map.
    Static,
    /// `_talk<N>`: the action key `N` times, into a message window.
    Talk(u32),
    /// `_step<N>`: `N` steps the way the hero faces in the save.
    Step(u32),
    /// `_menu`: the menu key once.
    Menu,
}

/// The replay has no frames to wait on, so it sleeps: how long a step tap is held (8 ticks at 45 UPS) and the
/// wait after it for the hero to arrive and the scene to rest. The native plan counts the update counter and waits
/// in the frames instead ([`action_plan`]); the hold is only its fallback for a build with no counter to read.
const SAVE_GOLDEN_STEP_HOLD_MS: u32 = 180;
const SAVE_GOLDEN_STEP_WAIT_MS: u32 = 1800;
/// The replay's wait after each action key of a talk checkpoint, for the typewriter text to finish.
const SAVE_GOLDEN_TALK_WAIT_MS: u32 = 1200;
/// The replay's wait after the menu key, for the menu to slide in.
const SAVE_GOLDEN_MENU_WAIT_MS: u32 = 1500;
/// Logic updates of one tile at the standard speed (4); the native plan holds a step key for this many.
const SAVE_GOLDEN_STEP_TICKS: u32 = 8;
/// The timeout that only ends a hang of the native plan's wait after an action key.
const SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS: u32 = 5000;

impl SaveAction {
    /// The action a checkpoint `name` ends in: `_static`, `_talk[N]`, `_step[N]` or `_menu`, `N >= 1`
    /// (1 when omitted). Any other name is a static checkpoint.
    fn of(name: &str) -> Self {
        let Some((_, suffix)) = name.rsplit_once('_') else {
            return Self::Static;
        };
        let counted = |word: &str| {
            let digits = suffix.strip_prefix(word)?;
            if digits.is_empty() {
                return Some(1);
            }
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u32>().ok().map(|n| n.max(1))
        };
        if suffix == "menu" {
            Self::Menu
        } else if let Some(n) = counted("talk") {
            Self::Talk(n)
        } else if let Some(n) = counted("step") {
            Self::Step(n)
        } else {
            Self::Static
        }
    }

    /// What the checkpoint's scene shows.
    fn class(self) -> SceneClass {
        match self {
            Self::Static | Self::Step(_) => SceneClass::Static,
            Self::Talk(_) | Self::Menu => SceneClass::Text,
        }
    }
}

/// The arrow key that walks the way a hero faces (numpad direction: 2 down, 4 left, 6 right, 8 up).
fn facing_key(direction: i16) -> Step<&'static str> {
    match direction {
        2 => Ok("down"),
        4 => Ok("left"),
        6 => Ok("right"),
        8 => Ok("up"),
        other => Err(format!("the hero faces {other}, not 2, 4, 6 or 8")),
    }
}

/// The key that walks the way the hero of `save`'s Data 1 faces.
fn saved_facing_key(save: &SaveGolden) -> Step<&'static str> {
    let path = save.dir.join("SaveData01.sav");
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let stream = wolf_core::save::NativeSave::parse(&bytes)
        .map_err(|why| format!("{}: {why:?}", path.display()))?
        .native_stream()
        .map_err(|why| format!("{}: {why:?}", path.display()))?;
    facing_key(stream.hero_block.hero.direction).map_err(|why| format!("{}: {why}", path.display()))
}

/// The script a catalog checkpoint takes its timing from: the game's `<alias>_load.toml`, else its `<alias>.toml`,
/// else the defaults.
fn save_golden_base(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Script> {
    game_alias(&save.folder)
        .into_iter()
        .flat_map(|alias| [format!("{alias}_load"), alias.to_owned()])
        .map(|name| find_script(scripts, &name))
        .find_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some(parse_script(&text).map_err(|why| format!("{}: {why}", path.display())))
        })
        .unwrap_or_else(|| parse_script(""))
}

/// The tap hold of a game's own scripts: that of the first tap of `base`.
fn save_golden_hold(base: &Script) -> u32 {
    base.steps
        .iter()
        .find_map(|op| match op {
            Op::Tap(_, hold) => Some(*hold),
            _ => None,
        })
        .unwrap_or(DEFAULT_TAP_HOLD_MS)
}

/// What a checkpoint does once the load has settled, for its `action`: the keys and the waits after each.
/// The replay ([`save_golden_script`]) sleeps through the waits; the native plan ([`save_golden_plan`]) presses
/// the same keys in the same order but waits in the frames ([`action_plan`]).
fn save_action_ops(save: &SaveGolden, action: SaveAction, hold: u32) -> Step<Vec<Op>> {
    let tap = |key: &str, hold: u32| Op::Tap(key.to_owned(), hold);
    let mut ops = Vec::new();
    match action {
        SaveAction::Static => {}
        SaveAction::Talk(n) => {
            for _ in 0..n {
                ops.extend([tap("z", hold), Op::Wait(SAVE_GOLDEN_TALK_WAIT_MS)]);
            }
        }
        SaveAction::Step(n) => {
            let key = saved_facing_key(save)?;
            for _ in 0..n {
                ops.extend([
                    tap(key, SAVE_GOLDEN_STEP_HOLD_MS),
                    Op::Wait(SAVE_GOLDEN_STEP_WAIT_MS),
                ]);
            }
        }
        SaveAction::Menu => {
            ops.extend([tap("x", hold), Op::Wait(SAVE_GOLDEN_MENU_WAIT_MS)]);
        }
    }
    Ok(ops)
}

/// The script that loads a catalog checkpoint: title, Continue, Data 1, the settle wait, the keys its
/// suffix asks for ([`SaveAction`]), one checkpoint.
/// The timing keys (`native_ups`, grab times, key release latency), the first wait and the tap hold are
/// the game's own: those of its `<alias>_load.toml`, else of its `<alias>.toml`, else the defaults.
fn save_golden_script(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Script> {
    let base = save_golden_base(save, scripts)?;
    let boot = base.steps.iter().find_map(|op| match op {
        Op::Wait(ms) => Some(*ms),
        _ => None,
    });
    let hold = save_golden_hold(&base);
    let action = SaveAction::of(&save.name);
    let mut steps = vec![
        Op::Wait(boot.unwrap_or(SAVE_GOLDEN_BOOT_MS)),
        // The title's cursor starts on Continue: `System.sav` records a last save.
        Op::Tap("z".to_owned(), hold),
        Op::Wait(SAVE_GOLDEN_SLOTS_MS),
        // Data 1 is under the slot list's cursor.
        Op::Tap("z".to_owned(), hold),
        Op::Wait(SAVE_GOLDEN_SETTLE_MS),
    ];
    steps.extend(save_action_ops(save, action, hold)?);
    steps.push(Op::Checkpoint(CheckpointSpec {
        name: save.name.clone(),
        class: action.class(),
        masks: Vec::new(),
        settle_ms: None,
    }));
    Ok(Script {
        steps,
        seed_save: None,
        goldens_dir: None,
        captured_with: None,
        ..base
    })
}

/// One step of the plan the native capture plays against Game.exe (`--emit-plan`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum PlanStep {
    /// Waits until the scene is drawn and still: the title, the slot list. With `cycle` a scene that only pulses
    /// through states it has shown (the slot list's selection highlight, which pulses for as long as it is up)
    /// is at rest too; a title that cycled could be an opening cutscene's loop, so it is not asked for there.
    WaitSettle { timeout_ms: u32, cycle: bool },
    /// Waits for a map load: the fade out, the dark while it runs, the fade in, the rest.
    WaitTransition { timeout_ms: u32 },
    /// Holds a key down for `ticks` logic updates (the update counter's advance), then releases it: one tile of
    /// walking is 8 of them at the standard speed, whatever the host's frame rate. `fallback_ms` is the wall-clock
    /// hold of a build whose counter is not known.
    HoldTicks {
        key: String,
        ticks: u32,
        fallback_ms: u32,
    },
    Tap {
        key: String,
        hold_ms: u32,
        /// The tap is repeated until a frame changes.
        expect_change: bool,
    },
    Checkpoint {
        name: String,
        class: SceneClass,
        burst_ms: u32,
    },
}

impl PlanStep {
    fn json(&self) -> String {
        match self {
            Self::WaitSettle { timeout_ms, cycle } => {
                let cycle = if *cycle { ",\"cycle\":true" } else { "" };
                format!("{{\"op\":\"wait_settle\",\"timeout_ms\":{timeout_ms}{cycle}}}")
            }
            Self::WaitTransition { timeout_ms } => format!(
                "{{\"op\":\"wait_transition\",\"phase\":\"dip_and_rise\",\"timeout_ms\":{timeout_ms}}}"
            ),
            Self::HoldTicks {
                key,
                ticks,
                fallback_ms,
            } => format!(
                "{{\"op\":\"hold_ticks\",\"key\":\"{}\",\"ticks\":{ticks},\"hold_ms\":{fallback_ms}}}",
                json_escape(key)
            ),
            Self::Tap {
                key,
                hold_ms,
                expect_change,
            } => {
                let key = json_escape(key);
                let expect = if *expect_change {
                    ",\"expect_change\":true"
                } else {
                    ""
                };
                format!("{{\"op\":\"tap\",\"key\":\"{key}\",\"hold_ms\":{hold_ms}{expect}}}")
            }
            Self::Checkpoint {
                name,
                class,
                burst_ms,
            } => format!(
                "{{\"op\":\"checkpoint\",\"name\":\"{}\",\"class\":\"{}\",\"burst_ms\":{burst_ms}}}",
                json_escape(name),
                class.label()
            ),
        }
    }
}

/// What the native capture does after the load, for `action`: the keys of [`save_action_ops`], but each awaited in
/// the frames, not slept. A message window and a menu are at rest when the prompt arrow and the cursor pulse
/// through states they have shown (`cycle`), and so is a map with light auras (the UTF-8 3.x game's): a step is held for the
/// ticks of its tile and then awaited at rest the same way.
/// `facing` is asked for only by a step: the key that walks the way the hero of the save faces.
fn action_plan(
    action: SaveAction,
    hold: u32,
    facing: impl FnOnce() -> Step<&'static str>,
) -> Step<Vec<PlanStep>> {
    let tap = |key: &str| PlanStep::Tap {
        key: key.to_owned(),
        hold_ms: hold,
        expect_change: false,
    };
    let rest = |cycle| PlanStep::WaitSettle {
        timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
        cycle,
    };
    let mut steps = Vec::new();
    match action {
        SaveAction::Static => {}
        SaveAction::Talk(n) => {
            for _ in 0..n {
                steps.extend([tap("z"), rest(true)]);
            }
        }
        SaveAction::Step(n) => {
            let key = facing()?;
            for _ in 0..n {
                steps.extend([
                    PlanStep::HoldTicks {
                        key: key.to_owned(),
                        ticks: SAVE_GOLDEN_STEP_TICKS,
                        fallback_ms: SAVE_GOLDEN_STEP_HOLD_MS,
                    },
                    rest(true),
                ]);
            }
        }
        SaveAction::Menu => steps.extend([tap("x"), rest(true)]),
    }
    Ok(steps)
}

/// The plan the native capture plays for a catalog checkpoint. The load is awaited in the frames, not slept:
/// the title, the slot list and the map load each have their own wait; the keys, their hold and the action of the
/// checkpoint's name are those of [`save_golden_script`], the replay of the same checkpoint.
fn save_golden_plan(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Vec<PlanStep>> {
    let base = save_golden_base(save, scripts)?;
    let hold = save_golden_hold(&base);
    let action = SaveAction::of(&save.name);
    let tap = |key: &str, expect_change: bool, hold_ms: u32| PlanStep::Tap {
        key: key.to_owned(),
        hold_ms,
        expect_change,
    };
    let mut steps = vec![
        PlanStep::WaitSettle {
            timeout_ms: SAVE_GOLDEN_TITLE_SETTLE_TIMEOUT_MS,
            cycle: false,
        },
        // Neither load tap is a sure thing at the first press: each is repeated until a frame changes.
        tap("z", true, hold),
        PlanStep::WaitSettle {
            timeout_ms: SAVE_GOLDEN_SLOTS_SETTLE_TIMEOUT_MS,
            cycle: true,
        },
        tap("z", true, hold),
        PlanStep::WaitTransition {
            timeout_ms: SAVE_GOLDEN_TRANSITION_TIMEOUT_MS,
        },
    ];
    steps.extend(action_plan(action, hold, || saved_facing_key(save))?);
    steps.push(PlanStep::Checkpoint {
        name: save.name.clone(),
        class: action.class(),
        burst_ms: SAVE_GOLDEN_BURST_MS,
    });
    Ok(steps)
}

/// The plan of `save` as one line of JSON: `{"target", "checkpoint", "steps"}`, the file the native capture
/// reads (`--rust-plan`). `target` is the game's alias (`sample`, `v300_utf8`), else its folder.
fn save_golden_plan_json(save: &SaveGolden, scripts: &[PathBuf]) -> Step<String> {
    let steps: Vec<String> = save_golden_plan(save, scripts)?
        .iter()
        .map(PlanStep::json)
        .collect();
    Ok(format!(
        "{{\"target\":\"{}\",\"checkpoint\":\"{}\",\"steps\":[{}]}}",
        json_escape(game_alias(&save.folder).unwrap_or(&save.folder)),
        json_escape(&save.name),
        steps.join(",")
    ))
}

/// The saved game a script starts from (`seed_save`): the files Game.exe is given in its `Save/`.
#[derive(Debug, Clone)]
struct SeedSave {
    /// `<target>/<seed_save>/Save`, where the oracle reads the same files from.
    dir: PathBuf,
    /// Every `*.sav` of it, by file name.
    files: Vec<(String, Vec<u8>)>,
}

impl SeedSave {
    /// The seed of `script` under the target folder `root`; `None` for a script without the key.
    fn load(root: &Path, script: &Script) -> Step<Option<Self>> {
        let Some(folder) = &script.seed_save else {
            return Ok(None);
        };
        let dir = root.join(folder).join("Save");
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| format!("seed_save: {}: {error}", dir.display()))?;
        let mut files = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".sav") && entry.path().is_file() {
                let bytes = std::fs::read(entry.path())
                    .map_err(|error| format!("seed_save: {name}: {error}"))?;
                files.push((name, bytes));
            }
        }
        files.sort();
        let seed = Self { dir, files };
        // A game may keep its system data under another name or none; `System.sav` alone holds no save.
        if seed.files.is_empty()
            || (seed.bytes("System.sav").is_some()
                && !seed
                    .files
                    .iter()
                    .any(|(name, _)| name.starts_with("SaveData")))
        {
            return Err(format!(
                "seed_save: {} needs a *.sav file, and a SaveData*.sav beside System.sav",
                seed.dir.display()
            ));
        }
        Ok(Some(seed))
    }

    /// The seed of a catalog checkpoint: its `SaveData01.sav` (Data 1, the slot the load path chooses) and `System.sav`.
    fn from_checkpoint(save: &SaveGolden) -> Step<Self> {
        let files = ["SaveData01.sav", "System.sav"]
            .into_iter()
            .map(|name| {
                let path = save.dir.join(name);
                std::fs::read(&path)
                    .map(|bytes| (name.to_owned(), bytes))
                    .map_err(|error| format!("{}: {error}", path.display()))
            })
            .collect::<Step<Vec<_>>>()?;
        Ok(Self {
            dir: save.dir.clone(),
            files,
        })
    }

    /// The bytes of the seed's `file`.
    fn bytes(&self, file: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(name, _)| name == file)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

/// The replay's in-memory saves: empty, or holding the seed's files as `Save/<name>` before the first tick.
fn seeded_saves(seed: Option<&SeedSave>) -> MemorySaves {
    let saves = MemorySaves::new();
    for (name, bytes) in seed.map_or(&[][..], |seed| seed.files.as_slice()) {
        saves.write(&format!("Save/{name}"), bytes);
    }
    saves
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

struct Outcome {
    target: String,
    name: String,
    class: SceneClass,
    /// The checkpoint's score, or why it cannot be compared (no golden frame, sizes differ).
    result: Result<Score, String>,
    /// Misses inside the checkpoint's declared `mask` regions (`--masks`).
    masked: Option<usize>,
    mask: Option<PathBuf>,
    /// The engine's map and hero tile at the checkpoint, for diagnosing diffs.
    engine_at: String,
    /// The reference-games folder of the game whose save-state catalog the checkpoint belongs to (`None` for a script's
    /// checkpoint): checkpoint names repeat across games, so the results file says which one.
    save_folder: Option<String>,
    /// The fewest pixels the engine's frame differs by from any native run: how
    /// close it came to the native phase it might have been captured in.
    best_run: Option<usize>,
    /// Layout probe of the diff (only for checkpoints that do not pass).
    probe: Option<String>,
    /// Bounding boxes of the diff's pixel clusters, as text (`--masks`).
    cluster_lines: Vec<String>,
    /// The diff's pixel clusters as `(pixels, (x0, y0, x1, y1))`; the JSON lists the
    /// `JSON_CLUSTERS` largest of at least `JSON_CLUSTER_MIN_PX`.
    clusters: Vec<(usize, (u32, u32, u32, u32))>,
    /// The class mask written beside the diff (`NAME_gold_mask.png`).
    class_mask: Option<PathBuf>,
    /// The best pair of a checkpoint scored against a native burst.
    burst: Option<BurstReport>,
    /// The single-frame similarity: the engine frame at the plan tick against `NAME.png`.
    last_frame_similarity: Option<f64>,
    /// The engine frame and the native frame of the scored pair, as written to `renders/`.
    engine_frame: Option<PathBuf>,
    native_frame: Option<PathBuf>,
    /// The 32 x 32 tile of the scored pair with the largest share of judged pixels that still
    /// differ (measurement only).
    worst_tile: Option<WorstTile>,
}

impl Outcome {
    fn verdict(&self) -> &'static str {
        self.result
            .as_ref()
            .map_or("uncomparable", |score| score.verdict.label())
    }

    fn scored(&self, verdict: Verdict) -> bool {
        self.result
            .as_ref()
            .is_ok_and(|score| score.verdict == verdict)
    }
}

/// The most a checkpoint's similarity may drop from a `--against` file, in percentage points.
const MAX_DROP: f64 = 0.5;

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The results as JSON, one checkpoint per line (what [`baseline`] reads back).
fn results_json(outcomes: &[Outcome], tick_slack: u32, tape: Option<&TapeReport>) -> String {
    let rows: Vec<String> = outcomes
        .iter()
        .map(|o| {
            let (target, name) = (json_escape(&o.target), json_escape(&o.name));
            let name = match &o.save_folder {
                Some(folder) => format!("{name}\",\"save_folder\":\"{}", json_escape(folder)),
                None => name,
            };
            match &o.result {
                Ok(score) => format!(
                    "{{\"target\":\"{target}\",\"name\":\"{name}\",\"similarity\":{:.2},\"exact_similarity\":{:.2},\"judged_percent\":{:.1},\"verdict\":\"{}\"{}}}",
                    score.similarity,
                    score.exact_similarity,
                    score.judged_percent,
                    score.verdict.label(),
                    burst_json(o, tick_slack)
                ),
                Err(why) => format!(
                    "{{\"target\":\"{target}\",\"name\":\"{name}\",\"verdict\":\"uncomparable\",\"error\":\"{}\"}}",
                    json_escape(why)
                ),
            }
        })
        .collect();
    let tape = tape.map_or_else(String::new, |tape| {
        format!(
            "\"rng_tape\":{{\"tape_rolls\":{},\"consumed\":{},\"fallbacks\":{},\"path\":\"{}\"}},",
            tape.total,
            tape.consumed,
            tape.fallbacks,
            json_escape(&tape.path.display().to_string())
        )
    });
    format!(
        "{{\"metric\":1,{tape}\"checkpoints\":[\n{}\n]}}\n",
        rows.join(",\n")
    )
}

/// The fields a burst adds after the old ones (`,"key":value` each): the best pair's tick,
/// native frame and counts, the single-frame similarity and the paths of the files written.
fn burst_json(o: &Outcome, tick_slack: u32) -> String {
    let number = |value: Option<i64>| value.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let path = |path: &Option<PathBuf>| {
        path.as_ref().map_or_else(
            || "null".to_owned(),
            |p| format!("\"{}\"", json_escape(&p.display().to_string())),
        )
    };
    let mut fields = vec![format!("\"burst\":{}", o.burst.is_some())];
    if let Some(similarity) = o.last_frame_similarity {
        fields.push(format!("\"last_frame_similarity\":{similarity:.2}"));
    }
    if let Some(b) = &o.burst {
        fields.push(format!("\"best_tick\":{}", b.best_tick));
        fields.push(format!("\"tick_offset\":{}", b.tick_offset));
        fields.push(format!("\"expected_tick\":{}", number(b.expected_tick)));
        fields.push(format!("\"sync_residual\":{}", number(b.sync_residual)));
        fields.push(format!("\"native_present\":{}", b.present));
        fields.push(format!("\"native_counter\":{}", number(b.counter)));
        fields.push(format!("\"native_frames\":{}", b.native_frames));
        fields.push(format!("\"distinct_native_frames\":{}", b.distinct_native));
        fields.push(format!("\"engine_ticks\":{}", b.engine_ticks));
        fields.push(format!("\"distinct_engine_frames\":{}", b.distinct_engine));
        fields.push(format!("\"timing_suspect\":{}", b.timing_suspect));
        fields.push(format!(
            "\"scored_native_frames\":{}",
            b.scored_native_frames
        ));
        fields.push(format!("\"scored_distinct\":{}", b.scored_distinct));
        fields.push(format!("\"settled_ms\":{}", b.settled_ms));
        fields.push(format!("\"settled_kind\":\"{}\"", b.settled_kind.label()));
        fields.push(format!("\"unsettled\":{}", b.unsettled));
        let fixed =
            |value: Option<f64>| value.map_or_else(|| "null".to_owned(), |v| format!("{v:.2}"));
        fields.push(format!(
            "\"motion_agreement\":{}",
            fixed(b.motion_agreement)
        ));
        fields.push(format!(
            "\"motion_worst_similarity\":{}",
            fixed(b.motion_worst.map(|(similarity, _)| similarity))
        ));
        fields.push(format!(
            "\"motion_worst_age_ms\":{}",
            number(b.motion_worst.and_then(|(_, age)| i64::try_from(age).ok()))
        ));
        fields.push(format!("\"motion_skipped\":{}", b.motion_skipped));
        if let Some((native, engine)) = b.scale {
            fields.push(format!("\"native_scale\":{native:.4}"));
            fields.push(format!("\"engine_scale\":{engine:.4}"));
        }
    }
    match &o.worst_tile {
        Some(tile) => {
            fields.push(format!("\"worst_tile_share\":{:.2}", tile.share));
            fields.push(format!("\"worst_tile_x\":{}", tile.x));
            fields.push(format!("\"worst_tile_y\":{}", tile.y));
        }
        None => fields.push("\"worst_tile_share\":null".to_owned()),
    }
    if !o.engine_at.is_empty() {
        fields.push(format!("\"engine_at\":\"{}\"", json_escape(&o.engine_at)));
    }
    fields.push(format!("\"engine_frame\":{}", path(&o.engine_frame)));
    fields.push(format!("\"native_frame\":{}", path(&o.native_frame)));
    fields.push(format!("\"diff\":{}", path(&o.mask)));
    fields.push(format!("\"class_mask\":{}", path(&o.class_mask)));
    let mut largest: Vec<_> = o
        .clusters
        .iter()
        .filter(|&&(pixels, _)| pixels >= JSON_CLUSTER_MIN_PX)
        .collect();
    largest.sort_by_key(|&&(pixels, _)| std::cmp::Reverse(pixels));
    let clusters: Vec<String> = largest
        .iter()
        .take(JSON_CLUSTERS)
        .map(|(pixels, (x0, y0, x1, y1))| format!("[{pixels},{x0},{y0},{x1},{y1}]"))
        .collect();
    fields.push(format!("\"clusters\":[{}]", clusters.join(",")));
    fields.push(format!("\"tick_slack\":{tick_slack}"));
    format!(",{}", fields.join(","))
}

/// The string value of `"key":"..."` in one line of [`results_json`].
fn json_string(line: &str, key: &str) -> Option<String> {
    let rest = &line[line.find(&format!("\"{key}\":\""))? + key.len() + 4..];
    let mut value = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(value),
            '\\' => value.push(chars.next()?),
            c => value.push(c),
        }
    }
    None
}

/// The number value of `"key":N` in one line of [`results_json`].
fn json_number(line: &str, key: &str) -> Option<f64> {
    let rest = &line[line.find(&format!("\"{key}\":"))? + key.len() + 3..];
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

/// `(target, checkpoint, similarity)` of every scored checkpoint of a [`results_json`] file.
fn baseline(text: &str) -> Vec<(String, String, f64)> {
    text.lines()
        .filter_map(|line| {
            Some((
                json_string(line, "target")?,
                json_string(line, "name")?,
                json_number(line, "similarity")?,
            ))
        })
        .collect()
}

/// The checkpoints whose similarity dropped by more than [`MAX_DROP`] from `baseline`; a
/// checkpoint this run did not score is not compared.
fn regressions(baseline: &[(String, String, f64)], outcomes: &[Outcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter_map(|o| {
            let score = o.result.as_ref().ok()?;
            let (_, _, before) = baseline
                .iter()
                .find(|(target, name, _)| *target == o.target && *name == o.name)?;
            (before - score.similarity > MAX_DROP).then(|| {
                format!(
                    "[{}] {}: similarity {:.2} -> {:.2}",
                    o.target, o.name, before, score.similarity
                )
            })
        })
        .collect()
}

/// The most clusters a checkpoint's JSON row lists, and the fewest pixels a listed one has.
const JSON_CLUSTERS: usize = 8;
const JSON_CLUSTER_MIN_PX: usize = 20;

/// Side of the grid cells [`diff_clusters`] groups the differing pixels by.
const CLUSTER_CELL: u32 = 8;

/// The missed (red) pixels of `mask` grouped into clusters of touching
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
    let is_diff = |x: u32, y: u32| mask.get_pixel(x, y).0 == golden_support::MISS_COLOR;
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
/// Game.exe writes a `.sav` where the game's own command 220 runs (the v2 game's
/// `AutoSave.sav` at the end of the nursery intro event), so the file is the
/// state at that command, not at the oracle step several events later. When
/// the engine's 220 wrote `Save/<file>` into `saves`, that snapshot is what
/// the save is compared with; otherwise (no 220 yet, or a file that is not a
/// save) the live store is.
fn engine_variables(
    live: &VariableStore,
    saves: &MemorySaves,
    file: &str,
    seed: Option<&SeedSave>,
    encoding: WolfEncoding,
) -> (VariableStore, bool) {
    // The seed's own file in the saves is what the game started with, not something the engine wrote.
    saves
        .file(&format!("Save/{file}"))
        .filter(|bytes| seed.and_then(|seed| seed.bytes(file)) != Some(bytes.as_slice()))
        .and_then(|bytes| SaveData::from_bytes(&bytes, encoding))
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
    seed: Option<&SeedSave>,
) -> OracleResult {
    let (engine, snapshot) = engine_variables(
        &host.events.world.variables,
        saves,
        file,
        seed,
        host.events.world.text_encoding,
    );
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
    for (n, &value) in numbers {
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
    for (n, value) in strings {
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

/// Diagnostics for a frame that differs from the native one, read from the environment so no option
/// reaches the scored runs: `GOLDEN_HIDE_PICTURES=ID,ID` drops those pictures and `GOLDEN_HIDE_EVENTS=ID,ID`
/// makes those map events transparent before the checkpoint is drawn; `GOLDEN_PROBE_PX=X,Y` lists, for that
/// pixel of the frame, the camera, the tile and its layers, the map events standing on it and the pictures.
fn diagnostic_hides_and_probe(host: &mut EngineHost, name: &str) {
    let ids = |var: &str| -> Vec<i64> {
        std::env::var(var)
            .ok()
            .map(|text| {
                text.split(',')
                    .filter_map(|id| id.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let hidden_pictures = ids("GOLDEN_HIDE_PICTURES");
    if !hidden_pictures.is_empty() {
        let kept: Vec<_> = host
            .events
            .world
            .pictures
            .restorable()
            .into_iter()
            .filter(|picture| !hidden_pictures.contains(&i64::from(picture.id)))
            .collect();
        host.events.world.pictures.replace(kept);
    }
    let hidden_events = ids("GOLDEN_HIDE_EVENTS");
    for actor in &mut host.events.actors {
        if actor
            .event_id
            .is_some_and(|id| hidden_events.contains(&i64::from(id)))
        {
            actor.opacity = 0;
        }
    }
    // `GOLDEN_PROBE_EVENT=ID,ID` prints those map events' pages: trigger, conditions, graphic and commands.
    for id in ids("GOLDEN_PROBE_EVENT") {
        let Some(event) = host
            .map
            .events
            .iter()
            .find(|event| i64::from(event.id) == id)
        else {
            continue;
        };
        println!(
            "  probe at {name}: map {} event {} at tile ({}, {}), {} page(s)",
            host.events.map_id,
            event.id,
            event.x,
            event.y,
            event.pages.len()
        );
        println!(
            "    self variables {:?}",
            host.events
                .world
                .variables
                .self_vars
                .get(&(host.events.map_id, event.id))
        );
        for (index, page) in event.pages.iter().enumerate() {
            println!(
                "    page {index}: trigger {} conditions ops {:?} vars {:?} values {:?} graphic {:?}",
                page.trigger_type,
                page.condition_operators,
                page.condition_variables,
                page.condition_values,
                page.graphic_name.as_str()
            );
            for command in &page.commands {
                println!(
                    "      {}{} {:?} {:?}",
                    "  ".repeat(usize::from(command.branch_depth)),
                    command.command_type,
                    command.int_args,
                    command
                        .str_args
                        .iter()
                        .map(|text| text.as_str())
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    let Some(pixel) = std::env::var("GOLDEN_PROBE_PX").ok().and_then(|text| {
        let (x, y) = text.split_once(',')?;
        Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))
    }) else {
        return;
    };
    let tile = i32::try_from(host.tile_size).unwrap_or(32);
    #[allow(clippy::cast_possible_truncation)]
    let (cam_x, cam_y) = (host.camera.x as i32, host.camera.y as i32);
    // The frame may be drawn larger than the game's resolution (the UI scale).
    let scale = i32::try_from(host.presentation().width / host.camera.viewport_width.max(1))
        .unwrap_or(1)
        .max(1);
    let (world_x, world_y) = (pixel.0 / scale + cam_x, pixel.1 / scale + cam_y);
    let (tx, ty) = (world_x.div_euclid(tile), world_y.div_euclid(tile));
    println!(
        "  probe at {name}: pixel {pixel:?} at scale {scale}, camera ({cam_x}, {cam_y}), tile size {tile}, world pixel ({world_x}, {world_y}) = tile ({tx}, {ty})"
    );
    let map = &host.map;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (tx + dx, ty + dy);
            let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
                continue;
            };
            if ux >= map.width || uy >= map.height {
                continue;
            }
            let layers: Vec<String> = (0..map.layer_count)
                .map(|layer| {
                    let index = (layer * map.height + uy) * map.width + ux;
                    map.tiles
                        .get(index as usize)
                        .map_or("-".to_owned(), |id| id.to_string())
                })
                .collect();
            println!("    tile ({x}, {y}) layers {layers:?}");
        }
    }
    for actor in &host.events.actors {
        let position = actor.position();
        let graphic = actor
            .event_id
            .and_then(|id| host.map.events.iter().find(|event| event.id == id))
            .zip(actor.page)
            .and_then(|(event, page)| event.pages.get(page))
            .map(|page| (page.graphic_name.as_str().to_owned(), page.graphic_tile_id));
        println!(
            "    event {:?} half {:?} page {:?} sprite {:?} graphic {:?} opacity {}",
            actor.event_id, position, actor.page, actor.sprite, graphic, actor.opacity
        );
    }
    for (id, picture) in host.events.world.pictures.iter() {
        println!(
            "    picture {id}: {:?} z {}",
            picture.source.file(),
            picture.z_order
        );
    }
}

/// `GOLDEN_WATCH_PICTURE=ID`: prints the tick at which that picture appears or goes, and the event
/// that was running.
fn watch_picture(host: &EngineHost, tick: u64) {
    thread_local! {
        static SEEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }
    watch_actor(host, tick);
    let Some(id) = std::env::var("GOLDEN_WATCH_PICTURE")
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
    else {
        return;
    };
    let shown = host.events.world.pictures.get(id).is_some();
    if SEEN.with(|seen| seen.replace(Some(shown))) != Some(shown) {
        println!(
            "  watch picture {id} at script tick {tick}: {} (map {}, scope {:?}, call stack {:?}, busy {})",
            if shown { "shown" } else { "gone" },
            host.events.map_id,
            host.events.interpreter.scope(),
            host.events.interpreter.call_stack(),
            host.events.is_busy()
        );
    }
}

/// `GOLDEN_WATCH_EVENT=ID`: prints the ticks at which that map event's shown page or opacity changes,
/// and the tick the map changes.
fn watch_actor(host: &EngineHost, tick: u64) {
    thread_local! {
        static SEEN: std::cell::RefCell<Option<(u32, Option<usize>, u8)>> = const { std::cell::RefCell::new(None) };
    }
    let Some(id) = std::env::var("GOLDEN_WATCH_EVENT")
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
    else {
        return;
    };
    let state = host
        .events
        .actors
        .iter()
        .find(|actor| actor.event_id == Some(id))
        .map(|actor| (host.events.map_id, actor.page, actor.opacity));
    let Some(state) = state else { return };
    if SEEN.with(|seen| seen.replace(Some(state))) != Some(state) {
        println!(
            "  watch event {id} at script tick {tick}: map {} page {:?} opacity {} (scope {:?}, busy {})",
            state.0,
            state.1,
            state.2,
            host.events.interpreter.scope(),
            host.events.is_busy()
        );
    }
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
                    print_route(route, i32::from(page.move_speed()));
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
    /// The checkpoint's best pair against its native burst, in step with `checkpoints`
    /// (`None`: no burst, the single-frame rule).
    bursts: Vec<Option<Step<BurstMatch>>>,
    /// The characters on screen at each checkpoint, in step with `checkpoints`.
    characters: Vec<Vec<Character>>,
    /// Both rasterizers' frames at each checkpoint, by name; empty without `--compare-gpu`.
    parity: Vec<(String, Parity)>,
    ticks: u64,
    /// `(consumed, total, fallbacks)` of the rng tape, at the end of the main replay.
    tape: Option<(usize, usize, usize)>,
    /// Where the rng tape's order and the main replay's rolls came apart.
    alignment: Option<TapeAlignment>,
    clock: Option<ClockTapeStats>,
    /// The `--state-json` snapshots, one per checkpoint reached.
    states: Vec<StateCheckpoint>,
    /// The main replay's audio calls, when `--audio-json` asked for them.
    audio: Option<TimelineAudio>,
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
            .with_rest_pattern(hero.pattern)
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

fn boot(data_dir: &Path, locale: wolf_core::HostLocale) -> Result<EngineHost, String> {
    let audio = RecordingAudio::new();
    let files = open_dir_files(data_dir);
    let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
    game_data::require_complete(&loaded, data_dir)?;
    let mut host = EngineHost::new(loaded);
    host.set_audio(Box::new(audio));
    // The host the goldens were captured on: English unless their host stamp says otherwise.
    host.set_host_locale(locale);
    load_game_fonts(&mut host, Some(data_dir));
    host.use_high_res_ui();
    // Game.exe names the pad buttons in this machine's system language.
    host.set_system_language(wolf_host::system_language::system_default_language());
    // Game.exe walks in the unit of Game.dat's settings byte 8; the
    // whole-tile default would put a half-tile start on the wrong rows.
    host.use_game_step_unit();
    // Game.exe shows its input box and waits on it; without this the host
    // answers a keyboard input at once and never draws the box.
    host.interactive_text_input = true;
    Ok(host)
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

// ---------------------------------------------------------------------------
// Burst windows
// ---------------------------------------------------------------------------

/// The numbers of a checkpoint scored against a native burst.
#[derive(Debug, Clone, PartialEq)]
struct BurstReport {
    /// The tick of the engine frame in the best pair, and its distance from the plan tick.
    best_tick: u64,
    tick_offset: i64,
    /// Where the burst's scene counters put the matched frame (`T_c - (c_last - c)`) and how far
    /// the best tick is from it; `None` where the build has no counter.
    expected_tick: Option<i64>,
    sync_residual: Option<i64>,
    /// The matched native frame.
    present: u64,
    counter: Option<i64>,
    native_frames: usize,
    distinct_native: usize,
    /// The native frames that decide the verdict and the distinct ones among them: always the one
    /// golden frame (kept in the results file for the readers of the earlier stages).
    scored_native_frames: usize,
    scored_distinct: usize,
    /// Ticks of the window the replay reached, and the distinct frames among them.
    engine_ticks: usize,
    distinct_engine: usize,
    /// The window the engine side was taken over.
    window: (u64, u64),
    /// `|tick_offset| > slack / 2`: the match is too far from the plan tick to trust the timing.
    timing_suspect: bool,
    /// How long before the request the newest native frame that differs from the final one was
    /// presented (`golden_support::settled_ms`): how long the scene had been unchanged.
    settled_ms: u64,
    /// Why the scene counts as settled: unchanged for `settle_ms`, a recurring final frame, or not.
    settled_kind: SettledKind,
    /// A static or text checkpoint whose settled kind is `no`.
    unsettled: bool,
    /// With the best tick fixed, the share of the last second's native frames the engine matches at
    /// the aligned tick, the lowest similarity with that frame's age in ms, and the frames skipped
    /// because their tick was not rendered (a diagnostic, never the verdict).
    motion_agreement: Option<f64>,
    motion_worst: Option<(f64, u64)>,
    motion_skipped: usize,
    /// The factors the native and the engine frames were resampled by to be compared at one size;
    /// `None` when both already had it.
    scale: Option<(f64, f64)>,
}

/// A checkpoint's best pair, with the frames and the diff to write.
struct BurstMatch {
    report: BurstReport,
    score: Score,
    mask: image::RgbaImage,
    engine: image::RgbaImage,
    native: image::RgbaImage,
}

/// The engine frames of the window `[lo, hi]` around a burst checkpoint, collected while the
/// replay runs and scored when the window closes.
struct Window {
    index: usize,
    name: String,
    t_c: u64,
    /// The first tick rendered: the motion span before the search window.
    lo: u64,
    /// The first tick the best tick is searched at, `T_c - S`.
    search_lo: u64,
    hi: u64,
    slack: u32,
    class: SceneClass,
    /// The time the scene must have been unchanged for the checkpoint not to be `unsettled`.
    settle_ms: u32,
    /// The checkpoint's input is held: the main pass renders `lo..=t_c`, the shadow pass the
    /// ticks after (`input_holds`).
    held: bool,
    info: BurstInfo,
    /// Every rendered tick of `lo..=hi`: the motion check reads them.
    frames: DistinctFrames,
    /// The ticks of `search_lo..=hi`: the only ones the verdict is searched in.
    searched: DistinctFrames,
}

/// Collects the windows of every checkpoint that has a burst.
struct Collector {
    windows: Vec<Window>,
    /// The scored pair of every checkpoint, by its place in the script.
    results: Vec<Option<Step<BurstMatch>>>,
    goldens: PathBuf,
    native_root: PathBuf,
    /// The game scales its frame bilinearly (the picture draw mode setting); otherwise it picks the
    /// nearest source pixel, and a frame of another size is resampled the same way to be compared.
    bilinear: bool,
}

impl Collector {
    /// The windows of the checkpoints of `script` whose native side under `native_root` has a burst.
    #[cfg(test)]
    fn plan(script: &Script, goldens: &Path, native_root: &Path, slack: u32) -> Self {
        Self::plan_held(script, goldens, native_root, slack, &BTreeSet::new())
    }

    /// `Self::plan` with the checkpoints named in `held` taking their frames after the plan tick
    /// from the shadow pass.
    fn plan_held(
        script: &Script,
        goldens: &Path,
        native_root: &Path,
        slack: u32,
        held: &BTreeSet<String>,
    ) -> Self {
        let ticks = checkpoint_ticks(script);
        let specs = script.steps.iter().filter_map(|op| match op {
            Op::Checkpoint(spec) => Some(spec),
            _ => None,
        });
        let mut collector = Self {
            windows: Vec::new(),
            results: (0..ticks.len()).map(|_| None).collect(),
            goldens: goldens.to_owned(),
            native_root: native_root.to_owned(),
            bilinear: false,
        };
        for (index, (spec, &t_c)) in specs.zip(&ticks).enumerate() {
            match read_burst_info(native_root, &spec.name) {
                None => {}
                Some(Err(why)) => collector.results[index] = Some(Err(why)),
                Some(Ok(info)) => {
                    // The native side is one frame; the engine side absorbs the timing around the plan
                    // tick. The ticks of the motion span before the search window are rendered too.
                    let span =
                        (u64::from(MOTION_MS) * u64::from(script.ups_milli)).div_ceil(1_000_000);
                    collector.windows.push(Window {
                        index,
                        name: spec.name.clone(),
                        t_c,
                        lo: t_c.saturating_sub(span + u64::from(slack)),
                        search_lo: t_c.saturating_sub(u64::from(slack)),
                        hi: t_c + u64::from(slack),
                        slack,
                        class: spec.class,
                        settle_ms: script.settle_ms_of(spec),
                        held: held.contains(&spec.name),
                        info,
                        frames: DistinctFrames::default(),
                        searched: DistinctFrames::default(),
                    });
                }
            }
        }
        collector
    }

    /// No windows: the replay of a sweep, which stops at its checkpoint.
    fn none() -> Self {
        Self {
            windows: Vec::new(),
            results: Vec::new(),
            goldens: PathBuf::new(),
            native_root: PathBuf::new(),
            bilinear: false,
        }
    }

    /// Whether some open window takes the frame of `tick`.
    fn wants(&self, tick: u64) -> bool {
        self.windows.iter().any(|w| (w.lo..=w.hi).contains(&tick))
    }

    /// Adds the engine frame of `tick` to the windows it falls in; scores and frees a window at its last tick.
    fn record(&mut self, tick: u64, frame: &std::sync::Arc<image::RgbaImage>) {
        let hash = frame_hash(frame);
        for window in &mut self.windows {
            if (window.lo..=window.hi).contains(&tick) && !(window.held && tick > window.t_c) {
                window
                    .frames
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                if tick >= window.search_lo {
                    window
                        .searched
                        .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                }
            }
        }
        let (closing, open): (Vec<_>, Vec<_>) = std::mem::take(&mut self.windows)
            .into_iter()
            .partition(|w| w.hi == tick && !w.held);
        self.windows = open;
        for window in closing {
            self.close(window);
        }
    }

    /// The shadow pass wants the engine frame of `tick`: the ticks after the plan tick of a held window.
    fn wants_after(&self, tick: u64) -> bool {
        self.windows
            .iter()
            .any(|w| w.held && (w.t_c + 1..=w.hi).contains(&tick))
    }

    /// The last tick the shadow pass has to run to.
    fn last_held_tick(&self) -> Option<u64> {
        self.windows.iter().filter(|w| w.held).map(|w| w.hi).max()
    }

    /// Adds the shadow pass's engine frame of `tick` to the held windows it falls after the plan tick of.
    fn record_after(&mut self, tick: u64, frame: &std::sync::Arc<image::RgbaImage>) {
        let hash = frame_hash(frame);
        for window in &mut self.windows {
            if window.held && (window.t_c + 1..=window.hi).contains(&tick) {
                window
                    .frames
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                window
                    .searched
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
            }
        }
    }

    /// The replay ended: scores the windows it did not reach the end of.
    fn finish(&mut self) {
        for window in std::mem::take(&mut self.windows) {
            self.close(window);
        }
    }

    fn close(&mut self, window: Window) {
        let index = window.index;
        self.results[index] = Some(self.score_window(window));
    }

    fn score_window(&self, mut window: Window) -> Step<BurstMatch> {
        let name = &window.name.clone();
        if window.searched.is_empty() {
            return Err(format!(
                "{name}: the replay never reached the burst's window"
            ));
        }
        let mut frames = load_burst_frames(&self.native_root, name, &window.info)?;
        let size = frames[0].dimensions();
        // The volatile pixels are measured on the repeat captures against the checkpoint's golden.
        let reference_path = self.goldens.join(format!("{name}.png"));
        let mut reference = if reference_path.is_file() {
            image::open(&reference_path)
                .map_err(|error| format!("{}: {error}", reference_path.display()))?
                .to_rgba8()
        } else {
            frames[frames.len() - 1].clone()
        };
        if reference.dimensions() != size {
            return Err(format!(
                "{name}: the burst's frames are {}x{}, the golden {}x{}",
                size.0,
                size.1,
                reference.width(),
                reference.height()
            ));
        }
        // The native reference is one frame, the golden `NAME.png` (the burst's last frame); the rest
        // of the burst is hashed for the counts and feeds the settledness and the motion.
        let final_path = self.native_root.join(format!("{name}.png"));
        let mut native_frame = if final_path.is_file() {
            image::open(&final_path)
                .map_err(|error| format!("{}: {error}", final_path.display()))?
                .to_rgba8()
        } else {
            frames[frames.len() - 1].clone()
        };
        if native_frame.dimensions() != size {
            return Err(format!(
                "{name}: the burst's frames are {}x{}, the golden {}x{}",
                size.0,
                size.1,
                native_frame.width(),
                native_frame.height()
            ));
        }
        let engine_size = window.searched.images[0].dimensions();
        let common = golden_support::common_size(size, engine_size).ok_or_else(|| {
            format!(
                "{name}: the engine frame and the burst differ in size and aspect ratio ({}x{} and {}x{})",
                engine_size.0, engine_size.1, size.0, size.1
            )
        })?;
        let mut runs = native_runs(&self.goldens, name);
        let scale = (size != engine_size).then(|| {
            (
                f64::from(common.0) / f64::from(size.0),
                f64::from(common.0) / f64::from(engine_size.0),
            )
        });
        if common != size {
            for image in frames.iter_mut().chain(runs.iter_mut()) {
                // A run of another size than the golden was never judged; keep it that way.
                if image.dimensions() == size {
                    *image = golden_support::resample(image, common, self.bilinear);
                }
            }
            reference = golden_support::resample(&reference, common, self.bilinear);
            native_frame = golden_support::resample(&native_frame, common, self.bilinear);
        }
        if common != engine_size {
            for set in [&mut window.searched, &mut window.frames] {
                for image in &mut set.images {
                    *image = Arc::new(golden_support::resample(image, common, self.bilinear));
                }
            }
        }
        let volatile = volatile_mask(&reference, &runs);
        let judge = Judge::new(common.0, common.1, volatile.clone())?;
        let last_index = window.info.frames.len() - 1;
        let mut burst = DistinctFrames::default();
        for (index, frame) in frames.iter().enumerate() {
            burst.push(std::sync::Arc::new(frame.clone()), index as u64);
        }
        let mut native = DistinctFrames::default();
        native.push(std::sync::Arc::new(native_frame.clone()), last_index as u64);
        if std::env::var_os("TRACE_WINDOW_SCORES").is_some() {
            for (index, ticks) in window.searched.labels.iter().enumerate() {
                if let Ok((score, _)) =
                    score_with(&window.searched.images[index], &native_frame, &volatile)
                {
                    let ink = message_band_ink(&window.searched.images[index]);
                    println!(
                        "  window score {} {name}: ink {ink} ticks {}..{} similarity {:.2} exact {:.2} misses {}",
                        self.native_root.display(),
                        ticks.first().copied().unwrap_or(0),
                        ticks.last().copied().unwrap_or(0),
                        score.similarity,
                        score.exact_similarity,
                        score.misses
                    );
                }
            }
        }
        let best = best_pair(&judge, &window.searched, &native, window.t_c, true)
            .ok_or_else(|| format!("{name}: no pair to score"))?;
        let engine = (*window.searched.images[best.engine]).clone();
        let (score, mask) = score_with(&engine, &native_frame, &volatile)?;
        if score.misses != best.misses {
            return Err(format!(
                "{name}: the pruned search counted {} misses, the full score {}",
                best.misses, score.misses
            ));
        }
        let matched = &window.info.frames[last_index];
        let t_c = i64::try_from(window.t_c).unwrap_or(i64::MAX);
        let best_tick = i64::try_from(best.tick).unwrap_or(i64::MAX);
        // The golden is the frame of the checkpoint's request: where the counters put it is the plan tick.
        let expected_tick = matched.counter.map(|_| t_c);
        let tick_offset = best_tick - t_c;
        // A checkpoint with `settle_ms = 0` is exempt from the flag, not from the measurement: its kind
        // is judged at the default, so scrolling credits are reported as `no`, not as `still`.
        let measured_at = match window.settle_ms {
            0 => DEFAULT_SETTLE_MS,
            ms => ms,
        };
        let (settled_kind, settled_ms) =
            settledness(&judge, &window.info, &frames, &native_frame, measured_at);
        let motion =
            golden_support::motion(&judge, &window.info, &frames, &window.frames, best.tick);
        Ok(BurstMatch {
            report: BurstReport {
                best_tick: best.tick,
                tick_offset,
                expected_tick,
                sync_residual: expected_tick.map(|expected| best_tick - expected),
                present: matched.present,
                counter: matched.counter,
                native_frames: window.info.frames.len(),
                distinct_native: burst.len(),
                scored_native_frames: 1,
                scored_distinct: 1,
                engine_ticks: window.searched.pushed(),
                distinct_engine: window.searched.len(),
                window: (window.search_lo, window.hi),
                timing_suspect: tick_offset.unsigned_abs() * 2 > u64::from(window.slack),
                settled_ms,
                settled_kind,
                unsettled: matches!(window.class, SceneClass::Static | SceneClass::Text)
                    && settled_kind == SettledKind::No
                    && window.settle_ms != 0,
                motion_agreement: motion.agreement,
                motion_worst: motion.worst,
                motion_skipped: motion.skipped,
                scale,
            },
            score,
            mask,
            engine,
            native: native_frame,
        })
    }
}

/// The second pass of the checkpoints whose input is held ([`input_holds`]): the script again,
/// with each such checkpoint's taps `tick_slack` ticks late (the wait after them gives the ticks
/// back, so the later checkpoints stay on their plan ticks), feeding the frames after the plan
/// ticks to the held windows. The main pass renders no frame there: its taps run at the plan
/// tick, which the native burst never saw.
fn shadow_pass(
    data_dir: &Path,
    script: &Script,
    seed: Option<&SeedSave>,
    options: &Options,
    (holds, gives): (&BTreeSet<usize>, &std::collections::BTreeMap<usize, u32>),
    collector: &mut Collector,
) {
    let Some(last) = collector.last_held_tick() else {
        return;
    };
    // The replay that fed `collector` has refused a game that does not load.
    let Ok((mut host, _)) = start_host(data_dir, seeded_saves(seed), options, None) else {
        return;
    };
    let mut keys = Keys::new(script.release_latency_ticks);
    let mut clock = WaitClock::new(script.ups_milli);
    let mut ticks = 0u64;
    let held = options
        .tape
        .as_ref()
        .map_or(0, |tape| tape.held_ticks(script.ups_milli));
    let mut run = |host: &mut EngineHost, keys: &mut Keys, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            if *ticks >= held {
                host.events.world.random().set_tape_held(false);
            }
            step_with_keys(host, keys);
            *ticks += 1;
            if collector.wants_after(*ticks) {
                host.render();
                let frame = std::sync::Arc::new(frame_image(host.presentation()));
                collector.record_after(*ticks, &frame);
            }
        }
    };
    for (index, op) in script.steps.iter().enumerate() {
        if ticks >= last {
            break;
        }
        match op {
            Op::Wait(ms) => {
                let count = clock.wait(*ms);
                run(
                    &mut host,
                    &mut keys,
                    count.saturating_sub(gives.get(&index).copied().unwrap_or(0)),
                    &mut ticks,
                );
            }
            Op::KeyDown(key) => {
                let _ = press(&mut host, &mut keys, key);
            }
            Op::KeyUp(key) => {
                let _ = keys.up(key);
            }
            Op::MouseMove(x, y) => keys.move_to(*x, *y),
            Op::MouseButton(button, held) => keys.button(*button, *held),
            Op::Tap(key, hold) => {
                let _ = press(&mut host, &mut keys, key);
                run(&mut host, &mut keys, clock.wait(*hold), &mut ticks);
                let _ = keys.tap_up(key);
            }
            Op::Checkpoint(_) => {
                run(
                    &mut host,
                    &mut keys,
                    clock.wait(script.checkpoint_ms()),
                    &mut ticks,
                );
                if holds.contains(&index) {
                    run(&mut host, &mut keys, options.tick_slack, &mut ticks);
                }
            }
            Op::Oracle(_) => {}
        }
    }
}

/// The host a replay starts its script with: booted, with the saves and the rng tape in place,
/// and run past the first picture to the script's clock ([`lead_ticks`]). The main and the shadow replay both start
/// here, so they draw the same numbers. Only the main replay passes `audio`. Also returns the ticks to the first picture.
fn start_host(
    data_dir: &Path,
    saves: MemorySaves,
    options: &Options,
    audio: Option<&TimelineAudio>,
) -> Step<(EngineHost, u32)> {
    let mut host = boot(data_dir, options.host.get())?;
    // Before the first tick, so that the title's sounds are on the list.
    if let Some(audio) = audio {
        host.set_audio(Box::new(audio.clone()));
    }
    if let Some(mode) = options.picture_text {
        host.fonts.borrow().set_picture_text(mode);
    }
    // The folder an event lists has to show the seed's files too, as the game folder of a
    // player does; commands 220..222 use `saves`, which the replay reads back.
    let folder = Rc::new(MemoryGameFolder::new(host.files.clone()));
    for file in saves.list("Save") {
        if let Some(bytes) = saves.file(&file.name) {
            folder.write(&file.name, &bytes);
        }
    }
    host.set_game_folder(folder);
    host.set_save_files(Rc::new(saves));
    // Before the first tick: boot and title draws are on the tape too.
    if let Some(tape) = &options.tape {
        host.events.world.set_random_tape(tape.random());
        host.events
            .world
            .random()
            .set_tape_held(tape.held_ms.is_some());
    }
    if let Some(clock) = &options.clock {
        host.events.world.set_clock_tape(clock.clone());
    }
    let sync = sync_first_frame(&mut host);
    for _ in 0..lead_ticks(options, sync) {
        host.step();
    }
    Ok((host, sync))
}

/// Whether the game at `data_dir` draws its pictures (and so scales its frame) bilinearly: the
/// picture draw mode of its Game.dat settings. A game without a readable one is point sampled.
fn picture_draw_is_bilinear(data_dir: &Path) -> bool {
    let files = open_dir_files(data_dir);
    ["BasicData/Game.dat", "Game.dat"]
        .iter()
        .find_map(|path| files.read(path))
        .and_then(|bytes| wolf_parsers::WolfGameDat::from_bytes(&bytes).ok())
        .is_some_and(|game| wolf_core::SystemInfo::from_game_dat(&game).picture_bilinear)
}

fn replay(
    data_dir: &Path,
    goldens: &Path,
    native_root: &Path,
    script: &Script,
    seed: Option<&SeedSave>,
    options: &Options,
) -> Step<Replay> {
    // The game's own saves (command 220) stay in memory: the oracle compares
    // against what the engine wrote, and no file reaches the disk. A script
    // that starts from a saved game finds its files there before the first tick.
    let saves = seeded_saves(seed);
    let audio = options.audio_json.is_some().then(TimelineAudio::default);
    let (mut host, sync) = start_host(data_dir, saves.clone(), options, audio.as_ref())?;
    let mut oracles = Vec::new();
    let mut oracle_steps = 0;
    let mut keys = Keys::new(script.release_latency_ticks);
    let mut checkpoints = Vec::new();
    let mut characters = Vec::new();
    let mut states = Vec::new();
    let mut gpu = options.compare_gpu.then(GpuParity::new).transpose()?;
    if let Some(gpu) = &gpu {
        println!("[sw_vs_gpu] adapter: {}", gpu.adapter());
    }
    let mut parity = Vec::new();
    let list_pictures = options.pictures;
    let trace_map = options.trace_map;
    let trace_every = options.trace_every;
    let trace_message = options.trace_message;
    let trace_font = options.trace_font;
    if trace_font {
        print_font_state(&host, "boot (before the script's first tick)");
    }
    let mut ticks = 0u64;
    let mut clock = WaitClock::new(script.ups_milli);
    let sweeping = options.tick_sweep.is_some() || options.idle_sweep.is_some();
    // The checkpoints whose frames after the plan tick come from the shadow pass.
    let (holds, gives) = input_holds(
        script,
        |name| read_burst_info(native_root, name).is_some(),
        options.tick_slack,
    );
    let held_names: BTreeSet<String> = if sweeping {
        BTreeSet::new()
    } else {
        script
            .steps
            .iter()
            .enumerate()
            .filter_map(|(index, op)| match op {
                Op::Checkpoint(spec) if holds.contains(&index) => Some(spec.name.clone()),
                _ => None,
            })
            .collect()
    };
    let collector = std::cell::RefCell::new(if sweeping {
        Collector::none()
    } else {
        let mut collector = Collector::plan_held(
            script,
            goldens,
            native_root,
            options.tick_slack,
            &held_names,
        );
        collector.bilinear = picture_draw_is_bilinear(data_dir);
        collector
    });
    // The frame of a tick some burst window covers, drawn after the tick's step.
    let collect = |host: &mut EngineHost, tick: u64| {
        if collector.borrow().wants(tick) {
            host.render();
            let frame = std::sync::Arc::new(frame_image(host.presentation()));
            collector.borrow_mut().record(tick, &frame);
        }
    };
    collect(&mut host, 0);
    // The map the replay is on and the script tick it was entered at.
    let map_watch = std::cell::Cell::new((host.events.map_id, 0u64));
    let held = options
        .tape
        .as_ref()
        .map_or(0, |tape| tape.held_ticks(script.ups_milli));
    let run = |host: &mut EngineHost, keys: &mut Keys, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            let before = host.player.position();
            if let Some(audio) = &audio {
                audio.tick.set(ticks.saturating_add(1));
            }
            if *ticks >= held {
                host.events.world.random().set_tape_held(false);
            }
            step_with_keys(host, keys);
            *ticks += 1;
            watch_picture(host, *ticks);
            collect(host, *ticks);
            if let Some((first, last, every)) = trace_message
                && (first..=last).contains(ticks)
                && (*ticks - first).is_multiple_of(every)
            {
                trace_message_state(host, *ticks);
            }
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
                run(&mut host, &mut keys, count, &mut ticks);
            }
            Op::KeyDown(key) => press(&mut host, &mut keys, key)?,
            Op::KeyUp(key) => keys.up(key)?,
            Op::MouseMove(x, y) => keys.move_to(*x, *y),
            Op::MouseButton(button, held) => keys.button(*button, *held),
            Op::Tap(key, hold) => {
                press(&mut host, &mut keys, key)?;
                run(&mut host, &mut keys, clock.wait(*hold), &mut ticks);
                keys.tap_up(key)?;
            }
            Op::Oracle(file) => {
                oracle_steps += 1;
                // The promoted run's save first, then every captured run's own.
                let mut sources = vec![("golden".to_owned(), goldens.join("Save").join(file))];
                if let Some(seed) = seed.filter(|seed| seed.bytes(file).is_some()) {
                    sources.insert(0, ("seed".to_owned(), seed.dir.join(file)));
                }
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
                        oracles.push(run_oracle(&host, &saves, &path, &source, file, ticks, seed));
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
                                lead_ticks(options, sync),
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
                        &keys.input,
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
                        bursts: Vec::new(),
                        characters,
                        parity,
                        ticks,
                        tape: host.events.world.random().tape_stats(),
                        clock: host.events.world.variables.clock_tape().stats(),
                        alignment: host.events.world.random().tape_alignment(),
                        states,
                        audio: audio.clone(),
                    });
                }
                diagnostic_hides_and_probe(&mut host, name);
                host.render();
                let at = format!(
                    "tick {ticks:>4}, map {} ({}, {}) {:?}, step {} ticks; busy {}, tone {:?}, frozen {}",
                    host.events.map_id,
                    host.player.tile_x,
                    host.player.tile_y,
                    host.player.facing,
                    host.player.step_duration,
                    host.events.is_busy(),
                    host.events.world.screen_tone.offsets(),
                    host.events.world.screen_transition.frozen
                );
                if trace_font {
                    print_font_state(&host, name);
                }
                if list_pictures {
                    print_pictures(&host, name);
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
                        keys.input.down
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
                if options.state_json.is_some() {
                    states.push(capture_state(&host, &spec.name, ticks));
                }
                checkpoints.push((spec.clone(), frame_image(host.presentation()), at));
                if let Some(gpu) = gpu.as_mut() {
                    let both = gpu
                        .compare(&mut host)
                        .map_err(|why| format!("{name}: {why}"))?;
                    parity.push((name.clone(), both));
                }
                run(
                    &mut host,
                    &mut keys,
                    clock.wait(script.checkpoint_ms()),
                    &mut ticks,
                );
            }
        }
    }
    let mut collector = collector.into_inner();
    if !held_names.is_empty() {
        shadow_pass(
            data_dir,
            script,
            seed,
            options,
            (&holds, &gives),
            &mut collector,
        );
    }
    collector.finish();
    Ok(Replay {
        oracle_steps,
        sync,
        oracles,
        checkpoints,
        bursts: collector.results,
        characters,
        parity,
        ticks,
        tape: host.events.world.random().tape_stats(),
        clock: host.events.world.variables.clock_tape().stats(),
        alignment: host.events.world.random().tape_alignment(),
        states,
        audio,
    })
}

// ---------------------------------------------------------------------------
// Per-target run
// ---------------------------------------------------------------------------

/// Where the diff of `actual` against `golden` is dense and whether a plain shift explains it.
fn layout_probe(actual: &image::RgbaImage, golden: &image::RgbaImage) -> Option<String> {
    golden_support::shift_probe(actual, golden).map(|probe| {
        let shift = if probe.shifted_before == 0 {
            "no shift of +-4 px helps".to_owned()
        } else {
            format!(
                "native offset ({},{}) cuts {} -> {} px",
                probe.best_shift.0, probe.best_shift.1, probe.shifted_before, probe.shifted_after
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
    })
}

enum TargetRun {
    Skipped(String),
    Done(Vec<Outcome>, Box<Replay>),
}

/// Prints what differs between the two rasterizers at each checkpoint, and writes the frames of
/// those that differ into `dir`: the CPU's, the GPU's and the changed pixels.
fn report_parity(alias: &str, dir: &Path, parity: &[(String, Parity)]) -> Step {
    for (name, both) in parity {
        let flag = if both.diff.percent() > PARITY_REPORT_PERCENT {
            "  ABOVE 0.1%"
        } else {
            ""
        };
        println!("[sw_vs_gpu] {alias} {name}: {}{flag}", both.diff);
        if both.diff.differing > 0 {
            let changed = exact_mask(&both.cpu, &both.gpu);
            for (suffix, image) in [("sw", &both.cpu), ("gpu", &both.gpu), ("diff", &changed)] {
                save_image(&dir.join(format!("{name}_{suffix}.png")), image)?;
            }
        }
    }
    Ok(())
}

fn run_target(alias: &str, options: &Options) -> Step<TargetRun> {
    let targets = Path::new(TARGETS_DIR);
    // A catalog checkpoint is looked up when the run starts, after the scripted targets.
    let save = match target_folder(alias) {
        _ if options.game_dir.is_some() => None,
        Some(_) => None,
        None => Some(find_save_golden(targets, alias)?.ok_or_else(|| {
            format!(
                "unknown target {alias:?} (no game, script or save_goldens checkpoint of that name)"
            )
        })?),
    };
    let root = match &options.game_dir {
        Some(dir) => dir.clone(),
        None => {
            let folder = save
                .as_ref()
                .map(|save| save.folder.as_str())
                .or_else(|| target_folder(alias))
                .ok_or_else(|| format!("unknown target {alias:?}"))?;
            targets.join(folder)
        }
    };
    let data_dir = game_data::data_dir(&root);
    if !data_dir.is_dir() {
        return Ok(TargetRun::Skipped(format!(
            "{} not found",
            data_dir.display()
        )));
    }
    let (script, script_label) = match (&options.script, &save) {
        (Some(path), _) => (None, path.clone()),
        (None, Some(save)) => (
            Some(save_golden_script(save, &script_dirs())?),
            save.dir.clone(),
        ),
        (None, None) => {
            let path = find_script(&script_dirs(), alias);
            if !path.is_file() {
                return Ok(TargetRun::Skipped(format!(
                    "{} not found (private scripts: {PRIVATE_SCRIPTS_DIR} or ${PRIVATE_SCRIPTS_ENV})",
                    path.display()
                )));
            }
            (None, path)
        }
    };
    let script = match script {
        Some(script) => script,
        None => {
            let text = std::fs::read_to_string(&script_label)
                .map_err(|error| format!("{}: {error}", script_label.display()))?;
            parse_script(&text).map_err(|why| format!("{}: {why}", script_label.display()))?
        }
    };
    // A script with a `goldens_dir` keeps its goldens, and its renders (`renders_<suffix>`), beside the usual ones;
    // a catalog checkpoint keeps both in its own folders.
    let goldens_dir = script.goldens_dir.clone().unwrap_or("goldens".to_owned());
    let goldens = options.goldens.clone().unwrap_or_else(|| {
        save.as_ref()
            .map_or_else(|| root.join(&goldens_dir), |save| save.dir.clone())
    });
    let renders_dir = options.render_dir.clone().unwrap_or_else(|| {
        save.as_ref().map_or_else(
            || {
                root.join(format!(
                    "renders{}",
                    goldens_dir.strip_prefix("goldens").unwrap_or_default()
                ))
            },
            |save| root.join(SAVE_GOLDEN_RENDERS).join(&save.name),
        )
    });
    let missing_goldens = match &save {
        Some(save) => !goldens.is_dir() || !has_golden(&goldens, &save.name),
        None => !goldens.is_dir(),
    };
    if missing_goldens && !options.engine_only {
        let how = match &save {
            Some(save) => format!(
                "put the native burst of the load in it: {0}.png and {0}/burst.json",
                save.name
            ),
            None => format!("run `{}` on Windows", capture_command(alias)),
        };
        return Ok(TargetRun::Skipped(format!(
            "no goldens in {} ({how})",
            goldens.display(),
        )));
    }
    // How the native side was captured, from the script copy beside it; for a scratch folder
    // (`--native-dir`) its own copy, else its capture log, else the goldens' copy.
    let native_root = options
        .native_dir
        .clone()
        .unwrap_or_else(|| goldens.clone());
    let host = golden_support::resolve_golden_host(
        options.host_locale,
        &[
            native_root.clone(),
            goldens.clone(),
            goldens.join("runs").join("run1"),
        ],
    );
    println!("[host] {alias}: {}", host.describe());
    options.host.set(host.locale);
    let goldens_script = goldens.join("script.toml");
    let goldens_text = if options.engine_only {
        // No native side to read it from: the capture driver's default.
        Some("captured_with = \"hook\"\n".to_owned())
    } else if options.native_dir.is_none() {
        std::fs::read_to_string(&goldens_script).ok()
    } else {
        std::fs::read_to_string(native_root.join("script.toml"))
            .ok()
            .or_else(|| {
                let log = std::fs::read_to_string(native_root.join("capture_log.json")).ok()?;
                golden_support::json_after(&log, "capture")?
                    .starts_with("\"frame_hook\"")
                    .then(|| "captured_with = \"hook\"\n".to_owned())
            })
            .or_else(|| std::fs::read_to_string(&goldens_script).ok())
    };
    let script = script
        .captured_with_goldens(goldens_text.as_deref())
        .map_err(|why| format!("{}: {why}", goldens_script.display()))?;
    if options.print_plan {
        for (tick, row) in plan_rows(&script) {
            println!("{tick:>7}  {row}");
        }
    }
    let seed = match &save {
        Some(save) => Some(SeedSave::from_checkpoint(save)?),
        None => SeedSave::load(&root, &script)?,
    };
    let mut replayed = replay(
        &data_dir,
        &goldens,
        &native_root,
        &script,
        seed.as_ref(),
        options,
    )?;
    let gpu_dir = renders_dir.join("sw_vs_gpu");
    report_parity(alias, &gpu_dir, &replayed.parity)?;
    if options.engine_only {
        let render_root = std::env::var_os("GOLDEN_RENDERS_DIR")
            .map_or_else(|| renders_dir.clone(), PathBuf::from);
        engine_frames(alias, &render_root.join("gold"), &replayed)?;
        return Ok(TargetRun::Done(Vec::new(), Box::new(replayed)));
    }
    // A scratch native folder renders beside, not over, the goldens' renders.
    let render_root = if options.native_dir.is_some() && options.render_dir.is_none() {
        root.join("renders/scratch")
    } else {
        renders_dir
    };
    let (renders, diffs, natives) = (
        render_root.join("gold"),
        render_root.join("diff"),
        render_root.join("best_native"),
    );
    let mut bursts = std::mem::take(&mut replayed.bursts).into_iter();
    let mut outcomes = Vec::new();
    for ((spec, actual, at), characters) in replayed.checkpoints.iter().zip(&replayed.characters) {
        let CheckpointSpec {
            name, class, masks, ..
        } = spec;
        let burst = bursts.next().flatten();
        let golden_path = native_root.join(format!("{name}.png"));
        if options.run_clusters.contains(name) {
            print_run_clusters(alias, &goldens, name, actual);
        }
        if options.shift_clusters.contains(name) {
            print_shift_clusters(alias, &goldens, name, actual, characters);
        }
        let mut outcome = Outcome {
            target: save
                .as_ref()
                .map_or_else(|| alias.to_owned(), |save| save.name.clone()),
            name: name.clone(),
            class: *class,
            result: Err(format!("no golden frame {}", golden_path.display())),
            masked: None,
            mask: None,
            engine_at: at.clone(),
            save_folder: save.as_ref().map(|save| save.folder.clone()),
            best_run: None,
            probe: None,
            cluster_lines: Vec::new(),
            clusters: Vec::new(),
            class_mask: None,
            burst: None,
            last_frame_similarity: None,
            engine_frame: None,
            native_frame: None,
            worst_tile: None,
        };
        // The pair that decides the checkpoint: the best of the burst, or the engine frame at the
        // plan tick against the golden.
        let scored = match burst {
            Some(Err(why)) => {
                outcome.result = Err(why);
                None
            }
            Some(Ok(found)) => {
                let BurstMatch {
                    report,
                    score,
                    mask,
                    engine,
                    native,
                } = found;
                outcome.last_frame_similarity =
                    last_frame_similarity(&goldens, &golden_path, name, actual);
                outcome.burst = Some(report);
                Some((score, mask, engine, native))
            }
            None if golden_path.is_file() => {
                let golden = image::open(&golden_path)
                    .map_err(|error| format!("{}: {error}", golden_path.display()))?
                    .to_rgba8();
                let reference = reference_frame(&goldens, name, &golden)?;
                let volatile = volatile_mask(&reference, &native_runs(&goldens, name));
                match score_with(actual, &golden, &volatile) {
                    Ok((score, mask)) => {
                        outcome.last_frame_similarity = Some(score.similarity);
                        Some((score, mask, actual.clone(), golden))
                    }
                    Err(why) => {
                        outcome.result = Err(why);
                        None
                    }
                }
            }
            None => None,
        };
        let engine_path = renders.join(format!("{name}.png"));
        match scored {
            Some((score, mask, engine, native)) => {
                save_image(&engine_path, &engine)?;
                let native_path = natives.join(format!("{name}.png"));
                save_image(&native_path, &native)?;
                let mask_path = diffs.join(format!("{name}_gold_diff.png"));
                save_image(&mask_path, &mask)?;
                let class_path = diffs.join(format!("{name}_gold_mask.png"));
                png_out::save_indexed_png(
                    &class_path,
                    &class_indices(&mask),
                    &golden_support::CLASS_PALETTE,
                )?;
                outcome.class_mask = Some(class_path);
                outcome.clusters = cluster_boxes(&mask);
                outcome.worst_tile = worst_tile(&mask);
                outcome.engine_frame = Some(engine_path);
                outcome.native_frame = Some(native_path);
                outcome.mask = Some(mask_path);
                outcome.best_run = best_run_diff(&goldens, name, &engine);
                if score.verdict != Verdict::Pass {
                    outcome.probe = layout_probe(&engine, &native);
                }
                if options.masks {
                    outcome.cluster_lines = diff_clusters(&mask);
                    if !masks.is_empty() {
                        outcome.masked = Some(masked_misses(&mask, masks));
                    }
                }
                outcome.result = Ok(score);
            }
            None => save_image(&engine_path, actual)?,
        }
        outcomes.push(outcome);
    }
    Ok(TargetRun::Done(outcomes, Box::new(replayed)))
}

/// `--engine-only`: writes each checkpoint's engine frame to `renders` and lists its key numbers (the
/// tick, the mean level of [`mean_level`] and the frame hash), which stand in for a score.
fn engine_frames(alias: &str, renders: &Path, replayed: &Replay) -> Step<()> {
    for (spec, frame, at) in &replayed.checkpoints {
        let path = renders.join(format!("{}.png", spec.name));
        save_image(&path, frame)?;
        println!(
            "[engine] {alias} {:<22} {at}  mean level {:>6.2}  hash {:016x}  {}",
            spec.name,
            mean_level(frame),
            frame_hash(frame),
            path.display()
        );
    }
    Ok(())
}

/// The frame whose repeat captures give the checkpoint's volatile pixels: the goldens' own
/// `NAME.png`, which is the golden itself unless `--native-dir` points the native side elsewhere.
fn reference_frame(
    goldens: &Path,
    name: &str,
    fallback: &image::RgbaImage,
) -> Step<image::RgbaImage> {
    let path = goldens.join(format!("{name}.png"));
    if path.is_file() {
        Ok(image::open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .to_rgba8())
    } else {
        Ok(fallback.clone())
    }
}

/// The single-frame similarity of a burst checkpoint: the engine frame at the plan tick against the
/// burst's last frame (`NAME.png`), as the checkpoint was scored before bursts. `None` when that
/// frame is missing or cannot be compared.
fn last_frame_similarity(
    goldens: &Path,
    golden_path: &Path,
    name: &str,
    actual: &image::RgbaImage,
) -> Option<f64> {
    let golden = image::open(golden_path).ok()?.to_rgba8();
    let reference = reference_frame(goldens, name, &golden).ok()?;
    let volatile = volatile_mask(&reference, &native_runs(goldens, name));
    score_with(actual, &golden, &volatile)
        .ok()
        .map(|(score, _)| score.similarity)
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
        "{:<9} {:<28} {:<10} {:>10} {:>8} {:>8} {:>7} {:>10} {:>8} {:>6} {:>6}  verdict",
        "target",
        "checkpoint",
        "class",
        "similarity",
        "exact",
        "judged",
        "offset",
        "last frame",
        "settled",
        "motion",
        "tile"
    );
    for o in outcomes {
        let (similarity, exact, judged) = match &o.result {
            Ok(score) => (
                format!("{:.2}", score.similarity),
                format!("{:.2}", score.exact_similarity),
                format!("{:.1}%", score.judged_percent),
            ),
            Err(_) => ("-".to_owned(), "-".to_owned(), "-".to_owned()),
        };
        let offset = o
            .burst
            .as_ref()
            .map_or_else(|| "-".to_owned(), |b| format!("{:+}", b.tick_offset));
        let last_frame = o
            .last_frame_similarity
            .map_or_else(|| "-".to_owned(), |s| format!("{s:.2}"));
        // Settled time in ms, "cycle" where the final frame recurs, `!` where the checkpoint is flagged unsettled.
        let settled = o.burst.as_ref().map_or_else(
            || "-".to_owned(),
            |b| match b.settled_kind {
                SettledKind::Cycle => "cycle".to_owned(),
                _ => format!("{}{}", b.settled_ms, if b.unsettled { "!" } else { "" }),
            },
        );
        let motion = o
            .burst
            .as_ref()
            .and_then(|b| b.motion_agreement)
            .map_or_else(|| "-".to_owned(), |share| format!("{share:.0}%"));
        let tile = o
            .worst_tile
            .map_or_else(|| "-".to_owned(), |tile| format!("{:.1}%", tile.share));
        let mut notes = String::new();
        if o.burst.as_ref().is_some_and(|b| b.timing_suspect) {
            notes.push_str("  TIMING SUSPECT");
        }
        if o.burst.as_ref().is_some_and(|b| b.unsettled) {
            notes.push_str("  UNSETTLED");
        }
        println!(
            "{:<9} {:<28} {:<10} {:>10} {:>8} {:>8} {:>7} {:>10} {:>8} {:>6} {:>6}  {}{}{}",
            o.target,
            o.name,
            o.class.label(),
            similarity,
            exact,
            judged,
            offset,
            last_frame,
            settled,
            motion,
            tile,
            o.verdict().to_uppercase(),
            notes,
            o.mask
                .as_ref()
                .filter(|_| !o.scored(Verdict::Pass))
                .map_or(String::new(), |m| format!("  mask {}", m.display()))
        );
        println!("{:<9} {:<28} engine at {}", "", "", o.engine_at);
        if let Some(b) = &o.burst {
            let expected = match (b.expected_tick, b.sync_residual) {
                (Some(tick), Some(residual)) => {
                    format!(", counter expects tick {tick} (residual {residual:+})")
                }
                _ => String::new(),
            };
            let counter = b
                .counter
                .map_or_else(String::new, |c| format!(", counter {c}"));
            println!(
                "{:<9} {:<28} burst: best tick {} (window {}..{}){expected}; golden is present {}{counter}; \
                 {} native / {} distinct, {} engine ticks / {} distinct",
                "",
                "",
                b.best_tick,
                b.window.0,
                b.window.1,
                b.present,
                b.native_frames,
                b.distinct_native,
                b.engine_ticks,
                b.distinct_engine
            );
            let worst = b
                .motion_worst
                .map_or_else(String::new, |(similarity, age)| {
                    format!(", worst {similarity:.2} at {age} ms")
                });
            println!(
                "{:<9} {:<28} settled: {} (unchanged for {} ms); motion over the last second: {} agree{worst}, {} skipped",
                "",
                "",
                b.settled_kind.label(),
                b.settled_ms,
                b.motion_agreement
                    .map_or_else(|| "-".to_owned(), |share| format!("{share:.1}%")),
                b.motion_skipped
            );
        }
        if let Err(why) = &o.result {
            println!("{:<9} {:<28} cannot compare: {why}", "", "");
            continue;
        }
        if let Some(tile) = &o.worst_tile {
            println!(
                "{:<9} {:<28} worst 32x32 tile at ({}, {}): {:.2}% of its judged pixels still differ (not used by the verdict)",
                "", "", tile.x, tile.y, tile.share
            );
        }
        if let Some(masked) = o.masked {
            println!(
                "{:<9} {:<28} {masked} missed px inside the declared mask region(s) (not used by the verdict)",
                "", ""
            );
        }
        if !o.scored(Verdict::Pass) {
            let best = o
                .best_run
                .map_or_else(|| "-".to_owned(), |px| px.to_string());
            println!("{:<9} {:<28} best native run {best} px", "", "");
        }
        if let Some(probe) = &o.probe {
            println!("{:<9} {:<28} {probe}", "", "");
        }
        for cluster in &o.cluster_lines {
            println!("{:<9} {:<28} cluster {cluster}", "", "");
        }
    }
}

/// `--plan-only`: the tick plan of every target's script, no game needed.
fn print_plans(options: &Options) -> ExitCode {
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
fn emit_plans(options: &Options) -> ExitCode {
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

/// Lists the pictures `host` shows at the point `name`, with the text of the text pictures.
fn print_pictures(host: &EngineHost, name: &str) {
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
        if let wolf_core::picture::PictureSource::Text(text) = &picture.source {
            print_text_picture(host, text);
        }
    }
}

/// The pixels of `image` in the message window's band (rows 340 to 445 of a 480-row frame) that
/// are bright in every channel: the window's text ink.
fn message_band_ink(image: &image::RgbaImage) -> usize {
    let (top, bottom) = (image.height() * 340 / 480, image.height() * 445 / 480);
    image
        .enumerate_pixels()
        .filter(|(_, y, p)| {
            (top..bottom).contains(y) && p.0[..3].iter().min().is_some_and(|&m| m > 200)
        })
        .count()
}

/// The pixels of the diff `mask` that miss inside the volatile `masks`.
fn masked_misses(mask: &image::RgbaImage, masks: &[Region]) -> usize {
    mask.enumerate_pixels()
        .filter(|&(x, y, p)| p.0 == golden_support::MISS_COLOR && is_masked(masks, x, y))
        .count()
}

/// `--pictures`: a text picture's codes in order, and the face, size, border and shadow the layout
/// gave its first glyph of each line.
fn print_text_picture(host: &EngineHost, text: &wolf_core::text_codes::ExpandedText) {
    let fonts = host.fonts.borrow();
    for line in &text.lines {
        println!("        spans {:?}", line.spans);
    }
    let layout = wolf_render::text_layout::layout_with_images(&fonts, text, |_| None);
    let mut seen = Vec::new();
    for glyph in &layout.glyphs {
        let key = (glyph.font, glyph.size, glyph.style);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let paint = fonts.paint_for(&glyph.style, wolf_render::Color::WHITE);
        println!(
            "        glyph {:?}: slot {} drawn by {:?} size {} border {:?} shadow {:?} at distance {} smooth {} color {}",
            glyph.c,
            glyph.font,
            fonts.drawing_font(glyph.font, glyph.c),
            glyph.size,
            paint.border,
            paint.shadow,
            fonts.shadow_distance(),
            glyph.style.smooth,
            glyph.style.font_color
        );
    }
}

/// `--trace-font`: what decides the weight of the text at a checkpoint. System
/// variable 125 "Font Thickness" (`Thick`) reaches GDI as `lfWeight = Thick * 100`; the engine loads the primary font at
/// the constant `DEFAULT_UI_FONT_WEIGHT` (500) whatever the variable says (from 600 it emboldens
/// a face no heavier than Regular instead), so this prints
/// the face each weight picks, then the codes of the shown message, choices and text pictures.
fn print_font_state(host: &EngineHost, name: &str) {
    let thick = host
        .events
        .world
        .variables
        .system_var(wolf_core::system_info::SYSTEM_FONT_THICKNESS);
    let lf_weight = thick.saturating_mul(100);
    let describe = |weight: i32| {
        u16::try_from(weight)
            .ok()
            .and_then(|weight| host.primary_face_at(weight))
            .map_or_else(
                || "no face".to_owned(),
                |face| format!("{} weight {}", face.family, face.weight),
            )
    };
    let constant = 500;
    println!(
        "  font at {name}: system variable 125 (Thick) {thick}; lfWeight {lf_weight}; primary font {:?}; engine loads (constant {constant}): {}; lfWeight would pick: {}; differ {}",
        host.font_name(0),
        describe(constant),
        describe(lf_weight),
        lf_weight != constant,
    );
    let expand = |raw: &str| wolf_core::text_codes::expand(raw, |_, _| None);
    if let Some(message) = host.events.shown_message() {
        println!("    message codes {:?}", message.text);
        print_text_picture(host, &expand(&message.text));
    }
    if let Some(prompt) = host.events.interpreter.choices() {
        for option in &prompt.options {
            println!("    choice {option:?}");
        }
    }
    for (id, picture) in host.events.world.pictures.iter() {
        if let wolf_core::picture::PictureSource::Text(text) = &picture.source {
            println!("    text picture {id}: {:?}", text.plain());
            print_text_picture(host, text);
        }
    }
}

/// The top row of each text line in the message rows of a 640 x 480 frame: where a run of rows with
/// a bright pixel (`min(r, g, b) > 200`, x 30..609) starts after three rows without one, from
/// y 335 to 449 (the measure of the native line tops).
fn message_line_tops(frame: &image::RgbaImage) -> Vec<u32> {
    let bright = |y: u32| {
        (30..610u32).any(|x| {
            frame
                .get_pixel_checked(x, y)
                .is_some_and(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        })
    };
    let mut tops = Vec::new();
    let mut quiet = 3;
    for y in 335..frame.height().min(450) {
        if bright(y) {
            if quiet >= 3 {
                tops.push(y);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    tops
}

/// One `--trace-message` line: the shown message, the interpreter, and the bright pixels
/// (`min(r, g, b) > 200`) of the frame in the message rows, drawn with and without the pictures
/// drawn after the windows.
fn trace_message_state(host: &mut EngineHost, tick: u64) {
    let before = frame_image(host.presentation())
        .pixels()
        .filter(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        .count();
    println!("  frame before this render ink(all) {before}");
    host.render();
    let first = frame_image(host.presentation())
        .pixels()
        .filter(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        .count();
    println!("  first render ink(all) {first}");
    host.render();
    let frame = frame_image(host.presentation());
    if let Ok(dir) = std::env::var("TRACE_MESSAGE_PNG") {
        let _ = frame.save(format!("{dir}/msg_{tick}.png"));
    }
    // The native measure of the message ink: the bright pixels of x 30..609, y 335..399 of a 640 x 480 frame.
    let ink = (335..400u32)
        .flat_map(|y| (30..610u32).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            frame
                .get_pixel_checked(x, y)
                .is_some_and(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        })
        .count();
    let tops = message_line_tops(&frame);
    let message = match host.events.shown_message() {
        None => "none".to_owned(),
        Some(message) => format!(
            "{:?} reveal {:?} complete {} origin {:?}",
            message.text,
            message.reveal(),
            message.is_complete(),
            (
                host.events
                    .world
                    .variables
                    .system_var(wolf_core::system_info::SYSTEM_MESSAGE_WINDOW_X),
                host.events
                    .world
                    .variables
                    .system_var(wolf_core::system_info::SYSTEM_MESSAGE_WINDOW_Y)
            )
        ),
    };
    println!(
        "  msg tick {tick}: {message}; running {} key-wait {} choices {} busy {}; speed (system variable 9) {}; line spacing (158) {}; ink {ink}; line tops {tops:?}",
        host.events.interpreter.is_running(),
        host.events.interpreter.is_waiting_for_key(),
        host.events.interpreter.choices().is_some(),
        host.events.is_busy(),
        host.events.world.variables.system_var(9),
        host.events.world.variables.system_var(158),
    );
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
fn write_file(path: &Path, text: String) -> u32 {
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

/// Prints a move route's commands, each move with the ticks a step takes at the speed the
/// route has set by then (from `speed`, the page's).
fn print_route(route: &wolf_parsers::command::MovementRoute, mut speed: i32) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::MouseState;

    #[test]
    fn compare_gpu_is_off_unless_asked_for() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        assert!(!parse_options(&args(&[])).unwrap().compare_gpu);
        assert!(
            parse_options(&args(&["--compare-gpu"]))
                .unwrap()
                .compare_gpu
        );
    }

    #[test]
    fn a_booted_game_waits_on_its_input_box() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        let host = boot(&data, golden_support::GOLDEN_HOST_LOCALE).unwrap();
        assert!(host.interactive_text_input);
    }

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
    fn a_released_key_is_seen_down_for_the_release_latency_and_a_tap_is_not() {
        // The ticks the game sees `key` down, `held` ticks after `key_down`, with a script that
        // declares `latency` ticks.
        let seen = |release: fn(&mut Keys, &str) -> Step, latency: u32, held: u32| {
            let mut keys = Keys::new(latency);
            keys.down("down").unwrap();
            let mut down = 0;
            for _ in 0..held {
                down += u32::from(keys.input.down);
                keys.tick();
            }
            release(&mut keys, "down").unwrap();
            for _ in 0..4 {
                down += u32::from(keys.input.down);
                keys.tick();
            }
            down
        };
        assert_eq!(seen(Keys::tap_up, 1, 16), 16);
        assert_eq!(seen(Keys::up, 0, 16), 16);
        assert_eq!(seen(Keys::up, 1, 16), 17);
        assert_eq!(seen(Keys::up, 3, 16), 19);
        // Pressed again before the late release is due, the key stays down.
        let mut keys = Keys::new(1);
        keys.down("down").unwrap();
        keys.up("down").unwrap();
        keys.down("down").unwrap();
        for _ in 0..4 {
            keys.tick();
        }
        assert!(keys.input.down);
    }

    #[test]
    fn every_extra_key_holds_its_direct_input_code_and_releases_it() {
        for (key, dik) in [
            ("ctrl", 0x1D),
            ("alt", 0x38),
            ("tab", 0x0F),
            ("backspace", 0x0E),
            ("a", 0x1E),
            ("s", 0x1F),
            ("d", 0x20),
            ("q", 0x10),
            ("w", 0x11),
            ("e", 0x12),
            ("f", 0x21),
        ] {
            let mut input = InputSnapshot::default();
            set_key(&mut input, key, true).unwrap();
            assert!(input.keys.is_held(dik), "{key}");
            // Only Backspace is also a semantic key, as in the desktop's input map.
            let expected = InputSnapshot {
                cancel: key == "backspace",
                keys: input.keys,
                ..InputSnapshot::default()
            };
            assert_eq!(input, expected, "{key}");
            set_key(&mut input, key, false).unwrap();
            assert_eq!(input, InputSnapshot::default(), "{key}");
        }
    }

    #[test]
    fn mouse_steps_parse_and_show_in_the_plan() {
        let script = parse_script(
            "[[step]]\nmouse_move = [12, 34]\n[[step]]\nmouse_down = \"left\"\n\
             [[step]]\nwait_ms = 100\n[[step]]\nmouse_up = \"middle\" # released\n",
        )
        .unwrap();
        let rows: Vec<String> = plan_rows(&script).into_iter().map(|row| row.1).collect();
        assert_eq!(
            rows,
            [
                "mouse_move 12 34",
                "mouse_down left",
                "wait 100 ms",
                "mouse_up middle",
                "end"
            ]
        );
        for bad in [
            "mouse_move = [1]",
            "mouse_move = [1, 2, 3]",
            "mouse_move = [-1, 2]",
            "mouse_move = 3",
            "mouse_down = \"thumb\"",
            "mouse_up = 1",
        ] {
            assert!(
                parse_script(&format!("[[step]]\n{bad}\n")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn mouse_steps_move_the_pointer_and_hold_its_buttons() {
        let mut keys = Keys::new(0);
        assert_eq!(keys.input.mouse, MouseState::NONE);
        keys.move_to(10, 20);
        keys.move_to(15, 18);
        keys.button(MouseButton::Left, true);
        let expected = MouseState {
            x: 15,
            y: 18,
            dx: 15,
            dy: 18,
            left: true,
            inside: true,
            ..MouseState::NONE
        };
        assert_eq!(keys.input.mouse, expected);
        // A movement counts for one tick; the position and the button stay.
        keys.tick();
        assert_eq!(
            keys.input.mouse,
            MouseState {
                dx: 0,
                dy: 0,
                ..expected
            }
        );
        keys.button(MouseButton::Right, true);
        keys.button(MouseButton::Middle, true);
        keys.button(MouseButton::Left, false);
        let mouse = keys.input.mouse;
        assert_eq!((mouse.left, mouse.right, mouse.middle), (false, true, true));
    }

    #[test]
    fn release_latency_ticks_is_a_script_key_that_defaults_to_zero() {
        let latency = |text: &str| parse_script(text).map(|script| script.release_latency_ticks);
        assert_eq!(latency("[[step]]\nwait_ms = 1\n"), Ok(0));
        assert_eq!(latency("release_latency_ticks = 1\n"), Ok(1));
        assert_eq!(latency("release_latency_ticks = 0 # none\n"), Ok(0));
        assert_eq!(
            latency(&format!(
                "release_latency_ticks = {MAX_RELEASE_LATENCY_TICKS}\n"
            )),
            Ok(MAX_RELEASE_LATENCY_TICKS)
        );
        for bad in [
            "release_latency_ticks = 9",
            "release_latency_ticks = -1",
            "release_latency_ticks = 1.5",
            "release_latency_ticks = \"1\"",
            "release_latency_ticks = true",
        ] {
            assert!(latency(&format!("{bad}\n")).is_err(), "{bad}");
        }
        // A key inside a step is not the script's.
        assert_eq!(
            latency("[[step]]\nrelease_latency_ticks = 3\nwait_ms = 1\n"),
            Ok(0)
        );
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
    fn expect_change_on_a_tap_is_the_capture_driver_s_and_the_replay_ignores_it() {
        // The key is for the native capture's retry; the replay's tap and its timing are the same.
        let with = parse_script(
            "native_ups = 45.0\n[[step]]\ntap = \"z\"\nexpect_change = true\n[[step]]\nwait_ms = 3000\n",
        )
        .unwrap();
        let without =
            parse_script("native_ups = 45.0\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n")
                .unwrap();
        assert_eq!(plan_rows(&with), plan_rows(&without));
        assert_eq!(plan_rows(&with)[0].1, "tap z (5 ticks)");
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
    fn hook_grab_ms_parses_and_defaults_to_zero() {
        let script =
            parse_script("grab_ms = 90\nhook_grab_ms = 3\n[[step]]\nwait_ms = 1\n").unwrap();
        assert_eq!((script.grab_ms, script.hook_grab_ms), (90, 3));
        let plain = parse_script("grab_ms = 90\n[[step]]\nwait_ms = 1\n").unwrap();
        assert_eq!(plain.hook_grab_ms, 0);
    }

    #[test]
    fn the_goldens_method_line_selects_the_checkpoint_cost() {
        let text =
            "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 3\n[[step]]\ncheckpoint = \"a\"\n";
        let cost = |goldens: Option<&str>| {
            parse_script(text)
                .unwrap()
                .captured_with_goldens(goldens)
                .unwrap()
                .checkpoint_ms()
        };
        assert_eq!(
            cost(Some("captured_with = \"hook\"\n[[step]]\nwait_ms = 1\n")),
            3
        );
        assert_eq!(
            cost(Some(
                "captured_with = \"printwindow\"\n[[step]]\nwait_ms = 1\n"
            )),
            90
        );
        // A goldens folder from before the line, or with no copy at all, keeps the PrintWindow cost.
        assert_eq!(cost(Some("grab_ms = 90\n[[step]]\nwait_ms = 1\n")), 90);
        assert_eq!(cost(None), 90);
        // The method is a top-level key: the same words inside a step are not it.
        assert_eq!(cost(Some("[[step]]\ncaptured_with = \"hook\"\n")), 90);
    }

    #[test]
    fn a_hooked_golden_advances_the_plan_by_hook_grab_ms() {
        let text =
            "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 100\n[[step]]\ncheckpoint = \"a\"\n";
        let end = |goldens: &str| {
            let script = parse_script(text)
                .unwrap()
                .captured_with_goldens(Some(goldens))
                .unwrap();
            plan_rows(&script).last().unwrap().0
        };
        // 100 ms is 4.5 -> 5 ticks (rounded half up); 90 ms is 4.05 -> 4 ticks.
        assert_eq!(end("captured_with = \"hook\"\n"), 5);
        assert_eq!(end("captured_with = \"printwindow\"\n"), 4);
    }

    #[test]
    fn an_unknown_capture_method_is_refused() {
        assert!(parse_capture_method("captured_with = \"screenshot\"\n").is_err());
        assert_eq!(parse_capture_method("native_ups = 45.0\n"), Ok(None));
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
    fn a_checkpoint_carries_its_class_as_a_label() {
        let script = parse_script(
            "[[step]]\ncheckpoint = \"a\"\nclass = \"text\"\n\
             [[step]]\ncheckpoint = \"b\"\n",
        )
        .unwrap();
        assert_eq!(
            script.steps,
            [
                Op::Checkpoint(CheckpointSpec {
                    name: "a".to_owned(),
                    class: SceneClass::Text,
                    masks: Vec::new(),
                    settle_ms: None,
                }),
                Op::Checkpoint(CheckpointSpec {
                    name: "b".to_owned(),
                    class: SceneClass::Static,
                    masks: Vec::new(),
                    settle_ms: None,
                }),
            ]
        );
        assert!(parse_script("[[step]]\ncheckpoint = \"a\"\nclass = \"loud\"\n").is_err());
    }

    #[test]
    fn a_checkpoint_declares_regions_for_the_mask_diagnostics() {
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

    /// A store with `V[7] = value`.
    fn store(value: i32) -> VariableStore {
        let mut variables = VariableStore::default();
        variables.globals.insert(7, value);
        variables
    }

    #[test]
    fn the_engine_is_compared_by_its_own_save_when_a_220_wrote_one() {
        // The v2 game writes `Save/AutoSave.sav` with `220 [0, S3]` at the
        // end of the nursery intro event; the events after it change the live
        // variables the oracle step would otherwise read (V[7] here).
        let saves = MemorySaves::new();
        let at_220 = SaveData {
            variables: store(0),
            ..SaveData::default()
        };
        assert!(saves.write("Save/AutoSave.sav", &at_220.to_bytes()));
        let (variables, snapshot) = engine_variables(
            &store(13),
            &saves,
            "AutoSave.sav",
            None,
            WolfEncoding::ShiftJis,
        );
        assert!(snapshot);
        assert_eq!(variables.globals.get(&7), Some(&0));
    }

    #[test]
    fn the_engine_is_compared_live_without_a_save_of_its_own() {
        let saves = MemorySaves::new();
        let (variables, snapshot) = engine_variables(
            &store(13),
            &saves,
            "AutoSave.sav",
            None,
            WolfEncoding::ShiftJis,
        );
        assert!(!snapshot);
        assert_eq!(variables.globals.get(&7), Some(&13));
        // A file that is not a save does not count either.
        assert!(saves.write("Save/AutoSave.sav", b"not a save"));
        let (variables, snapshot) = engine_variables(
            &store(13),
            &saves,
            "AutoSave.sav",
            None,
            WolfEncoding::ShiftJis,
        );
        assert!(!snapshot);
        assert_eq!(variables.globals.get(&7), Some(&13));
    }

    /// A seed folder `<scratch>/seed/Save` holding `files`.
    fn seed_folder(scratch: &Scratch, files: &[(&str, &[u8])]) {
        let save = scratch.0.join("seed/Save");
        std::fs::create_dir_all(&save).unwrap();
        for (name, bytes) in files {
            std::fs::write(save.join(name), bytes).unwrap();
        }
    }

    fn seeded_script() -> Script {
        script_of("seed_save = \"seed\"\n[[step]]\nwait_ms = 1\n")
    }

    #[test]
    fn a_script_names_its_seed_save_and_its_goldens_folder() {
        let plain = script_of("[[step]]\nwait_ms = 1\n");
        assert_eq!((plain.seed_save, plain.goldens_dir), (None, None));
        let script = script_of(
            "seed_save = \"load_seed\"\ngoldens_dir = \"goldens_load\"\n[[step]]\nwait_ms = 1\n",
        );
        assert_eq!(script.seed_save.as_deref(), Some("load_seed"));
        assert_eq!(script.goldens_dir.as_deref(), Some("goldens_load"));
        assert_eq!(
            script_of("seed_save = \"a/b\"\n").seed_save.as_deref(),
            Some("a/b")
        );
    }

    #[test]
    fn a_seed_save_or_goldens_folder_cannot_leave_the_target_folder() {
        for bad in [
            "seed_save = \"../x\"",
            "seed_save = \"/x\"",
            "seed_save = \"a/../x\"",
            "seed_save = \"a\\\\b\"",
            "seed_save = \"C:x\"",
            "seed_save = \"\"",
            "seed_save = 3",
            "goldens_dir = \"a/b\"",
            "goldens_dir = \"..\"",
            "goldens_dir = \"renders\"",
            "goldens_dir = 3",
        ] {
            assert!(parse_script(&format!("{bad}\n")).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_script_target_is_named_on_request_and_not_in_the_default_run() {
        assert_eq!(target_folder("sample_load"), Some("wolf_game"));
        assert_eq!(target_folder("sample"), Some("wolf_game"));
        assert_eq!(
            capture_command("sample_load"),
            "just golden-capture sample sample_load"
        );
        assert_eq!(capture_command("v3"), "just golden-capture v3 v3");
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let set = parse_options(&args(&[])).unwrap();
        assert_eq!(set.targets, ["sample", "v200", "v3", "v300_utf8"]);
        let named = parse_options(&args(&["--target", "sample_load"])).unwrap();
        assert_eq!(named.targets, ["sample_load"]);
        // The other two load scripts are registered the same way, in their own game's folder.
        assert_eq!(target_folder("v3_load"), Some("wolf_game_v3"));
        assert_eq!(target_folder("v300_utf8_load"), Some("v300_utf8"));
        assert_eq!(target_folder("v300_utf8_load_z"), Some("v300_utf8"));
        assert_eq!(
            capture_command("v300_utf8_load_z"),
            "just golden-capture v300_utf8 v300_utf8_load_z"
        );
        assert_eq!(capture_command("v3_load"), "just golden-capture v3 v3_load");
        assert_eq!(
            capture_command("v300_utf8_load"),
            "just golden-capture v300_utf8 v300_utf8_load"
        );
    }

    /// A reference-games-like folder with a catalog: `games` = (game folder, checkpoint names), each checkpoint holding
    /// the two saves.
    fn catalog_root(test: &str, games: &[(&str, &[&str])]) -> Scratch {
        let scratch = Scratch::new(test);
        for (folder, names) in games {
            std::fs::create_dir_all(scratch.0.join(folder).join("Data")).unwrap();
            for name in *names {
                let dir = scratch.0.join(folder).join(SAVE_GOLDENS_DIR).join(name);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("SaveData01.sav"), format!("{folder}/{name}")).unwrap();
                std::fs::write(dir.join("System.sav"), b"system").unwrap();
            }
        }
        scratch
    }

    #[test]
    fn a_checkpoint_resolves_without_a_compile_time_entry() {
        let root = catalog_root(
            "catalog_resolve",
            &[
                ("wolf_game", &["mapB_static", "mapA_static", "shared"]),
                ("v300_utf8", &["shared"]),
            ],
        );
        let found = find_save_golden(&root.0, "mapA_static").unwrap().unwrap();
        assert_eq!(found.folder, "wolf_game");
        assert_eq!(found.dir, root.0.join("wolf_game/save_goldens/mapA_static"));
        // A name two catalogs hold needs its game; the game may be an alias or the folder.
        assert!(find_save_golden(&root.0, "shared").is_err());
        for game in ["wolf_game", "sample"] {
            let named = find_save_golden(&root.0, &format!("{game}/shared"));
            assert_eq!(named.unwrap().unwrap().folder, "wolf_game", "{game}");
        }
        assert_eq!(find_save_golden(&root.0, "nowhere").unwrap(), None);
        // No path component leaves the catalog.
        for bad in [
            "..",
            "a/../b",
            "wolf_game/..",
            "wolf_game/a/b",
            "wolf_game\\x",
        ] {
            assert!(
                matches!(find_save_golden(&root.0, bad), Ok(None) | Err(_)),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_scripted_target_wins_over_a_checkpoint_of_its_name() {
        // `run_target` asks `target_folder` first: a catalog cannot shadow `sample_load`.
        let root = catalog_root("catalog_shadow", &[("wolf_game", &["sample_load"])]);
        assert_eq!(target_folder("sample_load"), Some("wolf_game"));
        assert!(find_save_golden(&root.0, "sample_load").unwrap().is_some());
    }

    #[test]
    fn save_goldens_expands_to_the_sorted_checkpoints_and_leaves_the_default_run_alone() {
        let root = catalog_root(
            "catalog_expand",
            &[("wolf_game", &["b_static", "a_static"]), ("v300_utf8", &[])],
        );
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let mut options = parse_options(&args(&["--save-goldens", "wolf_game"])).unwrap();
        // The catalog alone: the four reference games are not added.
        assert!(options.targets.is_empty());
        assert!(
            expand_save_goldens(&root.0, &mut options)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            options.targets,
            ["wolf_game/a_static", "wolf_game/b_static"]
        );
        // Beside a `--target`, once each; a game without checkpoints is a skip, an unknown game an error.
        let mut options = parse_options(&args(&[
            "--target",
            "wolf_game/a_static",
            "--save-goldens",
            "sample",
            "--save-goldens",
            "v300_utf8",
        ]))
        .unwrap();
        let skipped = expand_save_goldens(&root.0, &mut options).unwrap();
        assert_eq!(
            options.targets,
            ["wolf_game/a_static", "wolf_game/b_static"]
        );
        assert_eq!(skipped.len(), 1);
        let mut options = parse_options(&args(&["--save-goldens", "nope"])).unwrap();
        assert!(expand_save_goldens(&root.0, &mut options).is_err());
        assert_eq!(
            parse_options(&args(&[])).unwrap().targets,
            ["sample", "v200", "v3", "v300_utf8"]
        );
    }

    #[test]
    fn a_checkpoint_seeds_slot_one_and_the_system_data() {
        let root = catalog_root("catalog_seed", &[("wolf_game", &["a_static"])]);
        let save = find_save_golden(&root.0, "a_static").unwrap().unwrap();
        let seed = SeedSave::from_checkpoint(&save).unwrap();
        assert_eq!(
            seed.bytes("SaveData01.sav"),
            Some(&b"wolf_game/a_static"[..])
        );
        assert_eq!(seed.bytes("System.sav"), Some(&b"system"[..]));
        let saves = seeded_saves(Some(&seed));
        assert_eq!(
            saves.read("Save/SaveData01.sav").as_deref(),
            Some(&b"wolf_game/a_static"[..])
        );
        std::fs::remove_file(save.dir.join("System.sav")).unwrap();
        assert!(SeedSave::from_checkpoint(&save).is_err());
    }

    #[test]
    fn a_checkpoint_script_takes_the_load_path_with_its_games_timing() {
        let scripts = scripts_dir();
        let save = |folder: &str| SaveGolden {
            name: "a_static".to_owned(),
            folder: folder.to_owned(),
            dir: PathBuf::from("x"),
        };
        let sample = save_golden_script(&save("wolf_game"), &scripts).unwrap();
        // Title, Continue, the slot list, Data 1, the settle wait, the one checkpoint: nothing else, no seed folder.
        let kinds: Vec<&str> = sample
            .steps
            .iter()
            .map(|op| match op {
                Op::Wait(_) => "wait",
                Op::Tap(key, _) if key == "z" => "z",
                Op::Checkpoint(spec) if spec.name == "a_static" => "checkpoint",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["wait", "z", "wait", "z", "wait", "checkpoint"]);
        assert_eq!((sample.seed_save, sample.goldens_dir), (None, None));
        // The timing keys are the game's: sample_load's 45 updates per second, the UTF-8 3.x game's key release latency
        // and its longer wait for the title.
        let sample_load = shipped_script("sample_load");
        assert_eq!(sample.ups_milli, sample_load.ups_milli);
        // Its script is not shipped here (it lives in the private scripts folder): checked when found.
        if read_script("v300_utf8_load").is_some() {
            let v300_utf8 = save_golden_script(&save("v300_utf8"), &scripts).unwrap();
            assert_eq!(v300_utf8.release_latency_ticks, 0);
            assert_eq!(v300_utf8.steps[0], Op::Wait(9000));
        }
        // A folder no script knows runs on the defaults.
        let other = save_golden_script(&save("unscripted"), &scripts).unwrap();
        assert_eq!(other.steps[0], Op::Wait(SAVE_GOLDEN_BOOT_MS));
        assert_eq!(other.ups_milli, 60_000);
    }

    /// The folders of the capture scripts, which every game's timing keys come from: the checkout's own, then the
    /// local one (`EASYWOLF_PRIVATE_SCRIPTS_DIR`, else a local folder), which may be absent.
    fn scripts_dir() -> Vec<PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let private = std::env::var_os(PRIVATE_SCRIPTS_ENV)
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| root.join(PRIVATE_SCRIPTS_DIR), PathBuf::from);
        vec![root.join(SCRIPTS_DIR), private]
    }

    /// The script `name` if one of the folders holds it: the private scripts are not in a public checkout, and
    /// the tests that read them check what they can and skip the rest.
    fn read_script(name: &str) -> Option<Script> {
        let text = std::fs::read_to_string(find_script(&scripts_dir(), name)).ok()?;
        Some(parse_script(&text).unwrap())
    }

    /// A script this repository ships (`sample*.toml`).
    fn shipped_script(name: &str) -> Script {
        read_script(name).unwrap_or_else(|| panic!("{name}.toml is shipped in {SCRIPTS_DIR}"))
    }

    #[test]
    fn a_script_is_looked_up_in_the_public_folder_then_the_private_one() {
        let scratch = Scratch::new("script_lookup");
        let (public, private) = (scratch.0.join("public"), scratch.0.join("private"));
        std::fs::create_dir_all(&public).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(public.join("both.toml"), "# public").unwrap();
        std::fs::write(private.join("both.toml"), "# private").unwrap();
        std::fs::write(private.join("only_private.toml"), "").unwrap();
        let dirs = [public.clone(), private.clone()];
        assert_eq!(find_script(&dirs, "both"), public.join("both.toml"));
        assert_eq!(
            find_script(&dirs, "only_private"),
            private.join("only_private.toml")
        );
        // A script found nowhere is named in the first (public) folder.
        assert_eq!(find_script(&dirs, "absent"), public.join("absent.toml"));
        assert_eq!(find_script(&[], "absent"), PathBuf::from("absent.toml"));
        // A catalog game takes its timing from the private script when only that one exists.
        let save = catalog_save("v300_utf8", "a_static");
        std::fs::write(
            private.join("v300_utf8_load.toml"),
            "tap_hold_ms = 77\n[[step]]\nwait_ms = 1234\n[[step]]\ntap = \"z\"\n",
        )
        .unwrap();
        let script = save_golden_script(&save, &dirs).unwrap();
        assert_eq!(script.steps[0], Op::Wait(1234));
        assert_eq!(script.steps[1], Op::Tap("z".to_owned(), 77));
        // Without it the defaults apply.
        let none = save_golden_script(&save, &[public]).unwrap();
        assert_eq!(none.steps[0], Op::Wait(SAVE_GOLDEN_BOOT_MS));
    }

    fn catalog_save(folder: &str, name: &str) -> SaveGolden {
        SaveGolden {
            name: name.to_owned(),
            folder: folder.to_owned(),
            dir: PathBuf::from("x"),
        }
    }

    #[test]
    fn the_native_plan_awaits_the_load_in_the_frames() {
        let plan =
            save_golden_plan(&catalog_save("v300_utf8", "Map001_static"), &scripts_dir()).unwrap();
        let json: Vec<String> = plan.iter().map(PlanStep::json).collect();
        assert_eq!(
            json,
            [
                r#"{"op":"wait_settle","timeout_ms":30000}"#,
                r#"{"op":"tap","key":"z","hold_ms":100,"expect_change":true}"#,
                r#"{"op":"wait_settle","timeout_ms":10000,"cycle":true}"#,
                r#"{"op":"tap","key":"z","hold_ms":100,"expect_change":true}"#,
                r#"{"op":"wait_transition","phase":"dip_and_rise","timeout_ms":15000}"#,
                r#"{"op":"checkpoint","name":"Map001_static","class":"static","burst_ms":350}"#,
            ]
        );
        assert_eq!(
            save_golden_plan_json(&catalog_save("v300_utf8", "Map001_static"), &scripts_dir())
                .unwrap(),
            format!(
                r#"{{"target":"v300_utf8","checkpoint":"Map001_static","steps":[{}]}}"#,
                json.join(",")
            )
        );
    }

    #[test]
    fn the_native_plan_takes_its_hold_from_the_games_own_script() {
        let scripts = scripts_dir();
        let hold_of = |folder: &str| {
            let base = save_golden_base(&catalog_save(folder, "a_static"), &scripts).unwrap();
            save_golden_hold(&base)
        };
        for folder in ["wolf_game", "wolf_game_v3", "v300_utf8", "unscripted"] {
            let plan = save_golden_plan(&catalog_save(folder, "a_static"), &scripts).unwrap();
            let holds: Vec<u32> = plan
                .iter()
                .filter_map(|step| match step {
                    PlanStep::Tap { hold_ms, .. } => Some(*hold_ms),
                    _ => None,
                })
                .collect();
            assert_eq!(holds, [hold_of(folder); 2], "{folder}");
        }
        // A game no script knows runs on the default; the target is then the folder.
        assert_eq!(hold_of("unscripted"), DEFAULT_TAP_HOLD_MS);
        let json =
            save_golden_plan_json(&catalog_save("unscripted", "a_static"), &scripts).unwrap();
        assert!(json.starts_with(r#"{"target":"unscripted","checkpoint":"a_static""#));
        assert!(
            save_golden_plan_json(&catalog_save("wolf_game", "a_static"), &scripts)
                .unwrap()
                .starts_with(r#"{"target":"sample","#)
        );
    }

    #[test]
    fn the_native_plan_and_the_replay_press_the_same_keys() {
        let scripts = scripts_dir();
        for (folder, name) in [
            ("v300_utf8", "a_static"),
            ("unscripted", "a_Lady_talk3"),
            ("wolf_game", "a_menu"),
        ] {
            let save = catalog_save(folder, name);
            let replay = save_golden_script(&save, &scripts).unwrap().steps;
            let plan = save_golden_plan(&save, &scripts).unwrap();
            // The taps, in order, with their holds, and the checkpoint's name and class.
            let replay_taps: Vec<(String, u32)> = replay
                .iter()
                .filter_map(|op| match op {
                    Op::Tap(key, hold) => Some((key.clone(), *hold)),
                    _ => None,
                })
                .collect();
            let plan_taps: Vec<(String, u32)> = plan
                .iter()
                .filter_map(|step| match step {
                    PlanStep::Tap { key, hold_ms, .. } => Some((key.clone(), *hold_ms)),
                    _ => None,
                })
                .collect();
            assert_eq!(plan_taps, replay_taps, "{name}");
            let Some(Op::Checkpoint(spec)) = replay.last() else {
                panic!("a checkpoint ends the replay");
            };
            assert_eq!(
                plan.last(),
                Some(&PlanStep::Checkpoint {
                    name: spec.name.clone(),
                    class: spec.class,
                    burst_ms: SAVE_GOLDEN_BURST_MS
                }),
                "{name}"
            );
            // The replay sleeps after each action key; the native plan waits in the frames instead, once per
            // sleep of the replay.
            let replay_waits = replay[5..]
                .iter()
                .filter(|op| matches!(op, Op::Wait(_)))
                .count();
            let action_settles = plan[5..]
                .iter()
                .filter(|step| matches!(step, PlanStep::WaitSettle { .. }))
                .count();
            assert_eq!(action_settles, replay_waits, "{name}");
            // The three load waits come first, in the frames.
            assert_eq!(
                plan[..5]
                    .iter()
                    .filter(|s| matches!(
                        s,
                        PlanStep::WaitSettle { .. } | PlanStep::WaitTransition { .. }
                    ))
                    .count(),
                3
            );
        }
    }

    #[test]
    fn a_step_plan_needs_the_saved_facing_and_a_talk_plan_waits_after_each_key() {
        let scripts = scripts_dir();
        let talk = save_golden_plan(&catalog_save("unscripted", "a_talk2"), &scripts).unwrap();
        let after_load: Vec<&str> = talk[5..]
            .iter()
            .map(|step| match step {
                PlanStep::Tap { key, .. } if key == "z" => "z",
                // The typewriter is done when the prompt arrow pulses: the rest is a cycle of states.
                PlanStep::WaitSettle {
                    timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
                    cycle: true,
                } => "settle",
                PlanStep::Checkpoint { class, .. } if *class == SceneClass::Text => "text",
                _ => "other",
            })
            .collect();
        assert_eq!(after_load, ["z", "settle", "z", "settle", "text"]);
        // Without its save the hero's facing is unknown: refused, not guessed.
        assert!(save_golden_plan(&catalog_save("unscripted", "a_step"), &scripts).is_err());
    }

    #[test]
    fn a_step_is_held_for_eight_logic_ticks_and_then_awaited_at_rest() {
        let plan = action_plan(SaveAction::Step(2), 100, || Ok("left")).unwrap();
        let hold = PlanStep::HoldTicks {
            key: "left".to_owned(),
            ticks: 8,
            fallback_ms: SAVE_GOLDEN_STEP_HOLD_MS,
        };
        let rest = PlanStep::WaitSettle {
            timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
            cycle: true,
        };
        assert_eq!(plan, [hold.clone(), rest.clone(), hold, rest]);
        assert_eq!(
            plan[0].json(),
            r#"{"op":"hold_ticks","key":"left","ticks":8,"hold_ms":180}"#
        );
        assert_eq!(
            plan[1].json(),
            r#"{"op":"wait_settle","timeout_ms":5000,"cycle":true}"#
        );
        // The standing hero is not asked for until a step needs it.
        assert!(
            action_plan(SaveAction::Static, 100, || Err("no".to_owned()))
                .unwrap()
                .is_empty()
        );
        assert!(action_plan(SaveAction::Step(1), 100, || Err("no".to_owned())).is_err());
    }

    #[test]
    fn a_menu_is_tapped_once_and_settles_on_its_pulsing_cursor() {
        let plan = action_plan(SaveAction::Menu, 120, || Err("no".to_owned())).unwrap();
        assert_eq!(
            plan,
            [
                PlanStep::Tap {
                    key: "x".to_owned(),
                    hold_ms: 120,
                    expect_change: false
                },
                PlanStep::WaitSettle {
                    timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
                    cycle: true
                }
            ]
        );
    }

    #[test]
    fn emit_plan_is_an_option() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let options =
            parse_options(&args(&["--emit-plan", "--target", "wolf_game/a_static"])).unwrap();
        assert!(options.emit_plan);
        assert_eq!(options.targets, ["wolf_game/a_static"]);
        assert!(!parse_options(&args(&[])).unwrap().emit_plan);
    }

    #[test]
    fn a_checkpoint_name_ends_in_the_action_the_replay_takes() {
        for (name, action) in [
            ("a_static", SaveAction::Static),
            ("plain", SaveAction::Static),
            ("a_talk", SaveAction::Talk(1)),
            ("a_Lady_talk3", SaveAction::Talk(3)),
            ("a_talk0", SaveAction::Talk(1)),
            ("a_step", SaveAction::Step(1)),
            ("a_fight_step2", SaveAction::Step(2)),
            ("a_menu", SaveAction::Menu),
            // The suffix is the last word and the whole of it.
            ("a_talk_static", SaveAction::Static),
            ("a_talkative", SaveAction::Static),
            ("a_step2x", SaveAction::Static),
            ("a_menu2", SaveAction::Static),
            ("talk3", SaveAction::Static),
        ] {
            assert_eq!(SaveAction::of(name), action, "{name}");
        }
        assert_eq!(SaveAction::Talk(2).class(), SceneClass::Text);
        assert_eq!(SaveAction::Menu.class(), SceneClass::Text);
        assert_eq!(SaveAction::Step(2).class(), SceneClass::Static);
    }

    #[test]
    fn the_hero_steps_the_way_the_save_faces() {
        let keys: Vec<_> = [2, 4, 6, 8].map(facing_key).into_iter().collect();
        assert_eq!(keys, [Ok("down"), Ok("left"), Ok("right"), Ok("up")]);
        assert!(facing_key(5).is_err());
    }

    #[test]
    fn a_talk_or_menu_checkpoint_presses_its_key_and_waits_before_the_checkpoint() {
        let scripts = scripts_dir();
        let script = |name: &str| {
            let save = SaveGolden {
                name: name.to_owned(),
                folder: "unscripted".to_owned(),
                dir: PathBuf::from("x"),
            };
            save_golden_script(&save, &scripts).unwrap().steps
        };
        let load = script("a_static");
        let hold = DEFAULT_TAP_HOLD_MS;
        let tail = |steps: &[Op]| steps[load.len() - 1..steps.len() - 1].to_vec();
        let talk = script("a_Lady_talk3");
        assert_eq!(talk[..load.len() - 1], load[..load.len() - 1]);
        let press = [
            Op::Tap("z".to_owned(), hold),
            Op::Wait(SAVE_GOLDEN_TALK_WAIT_MS),
        ];
        assert_eq!(
            tail(&talk),
            press.iter().cloned().cycle().take(6).collect::<Vec<_>>()
        );
        let menu = script("a_menu");
        assert_eq!(
            tail(&menu),
            [
                Op::Tap("x".to_owned(), hold),
                Op::Wait(SAVE_GOLDEN_MENU_WAIT_MS)
            ]
        );
        for steps in [&talk, &menu] {
            let Some(Op::Checkpoint(spec)) = steps.last() else {
                panic!("a checkpoint ends the script");
            };
            assert_eq!(spec.class, SceneClass::Text);
        }
        // A step reads the save's facing: without the save it is refused, not guessed.
        let save = SaveGolden {
            name: "a_step".to_owned(),
            folder: "unscripted".to_owned(),
            dir: PathBuf::from("x"),
        };
        assert!(save_golden_script(&save, &scripts).is_err());
    }

    #[test]
    fn a_checkpoint_needs_a_native_frame_or_burst_to_have_goldens() {
        let root = catalog_root("catalog_goldens", &[("wolf_game", &["a_static"])]);
        let dir = root.0.join("wolf_game/save_goldens/a_static");
        assert!(!has_golden(&dir, "a_static"));
        std::fs::write(dir.join("a_static.png"), b"").unwrap();
        assert!(has_golden(&dir, "a_static"));
    }

    #[test]
    fn the_shipped_load_scripts_seed_a_save_and_keep_their_goldens_apart() {
        for (alias, checkpoints) in [
            ("sample_load", 5),
            ("v3_load", 5),
            // The title, the slot list, the arrival on map 190, the state after its autorun
            // transfer, the free map, the hero moved and the menu.
            ("v300_utf8_load", 7),
            // The same four checkpoints up to the transfer, then one after each of five `z` presses and a `down`.
            ("v300_utf8_load_z", 10),
        ] {
            // Only the sample's scripts are shipped; the others are read from the private folder when it is there.
            let Some(script) = read_script(alias) else {
                assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
                continue;
            };
            assert_eq!(script.seed_save.as_deref(), Some("load_seed"), "{alias}");
            // The `z` script keeps its goldens apart from v300_utf8_load's.
            let goldens = if alias == "v300_utf8_load_z" {
                "goldens_load_z"
            } else {
                "goldens_load"
            };
            assert_eq!(script.goldens_dir.as_deref(), Some(goldens), "{alias}");
            let count = script
                .steps
                .iter()
                .filter(|op| matches!(op, Op::Checkpoint(_)))
                .count();
            assert_eq!(count, checkpoints, "{alias}");
        }
    }

    #[test]
    fn the_engine_seed_scripts_are_the_load_scripts_from_another_seed() {
        for alias in ["sample_load", "v3_load", "v300_utf8_load"] {
            let (Some(base), Some(engine)) =
                (read_script(alias), read_script(&format!("{alias}_eng")))
            else {
                assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
                continue;
            };
            assert_eq!(engine.seed_save.as_deref(), Some("seeds_engine"), "{alias}");
            assert_eq!(
                engine.goldens_dir.as_deref(),
                Some("goldens_load_eng"),
                "{alias}"
            );
            // The same steps at the same ticks: the two runs differ in the seed alone.
            assert_eq!(plan_rows(&engine), plan_rows(&base), "{alias}");
            assert_eq!(
                target_folder(&format!("{alias}_eng")),
                target_folder(alias),
                "{alias}"
            );
        }
    }

    #[test]
    fn the_transfer_seed_scripts_land_on_another_map_from_their_own_seed() {
        for alias in ["sample_load", "v3_load", "v300_utf8_load"] {
            let (Some(base), Some(xfer)) =
                (read_script(alias), read_script(&format!("{alias}_xfer")))
            else {
                assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
                continue;
            };
            assert_eq!(xfer.seed_save.as_deref(), Some("seeds_xfer"), "{alias}");
            assert_eq!(
                xfer.goldens_dir.as_deref(),
                Some("goldens_load_xfer"),
                "{alias}"
            );
            assert_eq!(
                target_folder(&format!("{alias}_xfer")),
                target_folder(alias),
                "{alias}"
            );
            // The Sample and v3 plans are the load scripts' (the saved map is another one, the steps
            // are the same); the UTF-8 3.x game's load no longer runs an autorun transfer and a dialogue, so it
            // has its own: the title, the slot list, the load, a few ticks on, the walk and the menu.
            if alias == "v300_utf8_load" {
                let count = |script: &Script, f: fn(&Op) -> bool| {
                    script.steps.iter().filter(|op| f(op)).count()
                };
                assert_eq!(count(&xfer, |op| matches!(op, Op::Checkpoint(_))), 6);
                assert_eq!(count(&xfer, |op| matches!(op, Op::Oracle(_))), 1);
                assert_eq!(xfer.release_latency_ticks, base.release_latency_ticks);
            } else {
                assert_eq!(plan_rows(&xfer), plan_rows(&base), "{alias}");
            }
        }
    }

    #[test]
    fn the_seed_is_read_from_the_save_folder_of_the_seed_save() {
        let scratch = Scratch::new("seed_read");
        seed_folder(
            &scratch,
            &[
                ("SaveData01.sav", b"one"),
                ("System.sav", b"sys"),
                ("Other.txt", b"no"),
            ],
        );
        let seed = SeedSave::load(&scratch.0, &seeded_script())
            .unwrap()
            .unwrap();
        let names: Vec<_> = seed.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["SaveData01.sav", "System.sav"]);
        assert_eq!(seed.bytes("SaveData01.sav"), Some(&b"one"[..]));
        assert_eq!(seed.dir, scratch.0.join("seed/Save"));
        // The in-memory saves hold them under the names the game reads.
        let saves = seeded_saves(Some(&seed));
        assert_eq!(saves.file("Save/System.sav"), Some(b"sys".to_vec()));
        assert_eq!(saves.file("Save/Other.txt"), None);
        assert_eq!(seeded_saves(None).file("Save/System.sav"), None);
    }

    #[test]
    fn the_seeded_saves_show_in_a_listing_of_the_save_folder() {
        let scratch = Scratch::new("seed_listing");
        seed_folder(
            &scratch,
            &[("SaveData01.sav", b"one"), ("System.sav", b"sys")],
        );
        let seed = SeedSave::load(&scratch.0, &seeded_script())
            .unwrap()
            .unwrap();
        let options = options_with_tape(None);
        let saves = seeded_saves(Some(&seed));
        let (host, _) = start_host(&blank_project(), saves, &options, None).unwrap();
        let listed = host.events.world.strings.list_folder("Save").unwrap();
        assert_eq!(listed, ["SaveData01.sav", "System.sav"]);
    }

    #[test]
    fn a_seed_of_system_sav_alone_is_refused_and_no_key_is_no_seed() {
        let plain = script_of("[[step]]\nwait_ms = 1\n");
        assert!(SeedSave::load(Path::new("."), &plain).unwrap().is_none());
        let scratch = Scratch::new("seed_refused");
        assert!(
            SeedSave::load(&scratch.0, &seeded_script()).is_err(),
            "no folder"
        );
        seed_folder(&scratch, &[("System.sav", b"sys")]);
        assert!(
            SeedSave::load(&scratch.0, &seeded_script()).is_err(),
            "no save"
        );
    }

    /// The names `SeedSave::load` reads out of a seed folder holding `files`, checked against the in-memory saves.
    fn loaded_seed_names(tag: &str, files: &[(&str, &[u8])]) -> Vec<String> {
        let scratch = Scratch::new(tag);
        seed_folder(&scratch, files);
        let seed = SeedSave::load(&scratch.0, &seeded_script())
            .unwrap()
            .unwrap();
        let saves = seeded_saves(Some(&seed));
        for (name, bytes) in &seed.files {
            assert_eq!(saves.file(&format!("Save/{name}")).as_ref(), Some(bytes));
        }
        seed.files.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn a_seed_of_numbered_saves_alone_is_read() {
        let names = loaded_seed_names("seed_numbered", &[("SaveData01.sav", b"one")]);
        assert_eq!(names, ["SaveData01.sav"]);
    }

    #[test]
    fn every_sav_file_of_a_seed_without_system_sav_is_read() {
        let names = loaded_seed_names(
            "seed_other_system",
            &[
                ("SystemData.sav", b"sys"),
                ("SaveData01.sav", b"one"),
                ("GalleryData.sav", b"cg"),
                ("Other.txt", b"no"),
            ],
        );
        assert_eq!(
            names,
            ["GalleryData.sav", "SaveData01.sav", "SystemData.sav"]
        );
    }

    #[test]
    fn a_seed_folder_without_any_sav_file_is_refused() {
        let scratch = Scratch::new("seed_empty");
        std::fs::create_dir_all(scratch.0.join("seed/Save")).unwrap();
        let error = SeedSave::load(&scratch.0, &seeded_script()).unwrap_err();
        assert!(error.contains("*.sav"), "{error}");
    }

    #[test]
    fn the_seed_in_the_saves_is_not_the_engines_own_save() {
        // A save the engine wrote itself is what the oracle compares; the seed's bytes, which
        // are what the game started with, are not.
        let bytes = SaveData {
            variables: store(0),
            ..SaveData::default()
        }
        .to_bytes();
        let seed = SeedSave {
            dir: PathBuf::new(),
            files: vec![("SaveData01.sav".to_owned(), bytes.clone())],
        };
        let saves = seeded_saves(Some(&seed));
        let (variables, snapshot) = engine_variables(
            &store(13),
            &saves,
            "SaveData01.sav",
            Some(&seed),
            WolfEncoding::ShiftJis,
        );
        assert!(!snapshot);
        assert_eq!(variables.globals.get(&7), Some(&13));
        // The same bytes without a seed are the engine's own save.
        let (_, snapshot) = engine_variables(
            &store(13),
            &saves,
            "SaveData01.sav",
            None,
            WolfEncoding::ShiftJis,
        );
        assert!(snapshot);
        // A file the engine wrote over the seed's is.
        let wrote = SaveData {
            variables: store(5),
            ..SaveData::default()
        };
        assert!(saves.write("Save/SaveData01.sav", &wrote.to_bytes()));
        let (variables, snapshot) = engine_variables(
            &store(13),
            &saves,
            "SaveData01.sav",
            Some(&seed),
            WolfEncoding::ShiftJis,
        );
        assert!(snapshot);
        assert_eq!(variables.globals.get(&7), Some(&5));
    }

    #[test]
    fn results_json_lists_the_largest_clusters_and_the_slack() {
        let mut outcome = scored("sample", "05_main_menu", 97.0);
        outcome.clusters = [900, 15, 700, 500, 19, 400, 300, 200, 100, 50]
            .iter()
            .enumerate()
            .map(|(i, &pixels)| {
                let at = u32::try_from(i).unwrap() * 10;
                (pixels, (at, at, at + 5, at + 6))
            })
            .collect();
        outcome.class_mask = Some(PathBuf::from("renders/diff/05_main_menu_gold_mask.png"));
        let text = results_json(&[outcome], 45, None);
        assert_eq!(
            text.lines()
                .filter(|line| line.contains("\"name\""))
                .count(),
            1
        );
        assert!(text.contains("\"tick_slack\":45"), "{text}");
        assert!(
            text.contains(
                "\"clusters\":[[900,0,0,5,6],[700,20,20,25,26],[500,30,30,35,36],[400,50,50,55,56],\
                 [300,60,60,65,66],[200,70,70,75,76],[100,80,80,85,86],[50,90,90,95,96]]"
            ),
            "{text}"
        );
        assert!(
            text.contains("\"class_mask\":\"renders/diff/05_main_menu_gold_mask.png\""),
            "{text}"
        );
    }

    /// An outcome that scored `similarity`.
    fn scored(target: &str, name: &str, similarity: f64) -> Outcome {
        let verdict = if similarity >= 98.0 {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        Outcome {
            target: target.to_owned(),
            name: name.to_owned(),
            class: SceneClass::Static,
            result: Ok(Score {
                total: 100,
                volatile: 0,
                exact_misses: 0,
                forgiven: 0,
                misses: 0,
                similarity,
                exact_similarity: similarity,
                judged_percent: 100.0,
                verdict,
            }),
            masked: None,
            mask: None,
            engine_at: String::new(),
            save_folder: None,
            best_run: None,
            probe: None,
            cluster_lines: Vec::new(),
            clusters: Vec::new(),
            class_mask: None,
            burst: None,
            last_frame_similarity: None,
            engine_frame: None,
            native_frame: None,
            worst_tile: None,
        }
    }

    // ---- bursts ----

    /// A scratch folder that goes away with the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("golden_compare_{test}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A black 32 x 32 frame with the white 4 x 4 block number `mark`.
    fn marked(mark: u32) -> image::RgbaImage {
        let mut image = image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 255]));
        for y in (mark / 8) * 4..(mark / 8) * 4 + 4 {
            for x in (mark % 8) * 4..(mark % 8) * 4 + 4 {
                image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        image
    }

    /// Writes a checkpoint's native side under `root`: `NAME.png` (the last frame) and a burst of
    /// frames showing `marks`, counters `first_counter..`, `window_ms` long.
    fn write_burst(
        root: &Path,
        name: &str,
        marks: &[u32],
        first_counter: Option<i64>,
        window_ms: u32,
    ) {
        write_burst_spaced(root, name, marks, first_counter, window_ms, 33);
    }

    /// [`write_burst`] with a frame every `spacing_ms`; the request is at the last frame.
    fn write_burst_spaced(
        root: &Path,
        name: &str,
        marks: &[u32],
        first_counter: Option<i64>,
        window_ms: u32,
        spacing_ms: u64,
    ) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rows = Vec::new();
        for (i, &mark) in marks.iter().enumerate() {
            let present = 100 + i as u64;
            marked(mark)
                .save(dir.join(format!("frame_{present:06}.png")))
                .unwrap();
            let counter = first_counter.map_or("null".to_owned(), |c| (c + i as i64).to_string());
            rows.push(format!(
                "[{present}, {}, {counter}]",
                1_000 + spacing_ms * i as u64
            ));
        }
        std::fs::write(
            dir.join("burst.json"),
            format!(
                "{{\"request_ms\": {}, \"window_ms\": {window_ms}, \"frames\": [{}]}}",
                1_000 + spacing_ms * (marks.len() as u64 - 1),
                rows.join(", ")
            ),
        )
        .unwrap();
        marked(marks[marks.len() - 1])
            .save(root.join(format!("{name}.png")))
            .unwrap();
    }

    fn script_of(text: &str) -> Script {
        parse_script(text).unwrap()
    }

    #[test]
    fn the_checkpoint_ticks_are_the_plan_rows_checkpoints() {
        let script = script_of(
            "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 3\ntap_hold_ms = 100\n[[step]]\nwait_ms = 1000\n\
             [[step]]\ncheckpoint = \"a\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n[[step]]\ncheckpoint = \"b\"\n",
        );
        let from_rows: Vec<u64> = plan_rows(&script)
            .iter()
            .filter(|(_, row)| row.starts_with("checkpoint"))
            .map(|&(tick, _)| u64::from(tick))
            .collect();
        assert_eq!(checkpoint_ticks(&script), from_rows);
        assert_eq!(from_rows.len(), 2);
    }

    #[test]
    fn a_checkpoints_taps_are_held_when_the_wait_after_them_can_give_the_slack_back() {
        // 45 updates a second: 2500 ms is 112 ticks, 400 ms is 18, 3000 ms is 135.
        let script = script_of(
            "native_ups = 45.0\ntap_hold_ms = 100\n\
             [[step]]\ncheckpoint = \"a\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 2500\n\
             [[step]]\ncheckpoint = \"b\"\n[[step]]\ntap = \"down\"\n[[step]]\nwait_ms = 400\n\
             [[step]]\ncheckpoint = \"c\"\n[[step]]\nkey_down = \"down\"\n[[step]]\nwait_ms = 3000\n\
             [[step]]\ncheckpoint = \"d\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n",
        );
        let (holds, gives) = input_holds(&script, |name| name != "d", 45);
        // `a`: held, its wait (op 2) gives 45 ticks back. `b`: the wait is too short. `c`: a key
        // goes down, not a tap. `d` has no burst.
        assert_eq!(holds.into_iter().collect::<Vec<_>>(), [0]);
        assert_eq!(gives.into_iter().collect::<Vec<_>>(), [(2, 45)]);
    }

    #[test]
    fn a_held_window_takes_the_main_passs_frames_up_to_the_plan_tick_and_the_shadow_passs_after() {
        let scratch = Scratch::new("held");
        write_burst(&scratch.0, "a", &[1, 2], None, 3000);
        let script = script_of(
            "native_ups = 45.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let held: BTreeSet<String> = ["a".to_owned()].into();
        let mut collector = Collector::plan_held(&script, &scratch.0, &scratch.0, 5, &held);
        let (t_c, hi) = (collector.windows[0].t_c, collector.windows[0].hi);
        assert!(collector.wants(t_c) && collector.wants(hi));
        assert!(!collector.wants_after(t_c) && collector.wants_after(t_c + 1));
        let frame = std::sync::Arc::new(marked(1));
        // The main pass's frames after the plan tick are dropped, and its last tick does not close
        // the window: the shadow pass's frames still have to come.
        collector.record(t_c, &frame);
        collector.record(t_c + 1, &frame);
        collector.record(hi, &frame);
        assert_eq!(collector.windows.len(), 1);
        assert_eq!(collector.windows[0].searched.pushed(), 1);
        collector.record_after(t_c + 1, &std::sync::Arc::new(marked(2)));
        assert_eq!(collector.windows[0].searched.pushed(), 2);
        assert_eq!(collector.last_held_tick(), Some(hi));
    }

    #[test]
    fn a_window_renders_the_motion_span_and_the_slack_before_the_plan_tick_and_the_slack_after() {
        let scratch = Scratch::new("window");
        write_burst(&scratch.0, "a", &[1, 2], None, 3000);
        let script = script_of(
            "native_ups = 45.0\n[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\nscore_ms = 1200\n[[step]]\ncheckpoint = \"nope\"\n",
        );
        let collector = Collector::plan(&script, &scratch.0, &scratch.0, 45);
        // 5000 ms at 45 Hz is tick 225. The best tick is searched in the slack each side of it
        // (`score_ms` is read and ignored); the ticks of the last second before the search window
        // (45 at 45 Hz) are rendered too, for the motion check only. A burst-less checkpoint has no window.
        let window = &collector.windows[0];
        assert_eq!(
            (window.t_c, window.lo, window.search_lo, window.hi),
            (225, 225 - 45 - 45, 225 - 45, 225 + 45)
        );
        assert_eq!(collector.windows.len(), 1);
        assert!(
            !collector.wants(window.lo - 1)
                && collector.wants(window.lo)
                && collector.wants(window.hi)
        );
        assert!(!collector.wants(window.hi + 1));
        // The window never starts before the first tick.
        let early = Collector::plan(
            &script_of("[[step]]\nwait_ms = 100\n[[step]]\ncheckpoint = \"a\"\n"),
            &scratch.0,
            &scratch.0,
            45,
        );
        assert_eq!(early.windows[0].lo, 0);
    }

    /// Feeds frames showing `shown(tick)` for every tick of every window, as the replay does.
    fn replay_marks(collector: &mut Collector, last_tick: u64, shown: impl Fn(u64) -> u32) {
        for tick in 0..=last_tick {
            if collector.wants(tick) {
                collector.record(tick, &std::sync::Arc::new(marked(shown(tick))));
            }
        }
        collector.finish();
    }

    /// `replay_marks` with every engine frame at twice the burst's size.
    fn replay_doubled(collector: &mut Collector, last_tick: u64, mark: u32) {
        let doubled = std::sync::Arc::new(golden_support::resample(&marked(mark), (64, 64), false));
        for tick in 0..=last_tick {
            if collector.wants(tick) {
                collector.record(tick, &doubled);
            }
        }
        collector.finish();
    }

    #[test]
    fn a_native_window_of_another_size_but_the_same_aspect_is_scored_resampled() {
        let scratch = Scratch::new("resampled");
        write_burst(&scratch.0, "a", &[25, 25, 25], Some(500), 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        replay_doubled(&mut collector, 80, 25);
        let found = collector.results[0].take().unwrap().unwrap();
        assert_eq!(found.score.verdict, Verdict::Pass);
        assert_eq!(found.engine.dimensions(), (32, 32));
        assert_eq!(found.report.scale, Some((1.0, 0.5)));
    }

    #[test]
    fn a_native_window_of_another_aspect_is_not_scored() {
        let scratch = Scratch::new("aspect");
        write_burst(&scratch.0, "a", &[25, 25], Some(500), 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        let wide = std::sync::Arc::new(golden_support::resample(&marked(25), (64, 32), false));
        for tick in 0..=80 {
            if collector.wants(tick) {
                collector.record(tick, &wide);
            }
        }
        collector.finish();
        let why = collector.results[0].take().unwrap().err().unwrap();
        assert!(why.contains("differ in size"), "{why}");
    }

    #[test]
    fn a_checkpoint_is_scored_by_the_best_engine_tick_against_the_last_native_frame() {
        let scratch = Scratch::new("pair");
        // Native frames show marks 20..26 at counters 500..506; the last frame (mark 25) is the checkpoint.
        write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        // The engine reaches the scene 8 ticks late: tick t shows mark t - 43, so mark 25 is at tick 68
        // instead of the plan tick 60.
        replay_marks(&mut collector, 80, |tick| {
            u32::try_from(tick.saturating_sub(43)).unwrap()
        });
        let found = collector.results[0].take().unwrap().unwrap();
        let report = &found.report;
        assert_eq!((report.best_tick, report.tick_offset), (68, 8));
        // The native frame is the last one (present 105, counter 505), which the counters put at the plan tick.
        assert_eq!((report.present, report.counter), (105, Some(505)));
        assert_eq!(
            (report.expected_tick, report.sync_residual),
            (Some(60), Some(8))
        );
        assert_eq!((report.native_frames, report.distinct_native), (6, 6));
        assert_eq!(
            (report.scored_native_frames, report.scored_distinct),
            (1, 1)
        );
        assert!(report.timing_suspect, "8 ticks is more than half of 10");
        assert_eq!(
            (found.score.misses, found.score.verdict),
            (0, Verdict::Pass)
        );
        assert_eq!(found.engine, marked(25));
        assert_eq!(found.native, marked(25));
    }

    #[test]
    fn a_match_farther_than_half_the_slack_from_the_plan_tick_is_flagged() {
        let scratch = Scratch::new("suspect");
        write_burst(&scratch.0, "a", &[10, 11], None, 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        // Mark 11 first shows at tick 66, six ticks from the plan tick 60: more than half of 10.
        replay_marks(&mut collector, 80, |tick| if tick >= 66 { 11 } else { 3 });
        let found = collector.results[0].take().unwrap().unwrap();
        assert_eq!(found.report.tick_offset, 6);
        assert!(found.report.timing_suspect);
        // A burst without counters has no expectation to compare with.
        assert_eq!(
            (found.report.expected_tick, found.report.sync_residual),
            (None, None)
        );
    }

    #[test]
    fn a_static_checkpoint_matches_at_offset_zero_and_a_missing_window_is_an_error() {
        let scratch = Scratch::new("static");
        write_burst(&scratch.0, "a", &[7, 7, 7], Some(1), 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 20);
        replay_marks(&mut collector, 100, |_| 7);
        let found = collector.results[0].take().unwrap().unwrap();
        assert_eq!(
            (
                found.report.tick_offset,
                found.report.distinct_native,
                found.report.distinct_engine
            ),
            (0, 1, 1)
        );
        assert_eq!(found.score.similarity, 100.0);
        // The replay stopped before the window opened: nothing to score.
        let mut never = Collector::plan(&script, &scratch.0, &scratch.0, 20);
        never.finish();
        assert!(never.results[0].take().unwrap().is_err());
    }

    #[test]
    fn a_checkpoint_without_a_burst_has_no_result_and_keeps_the_single_frame_rule() {
        let scratch = Scratch::new("plain");
        marked(1).save(scratch.0.join("a.png")).unwrap();
        let script = script_of("[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 45);
        assert!(collector.windows.is_empty() && !collector.wants(60));
        collector.finish();
        assert!(collector.results[0].is_none());
        // Its number is the plain score of the engine frame at the plan tick.
        let golden = image::open(scratch.0.join("a.png")).unwrap().to_rgba8();
        let volatile = volatile_mask(&golden, &[]);
        let (burstless, _) = score_with(&marked(2), &golden, &volatile).unwrap();
        let (today, _) = golden_support::score(&marked(2), &golden, &[]).unwrap();
        assert_eq!(burstless, today);
    }

    #[test]
    fn score_ms_is_still_read_and_checked_but_moves_nothing() {
        for ok in [
            "score_ms = 800\n[[step]]\ncheckpoint = \"a\"\n[[step]]\ncheckpoint = \"b\"\nscore_ms = 1200\n",
            "[[step]]\ncheckpoint = \"a\"\n",
        ] {
            assert!(parse_script(ok).is_ok(), "{ok:?}");
        }
        for bad in [
            "score_ms = 0\n",
            "score_ms = 40000\n",
            "score_ms = \"x\"\n",
            "[[step]]\ncheckpoint = \"a\"\nscore_ms = 0\n",
        ] {
            assert!(parse_script(bad).is_err(), "{bad:?}");
        }
        // score_ms is read for compatibility and moves nothing: the window is the slack each side.
        let scratch = Scratch::new("score_window");
        write_burst(&scratch.0, "b", &[1, 2], None, 3000);
        let collector = Collector::plan(
            &script_of("[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"b\"\nscore_ms = 1200\n"),
            &scratch.0,
            &scratch.0,
            10,
        );
        assert_eq!(collector.windows[0].search_lo, 300 - 10);
    }

    /// A 3 s burst with a frame every 100 ms: twenty-five of mark 5, then five of mark 9 (the last
    /// 500 ms, the final frame). At 60 Hz the plan tick is 300.
    fn history_burst(scratch: &Scratch, engine_shows: impl Fn(u64) -> u32) -> BurstMatch {
        let marks: Vec<u32> = (0..30).map(|i| if i < 25 { 5 } else { 9 }).collect();
        write_burst_spaced(&scratch.0, "a", &marks, None, 3000, 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        replay_marks(&mut collector, 320, engine_shows);
        collector.results[0].take().unwrap().unwrap()
    }

    #[test]
    fn early_frames_that_match_the_engine_do_not_save_a_final_frame_that_does_not() {
        let scratch = Scratch::new("final_only");
        // The scene was still changing: the burst's history shows what the engine shows (mark 5), the
        // final frame (the golden) does not. Only the final frame counts, so the checkpoint fails.
        let found = history_burst(&scratch, |_| 5);
        assert_eq!(found.native, marked(9));
        assert_eq!(found.report.present, 129);
        assert_eq!(
            (
                found.report.native_frames,
                found.report.distinct_native,
                found.report.scored_native_frames,
                found.report.scored_distinct
            ),
            (30, 2, 1, 1)
        );
        assert_eq!(found.score.verdict, Verdict::Fail);
        assert!(found.score.similarity < 98.0, "{}", found.score.similarity);
        // The engine side absorbs timing: showing the final frame's mark five ticks late is a pass at offset 5.
        let late = history_burst(&scratch, |tick| if tick < 305 { 5 } else { 9 });
        assert_eq!(late.score.verdict, Verdict::Pass);
        assert_eq!(late.report.tick_offset, 5);
    }

    /// The report of a burst scored for settledness: a script of one checkpoint `a` of `class`,
    /// `top` before the steps and `per` after the checkpoint line, the engine showing the last mark.
    fn settled_report(
        scratch: &Scratch,
        (top, class, per): (&str, &str, &str),
        marks: &[u32],
        spacing_ms: u64,
    ) -> BurstReport {
        write_burst_spaced(&scratch.0, "a", marks, None, 3000, spacing_ms);
        let script = script_of(&format!(
            "native_ups = 60.0\n{top}[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\nclass = \"{class}\"\n{per}"
        ));
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
        let last = marks[marks.len() - 1];
        replay_marks(&mut collector, 320, |_| last);
        collector.results[0].take().unwrap().unwrap().report
    }

    #[test]
    fn a_static_burst_has_been_settled_for_its_whole_length_and_is_not_flagged() {
        let scratch = Scratch::new("settled_static");
        // Four equal frames a second apart: no frame differs from the final one, so the scene has been
        // settled for as long as the burst reaches back (the oldest frame is 3000 ms before the request).
        let report = settled_report(&scratch, ("", "static", ""), &[7, 7, 7, 7], 1000);
        assert_eq!((report.settled_ms, report.unsettled), (3000, false));
        assert_eq!(report.settled_kind, SettledKind::Still);
    }

    #[test]
    fn an_idle_loop_is_a_cycle_and_is_not_flagged_but_a_fade_is() {
        let scratch = Scratch::new("settled_cycle");
        // Two phases of 700 ms against a settle_ms of 1000: never unchanged for long enough, but the
        // final phase recurs 1400 ms earlier.
        let cycle = settled_report(
            &scratch,
            ("settle_ms = 1000\n", "static", ""),
            &[5, 9, 5, 9, 5],
            700,
        );
        assert_eq!(
            (cycle.settled_kind, cycle.settled_ms, cycle.unsettled),
            (SettledKind::Cycle, 700, false)
        );
        // Every frame a new picture (a fade): the final state is seen nowhere earlier.
        let fade = settled_report(
            &scratch,
            ("settle_ms = 1000\n", "text", ""),
            &[1, 2, 3, 4, 5, 6],
            100,
        );
        assert_eq!((fade.settled_kind, fade.unsettled), (SettledKind::No, true));
        // settle_ms = 0 exempts the fade from the flag but still reports it as not settled.
        let exempt = settled_report(&scratch, ("", "text", "settle_ms = 0\n"), &[1, 2, 3], 100);
        assert_eq!(
            (exempt.settled_kind, exempt.unsettled),
            (SettledKind::No, false)
        );
    }

    #[test]
    fn a_late_change_gives_the_age_of_the_last_differing_frame() {
        let scratch = Scratch::new("settled_late");
        // Frames every 100 ms; the last two show mark 9. The newest frame that differs from the final
        // one is the fourth, 200 ms before the request.
        let marks = [5, 5, 5, 5, 9, 9];
        let report = settled_report(&scratch, ("", "static", ""), &marks, 100);
        assert_eq!((report.settled_ms, report.unsettled), (200, true));
        // A change on the very last frame but one.
        let report = settled_report(&scratch, ("", "text", ""), &[5, 5, 5, 9], 100);
        assert_eq!(report.settled_ms, 100);
    }

    #[test]
    fn only_static_and_text_checkpoints_are_flagged_unsettled() {
        let scratch = Scratch::new("settled_class");
        let marks = [5, 5, 5, 5, 9, 9];
        let flagged: Vec<bool> = ["static", "text", "light", "particles"]
            .iter()
            .map(|class| settled_report(&scratch, ("", class, ""), &marks, 100).unsettled)
            .collect();
        assert_eq!(flagged, [true, true, false, false]);
        // The settled time is reported for every class.
        assert_eq!(
            settled_report(&scratch, ("", "particles", ""), &marks, 100).settled_ms,
            200
        );
    }

    #[test]
    fn settle_ms_is_a_script_key_with_a_checkpoint_override_and_defaults_to_500() {
        let plain = script_of("[[step]]\ncheckpoint = \"a\"\n");
        assert_eq!(plain.settle_ms, 500);
        let script = script_of(
            "settle_ms = 800\n[[step]]\ncheckpoint = \"a\"\n[[step]]\ncheckpoint = \"b\"\nsettle_ms = 1200\n",
        );
        let ms: Vec<u32> = script
            .steps
            .iter()
            .filter_map(|op| match op {
                Op::Checkpoint(spec) => Some(script.settle_ms_of(spec)),
                _ => None,
            })
            .collect();
        assert_eq!((script.settle_ms, ms), (800, vec![800, 1200]));
        for bad in [
            "settle_ms = -1\n",
            "settle_ms = 40000\n",
            "settle_ms = \"x\"\n",
            "[[step]]\ncheckpoint = \"a\"\nsettle_ms = 40000\n",
        ] {
            assert!(parse_script(bad).is_err(), "{bad:?}");
        }
        // The flag compares against it: settled for 200 ms is unsettled at 201 and settled at 200.
        let scratch = Scratch::new("settle_override");
        let marks = [5, 5, 5, 5, 9, 9];
        let flag = |top: &str, per: &str| {
            settled_report(&scratch, (top, "static", per), &marks, 100).unsettled
        };
        assert!(!flag("settle_ms = 200\n", ""));
        assert!(flag("settle_ms = 201\n", ""));
        assert!(
            !flag("", "settle_ms = 100\n"),
            "the checkpoint's key wins over the default"
        );
        assert!(!flag("settle_ms = 5000\n", "settle_ms = 200\n"));
    }

    #[test]
    fn a_settle_ms_of_zero_switches_the_unsettled_flag_off() {
        let scratch = Scratch::new("settle_zero");
        // The scene changed 200 ms before the request: settled_ms is still reported.
        let marks = [5, 5, 5, 5, 9, 9];
        let report =
            |top: &str, per: &str| settled_report(&scratch, (top, "static", per), &marks, 100);
        assert_eq!(
            (
                report("", "settle_ms = 0\n").unsettled,
                report("", "settle_ms = 0\n").settled_ms
            ),
            (false, 200)
        );
        assert!(
            !report("settle_ms = 0\n", "").unsettled,
            "a script-wide 0 exempts every checkpoint"
        );
        assert!(
            report("settle_ms = 0\n", "settle_ms = 1000\n").unsettled,
            "a checkpoint's own value wins"
        );
        assert!(!report("settle_ms = 1000\n", "settle_ms = 0\n").unsettled);
        assert!(report("", "").unsettled, "the default still flags it");
    }

    /// Native marks 20..26 at counters 500..506 (a frame every 33 ms, the last one the checkpoint).
    fn counter_burst(
        scratch: &Scratch,
        slack: u32,
        engine_shows: impl Fn(u64) -> u32,
    ) -> BurstMatch {
        write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, slack);
        replay_marks(&mut collector, 120, engine_shows);
        collector.results[0].take().unwrap().unwrap()
    }

    #[test]
    fn an_engine_in_step_with_the_native_scene_agrees_on_every_frame_of_the_last_second() {
        let scratch = Scratch::new("motion_lockstep");
        // Tick t shows mark t - 43: the engine plays the same sequence 8 ticks late, frame for frame.
        let found = counter_burst(&scratch, 10, |tick| {
            u32::try_from(tick.saturating_sub(43)).unwrap()
        });
        let report = &found.report;
        assert_eq!(report.best_tick, 68);
        assert_eq!(report.motion_agreement, Some(100.0));
        assert_eq!(report.motion_skipped, 0);
        let (worst, _) = report.motion_worst.unwrap();
        assert_eq!(worst, 100.0);
    }

    #[test]
    fn an_engine_that_plays_the_sequence_at_another_pace_agrees_on_fewer_frames() {
        let scratch = Scratch::new("motion_shifted");
        // The engine advances one mark every two ticks: it shows mark 25 only from tick 73, and the
        // frames before it do not line up with the native ones.
        let found = counter_burst(&scratch, 20, |tick| {
            if tick < 63 {
                20
            } else {
                (20 + u32::try_from(tick - 63).unwrap() / 2).min(25)
            }
        });
        let report = &found.report;
        assert_eq!(report.best_tick, 73);
        let agreement = report.motion_agreement.unwrap();
        assert!((agreement - 100.0 * 2.0 / 6.0).abs() < 1e-9, "{agreement}");
        assert_eq!(report.motion_skipped, 0);
        let (worst, age) = report.motion_worst.unwrap();
        assert!(worst < 98.0, "{worst}");
        // The first lowest frame is the oldest of the burst (165 ms before the request).
        assert_eq!(age, 165);
        // The verdict itself does not depend on the motion: the best tick matches the final frame.
        assert_eq!(found.score.verdict, Verdict::Pass);
    }

    #[test]
    fn a_small_slack_does_not_skip_motion_frames_because_the_span_is_rendered_anyway() {
        let scratch = Scratch::new("motion_span");
        // On time (mark 25 at the plan tick 60), slack 2: the search window is ticks 58..62, but the
        // frames expected at ticks 55, 56 and 57 are rendered for the motion check, so none is skipped.
        let found = counter_burst(&scratch, 2, |tick| {
            u32::try_from(tick.saturating_sub(35)).unwrap()
        });
        let report = &found.report;
        assert_eq!(report.best_tick, 60);
        assert_eq!(
            (report.motion_skipped, report.motion_agreement),
            (0, Some(100.0))
        );
        // The report describes the searched window, not the span.
        assert_eq!((report.window, report.engine_ticks), ((58, 62), 5));
    }

    #[test]
    fn a_motion_frame_before_the_first_tick_is_skipped_and_counted() {
        let scratch = Scratch::new("motion_before_start");
        write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
        // 50 ms at 60 Hz is tick 3: the frames 5 and 4 updates before the last one would be ticks -2 and -1.
        let script =
            script_of("native_ups = 60.0\n[[step]]\nwait_ms = 50\n[[step]]\ncheckpoint = \"a\"\n");
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 2);
        replay_marks(&mut collector, 20, |tick| u32::try_from(tick + 22).unwrap());
        let found = collector.results[0].take().unwrap().unwrap();
        assert_eq!(found.report.best_tick, 3);
        assert_eq!(found.report.motion_skipped, 2);
        assert_eq!(found.report.motion_agreement, Some(100.0));
    }

    #[test]
    fn the_extra_motion_ticks_never_decide_the_verdict() {
        let scratch = Scratch::new("motion_not_verdict");
        // The final frame (mark 25) is shown only at ticks 20..40, inside the motion span (plan tick
        // 60, slack 10, search window 50..70) but outside the search window: the checkpoint must fail.
        let found = counter_burst(
            &scratch,
            10,
            |tick| {
                if (20..40).contains(&tick) { 25 } else { 3 }
            },
        );
        assert!(found.report.best_tick >= 50, "{}", found.report.best_tick);
        assert_eq!(found.score.verdict, Verdict::Fail);
        assert_eq!(found.report.window, (50, 70));
        assert_eq!(found.report.engine_ticks, 21);
    }

    #[test]
    fn a_burst_without_counters_aligns_the_frames_by_elapsed_time_at_sixty_ticks_a_second() {
        let scratch = Scratch::new("motion_ms");
        write_burst_spaced(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], None, 3000, 100);
        let script = script_of(
            "native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n",
        );
        let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 40);
        // A mark every 100 ms is every 6 ticks: mark 25 at ticks 60..65, mark 20 at 30..35.
        replay_marks(&mut collector, 120, |tick| {
            (20 + u32::try_from(tick.saturating_sub(30)).unwrap() / 6).min(25)
        });
        let found = collector.results[0].take().unwrap().unwrap();
        assert_eq!(found.report.best_tick, 60);
        assert_eq!(found.report.motion_agreement, Some(100.0));
        assert_eq!(found.report.motion_skipped, 0);
    }

    #[test]
    fn the_results_file_keeps_its_old_fields_and_adds_the_burst_ones() {
        let mut found = scored("sample", "01_title", 98.5);
        found.last_frame_similarity = Some(93.25);
        found.burst = Some(BurstReport {
            best_tick: 244,
            tick_offset: -3,
            expected_tick: Some(270),
            sync_residual: Some(-26),
            present: 254,
            counter: Some(303),
            native_frames: 90,
            distinct_native: 56,
            scored_native_frames: 23,
            scored_distinct: 17,
            engine_ticks: 226,
            distinct_engine: 116,
            window: (90, 315),
            timing_suspect: true,
            settled_ms: 300,
            settled_kind: SettledKind::No,
            unsettled: true,
            motion_agreement: Some(87.5),
            motion_worst: Some((91.25, 480)),
            motion_skipped: 2,
            scale: None,
        });
        found.worst_tile = Some(WorstTile {
            share: 12.5,
            x: 64,
            y: 96,
        });
        found.mask = Some(PathBuf::from("renders/diff/01_title_gold_diff.png"));
        found.engine_at = "tick  396, map 2 (16, 14) Down, step 8 ticks; busy false".to_owned();
        let text = results_json(
            &[found, scored("sample", "02", 97.0)],
            DEFAULT_TICK_SLACK,
            None,
        );
        let first = text.lines().nth(1).unwrap();
        assert!(first.starts_with("{\"target\":\"sample\",\"name\":\"01_title\",\"similarity\":98.50,\"exact_similarity\":98.50,\"judged_percent\":100.0,\"verdict\":\"pass\""), "{first}");
        for field in [
            "\"burst\":true",
            "\"last_frame_similarity\":93.25",
            "\"best_tick\":244",
            "\"tick_offset\":-3",
            "\"expected_tick\":270",
            "\"sync_residual\":-26",
            "\"native_present\":254",
            "\"native_counter\":303",
            "\"native_frames\":90",
            "\"distinct_native_frames\":56",
            "\"engine_ticks\":226",
            "\"distinct_engine_frames\":116",
            "\"timing_suspect\":true",
            "\"scored_native_frames\":23",
            "\"scored_distinct\":17",
            "\"settled_ms\":300",
            "\"settled_kind\":\"no\"",
            "\"unsettled\":true",
            "\"motion_agreement\":87.50",
            "\"motion_worst_similarity\":91.25",
            "\"motion_worst_age_ms\":480",
            "\"motion_skipped\":2",
            "\"worst_tile_share\":12.50",
            "\"worst_tile_x\":64",
            "\"worst_tile_y\":96",
            "\"engine_at\":\"tick  396, map 2 (16, 14) Down, step 8 ticks; busy false\"",
            "\"diff\":\"renders/diff/01_title_gold_diff.png\"",
        ] {
            assert!(first.contains(field), "{field} missing from {first}");
        }
        assert!(text.lines().nth(2).unwrap().contains("\"burst\":false"));
        assert!(!text.lines().nth(2).unwrap().contains("engine_at"));
        assert!(!text.lines().nth(2).unwrap().contains("save_folder"));
        // The old reader still finds the old numbers, not the new similarity-named field.
        assert_eq!(
            baseline(&text),
            [
                ("sample".to_owned(), "01_title".to_owned(), 98.5),
                ("sample".to_owned(), "02".to_owned(), 97.0)
            ]
        );
    }

    #[test]
    fn a_save_checkpoint_says_which_game_it_is_of() {
        let mut found = scored("SampleMapA_static", "SampleMapA_static", 99.0);
        found.save_folder = Some("wolf_game".to_owned());
        let mut broken = scored("SampleMapA_menu", "SampleMapA_menu", 0.0);
        broken.result = Err("no golden frame".to_owned());
        broken.save_folder = Some("wolf_game".to_owned());
        let text = results_json(&[found, broken], DEFAULT_TICK_SLACK, None);
        for row in text.lines().skip(1).take(2) {
            assert!(
                row.contains("\"save_folder\":\"wolf_game\""),
                "no folder in {row}"
            );
            assert!(row.starts_with("{\"target\":\"SampleMapA_"), "{row}");
        }
    }

    #[test]
    fn the_options_take_a_native_folder_and_a_tick_slack() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let plain = parse_options(&args(&[])).unwrap();
        assert_eq!((plain.tick_slack, plain.native_dir), (45, None));
        let set = parse_options(&args(&["--native-dir", "x/y", "--tick-slack", "12"])).unwrap();
        assert_eq!(
            (set.tick_slack, set.native_dir),
            (12, Some(PathBuf::from("x/y")))
        );
        assert!(parse_options(&args(&["--tick-slack", "many"])).is_err());
    }

    #[test]
    fn a_game_folder_runs_under_the_target_name_game() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let set = parse_options(&args(&["--game-dir", "g/x", "--render-dir", "r"])).unwrap();
        assert_eq!(set.targets, vec!["game".to_owned()]);
        assert_eq!(
            (set.game_dir, set.render_dir),
            (Some(PathBuf::from("g/x")), Some(PathBuf::from("r")))
        );
        assert!(parse_options(&args(&["--game-dir"])).is_err());
    }

    #[test]
    fn the_results_file_reads_back_as_a_baseline() {
        let mut outcomes = vec![
            scored("v200", "01_title", 99.583),
            scored("v3", "q\"x", 96.2),
        ];
        outcomes.push(Outcome {
            result: Err("size mismatch: engine 4x4, native 5x5".to_owned()),
            ..scored("sample", "gone", 0.0)
        });
        let text = results_json(&outcomes, DEFAULT_TICK_SLACK, None);
        assert!(text.contains("\"similarity\":99.58"), "{text}");
        assert_eq!(
            baseline(&text),
            [
                ("v200".to_owned(), "01_title".to_owned(), 99.58),
                ("v3".to_owned(), "q\"x".to_owned(), 96.2),
            ],
            "an uncomparable checkpoint has no similarity to compare against"
        );
    }

    #[test]
    fn a_drop_of_more_than_half_a_point_is_a_regression() {
        let before = [
            ("v200".to_owned(), "a".to_owned(), 99.0),
            ("v200".to_owned(), "b".to_owned(), 99.0),
            ("v200".to_owned(), "c".to_owned(), 90.0),
            ("v200".to_owned(), "absent".to_owned(), 99.0),
        ];
        let outcomes = [
            scored("v200", "a", 98.5),  // exactly half a point: allowed
            scored("v200", "b", 98.49), // more than half a point
            scored("v200", "c", 95.0),  // improved
        ];
        let found = regressions(&before, &outcomes);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("v200") && found[0].contains(" b:"),
            "{found:?}"
        );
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

    // ---- rng tape ----

    /// A recorded tape as the capture hook writes it, with fields the replay does not read.
    fn tape_file(dir: &Scratch, version: u32, rolls: &[u32]) -> PathBuf {
        let rows: Vec<String> = rolls
            .iter()
            .map(|v| format!("{{\"c\":1,\"p\":2,\"v\":{v},\"r\":\"0x1\"}}"))
            .collect();
        let path = dir.0.join("rng_tape.json");
        std::fs::write(
            &path,
            format!(
                "{{\"schema_version\":{version},\"rng_fn_va\":\"0x2\",\"initial_seed\":1,\"dropped\":0,\
                 \"rolls\":[{}],\"seeds\":[{{\"c\":0,\"p\":0,\"op\":\"init\",\"v\":1}}]}}",
                rows.join(",")
            ),
        )
        .unwrap();
        path
    }

    fn blank_project() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data")
    }

    fn options_with_tape(tape: Option<&Path>) -> Options {
        let mut options = parse_options(&args(&["--target", "game"])).unwrap();
        options.tape = tape.map(|path| load_rng_tape(path).unwrap());
        options
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    /// The run folder files that date a tape: `latency` ms to attach, presents 100 ms apart.
    fn hook_files(dir: &Scratch, latency: u32) {
        std::fs::write(
            dir.0.join("hook_ready.json"),
            format!("{{\"hook_latency_ms\":{latency}}}"),
        )
        .unwrap();
        std::fs::write(
            dir.0.join("hook_presents.json"),
            "{\"ms\":[1000,1100,1200]}",
        )
        .unwrap();
    }

    #[test]
    fn the_script_starts_at_the_recorded_count_only_when_the_boot_was_watched() {
        let dir = Scratch::new("recorded_start");
        let start = |present: usize, counter: &str| {
            std::fs::write(
                dir.0.join("first_frame.json"),
                format!("{{\"present\":{present},\"ms\":1000}}"),
            )
            .unwrap();
            std::fs::write(
                dir.0.join("hook_presents.json"),
                format!("{{\"ms\":[],\"counter\":[{counter}]}}"),
            )
            .unwrap();
            recorded_start(&dir.0)
        };
        assert_eq!(start(0, "1,2,3"), Some(1), "watched from the first update");
        assert_eq!(
            start(2, "0,0,7,8"),
            Some(7),
            "seen before the first picture"
        );
        assert_eq!(start(0, "19,20"), None, "attached to a running game");
        assert_eq!(start(2, "-1,-1,-1"), None, "no update counter");
        assert_eq!(start(2, "0,0,0"), None, "a counter that never moves");

        let mut options = options_with_tape(None);
        options.native_dir = Some(dir.0.clone());
        start(2, "0,0,7,8");
        assert_eq!(lead_ticks(&options, 4), 3);
        assert_eq!(lead_ticks(&options, 9), 0, "the engine cannot run back");
        options.pre_ticks = Some(2);
        assert_eq!(lead_ticks(&options, 4), 2, "--pre-ticks wins");
        options.pre_ticks = None;
        start(0, "19,20");
        assert_eq!(lead_ticks(&options, 4), NATIVE_SYNC_LAG_TICKS);
    }

    #[test]
    fn a_tape_whose_first_roll_came_after_the_attach_time_holds_the_earlier_rolls() {
        // `tape_file` puts its rolls at present 2, 200 ms after the recorder's first.
        let dir = Scratch::new("tape_start");
        let path = tape_file(&dir, 1, &[42]);
        let held = |path: &Path| load_rng_tape(path).unwrap().held_ticks(60_000);
        assert_eq!(held(&path), 0, "no attach time, no evidence");
        hook_files(&dir, 150);
        assert_eq!(held(&path), 9);
        assert!(load_rng_tape(&path).unwrap().start.contains("150 ms"));
        hook_files(&dir, 200);
        assert_eq!(held(&path), 0, "the first roll was made as it attached");
        assert!(load_rng_tape(&path).unwrap().start.contains("in order"));

        hook_files(&dir, 150);
        let options = options_with_tape(Some(&path));
        let (host, _) = start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
        let random = host.events.world.random();
        random.roll();
        assert_eq!(random.tape_stats(), Some((0, 1, 0)));
        assert_eq!(random.tape_alignment().unwrap().held_rolls, 1);
    }

    #[test]
    fn the_report_says_what_moved_the_tape() {
        let alignment = TapeAlignment {
            held_rolls: 1,
            restores: [(0, Some(3)), (4, Some(1)), (2, Some(2)), (5, None)]
                .map(|(from, to)| TapeRestore { from, to })
                .to_vec(),
        };
        let lines = alignment_lines("start", Some(&alignment));
        assert_eq!(lines.len(), 6);
        assert!(lines[1].starts_with("1 roll(s) took nothing"));
        assert!(lines[2].contains("3 entry(ies) after entry 0 left out"));
        assert!(lines[3].contains("back from entry 4 to entry 1"));
        assert!(lines[5].contains("stays at entry 5"));
        assert_eq!(alignment_lines("start", None), ["start"]);
    }

    /// A blank host waiting on its input box, with `initial` in it.
    fn typing_host(initial: &str) -> EngineHost {
        let mut host = boot(&blank_project(), golden_support::GOLDEN_HOST_LOCALE).unwrap();
        host.text_entry = Some(wolf_host::TextEntry::new(&wolf_core::TextInputRequest {
            max_chars: 20,
            initial: Some(initial.to_owned()),
            cancellable: true,
        }));
        host
    }

    #[test]
    fn a_scripted_key_edits_the_open_input_box_and_not_the_game() {
        let mut host = typing_host("Ed");
        let mut keys = Keys::new(0);
        for key in ["left", "backspace", "z", "space", "up"] {
            press(&mut host, &mut keys, key).unwrap();
        }
        // "d" stays: the cursor went left of it, and no letter or space was typed.
        assert_eq!(host.text_entry.as_ref().unwrap().text(), "d");
        assert_eq!(keys.input, InputSnapshot::default());
        assert!(press(&mut host, &mut keys, "nokey").is_err());
        press(&mut host, &mut keys, "enter").unwrap();
        assert!(host.text_entry.is_none());
        assert_eq!(keys.input, InputSnapshot::default());
        // The box closed: the next press is the game's.
        press(&mut host, &mut keys, "z").unwrap();
        assert!(keys.input.action);

        let mut host = typing_host("Ed");
        press(&mut host, &mut keys, "esc").unwrap();
        assert!(host.text_entry.is_none());
    }

    #[test]
    fn an_opening_box_lets_keys_go() {
        let mut keys = Keys::new(1);
        keys.down("z").unwrap();
        keys.button(MouseButton::Left, true);
        keys.up("down").unwrap();
        keys.release_all();
        assert!(!keys.input.action && !keys.input.mouse.left && keys.input.mouse.inside);
        assert!(keys.releasing.is_empty());
    }

    /// Adds an event that walks at random, with no wait between steps.
    fn add_random_walker(host: &mut EngineHost) {
        let event = wolf_parsers::map::WolfMapEvent {
            id: 90,
            name: wolf_parsers::WolfString::new("walker"),
            x: 8,
            y: 8,
            pages: vec![wolf_parsers::map::WolfEventPage {
                graphic_tile_id: -1,
                graphic_name: wolf_parsers::WolfString::new("CharaChip/Npc.png"),
                direction: 2,
                frame: 0,
                opacity: 255,
                render_mode: 0,
                trigger_type: 0,
                condition_operators: [0x20; 4],
                condition_variables: [0; 4],
                condition_values: [0; 4],
                movement_settings: [3, 3, 0],
                move_type: wolf_core::actor::MOVE_TYPE_RANDOM,
                flags: 0,
                route_flags: 0,
                route: Vec::new(),
                commands: Vec::new(),
                shadow_graphic: 0,
                contact_width: 0,
                contact_height: 0,
                extra_settings: Vec::new(),
            }],
        };
        host.map.events.push(event);
        host.events.reset_actors(&host.map.events);
    }

    /// The walker's position and the frame at every tick of a replay host started with `tape`, and
    /// the tape's `(consumed, total, fallbacks)`.
    fn walk(tape: Option<&Path>) -> (Vec<String>, Option<(usize, usize, usize)>) {
        let options = options_with_tape(tape);
        let (mut host, _) =
            start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
        add_random_walker(&mut host);
        let trail = (0..300)
            .map(|_| {
                host.step();
                host.render();
                let walker = host.events.actors.last().unwrap();
                format!(
                    "{:?} {}",
                    walker.position(),
                    frame_hash(&frame_image(host.presentation()))
                )
            })
            .collect();
        (trail, host.events.world.random().tape_stats())
    }

    #[test]
    fn the_host_locale_option_overrides_the_stamp_and_rejects_other_names() {
        let plain = parse_options(&args(&[])).unwrap();
        assert_eq!(plain.host_locale, None);
        assert_eq!(plain.host.get(), wolf_core::HostLocale::English);
        let set = parse_options(&args(&["--host-locale", "ja"])).unwrap();
        assert_eq!(set.host_locale, Some(wolf_core::HostLocale::Japanese));
        assert!(parse_options(&args(&["--host-locale", "fr"])).is_err());
        assert!(parse_options(&args(&["--host-locale"])).is_err());
    }

    #[test]
    fn a_replay_boots_the_host_its_golden_resolved_to() {
        for locale in [
            wolf_core::HostLocale::English,
            wolf_core::HostLocale::Japanese,
        ] {
            let options = parse_options(&args(&["--target", "game"])).unwrap();
            options.host.set(locale);
            let (host, _) =
                start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
            assert_eq!(host.host_locale(), locale);
        }
    }

    #[test]
    fn a_clock_tape_is_loaded_and_another_schema_refused() {
        let dir = Scratch::new("clock_load");
        let path = dir.0.join("clock_tape.json");
        let write = |version: u32| {
            let text = format!(
                "{{\"schema_version\":{version},\"reader\":\"v3\",\"reads\":[\
                 {{\"c\":-1,\"p\":74,\"s\":29,\"v\":125,\"r\":\"a\",\"n\":0}}]}}"
            );
            std::fs::write(&path, text).unwrap();
        };
        write(1);
        let reading = ClockReading {
            variable: 29,
            value: 125,
            rolls_before: 0,
            update: (-1, 74),
        };
        assert_eq!(
            load_clock_tape(&path).unwrap(),
            ClockTape::new(vec![reading])
        );
        write(2);
        assert!(
            load_clock_tape(&path)
                .unwrap_err()
                .contains("schema_version 2")
        );
        assert!(load_clock_tape(&dir.0.join("absent.json")).is_err());
    }

    #[test]
    fn the_report_says_where_the_replay_left_the_clock_tape() {
        let mut stats = ClockTapeStats {
            used: 2,
            total: 5,
            parted: None,
        };
        assert_eq!(clock_lines(&stats), ["used 2/5 reading(s)"]);
        stats.parted = Some("read 3 (variable 30): why".to_owned());
        assert!(clock_lines(&stats)[1].contains("read 3 (variable 30): why"));
    }

    #[test]
    fn the_clock_tape_option_is_parsed() {
        let set = parse_options(&args(&["--clock-tape", "runs/run1/clock_tape.json"])).unwrap();
        assert_eq!(
            set.clock_tape,
            Some(PathBuf::from("runs/run1/clock_tape.json"))
        );
        assert!(parse_options(&args(&[])).unwrap().clock_tape.is_none());
        assert!(parse_options(&args(&["--clock-tape"])).is_err());
    }

    #[test]
    fn the_rng_tape_option_is_parsed() {
        let set = parse_options(&args(&["--rng-tape", "runs/run1/rng_tape.json"])).unwrap();
        assert_eq!(set.rng_tape, Some(PathBuf::from("runs/run1/rng_tape.json")));
        assert!(parse_options(&args(&[])).unwrap().rng_tape.is_none());
        assert!(parse_options(&args(&["--rng-tape"])).is_err());
    }

    #[test]
    fn a_tape_file_is_loaded_and_another_schema_refused() {
        let dir = Scratch::new("tape_load");
        let tape = load_rng_tape(&tape_file(&dir, 1, &[16_807, 42])).unwrap();
        assert_eq!((tape.rolls, tape.initial_seed), (vec![16_807, 42], Some(1)));
        let error = load_rng_tape(&tape_file(&dir, 2, &[1])).unwrap_err();
        assert!(error.contains("schema_version 2"), "{error}");
        assert!(load_rng_tape(&dir.0.join("absent.json")).is_err());
        std::fs::write(
            dir.0.join("never.json"),
            r#"{"schema_version":1,"initial_seed":null,"rolls":[]}"#,
        )
        .unwrap();
        let never = load_rng_tape(&dir.0.join("never.json")).unwrap();
        assert_eq!((never.rolls.len(), never.initial_seed), (0, None));
    }

    #[test]
    fn a_replay_host_draws_the_recorded_values_then_falls_back() {
        let dir = Scratch::new("tape_values");
        let path = tape_file(&dir, 1, &[1_234_567, 7, 1_999_999_999]);
        let (host, _) = start_host(
            &blank_project(),
            seeded_saves(None),
            &options_with_tape(Some(&path)),
            None,
        )
        .unwrap();
        let random = host.events.world.random();
        let drawn = [random.roll(), random.roll(), random.roll()];
        assert_eq!(drawn, [1_234_567, 7, 1_999_999_999]);
        // The file's initial seed is 1: the fallback generator's first roll.
        assert_eq!(random.roll(), 16_807);
        assert_eq!(random.tape_stats(), Some((3, 3, 1)));
    }

    #[test]
    fn two_replays_of_one_tape_walk_and_draw_alike() {
        let dir = Scratch::new("tape_walk");
        let mut source = wolf_core::SeededRandom::new(1234);
        let rolls: Vec<u32> = (0..2_000)
            .map(|_| wolf_core::RandomSource::next_u32(&mut source))
            .collect();
        let path = tape_file(&dir, 1, &rolls);
        let (trail, stats) = walk(Some(&path));
        let (consumed, total, fallbacks) = stats.unwrap();
        assert!(consumed > 0, "the walker drew from the tape");
        assert_eq!((total, fallbacks), (2_000, 0));
        assert_eq!(walk(Some(&path)), (trail, stats));
    }

    #[test]
    fn a_tape_that_runs_out_keeps_the_replay_going_the_same_way() {
        let dir = Scratch::new("tape_short");
        let path = tape_file(&dir, 1, &[5]);
        let (trail, stats) = walk(Some(&path));
        let (consumed, total, fallbacks) = stats.unwrap();
        assert_eq!((consumed, total), (1, 1));
        assert!(fallbacks > 0);
        assert_eq!(walk(Some(&path)), (trail, stats));
    }

    #[test]
    fn without_a_tape_the_replay_rolls_as_before() {
        let (trail, stats) = walk(None);
        assert_eq!(stats, None);
        assert_eq!(walk(None).0, trail);
        assert_eq!(
            results_json(&[], 45, None),
            "{\"metric\":1,\"checkpoints\":[\n\n]}\n"
        );
    }

    #[test]
    fn the_results_name_the_tape_and_how_much_of_it_was_drawn() {
        let report = TapeReport {
            path: PathBuf::from(r"a\rng_tape.json"),
            consumed: 3,
            total: 5,
            fallbacks: 1,
        };
        let text = results_json(&[], 45, Some(&report));
        assert!(
            text.starts_with(
                "{\"metric\":1,\"rng_tape\":{\"tape_rolls\":5,\"consumed\":3,\"fallbacks\":1,\"path\":\"a\\\\rng_tape.json\"},\"checkpoints\":["
            ),
            "{text}"
        );
        assert_eq!(baseline(&text).len(), 0);
    }

    // ---- state snapshot ----

    fn blank_host() -> EngineHost {
        let options = options_with_tape(None);
        start_host(&blank_project(), seeded_saves(None), &options, None)
            .unwrap()
            .0
    }

    fn picture_at(id: i32, x: i32, opacity: i32) -> wolf_core::picture::RestoredPicture {
        wolf_core::picture::RestoredPicture {
            id,
            source: wolf_core::picture::PictureSource::File("Picture/a.png".to_owned()),
            pattern: 1,
            look: wolf_core::picture::PictureLook {
                x,
                y: 7,
                opacity,
                ..Default::default()
            },
            z_order: 0,
            show_order: 0,
            traits: wolf_core::PictureTraits::default(),
            auto_pattern: None,
            shift: Default::default(),
        }
    }

    #[test]
    fn the_variable_hash_is_fnv1a_over_little_endian_i32s() {
        assert_eq!(fnv1a_i32(&[0; 100]), "0xec3e6705");
        assert_eq!(fnv1a_i32(&[1, -1, 42]), "0xaf05d56a");
    }

    #[test]
    fn a_checkpoint_snapshot_holds_the_engine_state_in_schema_v1() {
        let mut host = blank_host();
        host.events
            .world
            .pictures
            .replace([picture_at(12, 40, 128), picture_at(3, -5, 255)]);
        let globals = &mut host.events.world.variables.globals;
        globals.insert(0, 5);
        globals.insert(12, -42);
        globals.insert(13, 0);
        globals.insert(100, 9);
        host.player.warp_to(wolf_core::HalfPoint { x: 31, y: 42 });
        host.player.facing = wolf_core::Direction::Left;
        let json = state_json(&[capture_state(&host, "d01", 77)]);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["source"], "easywolf");
        assert_eq!(value["exe_sha256_12"], "");
        assert!(value["pic_id_off"].is_null() && value["pic_stride"].is_null());
        let point = &value["checkpoints"][0];
        assert_eq!(point["name"], "d01");
        assert_eq!(point["tick"], 77);
        assert!(point["counter"].is_null() && point["present"].is_null());
        assert_eq!(point["map_id"], host.events.map_id);
        let half = i32::try_from(host.tile_size / 2).unwrap();
        assert_eq!(
            point["player"],
            serde_json::json!({
                "tile_x": 15, "tile_y": 21, "half_x": 31, "half_y": 42,
                "px_x": 31 * half, "px_y": 42 * half, "facing": 4
            })
        );
        assert_eq!(
            point["pictures"],
            serde_json::json!([
                {"id": 3, "x": -5, "y": 7, "w": null, "h": null, "opacity": 255, "visible": true},
                {"id": 12, "x": 40, "y": 7, "w": null, "h": null, "opacity": 128, "visible": true}
            ])
        );
        assert_eq!(point["parallel_ces"], serde_json::json!([]));
        assert_eq!(
            point["vars_v0_99_nonzero"],
            serde_json::json!({"0": 5, "12": -42})
        );
        let mut expected = [0; 100];
        (expected[0], expected[12]) = (5, -42);
        assert_eq!(point["vars_v0_99_fnv1a"], fnv1a_i32(&expected));
        let database = host.events.world.databases.variable.as_ref().unwrap();
        let rows: Vec<usize> = database.types.iter().map(|t| t.data.len()).collect();
        assert!(!rows.is_empty());
        assert_eq!(point["cdb_row_counts"], serde_json::json!(rows));
    }

    #[test]
    fn a_snapshot_keeps_at_most_256_pictures() {
        let mut host = blank_host();
        host.events
            .world
            .pictures
            .replace((0..300).map(|id| picture_at(id, 0, 255)));
        let state = capture_state(&host, "d01", 0);
        let ids: Vec<i32> = state.pictures.unwrap().iter().map(|p| p.id).collect();
        assert_eq!(ids, (0..256).collect::<Vec<_>>());
    }

    #[test]
    fn a_replay_snapshots_every_checkpoint_at_its_plan_tick_only_when_asked() {
        let script = script_of(
            "[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"a\"\n[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"b\"\n",
        );
        let dir = Scratch::new("state_replay");
        let run = |extra: &[&str]| {
            let mut list = vec!["--target", "game"];
            list.extend_from_slice(extra);
            let options = parse_options(&args(&list)).unwrap();
            replay(&blank_project(), &dir.0, &dir.0, &script, None, &options).unwrap()
        };
        let asked = run(&["--state-json", "state.json"]);
        let seen: Vec<(&str, Option<u64>)> = asked
            .states
            .iter()
            .map(|state| (state.name.as_str(), state.tick))
            .collect();
        assert_eq!(seen, [("a", Some(30)), ("b", Some(60))]);
        assert!(run(&[]).states.is_empty());
    }

    #[test]
    fn the_state_option_is_parsed() {
        let set = parse_options(&args(&["--state-json", "s.json"])).unwrap();
        assert_eq!(set.state_json, Some(PathBuf::from("s.json")));
        assert!(parse_options(&args(&[])).unwrap().state_json.is_none());
        assert!(parse_options(&args(&["--state-json"])).is_err());
    }

    // ---- audio events ----

    #[test]
    fn the_timeline_keeps_every_audio_call_in_order_with_its_tick_and_percentages() {
        use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
        let audio = TimelineAudio::default();
        let mut bgm = BgmTrack::from_percents("BGM/a.ogg".to_owned(), 25, 150);
        bgm.pan = -1.0;
        bgm.start = 3;
        let mut se = SoundEffect::from_percents("SE/b.ogg".to_owned(), 80, 90, 0.0);
        (se.delay, se.channel) = (6, 2);
        audio.play_bgm(&bgm);
        audio.tick.set(4);
        audio.play_sound(&se);
        audio.play_bgs(
            1,
            &BgmTrack::from_percents("SE/rain.ogg".to_owned(), 100, 100),
        );
        audio.set_bgm_level(0.5);
        audio.tick.set(9);
        audio.stop_bgm();
        audio.stop_bgs(1);
        audio.stop_sounds(None);
        audio.stop_sounds(Some(5));
        let value: serde_json::Value = serde_json::from_str(&audio.to_json()).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["source"], "easywolf");
        assert_eq!(value["audio_era"], "none");
        for va in ["sound_play_va", "sound_register_va", "sound_obj_va"] {
            assert_eq!(value[va], "0x0", "{va}");
        }
        assert_eq!(value["dropped"], 0);
        let event = |tick: u64,
                     kind: &str,
                     name: Option<&str>,
                     levels: Option<(i32, i32, i32)>,
                     fade_or_delay: Option<u32>,
                     start: Option<i32>,
                     channel: i32| {
            serde_json::json!({
                "c": null, "p": null, "tick": tick, "kind": kind,
                "num": name.is_none().then_some(-1), "name": name,
                "volume": levels.map(|l| l.0), "pitch": levels.map(|l| l.1),
                "pan": levels.map(|l| l.2), "fade_or_delay": fade_or_delay,
                "start": start, "channel": channel
            })
        };
        assert_eq!(
            value["events"],
            serde_json::json!([
                event(
                    0,
                    "bgm_play",
                    Some("BGM/a.ogg"),
                    Some((25, 150, -255)),
                    None,
                    Some(3),
                    0
                ),
                event(
                    4,
                    "se_play",
                    Some("SE/b.ogg"),
                    Some((80, 90, 0)),
                    Some(6),
                    None,
                    2
                ),
                event(
                    4,
                    "bgs_play",
                    Some("SE/rain.ogg"),
                    Some((100, 100, 0)),
                    None,
                    Some(0),
                    1
                ),
                event(9, "bgm_stop", None, None, None, None, 0),
                event(9, "bgs_stop", None, None, None, None, 1),
                event(9, "se_stop", None, None, None, None, -1),
                event(9, "se_stop", None, None, None, None, 5),
            ])
        );
        // The calls still reach the recording the host's checks read.
        assert_eq!(audio.inner.log().bgm_levels, [0.5]);
        assert_eq!(audio.inner.log().sounds.len(), 1);
    }

    #[test]
    fn the_timeline_counts_what_it_drops_past_its_cap() {
        use wolf_core::AudioEngine;
        let audio = TimelineAudio::default();
        for _ in 0..MAX_AUDIO_EVENTS + 2 {
            audio.stop_bgm();
        }
        let timeline = audio.timeline.borrow();
        assert_eq!(
            (timeline.events.len(), timeline.dropped),
            (MAX_AUDIO_EVENTS, 2)
        );
    }

    #[test]
    fn a_replay_host_records_its_sounds_on_the_timeline() {
        let audio = TimelineAudio::default();
        let options = options_with_tape(None);
        let (mut host, _) =
            start_host(&blank_project(), seeded_saves(None), &options, Some(&audio)).unwrap();
        host.events
            .world
            .audio_requests
            .push(wolf_core::audio::AudioRequest::StopSounds {
                channel: 2,
                delay: 0,
            });
        audio.tick.set(1);
        host.step();
        let timeline = audio.timeline.borrow();
        let seen: Vec<(u64, &str, i32)> = timeline
            .events
            .iter()
            .map(|event| (event.tick, event.kind, event.channel))
            .collect();
        assert_eq!(seen, [(1, "se_stop", 2)]);
    }

    #[test]
    fn a_replay_keeps_the_audio_only_when_asked() {
        let script = script_of("[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"a\"\n");
        let dir = Scratch::new("audio_replay");
        let run = |extra: &[&str]| {
            let mut list = vec!["--target", "game"];
            list.extend_from_slice(extra);
            let options = parse_options(&args(&list)).unwrap();
            replay(&blank_project(), &dir.0, &dir.0, &script, None, &options).unwrap()
        };
        assert!(run(&["--audio-json", "audio.json"]).audio.is_some());
        assert!(run(&[]).audio.is_none());
    }

    #[test]
    fn the_audio_option_is_parsed() {
        let set = parse_options(&args(&["--audio-json", "a.json"])).unwrap();
        assert_eq!(set.audio_json, Some(PathBuf::from("a.json")));
        assert!(parse_options(&args(&[])).unwrap().audio_json.is_none());
        assert!(parse_options(&args(&["--audio-json"])).is_err());
    }
}
