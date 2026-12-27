//! Starts a game from nothing, presses keys, and writes the save the engine makes there, so it
//! can be tried elsewhere. Tooling only.
//!
//! ```text
//! make_new_game_save GAME_DIR OUT_DIR KEY...
//! ```
//!
//! A key is `z` (confirm), `x` (cancel), `u` or `d` (up, down), or `wN` (wait `N` steps). The
//! save is written as `OUT_DIR/SaveData01.sav`, with `System.sav` beside it if the game keeps one.

use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::{CommonEventDef, EventScope, InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{CommonEvent, EventCommand, WolfString};

/// The command that saves or loads, and its words for "save to slot 2".
const SAVE_COMMAND: u32 = 220;
const SAVE_SLOT_2: [i32; 2] = [0, 2];

fn hold(host: &mut EngineHost, input: InputSnapshot, after: u32) {
    host.input = input;
    for _ in 0..6 {
        host.step();
    }
    host.input = InputSnapshot::default();
    for _ in 0..after {
        host.step();
    }
}

fn save_event() -> CommonEvent {
    CommonEvent {
        id: 9999,
        condition_flags: 0,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("save"),
        commands: vec![EventCommand {
            command_type: SAVE_COMMAND,
            int_args: SAVE_SLOT_2.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }],
        description: WolfString::default(),
        memo: WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0; 5],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: WolfString::default(),
        return_value: None,
    }
}

fn run(game: &str, out: &str, keys: &[String]) -> Result<(), String> {
    let saves = Rc::new(MemorySaves::new());
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(Path::new(
        game,
    )))));
    host.use_high_res_ui();
    host.use_game_step_unit();
    host.set_save_files(saves.clone());
    for key in keys {
        let mut input = InputSnapshot::default();
        match key.as_str() {
            "z" => input.action = true,
            "x" => input.cancel = true,
            "u" => input.up = true,
            "d" => input.down = true,
            wait => {
                let steps: u32 = wait
                    .strip_prefix('w')
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| format!("unknown key {wait:?}"))?;
                for _ in 0..steps {
                    host.step();
                }
                continue;
            }
        }
        let after = if input.action { 0 } else { 30 };
        hold(&mut host, input, after);
    }
    let event = CommonEventDef::from(&save_event());
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.interpreter.start_common(scope, &event);
    for _ in 0..30 {
        host.step();
    }
    let written = saves
        .read("Save/SaveData02.sav")
        .ok_or("the engine wrote no save")?;
    std::fs::create_dir_all(out).map_err(|error| error.to_string())?;
    let out = Path::new(out);
    std::fs::write(out.join("SaveData01.sav"), written).map_err(|error| error.to_string())?;
    if let Some(system) = saves.read("Save/System.sav") {
        std::fs::write(out.join("System.sav"), system).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [game, out, keys @ ..] = args.as_slice() else {
        eprintln!("usage: make_new_game_save GAME_DIR OUT_DIR KEY...");
        return ExitCode::FAILURE;
    };
    match run(game, out, keys) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
