//! The command line.

use crate::script::{CaptureMethod, Step};
use crate::tapes::RngTape;
use crate::targets::TARGETS;
use std::path::PathBuf;
use wolf_core::clock_tape::ClockTape;
use wolf_tools::golden_support;

/// Ticks of slack on each side of the plan tick (`--tick-slack`): about a second at 45 updates per second.
pub(crate) const DEFAULT_TICK_SLACK: u32 = 45;

pub(crate) struct Options {
    pub(crate) targets: Vec<String>,
    /// `--save-goldens`: games whose whole save-state catalog is run, after the `--target`s.
    pub(crate) save_goldens: Vec<String>,
    pub(crate) script: Option<PathBuf>,
    pub(crate) goldens: Option<PathBuf>,
    pub(crate) print_plan: bool,
    /// Lists the pictures on screen at each checkpoint (diagnosing a blank frame).
    pub(crate) pictures: bool,
    /// Traces a map: its events' commands on arrival, then the hero tile and the
    /// camera every `trace_every` ticks up to 2400 ticks after the arrival.
    pub(crate) trace_map: Option<u32>,
    /// Ticks between `--trace-map` lines.
    pub(crate) trace_every: u64,
    /// Checkpoints whose pixel clusters are listed per native run: the engine
    /// against each run, and the runs against each other (the native jitter).
    pub(crate) run_clusters: Vec<String>,
    /// Checkpoints whose engine-vs-native clusters of 100 px or more are listed with the best
    /// shift of the native content and the engine characters under them; a `--tick-sweep` of
    /// such a checkpoint also lists the clusters and the hero's box at every swept tick.
    pub(crate) shift_clusters: Vec<String>,
    /// Lists the bounding boxes of each checkpoint's red clusters (the diff masks are always written).
    pub(crate) masks: bool,
    /// Exits 1 when any checkpoint fails.
    pub(crate) strict: bool,
    /// Replays without goldens (`--engine-only`): the frames and the oracle, no scores.
    pub(crate) engine_only: bool,
    /// Draw each checkpoint on a headless GPU too and report the pixels that differ.
    pub(crate) compare_gpu: bool,
    /// Reads the native side (`NAME.png`, `NAME/burst.json` and its frames) from this folder
    /// instead of the goldens, and writes the renders to `renders/scratch/`.
    pub(crate) native_dir: Option<PathBuf>,
    /// `--host-locale en|ja`: the host the engine runs as whatever the goldens' host stamp says.
    pub(crate) host_locale: Option<wolf_core::HostLocale>,
    /// The host the target being replayed runs as, resolved per target from its goldens
    /// ([`golden_support::resolve_golden_host`]); English until one is.
    pub(crate) host: std::cell::Cell<wolf_core::HostLocale>,
    /// Replays the game in this folder (`--game-dir`) under the target name `game`, with the script of `--script`; the
    /// folder is only read.
    pub(crate) game_dir: Option<PathBuf>,
    /// Where the renders go (`--render-dir`), instead of beside the game.
    pub(crate) render_dir: Option<PathBuf>,
    /// Ticks added on each side of a burst's window (`--tick-slack`).
    pub(crate) tick_slack: u32,
    /// Prints the tick plan of each target's script and exits (`--plan-only`), with the checkpoint
    /// cost of `--captured-with` (default `hook`); the native capture's tick plan must be the same.
    pub(crate) plan_only: bool,
    /// Prints the native capture plan of each `--target` checkpoint as a line of JSON and exits (`--emit-plan`).
    pub(crate) emit_plan: bool,
    pub(crate) captured_with: Option<CaptureMethod>,
    /// Writes the results here (`--json`).
    pub(crate) json: Option<PathBuf>,
    /// Fails when a checkpoint's similarity dropped more than [`MAX_DROP`](crate::results::MAX_DROP) from this results file.
    pub(crate) against: Option<PathBuf>,
    /// Ticks run after the first picture before the script's clock starts
    /// (the flag probes other offsets; without it, [`lead_ticks`](crate::tapes::lead_ticks) decides).
    pub(crate) pre_ticks: Option<u32>,
    /// Prints, at every checkpoint, the ticks since the current map was entered
    /// and this map event's idle accumulator and cycle (diagnosing idle phase).
    pub(crate) idle_event: Option<u32>,
    /// At this checkpoint, steps on 0..=`IDLE_SWEEP_TICKS` extra ticks, diffing
    /// each frame against the golden, and stops the replay there.
    pub(crate) idle_sweep: Option<String>,
    /// `(checkpoint, first, last)`: replays up to the checkpoint's tick shifted by `first`
    /// (negative: earlier, taken off the wait before it), then steps through `last`, diffing
    /// each frame against the golden, and stops the replay there.
    pub(crate) tick_sweep: Option<(String, i32, i32)>,
    /// Prints, at every checkpoint, the font weight state ([`print_font_state`](crate::trace::print_font_state)).
    pub(crate) trace_font: bool,
    /// `(first, last, every)`: prints the message, interpreter and ink state at these script
    /// ticks (diagnosing a missing message text). One entry for each `--trace-message`.
    pub(crate) trace_message: Vec<(u64, u64, u64)>,
    /// How picture text is rasterised on the logical layer (`vector[:THRESHOLD]` or
    /// `strike[:EXTRA_PITCH[:ADVANCE_FROM_PPEM[:THRESHOLD]]]`); the engine's default when absent.
    pub(crate) picture_text: Option<wolf_render::PictureText>,
    /// The recorded rolls to replay (`--rng-tape`).
    pub(crate) rng_tape: Option<PathBuf>,
    /// The content of [`Self::rng_tape`], read once before the first replay.
    pub(crate) tape: Option<RngTape>,
    /// The recorded clock readings to replay (`--clock-tape`).
    pub(crate) clock_tape: Option<PathBuf>,
    /// The content of [`Self::clock_tape`], read once before the first replay.
    pub(crate) clock: Option<ClockTape>,
    /// Where the checkpoints' state goes (`--state-json`).
    pub(crate) state_json: Option<PathBuf>,
    /// Where the audio calls go (`--audio-json`).
    pub(crate) audio_json: Option<PathBuf>,
}

pub(crate) fn parse_picture_text(text: &str) -> Step<wolf_render::PictureText> {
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
pub(crate) fn parse_tick_sweep(text: &str) -> Result<(String, i32, i32), String> {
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

pub(crate) fn parse_options(args: &[String]) -> Result<Options, String> {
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
        trace_message: Vec::new(),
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
                options.trace_message.push((first, last, every.max(1)));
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
