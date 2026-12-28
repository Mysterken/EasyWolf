//! Headless reproducer: restores a savestate (`.ewstate`) or a bug bundle (`.ewbug.zip`) on its
//! game, runs ticks with scripted input, and writes what the game came to.
//!
//! ```text
//! cargo run -p wolf-tools --bin replay_state -- <game_dir> <state.ewstate|bug.ewbug.zip> [OPTIONS]
//! ```
//!
//! - `--pre`: with a bundle, restore its `pre_state.ewstate` and replay its `recent_input.jsonl`
//!   and `recent_mouse.jsonl` up to the tick the bundle was taken on.
//! - `--from-start`: with a bundle, restore its `start_state.ewstate` with the save files of
//!   `start/` and replay `start_input.jsonl` and `start_mouse.jsonl`, the actions included, up
//!   to the bundle's tick.
//! - `--from-previous-start`: the same from `previous_start/`, through the start after it.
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
use wolf_core::{InputSnapshot, MemorySaves, NO_MAP_EVENT, SaveFiles};
use wolf_host::{
    AssetLoader, BundleExtract, BundleStart, EngineHost, StartAction, extract_start_from_bundle,
    extract_state_from_bundle, open_dir_files,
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
    start: Option<FromStart>,
    ticks: Option<u64>,
    input: Option<PathBuf>,
    mouse: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    report: bool,
    trace: Option<PathBuf>,
    unchecked: bool,
}

/// Which start a replay of the long recording begins at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FromStart {
    Latest,
    Previous,
}

fn usage() -> &'static str {
    "usage: replay_state <game_dir> <state.ewstate|bug.ewbug.zip> [--pre] [--from-start] \
     [--from-previous-start] [--ticks N] \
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
            "--from-start" => options.start = Some(FromStart::Latest),
            "--from-previous-start" => options.start = Some(FromStart::Previous),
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
    if options.pre && options.start.is_some() {
        return Err(format!(
            "--pre and --from-start do not go together\n{}",
            usage()
        ));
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

/// A bundle's long recording: what to restore and what to do tick by tick.
struct LongReplay {
    state: Vec<u8>,
    saves: Vec<(String, Vec<u8>)>,
    inputs: Vec<InputSnapshot>,
    actions: Vec<(u64, StartAction)>,
}

/// The actions of `start_input.jsonl`, with their ticks.
fn parse_actions(text: &str) -> Result<Vec<(u64, StartAction)>, String> {
    let mut actions = Vec::new();
    for line in parse_jsonl::<Value>(text, "start_input.jsonl")? {
        let field = |key: &str| line.get(key).and_then(Value::as_str);
        let Some(name) = field("action") else {
            continue;
        };
        let tick = line.get("tick").and_then(Value::as_u64);
        let row = line.get("row").and_then(Value::as_u64);
        let action = StartAction::from_fields(name, field("key"), field("text"), row);
        match tick.zip(action) {
            Some(found) => actions.push(found),
            None => return Err(format!("start_input.jsonl: unknown action {name:?}")),
        }
    }
    Ok(actions)
}

/// The ticks `manifest.json` gives the start `key`.
fn start_ticks(extract: &BundleExtract, key: &str) -> Result<u64, String> {
    let manifest = parse_manifest(extract).ok_or("the bundle has no readable manifest.json")?;
    let start = manifest.get(key).filter(|start| !start.is_null());
    let start = start.ok_or_else(|| format!("manifest.json names no {key}"))?;
    if start.get("complete").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "the recording of {key} gave up past its limit: only the save and the first state are there"
        ));
    }
    manifest_number(start, "ticks").ok_or_else(|| format!("manifest.json: {key} has no ticks"))
}

/// Adds the input of `start` (`ticks` long) after what `replay` holds already.
fn append_start(replay: &mut LongReplay, start: &BundleStart, ticks: u64) -> Result<(), String> {
    let input = start.input.as_deref().unwrap_or("");
    let keys = parse_jsonl(input, "start_input.jsonl")?;
    let mouse = parse_jsonl(start.mouse.as_deref().unwrap_or(""), "start_mouse.jsonl")?;
    let base = u64::try_from(replay.inputs.len()).unwrap_or(u64::MAX);
    replay.inputs.extend(build_inputs(ticks, &keys, &mouse)?);
    let actions = parse_actions(input)?;
    replay.actions.extend(
        actions
            .into_iter()
            .map(|(tick, action)| (tick + base, action)),
    );
    Ok(())
}

/// What `from` asks of the bundle `bytes`.
fn long_replay(
    bytes: &[u8],
    extract: &BundleExtract,
    from: FromStart,
) -> Result<LongReplay, String> {
    let previous = (from == FromStart::Previous)
        .then(|| extract_start_from_bundle(bytes, true))
        .transpose()?;
    let latest = extract_start_from_bundle(bytes, false)?;
    let first = previous.as_ref().unwrap_or(&latest);
    let mut replay = LongReplay {
        state: first.state.clone(),
        saves: first.saves.clone(),
        inputs: Vec::new(),
        actions: Vec::new(),
    };
    if let Some(previous) = &previous {
        append_start(
            &mut replay,
            previous,
            start_ticks(extract, "previous_start")?,
        )?;
        // The load that began the latest start needs its files; those the earlier start had
        // are as the replay itself writes them.
        let missing: Vec<_> = latest
            .saves
            .iter()
            .filter(|(name, _)| !replay.saves.iter().any(|(held, _)| held == name))
            .cloned()
            .collect();
        replay.saves.extend(missing);
    }
    append_start(&mut replay, &latest, start_ticks(extract, "start")?)?;
    Ok(replay)
}

/// Runs the ticks of `inputs`, doing each action before its tick.
fn run_long(
    host: &mut EngineHost,
    inputs: &[InputSnapshot],
    actions: &[(u64, StartAction)],
    trace: Option<&RefCell<TraceFile>>,
) {
    let limit = inputs.len().saturating_mul(4).saturating_add(1000);
    let mut actions = actions.iter().peekable();
    let mut ran = 0usize;
    let mut steps = 0;
    while steps < limit && !host.should_exit {
        let tick = u64::try_from(ran).unwrap_or(u64::MAX);
        while let Some((_, action)) = actions.next_if(|(at, _)| *at <= tick) {
            host.apply_start_action(action);
        }
        let Some(input) = inputs.get(ran) else {
            break;
        };
        host.input = *input;
        if let Some(trace) = trace {
            trace.borrow_mut().tick = host.tick_count;
        }
        let before = host.tick_count;
        host.step();
        steps += 1;
        // A step that runs no tick (a transfer waiting for its map) is run again.
        if host.tick_count != before {
            ran += 1;
        }
    }
}

/// Restores a start of the bundle `bytes` with its save files, and replays it.
fn restore_and_replay_start(
    host: &mut EngineHost,
    bytes: &[u8],
    extract: &BundleExtract,
    options: &Options,
    from: FromStart,
    trace: Option<&RefCell<TraceFile>>,
) -> Result<u64, String> {
    let mut replay = long_replay(bytes, extract, from)?;
    if let Some(ticks) = options.ticks {
        let ticks = usize::try_from(ticks).unwrap_or(usize::MAX);
        replay.inputs.resize(ticks, InputSnapshot::default());
    }
    let saves = MemorySaves::new();
    for (name, data) in &replay.saves {
        saves.write(name, data);
    }
    host.set_save_files(Rc::new(saves));
    let restored = if options.unchecked {
        host.restore_state_bytes_unchecked(&replay.state)
    } else {
        host.restore_state_bytes(&replay.state)
    };
    restored.map_err(|why| format!("the state does not restore: {why}"))?;
    apply_switches(host, extract);
    let start = host.tick_count;
    run_long(host, &replay.inputs, &replay.actions, trace);
    Ok(start)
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
    let start = match options.start {
        Some(from) => {
            restore_and_replay_start(&mut host, &bytes, &extract, options, from, trace.as_deref())?
        }
        None => restore_and_replay(&mut host, &extract, options, trace.as_deref())?,
    };
    host.events.world.trace = TraceHandle::off();
    println!("restored tick {start}, ran to tick {}", host.tick_count);
    if options.pre || options.start.is_some() {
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
                start: None,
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

    fn event_command(code: u32, args: &[i32]) -> wolf_parsers::EventCommand {
        wolf_parsers::EventCommand {
            command_type: code,
            int_args: args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    /// A common event that runs in parallel while `V[var] == value`.
    fn while_var(
        id: u32,
        var: i32,
        value: i32,
        commands: Vec<wolf_parsers::EventCommand>,
    ) -> wolf_parsers::CommonEvent {
        wolf_parsers::CommonEvent {
            id,
            condition_flags: 0x22,
            condition_variable: 2_000_000 + var,
            condition_value: value,
            arg_num_count: 0,
            arg_str_count: 0,
            name: wolf_parsers::WolfString::new("test"),
            commands,
            description: wolf_parsers::WolfString::default(),
            memo: wolf_parsers::WolfString::default(),
            arg_names: Vec::new(),
            spec_modes: Vec::new(),
            manual_option_strings: Vec::new(),
            manual_option_values: Vec::new(),
            arg_num_default_values: vec![0; 5],
            color: 0,
            cself_names: Vec::new(),
            return_var_name: wolf_parsers::WolfString::default(),
            return_value: None,
        }
    }

    /// A game that rolls `V[1]` while it runs, saves slot 1 when `V[21]` is 1 and loads it when
    /// `V[20]` is 1.
    fn saving_game(saves: &MemorySaves) -> EngineHost {
        let mut host = empty_game();
        let ticker = while_var(
            1,
            9,
            0,
            vec![
                event_command(121, &[2_000_001, 8_000_100, 0, 0x100]),
                event_command(180, &[3]),
            ],
        );
        let saver = while_var(
            2,
            21,
            1,
            vec![
                event_command(121, &[2_000_021, 0, 0, 0]),
                event_command(220, &[0, 1]),
            ],
        );
        let loader = while_var(3, 20, 1, vec![event_command(220, &[1, 1])]);
        host.events.world.common_events = wolf_core::CommonEvents::new(&[ticker, saver, loader]);
        host.set_save_files(Rc::new(saves.clone()));
        host
    }

    fn play(host: &mut EngineHost, ticks: std::ops::Range<u64>) {
        for t in ticks {
            host.input = input_at(t);
            host.step();
        }
    }

    /// What the bundle's long recording replays to, from `from`.
    fn replayed(bundle: &[u8], from: FromStart) -> EngineHost {
        let extract = extract_state_from_bundle(bundle, false).unwrap();
        let mut replay = saving_game(&MemorySaves::new());
        restore_and_replay_start(
            &mut replay,
            bundle,
            &extract,
            &Options::default(),
            from,
            None,
        )
        .unwrap();
        replay
    }

    fn assert_same_game(replay: &mut EngineHost, game: &mut EngineHost) {
        assert_eq!(replay.tick_count, game.tick_count);
        assert_eq!(replay.events.map_id, game.events.map_id);
        assert_eq!(
            (replay.player.tile_x, replay.player.tile_y),
            (game.player.tile_x, game.player.tile_y)
        );
        assert!(
            state_without_clock(replay) == state_without_clock(game),
            "the states differ"
        );
    }

    fn poke(host: &mut EngineHost, var: u32) {
        host.events.world.variables.globals.insert(var, 1);
    }

    #[test]
    fn a_new_game_replays_from_its_first_tick() {
        let mut game = saving_game(&MemorySaves::new());
        game.set_developer_recording_enabled(true);
        play(&mut game, 0..500);
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let start = extract_start_from_bundle(&bundle, false).unwrap();
        assert!(start.saves.is_empty(), "a new game has no save");
        assert_same_game(&mut replayed(&bundle, FromStart::Latest), &mut game);
    }

    #[test]
    fn a_loaded_save_replays_from_the_bytes_that_were_loaded() {
        let saves = MemorySaves::new();
        let mut game = saving_game(&saves);
        game.set_developer_recording_enabled(true);
        play(&mut game, 0..30);
        poke(&mut game, 21);
        play(&mut game, 30..90);
        let saved = saves.read("Save/SaveData01.sav").expect("the game saved");
        poke(&mut game, 20);
        play(&mut game, 90..400);
        // The slot is written over after the load.
        saves.write("Save/SaveData01.sav", b"another game");
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let start = extract_start_from_bundle(&bundle, false).unwrap();
        // The slot (with the pictures the engine keeps beside it) as it was, not as it is now.
        let held = start
            .saves
            .iter()
            .find(|(name, _)| name == "Save/SaveData01.sav");
        assert_eq!(held.map(|(_, bytes)| bytes), Some(&saved));
        assert_same_game(&mut replayed(&bundle, FromStart::Latest), &mut game);
    }

    #[test]
    fn a_return_to_title_and_a_new_game_replay_from_the_start_before() {
        let mut game = saving_game(&MemorySaves::new());
        game.set_developer_recording_enabled(true);
        play(&mut game, 0..150);
        game.soft_reset();
        play(&mut game, 150..400);
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let earlier = extract_start_from_bundle(&bundle, true).unwrap();
        assert!(earlier.input.unwrap().contains("\"action\": \"f12\""));
        assert_same_game(&mut replayed(&bundle, FromStart::Previous), &mut game);
        assert_same_game(&mut replayed(&bundle, FromStart::Latest), &mut game);
    }

    #[test]
    fn a_bundle_of_unknown_start_cannot_replay_from_it() {
        let mut game = saving_game(&MemorySaves::new());
        play(&mut game, 0..5);
        game.set_developer_recording_enabled(true);
        play(&mut game, 5..30);
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let extract = extract_state_from_bundle(&bundle, false).unwrap();
        let mut replay = saving_game(&MemorySaves::new());
        let error = restore_and_replay_start(
            &mut replay,
            &bundle,
            &extract,
            &Options::default(),
            FromStart::Latest,
            None,
        )
        .unwrap_err();
        assert!(error.contains("no start"), "{error}");
    }

    #[test]
    fn a_test_start_replays_from_its_save() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        let mut game = load_host(&data).unwrap();
        game.set_developer_recording_enabled(true);
        play(&mut game, 0..60);
        // Stand still until a save can carry the moment.
        for t in 60..400 {
            if game.test_start_refusal().is_none() {
                break;
            }
            game.input = InputSnapshot::default();
            game.step();
            assert!(t < 399, "{:?}", game.test_start_refusal());
        }
        game.start_test_here().unwrap();
        play(&mut game, 400..700);
        let bundle = game.build_bug_bundle_at("report", &[], "test", 0).unwrap();
        let extract = extract_state_from_bundle(&bundle, false).unwrap();
        let mut replay = load_host(&data).unwrap();
        restore_and_replay_start(
            &mut replay,
            &bundle,
            &extract,
            &Options::default(),
            FromStart::Latest,
            None,
        )
        .unwrap();
        assert_same_game(&mut replay, &mut game);
    }
}
