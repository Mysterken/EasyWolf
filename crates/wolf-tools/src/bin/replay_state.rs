//! Headless reproducer: restores a savestate (`.ewstate`) or a bug bundle (`.ewbug.zip`) on its
//! game, runs ticks with scripted input, and writes what the game came to.
//!
//! ```text
//! cargo run -p wolf-tools --bin replay_state -- <game_dir> <state.ewstate|bug.ewbug.zip> [OPTIONS]
//! ```
//!
//! - `--pre`: with a bundle, restore its `pre_state.ewstate` and replay its `recent_input.jsonl`
//!   and `recent_mouse.jsonl` up to the tick the bundle was taken on.
//! - `--ticks N`: ticks to run after the restore (default 0, or the bundle's `replay_ticks` with
//!   `--pre`).
//! - `--input FILE` / `--mouse FILE`: `input.jsonl` / `mouse.jsonl` scripts (as `run_scenario`
//!   reads them) for those ticks, tick 0 being the restored one; they replace the bundle's.
//! - `--screenshot OUT.png`: the final frame (the game's screen, no overlay).
//! - `--report`: prints the diagnostic report.
//! - `--trace OUT.jsonl`: one line per command run and variable written.
//! - `--unchecked`: restore a state taken in another game.
//!
//! The game is the folder holding `Data` (or `Data.wolf`), or the `Data` folder itself. Saves go
//! to an in-memory folder; nothing of the game is written. The host takes the switches the
//! bundle's `manifest.json` lists (`host_switches`), else the desktop player's defaults. Without
//! a clock the play time does not advance, as in the other headless tools.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use serde_json::{Value, json};
use wolf_core::trace::{CommandTrace, TraceHandle, TraceSink, TraceValue, VarWriteTrace};
use wolf_core::{InputSnapshot, MemorySaves, NO_MAP_EVENT};
use wolf_host::{
    AssetLoader, BundleExtract, EngineHost, extract_state_from_bundle, open_dir_files,
};

// Only `save_png` of the PNG helpers is used here.
use wolf_tools::game_data;
use wolf_tools::png_out;
use wolf_tools::scenario_input::{InputEvent, MouseEvent, build_inputs, parse_jsonl};

/// The command line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    game_dir: PathBuf,
    state: PathBuf,
    pre: bool,
    ticks: Option<u64>,
    input: Option<PathBuf>,
    mouse: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    report: bool,
    trace: Option<PathBuf>,
    unchecked: bool,
}

fn usage() -> &'static str {
    "usage: replay_state <game_dir> <state.ewstate|bug.ewbug.zip> [--pre] [--ticks N] \
     [--input FILE] [--mouse FILE] [--screenshot OUT.png] [--report] [--trace OUT.jsonl] \
     [--unchecked]"
}

/// The value after the flag `flag`.
fn next_value<'a>(
    args: &mut impl Iterator<Item = &'a String>,
    flag: &str,
    what: &str,
) -> Result<String, String> {
    args.next()
        .cloned()
        .ok_or_else(|| format!("{flag} needs {what}\n{}", usage()))
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut positional = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let flag = arg.as_str();
        match flag {
            "--pre" => options.pre = true,
            "--report" => options.report = true,
            "--unchecked" => options.unchecked = true,
            "--ticks" => {
                let value = next_value(&mut args, flag, "a tick count")?;
                let ticks = value
                    .parse()
                    .map_err(|_| format!("--ticks: {value:?} is not a tick count"))?;
                options.ticks = Some(ticks);
            }
            "--input" => options.input = Some(next_value(&mut args, flag, "a file")?.into()),
            "--mouse" => options.mouse = Some(next_value(&mut args, flag, "a file")?.into()),
            "--screenshot" => {
                options.screenshot = Some(next_value(&mut args, flag, "a file")?.into());
            }
            "--trace" => options.trace = Some(next_value(&mut args, flag, "a file")?.into()),
            _ if flag.starts_with("--") => {
                return Err(format!("unknown argument {flag:?}\n{}", usage()));
            }
            _ => positional.push(PathBuf::from(flag)),
        }
    }
    let [game_dir, state]: [PathBuf; 2] = positional.try_into().map_err(|_| usage().to_owned())?;
    options.game_dir = game_dir;
    options.state = state;
    Ok(options)
}

// ---------------------------------------------------------------------------
// The trace
// ---------------------------------------------------------------------------

/// The `--trace` sink: one JSON line per command and per variable write, stamped with the tick.
#[derive(Debug, Default)]
struct TraceFile {
    tick: u64,
    lines: Vec<String>,
}

fn trace_value(value: &TraceValue<'_>) -> Value {
    match value {
        TraceValue::Int(n) => json!(n),
        TraceValue::Text(text) => json!(text),
    }
}

impl TraceSink for TraceFile {
    fn command(&mut self, command: &CommandTrace<'_>) {
        let event = (command.event != NO_MAP_EVENT).then_some(command.event);
        let line = json!({
            "t": self.tick,
            "kind": "cmd",
            "ev": event,
            "pg": command.page,
            "ce": command.common_event,
            "ip": command.ip,
            "op": command.code,
            "args": command.args,
        });
        self.lines.push(line.to_string());
    }

    fn var_write(&mut self, write: &VarWriteTrace<'_>) {
        let line = json!({
            "t": self.tick,
            "kind": "var",
            "space": write.space.name(),
            "index": write.index.to_string(),
            "old": trace_value(&write.old),
            "new": trace_value(&write.new),
        });
        self.lines.push(line.to_string());
    }
}

// ---------------------------------------------------------------------------
// The replay
// ---------------------------------------------------------------------------

/// The ticks to run and the scripts that drive them.
struct Replay {
    ticks: u64,
    keys: Vec<InputEvent>,
    mouse: Vec<MouseEvent>,
}

/// The number the bundle's manifest gives for `key`.
fn manifest_number(manifest: &Value, key: &str) -> Option<u64> {
    manifest.get(key).and_then(Value::as_u64)
}

fn parse_manifest(extract: &BundleExtract) -> Option<Value> {
    serde_json::from_str(extract.manifest.as_deref()?).ok()
}

/// How many ticks `--pre` replays: the manifest's `replay_ticks`, else its `tick` less its
/// `pre_state_tick`.
fn bundle_replay_ticks(extract: &BundleExtract) -> Result<u64, String> {
    let manifest = parse_manifest(extract).ok_or("the bundle has no readable manifest.json")?;
    manifest_number(&manifest, "replay_ticks")
        .or_else(|| {
            manifest_number(&manifest, "tick")?
                .checked_sub(manifest_number(&manifest, "pre_state_tick")?)
        })
        .ok_or_else(|| "manifest.json names no replay length: pass --ticks".to_owned())
}

/// The text of `path`, when given.
fn read_script(path: Option<&Path>) -> Result<Option<String>, String> {
    path.map(|path| {
        std::fs::read_to_string(path).map_err(|why| format!("{}: {why}", path.display()))
    })
    .transpose()
}

/// What to run: the options' scripts, else with `--pre` the bundle's.
fn plan(options: &Options, extract: &BundleExtract) -> Result<Replay, String> {
    let bundled = |text: &Option<String>| text.clone().filter(|_| options.pre);
    let keys = read_script(options.input.as_deref())?.or_else(|| bundled(&extract.recent_input));
    let mouse = read_script(options.mouse.as_deref())?.or_else(|| bundled(&extract.recent_mouse));
    let ticks = match options.ticks {
        Some(ticks) => ticks,
        None if options.pre => bundle_replay_ticks(extract)?,
        None => 0,
    };
    Ok(Replay {
        ticks,
        keys: parse_jsonl(keys.as_deref().unwrap_or(""), "input.jsonl")?,
        mouse: parse_jsonl(mouse.as_deref().unwrap_or(""), "mouse.jsonl")?,
    })
}

/// A switch of the host the manifest lists.
type Switch = fn(&mut EngineHost) -> &mut bool;

/// The host's switches as the bundle's manifest lists them; the desktop player's defaults
/// (pointer navigation and tap probing on) for a savestate file or an older manifest.
fn apply_switches(host: &mut EngineHost, extract: &BundleExtract) {
    host.touch_navigation = true;
    host.probe_taps = true;
    let Some(manifest) = parse_manifest(extract) else {
        return;
    };
    if let Some(name) = manifest.get("system_language").and_then(Value::as_str) {
        host.set_system_language(wolf_core::SystemLanguage::from_locale_name(name));
    }
    let Some(switches) = manifest.get("host_switches") else {
        return;
    };
    let fields: [(&str, Switch); 7] = [
        ("touch_navigation", |host| &mut host.touch_navigation),
        ("probe_taps", |host| &mut host.probe_taps),
        ("tap_to_walk", |host| &mut host.tap_to_walk),
        ("tap_interact", |host| &mut host.tap_interact),
        ("tap_assist", |host| &mut host.tap_assist),
        ("two_finger_cancel", |host| &mut host.two_finger_cancel),
        ("no_clip", |host| &mut host.events.world.no_clip),
    ];
    for (key, field) in fields {
        if let Some(on) = switches.get(key).and_then(Value::as_bool) {
            *field(host) = on;
        }
    }
}

/// Runs the ticks of `inputs` (the input of tick `i` after the restored one is `inputs[i]`),
/// stamping `trace` with each tick. A step that runs no tick (a transfer waiting for its map) is
/// run again, up to a bound.
fn run_ticks(host: &mut EngineHost, inputs: &[InputSnapshot], trace: Option<&RefCell<TraceFile>>) {
    let start = host.tick_count;
    let end = start.saturating_add(u64::try_from(inputs.len()).unwrap_or(u64::MAX));
    let limit = inputs.len().saturating_mul(4).saturating_add(1000);
    let mut steps = 0;
    while host.tick_count < end && steps < limit && !host.should_exit {
        let at = usize::try_from(host.tick_count - start).unwrap_or(usize::MAX);
        host.input = inputs.get(at).copied().unwrap_or_default();
        if let Some(trace) = trace {
            trace.borrow_mut().tick = host.tick_count;
        }
        host.step();
        steps += 1;
    }
}

/// Restores `extract`'s state on `host` and runs the replay the options ask for; returns the
/// tick restored.
fn restore_and_replay(
    host: &mut EngineHost,
    extract: &BundleExtract,
    options: &Options,
    trace: Option<&RefCell<TraceFile>>,
) -> Result<u64, String> {
    let restored = if options.unchecked {
        host.restore_state_bytes_unchecked(&extract.state)
    } else {
        host.restore_state_bytes(&extract.state)
    };
    restored.map_err(|why| format!("the state does not restore: {why}"))?;
    apply_switches(host, extract);
    let replay = plan(options, extract)?;
    let inputs = build_inputs(replay.ticks, &replay.keys, &replay.mouse)?;
    let start = host.tick_count;
    run_ticks(host, &inputs, trace);
    Ok(start)
}

/// The game of `game_dir`: its `Data` folder, else the folder itself (a packaged game, or the
/// `Data` folder given).
fn load_host(game_dir: &Path) -> Result<EngineHost, String> {
    let data = game_data::data_dir(game_dir);
    let data = if data.is_dir() {
        data
    } else {
        game_dir.to_path_buf()
    };
    if !data.is_dir() {
        return Err(format!("game folder {} not found", data.display()));
    }
    let loaded = AssetLoader::load_from(Some(open_dir_files(&data)));
    game_data::require_complete(&loaded, &data)?;
    let mut host = EngineHost::new(loaded);
    host.use_game_step_unit();
    host.set_save_files(Rc::new(MemorySaves::new()));
    Ok(host)
}

/// Writes the game's frame to `path` as a PNG, opaque.
fn save_screenshot(host: &mut EngineHost, path: &Path) -> Result<(), String> {
    host.render();
    let frame = &host.framebuffer;
    let image = image::RgbaImage::from_fn(frame.width, frame.height, |x, y| {
        let at = usize::try_from(u64::from(y) * u64::from(frame.width) + u64::from(x));
        let pixel = at.ok().and_then(|at| frame.pixels.get(at)).copied();
        pixel.map_or(image::Rgba([0, 0, 0, 255]), |c| {
            image::Rgba([c.r, c.g, c.b, 255])
        })
    });
    png_out::save_png(path, &image)
}

/// Where the replay ended next to where the bundle was taken, when the bundle says.
fn compare_with_bundle(bytes: &[u8], host: &EngineHost) {
    let Ok(bundle) = extract_state_from_bundle(bytes, false) else {
        return;
    };
    let Ok(meta) = EngineHost::peek_state_meta(&bundle.state) else {
        return;
    };
    let now = (
        host.tick_count,
        host.events.map_id,
        (host.player.tile_x, host.player.tile_y),
    );
    let then = (meta.tick_count, meta.map_id, meta.hero_tile);
    let verdict = if now == then { "matches" } else { "differs" };
    println!(
        "bundle: tick {} map {} hero {:?}; replay {verdict}: tick {} map {} hero {:?}",
        then.0, then.1, then.2, now.0, now.1, now.2
    );
}

fn run(options: &Options) -> Result<(), String> {
    let bytes = std::fs::read(&options.state)
        .map_err(|why| format!("{}: {why}", options.state.display()))?;
    let extract = extract_state_from_bundle(&bytes, options.pre)?;
    let mut host = load_host(&options.game_dir)?;
    let trace = options
        .trace
        .as_ref()
        .map(|_| Rc::new(RefCell::new(TraceFile::default())));
    if let Some(trace) = &trace {
        host.events.world.trace = TraceHandle::new(trace.clone());
    }
    let start = restore_and_replay(&mut host, &extract, options, trace.as_deref())?;
    host.events.world.trace = TraceHandle::off();
    println!("restored tick {start}, ran to tick {}", host.tick_count);
    if options.pre {
        compare_with_bundle(&bytes, &host);
    }
    if let (Some(path), Some(trace)) = (&options.trace, &trace) {
        let mut text = trace.borrow().lines.join("\n");
        text.push('\n');
        std::fs::write(path, text).map_err(|why| format!("{}: {why}", path.display()))?;
    }
    if let Some(path) = &options.screenshot {
        save_screenshot(&mut host, path)?;
    }
    if options.report {
        print!("{}", host.hud_copy_text(true).unwrap_or_default());
    }
    Ok(())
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
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::system_info::SYSTEM_DATE_TIME;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn options_parse_every_flag() {
        let options = parse_options(&args(&[
            "game",
            "bug.ewbug.zip",
            "--pre",
            "--ticks",
            "30",
            "--input",
            "i.jsonl",
            "--mouse",
            "m.jsonl",
            "--screenshot",
            "out.png",
            "--report",
            "--trace",
            "t.jsonl",
            "--unchecked",
        ]))
        .unwrap();
        assert_eq!(
            options,
            Options {
                game_dir: "game".into(),
                state: "bug.ewbug.zip".into(),
                pre: true,
                ticks: Some(30),
                input: Some("i.jsonl".into()),
                mouse: Some("m.jsonl".into()),
                screenshot: Some("out.png".into()),
                report: true,
                trace: Some("t.jsonl".into()),
                unchecked: true,
            }
        );
        let plain = parse_options(&args(&["g", "s.ewstate"])).unwrap();
        assert!(!plain.pre && plain.ticks.is_none() && !plain.report);
        assert!(
            parse_options(&args(&["g"])).is_err(),
            "the state is missing"
        );
        assert!(
            parse_options(&args(&["g", "s", "x"])).is_err(),
            "one game, one state"
        );
        assert!(parse_options(&args(&["g", "s", "--ticks"])).is_err());
        assert!(parse_options(&args(&["g", "s", "--ticks", "soon"])).is_err());
        assert!(parse_options(&args(&["g", "s", "--fast"])).is_err());
    }

    /// A game of no files: the hero on an empty map.
    fn empty_game() -> EngineHost {
        EngineHost::new(AssetLoader::load_from(None))
    }

    /// The input of tick `t`: the hero walks right, then down, by turns, while the pointer
    /// drifts and the Z key comes and goes.
    fn input_at(t: u64) -> InputSnapshot {
        let mut input = InputSnapshot {
            right: (t / 24).is_multiple_of(2),
            down: !(t / 24).is_multiple_of(2),
            ..InputSnapshot::default()
        };
        input.keys.set(0x2C, t % 50 < 10);
        input.mouse.inside = true;
        input.mouse.x = i32::try_from(t % 64).unwrap();
        input.mouse.dx = i32::from(!t.is_multiple_of(64));
        input.mouse.wheel = i32::from(t.is_multiple_of(90));
        input
    }

    /// The state without the wall clock (system variables 77 to 82 read the date).
    fn state_without_clock(host: &mut EngineHost) -> Vec<u8> {
        for n in SYSTEM_DATE_TIME {
            host.events.world.variables.system.insert(n, 0);
        }
        host.capture_state_raw()
    }

    #[test]
    fn a_bundles_pre_state_and_recorded_input_replay_to_its_state() {
        let mut game = empty_game();
        game.set_developer_recording_enabled(true);
        for t in 0..400 {
            game.input = input_at(t);
            game.step();
        }
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let expected = state_without_clock(&mut game);

        let options = Options {
            pre: true,
            ..Options::default()
        };
        let extract = extract_state_from_bundle(&bundle, true).unwrap();
        assert_eq!(bundle_replay_ticks(&extract), Ok(220));
        let mut replay = empty_game();
        let start = restore_and_replay(&mut replay, &extract, &options, None).unwrap();
        assert_eq!(start, 180);
        assert_eq!(replay.tick_count, 400);
        assert_eq!(
            (replay.player.tile_x, replay.player.tile_y),
            (game.player.tile_x, game.player.tile_y)
        );
        assert!(
            state_without_clock(&mut replay) == expected,
            "the states differ"
        );
    }

    #[test]
    fn a_trace_records_the_ticks_of_the_replay() {
        let mut game = empty_game();
        game.step();
        let state = game.capture_state_bytes();
        let extract = extract_state_from_bundle(&state, false).unwrap();
        let options = Options {
            ticks: Some(3),
            ..Options::default()
        };
        let trace = RefCell::new(TraceFile::default());
        let mut replay = empty_game();
        restore_and_replay(&mut replay, &extract, &options, Some(&trace)).unwrap();
        assert_eq!(replay.tick_count, 4);
        assert_eq!(trace.borrow().tick, 3, "stamped with the last tick run");
        // A savestate file has no bundle input to replay with --pre.
        assert!(extract_state_from_bundle(&state, true).is_err());
    }
}
