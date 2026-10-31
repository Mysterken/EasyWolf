//! `EASYWolf` host rule: while a tap walk steps the hero, command 123's basic-key read sees the
//! direction of the step as held, so a map event that waits for "any direction" (a v2.x Wolf game's
//! room-name label) ends as it does with a key. Not Game.exe behaviour. Runs on the synthetic
//! game, so no `.targets/` is needed.

use pretty_assertions::assert_eq;
use wolf_core::input::MouseState;
use wolf_core::{BasicKeyRead, EventScope, InputSnapshot, NO_MAP_EVENT};
use wolf_host::{AssetLoader, EngineHost};
use wolf_parsers::{CommonEvent, EventCommand, WolfString};

/// The flag the parallel event raises when its wait is answered.
const DONE: i32 = 2_000_009;

fn command(command_type: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// A host whose game has one parallel common event, running while V[9] is 0, that waits for one
/// of the four direction keys (command 123, basic keys, "held" read, wait) and then raises V[9],
/// the way Common Event 76 of a v2.x Wolf game waits for the first step.
fn waiting_game() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    let waiter = CommonEvent {
        id: 1,
        // Parallel (2), and while the variable equals the value (2).
        condition_flags: 0x22,
        condition_variable: DONE,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("Waiter"),
        commands: vec![
            // 4-dir, wait for input.
            command(123, &[2_000_000, 0x81]),
            command(121, &[DONE, 1, 0, 0x100]),
        ],
        description: WolfString::default(),
        memo: WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0, 1, 2, 3, 4],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: WolfString::default(),
        return_value: None,
    };
    host.events.world.common_events = wolf_core::CommonEvents::new(&[waiter]);
    host
}

fn done(host: &EngineHost) -> i32 {
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: NO_MAP_EVENT,
    };
    host.events.world.variables.get_int(scope, DONE)
}

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// Presses the left button at the centre of tile `(x, y)` for one tick, then lets go.
fn tap_tile(host: &mut EngineHost, (x, y): (i32, i32)) {
    let tile = host.tile_size as i32;
    let camera = host.events.world.variables.camera;
    host.input = InputSnapshot {
        mouse: MouseState {
            x: x * tile + tile / 2 - camera.0,
            y: y * tile + tile / 2 - camera.1,
            left: true,
            ..MouseState::default()
        },
        ..InputSnapshot::NONE
    };
    host.step();
    host.input = InputSnapshot::NONE;
}

#[test]
fn a_tap_walk_answers_a_wait_for_a_direction() {
    let mut host = waiting_game();
    run(&mut host, 5);
    assert_eq!(done(&host), 0, "nothing answered the wait yet");
    let start = (host.player.tile_x, host.player.tile_y);
    let goal = (start.0 + 3, start.1);
    tap_tile(&mut host, goal);
    assert!(host.is_tap_walking());
    run(&mut host, 200);
    assert_eq!(done(&host), 1, "the first step ended the wait");
    // The fed direction neither cancelled the walk nor drove the hero by itself.
    assert_eq!((host.player.tile_x, host.player.tile_y), goal);
    assert!(!host.is_tap_walking());
}

#[test]
fn without_a_tap_walk_the_wait_goes_on() {
    let mut host = waiting_game();
    run(&mut host, 200);
    assert_eq!(done(&host), 0);
    assert_eq!(
        host.events.world.basic_key_reads.parallel,
        Some(BasicKeyRead::Waiting),
        "the read is still the wait, as for a real key"
    );
}

#[test]
fn the_fed_direction_does_not_walk_the_hero_once_the_walk_is_over() {
    let mut host = waiting_game();
    let start = (host.player.tile_x, host.player.tile_y);
    let goal = (start.0 + 2, start.1);
    tap_tile(&mut host, goal);
    run(&mut host, 200);
    assert_eq!((host.player.tile_x, host.player.tile_y), goal);
    run(&mut host, 100);
    assert_eq!((host.player.tile_x, host.player.tile_y), goal, "still");
}
