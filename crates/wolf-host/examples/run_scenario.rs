// crates/wolf-host/examples/run_scenario.rs
//! Headless scenario runner: replays scripted input on a game and writes the engine's execution
//! trace as `engine.trace.jsonl` (schema v1, `docs/public/reference/trace_schema.md`).
//!
//! ```text
//! cargo run -p wolf-host --example run_scenario -- <scenario_dir> [--data DIR] [--out FILE]
//! ```
//!
//! A scenario folder holds:
//!
//! - `scenario.toml`: `ticks` (how many update ticks to trace), optional `start_save` (a native
//!   save file, a path relative to the scenario folder, loaded through command 220 before tick 0),
//!   optional `game_dir` (the game's folder, the parent of `Data`) or `data_dir` (the `Data`
//!   folder or a folder of `*.wolf` archives), optional `checkpoints` (ticks that also carry a
//!   `dump`). Relative paths are relative to the scenario folder. Only `key = value` lines are
//!   read (strings in double quotes, integers, `[1, 2]` lists, `#` comments).
//! - `input.jsonl`: `{"tick": N, "down": [...], "up": [...]}`, one object per line. The keys are
//!   held from tick `N` until released. A key is a logical button (`up`, `down`, `left`, `right`,
//!   `action`, `cancel`, `run`, `sub`) or a DOM `KeyboardEvent.code` (`ArrowUp`, `KeyZ`, ...),
//!   which sets the `DirectInput` key of command 123's keyboard device; the arrows, `Enter` /
//!   `Space` (action), `Escape` (cancel) and `ShiftLeft` / `ShiftRight` (run) also press the
//!   logical button.
//! - `mouse.jsonl` (optional): `{"tick": N, "x": .., "y": .., "left": .., "right": .., "middle":
//!   .., "wheel": .., "inside": ..}`; the pointer state holds from tick `N` until the next line
//!   (the wheel counts for tick `N` only).
//!
//! The game is read from `--data`, else the scenario's `data_dir` / `game_dir`. A packaged game
//! (`Data.wolf`) is mounted in memory like the player does; nothing is extracted. Saves go to an
//! in-memory folder: the game's own `Save/` is never read or written.
//!
//! The trace's `wait.timer` is always 0: the interpreters' wait counters are not exposed to the
//! host yet.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use serde::Serialize;
use wolf_core::interpreter::OPCODE_SAVE_LOAD;
use wolf_core::trace::{
    CommandTrace, ObjectTrace, TickTrace, TraceHandle, TraceSink, TraceValue, VarWriteTrace,
    WaitTrace,
};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles, dik_code};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

/// The slot the start save is loaded from.
const SLOT: i32 = 1;
/// The file of [`SLOT`] in the in-memory save folder.
const SLOT_FILE: &str = "Save/SaveData01.sav";
/// Command 220's load mode.
const SAVE_MODE_LOAD: i32 = 1;
/// Ticks run before the start save's load (the title boots) and after it settles.
const LOAD_TICKS: u32 = 5;
/// The most ticks the start save's load may take to settle.
const SETTLE_LIMIT: u32 = 1200;

// ---------------------------------------------------------------------------
// The scenario folder
// ---------------------------------------------------------------------------

/// `scenario.toml`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Scenario {
    ticks: u64,
    start_save: Option<String>,
    game_dir: Option<String>,
    data_dir: Option<String>,
    checkpoints: Vec<u64>,
}

/// Parses the `key = value` lines of `scenario.toml`.
fn parse_scenario(text: &str) -> Result<Scenario, String> {
    let mut scenario = Scenario::default();
    let mut has_ticks = false;
    for (number, raw) in text.lines().enumerate() {
        let line = number.saturating_add(1);
        let trimmed = strip_comment(raw).trim();
        if trimmed.is_empty() || trimmed.starts_with('[') && !trimmed.contains('=') {
            continue;
        }
        let (key, value) = trimmed
            .split_once('=')
            .ok_or_else(|| format!("scenario.toml:{line}: expected `key = value`"))?;
        let (key, value) = (key.trim(), value.trim());
        let bad = |what: &str| format!("scenario.toml:{line}: {key}: {what}");
        match key {
            "ticks" => {
                scenario.ticks = value.parse().map_err(|_| bad("not a tick count"))?;
                has_ticks = true;
            }
            "start_save" => {
                scenario.start_save = Some(parse_string(value).ok_or_else(|| bad("not a string"))?)
            }
            "game_dir" => {
                scenario.game_dir = Some(parse_string(value).ok_or_else(|| bad("not a string"))?)
            }
            "data_dir" => {
                scenario.data_dir = Some(parse_string(value).ok_or_else(|| bad("not a string"))?)
            }
            "checkpoints" => {
                let inner = value
                    .strip_prefix('[')
                    .and_then(|rest| rest.strip_suffix(']'))
                    .ok_or_else(|| bad("not a list"))?;
                scenario.checkpoints = inner
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(|item| item.parse::<u64>().map_err(|_| bad("not a tick list")))
                    .collect::<Result<_, _>>()?;
            }
            // Unknown keys (a scenario's notes) do not stop the run.
            _ => {}
        }
    }
    if has_ticks {
        Ok(scenario)
    } else {
        Err("scenario.toml: `ticks` is missing".to_owned())
    }
}

/// `line` without a trailing `#` comment (a `#` inside quotes stays).
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (at, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return line.get(..at).unwrap_or(line),
            _ => {}
        }
    }
    line
}

/// A double-quoted (or bare) TOML string value.
fn parse_string(value: &str) -> Option<String> {
    if let Some(inner) = value.strip_prefix('"') {
        return inner.strip_suffix('"').map(str::to_owned);
    }
    (!value.is_empty() && !value.contains('"')).then(|| value.to_owned())
}

/// One line of `input.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct InputEvent {
    tick: u64,
    #[serde(default)]
    down: Vec<String>,
    #[serde(default)]
    up: Vec<String>,
}

/// One line of `mouse.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct MouseEvent {
    tick: u64,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    left: bool,
    #[serde(default)]
    right: bool,
    #[serde(default)]
    middle: bool,
    #[serde(default)]
    wheel: i32,
    #[serde(default = "inside_default")]
    inside: bool,
}

const fn inside_default() -> bool {
    true
}

/// The non-blank lines of a JSONL file, each parsed as `T`, in file order.
fn parse_jsonl<T: serde::de::DeserializeOwned>(text: &str, file: &str) -> Result<Vec<T>, String> {
    let mut out = Vec::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let item = serde_json::from_str(line)
            .map_err(|why| format!("{file}:{}: {why}", number.saturating_add(1)))?;
        out.push(item);
    }
    Ok(out)
}

/// Holds or releases `name` (a logical button or a DOM key code) in `input`.
fn apply_key(input: &mut InputSnapshot, name: &str, held: bool) -> Result<(), String> {
    let logical = match name {
        "up" | "ArrowUp" => Some(&mut input.up),
        "down" | "ArrowDown" => Some(&mut input.down),
        "left" | "ArrowLeft" => Some(&mut input.left),
        "right" | "ArrowRight" => Some(&mut input.right),
        "action" | "Enter" | "Space" => Some(&mut input.action),
        "cancel" | "Escape" => Some(&mut input.cancel),
        "run" | "ShiftLeft" | "ShiftRight" => Some(&mut input.run),
        "sub" => Some(&mut input.sub),
        _ => None,
    };
    let is_logical = logical.is_some();
    if let Some(flag) = logical {
        *flag = held;
    }
    match dik_code(name) {
        Some(code) => input.keys.set(code, held),
        None if is_logical => {}
        None => return Err(format!("unknown key {name:?}")),
    }
    Ok(())
}

/// The input of every tick `0..ticks`: the keys and the pointer as the two scripts leave them.
fn build_inputs(
    ticks: u64,
    keys: &[InputEvent],
    mouse: &[MouseEvent],
) -> Result<Vec<InputSnapshot>, String> {
    let mut inputs = Vec::new();
    let mut held = InputSnapshot::default();
    let mut pointer = (0, 0);
    let mut key_events = keys.iter().peekable();
    let mut mouse_events = mouse.iter().peekable();
    for tick in 0..ticks {
        while let Some(event) = key_events.next_if(|event| event.tick <= tick) {
            // The releases of a line come first, so a key in both lists ends up held.
            for key in &event.up {
                apply_key(&mut held, key, false)?;
            }
            for key in &event.down {
                apply_key(&mut held, key, true)?;
            }
        }
        let mut snapshot = held;
        while let Some(event) = mouse_events.next_if(|event| event.tick <= tick) {
            let mouse = &mut snapshot.mouse;
            mouse.dx = event.x.saturating_sub(pointer.0);
            mouse.dy = event.y.saturating_sub(pointer.1);
            pointer = (event.x, event.y);
            mouse.x = event.x;
            mouse.y = event.y;
            mouse.left = event.left;
            mouse.right = event.right;
            mouse.middle = event.middle;
            mouse.inside = event.inside;
            // The wheel and the movement count for the line's own tick only.
            mouse.wheel = if event.tick == tick { event.wheel } else { 0 };
            held.mouse = *mouse;
            held.mouse.wheel = 0;
            held.mouse.dx = 0;
            held.mouse.dy = 0;
        }
        if mouse_events.peek().is_none() && snapshot.mouse == InputSnapshot::default().mouse {
            // No pointer script, or none reached yet: the pointer stays out of the window.
        }
        // Carry the pointer between lines.
        if snapshot.mouse == InputSnapshot::default().mouse {
            snapshot.mouse = held.mouse;
        }
        inputs.push(snapshot);
    }
    Ok(inputs)
}

// ---------------------------------------------------------------------------
// The trace
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, PartialEq, Eq)]
struct CmdLine {
    ev: u32,
    pg: u32,
    cc: i32,
    ip: u32,
    args: Vec<i32>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(untagged)]
enum VarValue {
    Int(i32),
    Text(String),
}

impl From<TraceValue<'_>> for VarValue {
    fn from(value: TraceValue<'_>) -> Self {
        match value {
            TraceValue::Int(n) => Self::Int(n),
            TraceValue::Text(text) => Self::Text(text.to_owned()),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct VarLine {
    k: &'static str,
    i: String,
    old: VarValue,
    new: VarValue,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct HeroLine {
    x: i32,
    y: i32,
    dir: u8,
    vx: i32,
    vy: i32,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct EvtLine {
    id: i32,
    x: i32,
    y: i32,
    dir: u8,
    vis: u8,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct WaitLine {
    msg: u8,
    key: u8,
    timer: u32,
}

/// The state a checkpoint tick adds as `dump`.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct DumpLine {
    map: u32,
    tile: (i32, i32),
}

/// One line of `engine.trace.jsonl`, the fields in the schema's order.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct TickLine {
    t: u64,
    cmds: Vec<CmdLine>,
    vars: Vec<VarLine>,
    hero: HeroLine,
    evts: Vec<EvtLine>,
    wait: WaitLine,
    #[serde(skip_serializing_if = "Option::is_none")]
    dump: Option<DumpLine>,
}

impl TickLine {
    /// The line as JSON text, without the newline.
    fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|why| format!("{{\"error\":\"{why}\"}}"))
    }
}

/// The sink: gathers what one tick reports and turns each finished tick into a [`TickLine`].
#[derive(Default)]
struct Recorder {
    tick: u64,
    cmds: Vec<CmdLine>,
    vars: Vec<VarLine>,
    lines: Vec<TickLine>,
}

impl TraceSink for Recorder {
    fn command(&mut self, command: &CommandTrace<'_>) {
        self.cmds.push(CmdLine {
            ev: command.event,
            pg: command.page,
            cc: command.code,
            ip: command.ip,
            args: command.args.to_vec(),
        });
    }

    fn var_write(&mut self, write: &VarWriteTrace<'_>) {
        self.vars.push(VarLine {
            k: write.space.name(),
            i: write.index.to_string(),
            old: write.old.into(),
            new: write.new.into(),
        });
    }

    fn tick(&mut self, tick: &TickTrace<'_>) {
        let line = TickLine {
            t: self.tick,
            cmds: std::mem::take(&mut self.cmds),
            vars: std::mem::take(&mut self.vars),
            hero: HeroLine {
                x: tick.hero.x,
                y: tick.hero.y,
                dir: tick.hero.dir,
                vx: tick.hero.vx,
                vy: tick.hero.vy,
            },
            evts: tick
                .events
                .iter()
                .map(|event| EvtLine {
                    id: event.id,
                    x: event.x,
                    y: event.y,
                    dir: event.dir,
                    vis: u8::from(event.visible),
                })
                .collect(),
            wait: WaitLine {
                msg: u8::from(tick.wait.message),
                key: u8::from(tick.wait.key),
                timer: tick.wait.timer,
            },
            dump: None,
        };
        self.lines.push(line);
    }
}

/// The trace file's text: one line per tick, each ending in a newline.
fn render_trace(lines: &[TickLine]) -> String {
    let mut out = String::new();
    for line in lines {
        // Writing to a `String` cannot fail.
        let _ = writeln!(out, "{}", line.to_json());
    }
    out
}

/// The hero's and the map events' state at the end of a tick.
fn object_states(host: &EngineHost) -> (ObjectTrace, Vec<ObjectTrace>) {
    let half_tiles = |tile: i32, half: i32| tile.saturating_mul(2).saturating_add(half);
    let hero = &host.player;
    let hero = ObjectTrace {
        id: -1,
        x: half_tiles(hero.tile_x, hero.half.0),
        y: half_tiles(hero.tile_y, hero.half.1),
        dir: hero.facing as u8,
        vx: hero.pixel.0,
        vy: hero.pixel.1,
        visible: true,
    };
    let events = host
        .events
        .actors
        .iter()
        .enumerate()
        .map(|(index, actor)| {
            let body = &actor.body;
            let id = actor
                .event_id
                .or_else(|| host.map.events.get(index).map(|event| event.id))
                .and_then(|id| i32::try_from(id).ok())
                .unwrap_or(-2);
            ObjectTrace {
                id,
                x: half_tiles(body.tile_x, body.half.0),
                y: half_tiles(body.tile_y, body.half.1),
                dir: body.facing as u8,
                vx: body.pixel.0,
                vy: body.pixel.1,
                visible: actor.page.is_some() && !actor.is_erased() && actor.opacity > 0,
            }
        })
        .collect();
    (hero, events)
}

/// What the interpreters wait for now.
fn wait_state(host: &EngineHost) -> WaitTrace {
    WaitTrace {
        message: host.events.shown_message().is_some()
            || host.events.interpreter.choices().is_some(),
        key: host.events.interpreter.is_waiting_for_key(),
        timer: 0,
    }
}

// ---------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    scenario_dir: PathBuf,
    data: Option<PathBuf>,
    out: Option<PathBuf>,
}

fn usage() -> &'static str {
    "usage: run_scenario <scenario_dir> [--data DIR] [--out FILE]"
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut dir = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data" => {
                let value = args.next().ok_or("--data needs a folder")?;
                options.data = Some(PathBuf::from(value));
            }
            "--out" => {
                let value = args.next().ok_or("--out needs a file")?;
                options.out = Some(PathBuf::from(value));
            }
            flag if flag.starts_with("--") => {
                return Err(format!("unknown argument {flag:?}\n{}", usage()));
            }
            positional if dir.is_none() => dir = Some(PathBuf::from(positional)),
            extra => return Err(format!("unexpected argument {extra:?}\n{}", usage())),
        }
    }
    options.scenario_dir = dir.ok_or_else(|| usage().to_owned())?;
    Ok(options)
}

/// The `Data` folder (or the folder of archives) the run reads.
fn resolve_data(options: &Options, scenario: &Scenario) -> Result<PathBuf, String> {
    let relative = |path: &str| -> PathBuf {
        let path = Path::new(path);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            options.scenario_dir.join(path)
        }
    };
    if let Some(data) = &options.data {
        return Ok(data.clone());
    }
    if let Some(data) = &scenario.data_dir {
        return Ok(relative(data));
    }
    if let Some(game) = &scenario.game_dir {
        let game = relative(game);
        let data = game.join("Data");
        // A packaged game has no `Data` folder: its folder holds `Data.wolf`.
        return Ok(if data.is_dir() { data } else { game });
    }
    Err("no game: pass --data DIR or set `game_dir` / `data_dir` in scenario.toml".to_owned())
}

fn load_command(mode: i32) -> EventCommand {
    EventCommand {
        command_type: OPCODE_SAVE_LOAD,
        int_args: vec![mode, SLOT],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// Loads `save` as the game's own load entry does, then lets the load settle.
fn load_start_save(host: &mut EngineHost, saves: &MemorySaves, save: &[u8]) -> Result<(), String> {
    if !saves.write(SLOT_FILE, save) {
        return Err("the start save could not be staged".to_owned());
    }
    for _ in 0..LOAD_TICKS {
        host.step();
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events
        .interpreter
        .start(scope, &[load_command(SAVE_MODE_LOAD)]);
    host.step();
    let mut ticks = 0;
    while host.events.interpreter.is_running()
        || host
            .events
            .world
            .screen_transition
            .holds_events(&host.events.world.transition)
    {
        if ticks >= SETTLE_LIMIT {
            return Err(format!(
                "the start save's load did not end in {SETTLE_LIMIT} ticks"
            ));
        }
        host.step();
        ticks += 1;
    }
    for _ in 0..LOAD_TICKS {
        host.step();
    }
    Ok(())
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(format!("{}: {why}", path.display())),
    }
}

fn run(options: &Options) -> Result<(PathBuf, u64), String> {
    let dir = &options.scenario_dir;
    let scenario_path = dir.join("scenario.toml");
    let scenario = parse_scenario(
        &std::fs::read_to_string(&scenario_path)
            .map_err(|why| format!("{}: {why}", scenario_path.display()))?,
    )?;
    let keys: Vec<InputEvent> = match read_optional(&dir.join("input.jsonl"))? {
        Some(text) => parse_jsonl(&text, "input.jsonl")?,
        None => Vec::new(),
    };
    let mouse: Vec<MouseEvent> = match read_optional(&dir.join("mouse.jsonl"))? {
        Some(text) => parse_jsonl(&text, "mouse.jsonl")?,
        None => Vec::new(),
    };
    let inputs = build_inputs(scenario.ticks, &keys, &mouse)?;

    let data_dir = resolve_data(options, &scenario)?;
    if !data_dir.is_dir() {
        return Err(format!("data folder {} not found", data_dir.display()));
    }
    // A packaged game's `*.wolf` archives are mounted in memory by the virtual file system.
    let files = open_dir_files(&data_dir);
    let loaded = AssetLoader::load_from(Some(files));
    let mut host = EngineHost::new(loaded);
    host.use_game_step_unit();

    let saves = Rc::new(MemorySaves::new());
    host.set_save_files(saves.clone());
    if let Some(start) = &scenario.start_save {
        let path = dir.join(start);
        let bytes = std::fs::read(&path).map_err(|why| format!("{}: {why}", path.display()))?;
        load_start_save(&mut host, &saves, &bytes)?;
    }

    let recorder = Rc::new(RefCell::new(Recorder::default()));
    host.events.world.trace = TraceHandle::new(recorder.clone());
    for (tick, input) in (0u64..).zip(inputs) {
        host.input = input;
        recorder.borrow_mut().tick = tick;
        host.step();
        let (hero, events) = object_states(&host);
        host.events.world.trace.tick(&TickTrace {
            hero,
            events: &events,
            wait: wait_state(&host),
        });
        if scenario.checkpoints.contains(&tick)
            && let Some(line) = recorder.borrow_mut().lines.last_mut()
        {
            line.dump = Some(DumpLine {
                map: host.events.map_id,
                tile: (host.player.tile_x, host.player.tile_y),
            });
        }
    }
    host.events.world.trace = TraceHandle::off();

    let out = options
        .out
        .clone()
        .unwrap_or_else(|| dir.join("engine.trace.jsonl"));
    let recorder = recorder.borrow();
    std::fs::write(&out, render_trace(&recorder.lines))
        .map_err(|why| format!("{}: {why}", out.display()))?;
    Ok((out, scenario.ticks))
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
        Ok((out, ticks)) => {
            println!("{ticks} ticks traced to {}", out.display());
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::trace::{TraceIndex, TraceSpace};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn scenario_toml_reads_its_keys() {
        let text = "# a note\nticks = 120\nstart_save = \"saves/a.sav\" # the start\n\
                    game_dir = \"../game\"\ncheckpoints = [10, 60]\nname = \"x\"\n";
        let scenario = parse_scenario(text).unwrap();
        assert_eq!(scenario.ticks, 120);
        assert_eq!(scenario.start_save.as_deref(), Some("saves/a.sav"));
        assert_eq!(scenario.game_dir.as_deref(), Some("../game"));
        assert_eq!(scenario.data_dir, None);
        assert_eq!(scenario.checkpoints, vec![10, 60]);
        assert!(parse_scenario("start_save = \"a\"").is_err());
        assert!(parse_scenario("ticks = many").is_err());
    }

    #[test]
    fn input_jsonl_holds_keys_between_events() {
        let text = "{\"tick\": 1, \"down\": [\"ArrowRight\", \"action\"]}\n\n\
                    {\"tick\": 3, \"up\": [\"ArrowRight\"]}\n";
        let keys: Vec<InputEvent> = parse_jsonl(text, "input.jsonl").unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[1].up, vec!["ArrowRight".to_owned()]);
        let inputs = build_inputs(5, &keys, &[]).unwrap();
        let right: Vec<bool> = inputs.iter().map(|input| input.right).collect();
        assert_eq!(right, [false, true, true, false, false]);
        assert!(inputs[4].action && !inputs[0].action);
        assert!(inputs[1].keys.is_held(dik_code("ArrowRight").unwrap()));
        assert!(!inputs[3].keys.is_held(dik_code("ArrowRight").unwrap()));
    }

    #[test]
    fn input_jsonl_rejects_bad_lines_and_keys() {
        let bad: Result<Vec<InputEvent>, _> = parse_jsonl("{\"tick\": \"x\"}", "input.jsonl");
        assert!(bad.unwrap_err().starts_with("input.jsonl:1:"));
        let keys = [InputEvent {
            tick: 0,
            down: vec!["NoSuchKey".to_owned()],
            up: Vec::new(),
        }];
        assert!(build_inputs(1, &keys, &[]).is_err());
    }

    #[test]
    fn mouse_jsonl_holds_the_pointer_and_the_wheel_once() {
        let text = "{\"tick\": 1, \"x\": 40, \"y\": 30, \"left\": true, \"wheel\": 2}\n\
                    {\"tick\": 3, \"x\": 40, \"y\": 30}\n";
        let mouse: Vec<MouseEvent> = parse_jsonl(text, "mouse.jsonl").unwrap();
        let inputs = build_inputs(4, &[], &mouse).unwrap();
        assert!(!inputs[0].mouse.inside);
        assert_eq!((inputs[1].mouse.x, inputs[1].mouse.dx), (40, 40));
        assert_eq!(inputs[1].mouse.wheel, 2);
        assert!(inputs[2].mouse.left && inputs[2].mouse.wheel == 0);
        assert!(!inputs[3].mouse.left);
    }

    #[test]
    fn trace_lines_follow_schema_v1() {
        let mut recorder = Recorder::default();
        recorder.tick = 412;
        recorder.command(&CommandTrace {
            event: 17,
            page: 0,
            common_event: None,
            code: 111,
            ip: 6,
            args: &[1_100_000, 0, 0],
        });
        recorder.var_write(&VarWriteTrace {
            space: TraceSpace::System,
            index: TraceIndex::Slot(14),
            old: TraceValue::Int(0),
            new: TraceValue::Int(1),
        });
        recorder.var_write(&VarWriteTrace {
            space: TraceSpace::VariableDb,
            index: TraceIndex::Cell {
                ty: 3,
                data: 12,
                field: 4,
            },
            old: TraceValue::Text("a\"b"),
            new: TraceValue::Int(6),
        });
        let object = |id, x| ObjectTrace {
            id,
            x,
            y: 512,
            dir: 4,
            vx: 0,
            vy: 0,
            visible: true,
        };
        recorder.tick(&TickTrace {
            hero: ObjectTrace {
                dir: 2,
                ..object(-1, 640)
            },
            events: &[object(17, 704)],
            wait: WaitTrace {
                message: true,
                key: false,
                timer: 0,
            },
        });
        let text = render_trace(&recorder.lines);
        assert!(text.ends_with('\n') && text.lines().count() == 1);
        assert_eq!(
            text.trim_end(),
            concat!(
                r#"{"t":412,"cmds":[{"ev":17,"pg":0,"cc":111,"ip":6,"args":[1100000,0,0]}],"#,
                r#""vars":[{"k":"sys","i":"14","old":0,"new":1},"#,
                r#"{"k":"cdb","i":"3:12:4","old":"a\"b","new":6}],"#,
                r#""hero":{"x":640,"y":512,"dir":2,"vx":0,"vy":0},"#,
                r#""evts":[{"id":17,"x":704,"y":512,"dir":4,"vis":1}],"#,
                r#""wait":{"msg":1,"key":0,"timer":0}}"#
            )
        );
        // The next tick starts empty.
        recorder.tick(&TickTrace {
            hero: object(-1, 640),
            events: &[],
            wait: WaitTrace::default(),
        });
        assert!(recorder.lines[1].cmds.is_empty() && recorder.lines[1].vars.is_empty());
    }

    #[test]
    fn dump_is_added_only_when_set() {
        let mut line = TickLine {
            t: 0,
            cmds: Vec::new(),
            vars: Vec::new(),
            hero: HeroLine {
                x: 0,
                y: 0,
                dir: 2,
                vx: 0,
                vy: 0,
            },
            evts: Vec::new(),
            wait: WaitLine {
                msg: 0,
                key: 0,
                timer: 0,
            },
            dump: None,
        };
        assert!(!line.to_json().contains("dump"));
        line.dump = Some(DumpLine {
            map: 3,
            tile: (1, 2),
        });
        assert!(
            line.to_json()
                .ends_with(r#","dump":{"map":3,"tile":[1,2]}}"#)
        );
    }

    #[test]
    fn options_and_data_resolution() {
        let options = parse_options(&args(&["scn", "--data", "d", "--out", "o.jsonl"])).unwrap();
        assert_eq!(options.scenario_dir, PathBuf::from("scn"));
        assert_eq!(options.data, Some(PathBuf::from("d")));
        assert_eq!(options.out, Some(PathBuf::from("o.jsonl")));
        assert!(parse_options(&args(&[])).is_err());
        assert!(parse_options(&args(&["scn", "--nope"])).is_err());

        let scenario = Scenario {
            data_dir: Some("Data".to_owned()),
            ..Scenario::default()
        };
        let plain = parse_options(&args(&["scn"])).unwrap();
        assert_eq!(
            resolve_data(&plain, &scenario).unwrap(),
            PathBuf::from("scn/Data")
        );
        assert_eq!(
            resolve_data(&options, &scenario).unwrap(),
            PathBuf::from("d")
        );
        assert!(resolve_data(&plain, &Scenario::default()).is_err());
    }
}
