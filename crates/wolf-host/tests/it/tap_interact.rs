//! `EASYWolf` host rule: a tap on a map event the action key can start walks the hero to the
//! nearest tile from which the key would reach it, turns the hero toward it and presses Confirm
//! once (`EngineHost::tap_interact`). Not Game.exe behaviour. Runs on the v3.691 sample game
//! (map 1 `SampleMapA`); skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::input::MouseState;
use wolf_core::{Direction, EventScope, InputSnapshot, NO_MAP_EVENT};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{EventCommand, WolfString};

const MAP_A: u32 = 1;
const MAP_B: u32 = 2;

// Events of SampleMapA by id.
const INNKEEPER: u32 = 1;
const DUNGEON_DOOR: u32 = 2;
const SIGN: u32 = 3;
const PROFESSOR: u32 = 7;
const YUICHI: u32 = 0;
const CHEST: u32 = 12;

fn sample() -> Option<EngineHost> {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v3691_en/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    Some(EngineHost::new(AssetLoader::load_from(Some(
        open_dir_files(&data),
    ))))
}

/// The hero on `(x, y)` of `SampleMapA`, facing down, 10 ticks to settle.
fn on_map_a(x: i32, y: i32) -> Option<EngineHost> {
    let mut host = sample()?;
    host.transfer(MAP_A, x, y).expect("SampleMapA");
    host.player.facing = Direction::Down;
    for _ in 0..10 {
        host.step();
    }
    Some(host)
}

fn hero(host: &EngineHost) -> (i32, i32) {
    (host.player.tile_x, host.player.tile_y)
}

/// Presses the left button at the centre of tile `(x, y)` for one tick, then lets go.
fn tap(host: &mut EngineHost, (x, y): (i32, i32)) {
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

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// Steps until the main event `event_id` runs; the ticks it took, or `None` after `limit`.
fn until_event(host: &mut EngineHost, event_id: u32, limit: usize) -> Option<usize> {
    (0..limit).find(|_| {
        host.step();
        host.events.is_busy() && host.events.interpreter.event_id() == Some(event_id)
    })
}

/// Whether the main event `event_id` runs on any of the next `ticks` ticks.
fn event_runs_within(host: &mut EngineHost, event_id: u32, ticks: usize) -> bool {
    until_event(host, event_id, ticks).is_some()
}

/// One tick with Confirm pressed, then released.
fn confirm(host: &mut EngineHost) {
    host.input = InputSnapshot {
        action: true,
        ..InputSnapshot::NONE
    };
    host.step();
    host.input = InputSnapshot::NONE;
    host.step();
}

/// Confirm until the main event is over.
fn close_event(host: &mut EngineHost) {
    for _ in 0..200 {
        if !host.events.is_busy() {
            return;
        }
        confirm(host);
    }
    panic!("the event does not end");
}

/// Command 101 showing `text`.
fn message(text: &str) -> EventCommand {
    EventCommand {
        command_type: 101,
        int_args: Vec::new(),
        branch_depth: 0,
        str_args: vec![WolfString::new(text)],
        route: None,
    }
}

/// Moves map event `id` to `(x, y)` and rebuilds the actors.
fn move_event(host: &mut EngineHost, id: u32, (x, y): (i32, i32)) {
    let event = host
        .map
        .events
        .iter_mut()
        .find(|event| event.id == id)
        .expect("the event");
    event.x = x;
    event.y = y;
    host.events.reset_actors(&host.map.events);
}

/// The index of map event `id`.
fn index_of(host: &EngineHost, id: u32) -> usize {
    host.map
        .events
        .iter()
        .position(|event| event.id == id)
        .expect("the event")
}

#[test]
fn a_tap_on_the_professor_walks_up_to_him_faces_him_and_talks() {
    // He stands in a notch of the wall at (4, 6): only (4, 7) below him and the room above
    // reach him. From (1, 7) the way to (4, 7) is the shorter.
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    tap(&mut host, (4, 6));
    assert!(host.is_tap_walking());
    let plan = host.tap_interaction().expect("an interaction is planned");
    assert_eq!((plan.stand, plan.facing), ((4, 7), Direction::Up));
    assert_eq!(plan.tile, (4, 6));
    until_event(&mut host, PROFESSOR, 400).expect("the Professor starts talking");
    assert_eq!(hero(&host), (4, 7));
    assert_eq!(host.player.facing, Direction::Up);
    assert!(host.events.message().is_some(), "his message is up");
    assert_eq!(host.tap_interaction(), None);
    // No second Confirm leaked: the message waits for the player.
    run(&mut host, 120);
    assert!(host.events.is_busy());
    assert!(host.events.message().is_some());
    assert_eq!(host.events.interpreter.event_id(), Some(PROFESSOR));
}

#[test]
fn a_tap_on_a_graphic_less_door_and_a_sign_reach_them_from_the_tile_the_rule_gives() {
    // The Dungeon Door (34, 11) has no graphic and sits in the wall; the Sign (35, 12) stands
    // right of the tile below the door.
    let Some(mut host) = on_map_a(31, 13) else {
        return;
    };
    tap(&mut host, (34, 11));
    let plan = host.tap_interaction().expect("an interaction is planned");
    assert_eq!((plan.stand, plan.facing), ((34, 12), Direction::Up));
    until_event(&mut host, DUNGEON_DOOR, 400).expect("the door's event starts");
    assert_eq!(hero(&host), (34, 12));
    assert_eq!(host.player.facing, Direction::Up);

    let Some(mut host) = on_map_a(31, 13) else {
        return;
    };
    tap(&mut host, (35, 12));
    let plan = host.tap_interaction().expect("an interaction is planned");
    assert_eq!(plan.tile, (35, 12));
    let (stand, facing) = (plan.stand, plan.facing);
    let step = match facing {
        Direction::Up => (0, -1),
        Direction::Down => (0, 1),
        Direction::Left => (-1, 0),
        _ => (1, 0),
    };
    assert_eq!(
        (stand.0 + step.0, stand.1 + step.1),
        (35, 12),
        "the stand tile touches the sign"
    );
    until_event(&mut host, SIGN, 400).expect("the sign's event starts");
    assert_eq!(hero(&host), stand);
    assert_eq!(host.player.facing, facing);
}

#[test]
fn a_tap_on_a_clerk_behind_a_counter_stands_on_the_near_side() {
    // The Innkeeper (30, 17) is behind the counter tiles (29..=31, 18): the hero stands at
    // (30, 19), facing the counter, and the key reaches past it.
    let Some(mut host) = on_map_a(27, 19) else {
        return;
    };
    tap(&mut host, (30, 17));
    let plan = host.tap_interaction().expect("an interaction is planned");
    assert_eq!((plan.stand, plan.facing), ((30, 19), Direction::Up));
    until_event(&mut host, INNKEEPER, 400).expect("the Innkeeper talks");
    assert_eq!(hero(&host), (30, 19));
    assert_eq!(host.player.facing, Direction::Up);
}

#[test]
fn the_chest_opens_and_a_second_tap_meets_the_page_active_then() {
    let Some(mut host) = on_map_a(12, 15) else {
        return;
    };
    // Yuichi stands in the one-tile corridor in front of the chest: with him there it cannot be
    // reached; with him gone it can, from (8, 15).
    move_event(&mut host, YUICHI, (12, 5));
    // The chest's second page (shown once it is open) says something we can see.
    let index = index_of(&host, CHEST);
    host.map.events[index].pages[1].commands = vec![message("It is empty.")];
    tap(&mut host, (7, 15));
    let plan = host.tap_interaction().expect("an interaction is planned");
    assert_eq!((plan.stand, plan.facing), ((8, 15), Direction::Left));
    until_event(&mut host, CHEST, 400).expect("the chest opens");
    assert_eq!(hero(&host), (8, 15));
    assert!(
        host.events
            .message()
            .is_some_and(|m| m.contains("Dungeon Key"))
    );
    close_event(&mut host);

    // The hero stands in front of it already: turn (it faces left), press, no walk.
    host.player.facing = Direction::Down;
    tap(&mut host, (7, 15));
    assert!(!host.is_tap_walking(), "no walk when already there");
    assert!(event_runs_within(&mut host, CHEST, 10));
    assert_eq!(host.player.facing, Direction::Left);
    assert_eq!(
        host.events.message(),
        Some("It is empty."),
        "the second page"
    );
}

#[test]
fn already_next_to_the_event_facing_away_turns_and_talks() {
    let Some(mut host) = on_map_a(4, 7) else {
        return;
    };
    assert_eq!(host.player.facing, Direction::Down);
    tap(&mut host, (4, 6));
    assert!(!host.is_tap_walking(), "nothing to walk");
    assert!(event_runs_within(&mut host, PROFESSOR, 10));
    assert_eq!(hero(&host), (4, 7));
    assert_eq!(host.player.facing, Direction::Up);
}

#[test]
fn a_tap_on_open_ground_still_walks_and_one_on_a_wall_still_does_nothing() {
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    tap(&mut host, (5, 8));
    assert!(host.is_tap_walking());
    assert_eq!(host.tap_interaction(), None);
    run(&mut host, 200);
    assert_eq!(hero(&host), (5, 8));
    assert!(!host.events.is_busy());

    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    tap(&mut host, (0, 0));
    assert_eq!(host.tap_interaction(), None);
    run(&mut host, 100);
    assert_eq!(hero(&host), (1, 7), "a wall has no path: the hero stays");
    assert!(!host.is_tap_walking());
    assert!(!host.events.is_busy());
}

#[test]
fn a_tap_on_an_event_no_stand_tile_of_which_is_reachable_does_what_it_did_before() {
    // Yuichi (9, 15) blocks the corridor to the chest (7, 15).
    let walk = |interact: bool| {
        let mut host = on_map_a(12, 15)?;
        host.tap_interact = interact;
        tap(&mut host, (7, 15));
        assert_eq!(host.tap_interaction(), None);
        let walking = host.is_tap_walking();
        let facing_at_tap = host.player.facing;
        run(&mut host, 200);
        assert!(!host.events.is_busy(), "nothing starts");
        Some((walking, hero(&host), host.player.facing, facing_at_tap))
    };
    let (Some(with), Some(without)) = (walk(true), walk(false)) else {
        return;
    };
    assert_eq!(with, without);
}

#[test]
fn walks_cancelled_by_a_key_cancel_an_event_a_new_tap_or_a_map_change_do_not_talk() {
    type Cancel = fn(&mut EngineHost);
    let cancels: [(&str, Cancel); 5] = [
        ("a direction key", |host| {
            host.input = InputSnapshot {
                down: true,
                ..InputSnapshot::NONE
            };
            host.step();
            host.input = InputSnapshot::NONE;
        }),
        ("cancel", |host| {
            host.input = InputSnapshot {
                cancel: true,
                ..InputSnapshot::NONE
            };
            host.step();
            host.input = InputSnapshot::NONE;
        }),
        ("an event", |host| {
            let scope = EventScope {
                map_id: MAP_A,
                event_id: NO_MAP_EVENT,
            };
            host.events.interpreter.start(scope, &[message("Hello")]);
            run(host, 2);
            close_event(host);
        }),
        ("a new tap", |host| tap(host, (1, 9))),
        ("a map change", |host| {
            host.transfer(MAP_B, 12, 24).expect("map 2");
        }),
    ];
    for (name, cancel) in cancels {
        let Some(mut host) = on_map_a(1, 7) else {
            return;
        };
        tap(&mut host, (4, 6));
        run(&mut host, 4);
        assert!(host.tap_interaction().is_some(), "{name}: planned");
        cancel(&mut host);
        assert_eq!(host.tap_interaction(), None, "{name}: forgotten");
        assert!(
            !event_runs_within(&mut host, PROFESSOR, 300),
            "{name}: the Professor did not talk"
        );
    }
}

#[test]
fn an_event_that_left_the_faced_tile_before_the_hero_arrived_is_not_pressed() {
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    tap(&mut host, (4, 6));
    run(&mut host, 4);
    // The Professor walks off to the room above before the hero is there.
    let index = index_of(&host, PROFESSOR);
    host.events.actors[index].body.warp(4, 4);
    assert!(!event_runs_within(&mut host, PROFESSOR, 300));
    assert_eq!(hero(&host), (4, 7), "the walk ended at the stand tile");
    assert_eq!(
        host.player.facing,
        Direction::Right,
        "no turn toward a tile he left"
    );
    assert_eq!(host.tap_interaction(), None);
}

#[test]
fn with_the_option_off_a_tap_on_an_npc_does_what_it_did_before() {
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    assert!(host.tap_interact, "on by default");
    host.tap_interact = false;
    tap(&mut host, (4, 6));
    assert_eq!(host.tap_interaction(), None);
    assert!(!event_runs_within(&mut host, PROFESSOR, 300));
    // The walk still goes up to him and faces him, as it always did.
    assert_eq!(hero(&host), (4, 7));
    assert_eq!(host.player.facing, Direction::Up);
}

#[test]
fn a_walk_whose_last_step_is_refused_ends_short_and_does_not_talk() {
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    tap(&mut host, (4, 6));
    run(&mut host, 4);
    // Someone takes the stand tile before the hero is there.
    move_event(&mut host, YUICHI, (4, 7));
    assert!(!event_runs_within(&mut host, PROFESSOR, 300));
    assert_ne!(hero(&host), (4, 7));
    assert_eq!(host.tap_interaction(), None);
}

#[test]
fn a_game_that_reads_the_mouse_itself_gets_no_interaction() {
    let Some(mut host) = on_map_a(1, 7) else {
        return;
    };
    // A parallel common event that polls the mouse's left button every tick.
    let poll = EventCommand {
        command_type: 123,
        int_args: vec![2_000_000, 0x20310],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let reader = wolf_parsers::CommonEvent {
        id: 1,
        // Parallel, whatever the variable holds.
        condition_flags: 0x03,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("Reader"),
        commands: vec![poll],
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
    host.events.world.common_events = wolf_core::CommonEvents::new(&[reader]);
    run(&mut host, 3);
    assert!(host.events.world.mouse_polled);
    tap(&mut host, (4, 6));
    assert_eq!(host.tap_interaction(), None);
    assert!(!host.is_tap_walking());
    assert!(!event_runs_within(&mut host, PROFESSOR, 100));
    assert_eq!(hero(&host), (1, 7));
}

#[test]
fn the_same_tap_from_the_same_state_picks_the_same_stand_tile() {
    let picks: Vec<_> = (0..2)
        .filter_map(|_| {
            let mut host = on_map_a(1, 7)?;
            tap(&mut host, (4, 6));
            Some(host.tap_interaction())
        })
        .collect();
    let [Some(first), Some(second)] = picks.as_slice() else {
        assert!(
            picks.is_empty(),
            "a stand tile is picked, or the sample is missing"
        );
        return;
    };
    assert_eq!(first, second);
}
