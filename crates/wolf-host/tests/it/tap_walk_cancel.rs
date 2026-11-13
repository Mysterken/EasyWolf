//! `EASYWolf` host rule: a tap walk ends when an event starts or the map changes. The walk is the
//! host's own (`EngineHost::start_tap_to_walk`), not Game.exe behaviour, and its forced route used
//! to outlive a transfer, so the hero walked on to the tapped tile's number on the new map. Runs
//! on the v3.691 sample game (map 1 `SampleMapA`, map 2); skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::input::MouseState;
use wolf_core::{EventScope, InputSnapshot, NO_MAP_EVENT};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{EventCommand, MovementRoute, RouteCommand, WolfString};

const MAP_A: u32 = 1;
const MAP_B: u32 = 2;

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

/// The hero on `(x, y)` of `SampleMapA`, 10 ticks to settle.
fn on_map_a(x: i32, y: i32) -> Option<EngineHost> {
    let mut host = sample()?;
    host.transfer(MAP_A, x, y).expect("SampleMapA");
    for _ in 0..10 {
        host.step();
    }
    Some(host)
}

/// The hero's position in half tiles.
fn half_tiles(host: &EngineHost) -> (i32, i32) {
    (
        host.player.tile_x * 2 + host.player.half.0,
        host.player.tile_y * 2 + host.player.half.1,
    )
}

/// Presses the left button at the centre of tile `(x, y)` for one tick, then lets go.
fn press_on_tile(host: &mut EngineHost, (x, y): (i32, i32)) {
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

#[test]
fn a_walk_into_a_transfer_event_does_not_go_on_on_the_new_map() {
    // Tile (15, 0) of map 1 is event 6, a touch trigger that transfers to map 2 at (12, 24).
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 0));
    assert!(host.is_tap_walking(), "the tap started a walk");
    run(&mut host, 600);
    assert_eq!(host.events.map_id, MAP_B, "the transfer ran");
    assert_eq!(
        half_tiles(&host),
        (24, 48),
        "the hero stays where it arrived"
    );
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

#[test]
fn a_walk_is_cancelled_when_an_event_starts_without_a_map_change() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 2));
    run(&mut host, 4);
    assert!(host.is_tap_walking());
    let scope = EventScope {
        map_id: MAP_A,
        event_id: NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message("Hello")]);
    run(&mut host, 2);
    assert!(host.events.is_busy(), "the message is up");
    assert!(!host.is_tap_walking(), "the event ended the walk");
    assert!(!host.events.hero.has_forced_route());
    // A step under way still finishes; after that the hero is still.
    run(&mut host, 20);
    let stopped = half_tiles(&host);
    run(&mut host, 120);
    assert_eq!(half_tiles(&host), stopped, "the hero does not walk on");
}

#[test]
fn a_direction_key_still_cancels_the_walk() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 2));
    assert!(host.is_tap_walking());
    host.input = InputSnapshot {
        left: true,
        ..InputSnapshot::NONE
    };
    host.step();
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

#[test]
fn a_parallel_event_running_does_not_cancel_a_walk() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    // The sample's maps have no parallel page: turn the first page of event 11 into one that
    // waits for ever (command 180), so one runs the whole time.
    let wait = EventCommand {
        command_type: 180,
        int_args: vec![30],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let event = host
        .map
        .events
        .iter_mut()
        .find(|event| event.id == 11)
        .expect("event 11 of SampleMapA");
    event.pages[0].trigger_type = 2;
    event.pages[0].commands = vec![wait];
    host.events.reset_actors(&host.map.events);
    run(&mut host, 5);
    assert!(
        host.events.parallel_events.is_running(11),
        "the parallel page runs"
    );
    assert!(
        !host.events.is_busy(),
        "a parallel page is not an event start"
    );
    press_on_tile(&mut host, (15, 3));
    assert!(host.is_tap_walking());
    run(&mut host, 200);
    assert!(host.events.parallel_events.is_running(11), "still running");
    assert_eq!(
        (host.player.tile_x, host.player.tile_y),
        (15, 3),
        "the walk reached its tile"
    );
}

#[test]
fn returning_to_the_title_cancels_a_walk() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 2));
    assert!(host.is_tap_walking());
    host.return_to_title();
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
    assert_eq!(host.tap_ring, None);
}

#[test]
fn a_streamed_transfer_that_lands_later_cancels_the_walk() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 2));
    assert!(host.is_tap_walking());
    // The path a pending transfer takes once its map arrives.
    host.transfer(MAP_B, 12, 24).expect("map 2");
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

/// Command 201 giving the hero (target -2) four steps left, waited for.
fn hero_four_left() -> EventCommand {
    let step = RouteCommand {
        id: 1,
        args: Vec::new(),
    };
    EventCommand {
        command_type: 201,
        int_args: vec![-2],
        branch_depth: 0,
        str_args: Vec::new(),
        route: Some(MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 0x02 | 0x04,
            commands: vec![step; 4],
        }),
    }
}

fn start_hero_route_event(host: &mut EngineHost) {
    let scope = EventScope {
        map_id: MAP_A,
        event_id: NO_MAP_EVENT,
    };
    host.events
        .interpreter
        .start(scope, &[hero_four_left(), message("done")]);
}

#[test]
fn a_route_an_event_gives_the_hero_is_left_alone() {
    // Baseline: the event on a hero at rest.
    let Some(mut rest) = on_map_a(15, 8) else {
        return;
    };
    start_hero_route_event(&mut rest);
    run(&mut rest, 120);
    let expected = half_tiles(&rest);
    assert_eq!(expected.0, 30 - 4, "four steps left, half a tile each");
    // The same event started in the middle of a tap walk.
    let mut walking = on_map_a(15, 8).expect("sample");
    press_on_tile(&mut walking, (15, 2));
    run(&mut walking, 4);
    assert!(walking.is_tap_walking());
    start_hero_route_event(&mut walking);
    run(&mut walking, 20);
    assert!(!walking.is_tap_walking());
    run(&mut walking, 120);
    assert_eq!(
        half_tiles(&walking).0,
        expected.0,
        "the event's route ran to its end"
    );
}

#[test]
fn a_route_a_touched_event_gives_the_hero_on_its_first_tick_survives_the_cancel() {
    // The event starts inside a tick and its first command already hands the hero a route: the
    // walk's end must not take that route too. Event 6 of map 1 (a touch trigger at (15, 0)) is
    // given the route instead of its transfer.
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    let event = host
        .map
        .events
        .iter_mut()
        .find(|event| event.id == 6)
        .expect("event 6 of SampleMapA");
    event.pages[0].commands = vec![hero_four_left(), message("done")];
    host.events.reset_actors(&host.map.events);
    press_on_tile(&mut host, (15, 0));
    for _ in 0..200 {
        host.step();
        if host.events.is_busy() {
            break;
        }
    }
    assert!(host.events.is_busy(), "the walk touched the event");
    let (x, _) = half_tiles(&host);
    run(&mut host, 60);
    assert_eq!(
        half_tiles(&host).0,
        x - 4,
        "the event's route ran: four steps left"
    );
}

#[test]
fn control_the_same_event_reached_with_the_up_key() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    let event = host
        .map
        .events
        .iter_mut()
        .find(|event| event.id == 6)
        .expect("event 6 of SampleMapA");
    event.pages[0].commands = vec![hero_four_left(), message("done")];
    host.events.reset_actors(&host.map.events);
    host.input = InputSnapshot {
        up: true,
        ..InputSnapshot::NONE
    };
    for _ in 0..200 {
        host.step();
        if host.events.is_busy() {
            break;
        }
    }
    host.input = InputSnapshot::NONE;
    assert!(host.events.is_busy());
    let (x, _) = half_tiles(&host);
    run(&mut host, 60);
    assert_eq!(half_tiles(&host).0, x - 4);
}
