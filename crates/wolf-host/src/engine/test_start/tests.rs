//! Synthetic (Tier 1) tests of "Start a test here", on the blank project.

use std::path::Path;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::{MemorySaves, SaveFiles};
use wolf_parsers::{CommonEvent, WolfString};

use super::*;
use crate::engine::savestate::tests::{command, run};
use crate::sideload::{read_zip_directory, read_zip_entry};

const SLOT_FILE: &str = "Save/SaveData01.sav";

fn blank_game(saves: &MemorySaves) -> EngineHost {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wolf-parsers/tests/fixtures/blank_project/Data");
    let mut host = EngineHost::new(AssetLoader::load_from(Some(crate::open_dir_files(&data))));
    host.set_save_files(Rc::new(saves.clone()));
    host
}

/// A recording game that has stood a while, with a variable to carry and a player's own files.
fn quiet_game(saves: &MemorySaves) -> EngineHost {
    saves.write(SLOT_FILE, b"the player's own slot");
    saves.write("Save/System.sav", b"kept across saves");
    let mut host = blank_game(saves);
    host.set_developer_recording_enabled(true);
    run(&mut host, 0..30);
    host.events.world.variables.globals.insert(5, 41);
    host
}

fn bundled(host: &EngineHost) -> Vec<u8> {
    host.build_bug_bundle_at("", &[], "test", 0).unwrap()
}

fn zip_file(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let entries = read_zip_directory(bytes).unwrap();
    let entry = entries.iter().find(|entry| entry.name == name)?;
    Some(read_zip_entry(bytes, entry).unwrap())
}

#[test]
fn the_key_starts_the_recording_from_a_save_and_touches_no_file_of_the_player() {
    let saves = MemorySaves::new();
    let mut host = quiet_game(&saves);
    let at = (host.events.map_id, host.player.tile_x, host.player.tile_y);
    let facing = host.player.facing;
    assert_eq!(host.start_test_here(), Ok(TestStart { lost: Vec::new() }));
    assert_eq!(
        (host.events.map_id, host.player.tile_x, host.player.tile_y),
        at
    );
    assert_eq!(host.player.facing, facing);
    assert_eq!(host.events.world.variables.globals.get(&5), Some(&41));
    assert_eq!(
        saves.read(SLOT_FILE),
        Some(b"the player's own slot".to_vec())
    );
    assert_eq!(
        saves.read("Save/System.sav"),
        Some(b"kept across saves".to_vec())
    );
    assert_eq!(saves.list("Save").len(), 2, "no file was added");

    run(&mut host, 30..40);
    let bundle = bundled(&host);
    let manifest = String::from_utf8(zip_file(&bundle, "manifest.json").unwrap()).unwrap();
    for field in [
        "\"start\": {\"kind\": \"test_start\", \"save\": \"SaveData01.sav\"",
        "\"system\": \"System.sav\"}",
        "\"previous_start\": null",
    ] {
        assert!(manifest.contains(field), "{field} in {manifest}");
    }
    assert_eq!(
        zip_file(&bundle, "start/Save/System.sav"),
        Some(b"kept across saves".to_vec())
    );
    assert_ne!(
        zip_file(&bundle, "start/Save/SaveData01.sav"),
        Some(b"the player's own slot".to_vec())
    );
}

#[test]
fn the_game_after_the_key_is_as_a_load_of_that_save_leaves_it() {
    let saves = MemorySaves::new();
    let mut host = quiet_game(&saves);
    host.start_test_here().unwrap();
    stand(&mut host);
    let save = zip_file(&bundled(&host), "start/Save/SaveData01.sav").unwrap();

    // Another game, on its way, loads that save by its own command 220.
    let theirs = MemorySaves::new();
    theirs.write(SLOT_FILE, &save);
    theirs.write("Save/System.sav", b"kept across saves");
    let mut other = blank_game(&theirs);
    stand(&mut other);
    other.events.world.common_events = wolf_core::CommonEvents::new(&[load_once()]);
    other.events.world.variables.globals.insert(20, 1);
    stand(&mut other);
    other.events.world.common_events = wolf_core::CommonEvents::new(&[]);
    stand(&mut other);

    assert_eq!(other.events.map_id, host.events.map_id);
    assert_eq!(
        (
            other.player.tile_x,
            other.player.tile_y,
            other.player.facing
        ),
        (host.player.tile_x, host.player.tile_y, host.player.facing)
    );
    assert_eq!(
        other.events.world.variables.globals,
        host.events.world.variables.globals
    );
    assert_eq!(other.events.world.party, host.events.world.party);
    assert_eq!(other.events.world.pictures, host.events.world.pictures);
}

/// One tick with nothing held.
fn stand(host: &mut EngineHost) {
    host.input = wolf_core::InputSnapshot::default();
    host.step();
}

fn load_once() -> CommonEvent {
    CommonEvent {
        id: 1,
        condition_flags: 0x22,
        condition_variable: 2_000_020,
        condition_value: 1,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("test"),
        commands: vec![command(121, &[2_000_020, 0, 0, 0]), command(220, &[1, 1])],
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

fn start_command(host: &mut EngineHost, commands: &[wolf_parsers::EventCommand]) {
    let scope = wolf_core::variables::EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.interpreter.start(scope, commands);
}

#[test]
fn the_key_is_refused_where_a_save_would_lose_the_moment() {
    let refused = |name: &str, prepare: fn(&mut EngineHost)| {
        let saves = MemorySaves::new();
        let mut host = quiet_game(&saves);
        assert_eq!(host.test_start_refusal(), None);
        prepare(&mut host);
        let before = host.tick_count;
        assert_eq!(host.start_test_here(), Err(name), "{name}");
        assert_eq!(host.tick_count, before);
        assert_eq!(saves.list("Save").len(), 2);
    };
    refused("Developer Mode is off", |host| {
        host.set_developer_recording_enabled(false);
    });
    refused("an event is running", |host| {
        start_command(host, &[command(180, &[100])]);
        host.step();
    });
    refused("a message, choice or input box is open", |host| {
        let mut message = command(101, &[]);
        message.str_args = vec![WolfString::new("Hello")];
        start_command(host, &[message]);
        host.step();
    });
    refused("a screen transition is running", |host| {
        let settings = host.events.world.transition;
        host.events
            .world
            .screen_transition
            .start_map_transfer(&settings, false);
    });
    refused("a character is on a route", |host| {
        let route = wolf_parsers::command::MovementRoute {
            unknown: [0; 5],
            flags: 0,
            commands: Vec::new(),
        };
        host.events.hero.restore_forced_route(route, 0);
    });
    refused("the hero is between two tiles", |host| {
        host.player.is_moving = true;
    });
    refused("the hero cannot move (a menu or a scene)", |host| {
        host.events.world.key_permissions.movement.up = false;
    });
    refused("this looks like the title screen", |host| {
        host.events.hero.opacity = 0;
    });
}

#[test]
fn a_game_whose_saves_cannot_be_written_is_refused_and_goes_on_as_it_was() {
    let saves = MemorySaves::new();
    let mut host = quiet_game(&saves);
    host.start.system_info.native_save_magic = None;
    host.set_save_files(Rc::new(saves.clone()));
    let at = (host.tick_count, host.player.tile_x, host.player.tile_y);
    assert_eq!(
        host.start_test_here(),
        Err("this game's saves cannot be written in its own format")
    );
    assert_eq!(
        (host.tick_count, host.player.tile_x, host.player.tile_y),
        at
    );
    assert_eq!(
        saves.read(SLOT_FILE),
        Some(b"the player's own slot".to_vec())
    );
}
