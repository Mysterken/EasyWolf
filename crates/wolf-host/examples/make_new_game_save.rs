//! Starts a game from nothing, presses keys, and writes the save the engine makes there, so it
//! can be tried elsewhere. Tooling only.
//!
//! ```text
//! make_new_game_save GAME_DIR OUT_DIR KEY...
//! ```
//!
//! A key is `z` (confirm), `x` (cancel), `u` or `d` (up, down), or `wN` (wait `N` steps). `t:TEXT`
//! shows `TEXT`, codes and all, as a picture that is on screen when the game saves. The save is
//! written as `OUT_DIR/SaveData01.sav`, with `System.sav` beside it if the game keeps one, and what
//! it holds for each text picture is printed.

use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::{CommonEventDef, EventScope, InputSnapshot, MemorySaves, NativeSave, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::text::WolfEncoding;
use wolf_parsers::{CommonEvent, EventCommand, WolfString};

/// The command that saves or loads, and its words for "save to slot 2".
const SAVE_COMMAND: u32 = 220;
const SAVE_SLOT_2: [i32; 2] = [0, 2];
/// The picture command, and its words for "show a text picture number 2000 at (20, 20)".
const PICTURE_COMMAND: u32 = 150;
const SHOW_TEXT: [i32; 11] = [32, 2000, 0, 1, 1, 1, 255, 20, 20, 100, 0];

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

fn command(command_type: u32, int_args: &[i32], str_args: Vec<WolfString>) -> EventCommand {
    EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args,
        route: None,
    }
}

fn save_event(texts: &[&str]) -> CommonEvent {
    let mut commands: Vec<EventCommand> = texts
        .iter()
        .map(|text| command(PICTURE_COMMAND, &SHOW_TEXT, vec![WolfString::new(*text)]))
        .collect();
    commands.push(command(SAVE_COMMAND, &SAVE_SLOT_2, Vec::new()));
    CommonEvent {
        id: 9999,
        condition_flags: 0,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("save"),
        commands,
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
    let mut texts = Vec::new();
    for key in keys {
        if let Some(text) = key.strip_prefix("t:") {
            texts.push(text);
            continue;
        }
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
    let event = CommonEventDef::from(&save_event(&texts));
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
    print_text_pictures(&written)?;
    std::fs::create_dir_all(out).map_err(|error| error.to_string())?;
    let out = Path::new(out);
    std::fs::write(out.join("SaveData01.sav"), written).map_err(|error| error.to_string())?;
    if let Some(system) = saves.read("Save/System.sav") {
        std::fs::write(out.join("System.sav"), system).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Prints what the save holds for each text picture.
fn print_text_pictures(save: &[u8]) -> Result<(), String> {
    let save = NativeSave::parse(save).map_err(|error| error.to_string())?;
    // The later layouts of the save keep their text in UTF-8.
    let encoding = if save.header.version_magic < 0x90 {
        WolfEncoding::ShiftJis
    } else {
        WolfEncoding::Utf8
    };
    let stream = save.native_stream().map_err(|error| error.to_string())?;
    for picture in stream.pictures.iter().filter(|p| p.is_text != 0) {
        println!(
            "text picture {}: {:?}",
            picture.id,
            picture.text.text(encoding)
        );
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
