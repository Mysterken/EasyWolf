//! Two things a game's parallel events do to the hero, on the synthetic game (no local game folder).
//!
//! - A parallel event that gives the hero a route of only settings (a dash event sets the
//!   move speed after every step) must not end a tap walk: the settings take effect and the walk
//!   goes on. A route that moves the hero still replaces the walk.
//! - A message a parallel map event shows is shown, and holds the hero while it is open, like a
//!   message of the main event: a barrier that repels the hero and says so relies on it.

use pretty_assertions::assert_eq;
use wolf_core::InputSnapshot;
use wolf_core::input::MouseState;
use wolf_core::system_info::SYSTEM_MESSAGE_SHOWING;
use wolf_host::{AssetLoader, EngineHost};
use wolf_parsers::{EventCommand, MovementRoute, RouteCommand};

use crate::support::{self, command_with_strings, parallel_event};

/// Route command 29, "set the move speed".
const SET_MOVE_SPEED: u8 = 29;

fn host() -> EngineHost {
    EngineHost::new(AssetLoader::load_from(None))
}

fn hero(host: &EngineHost) -> (i32, i32) {
    (host.player.tile_x, host.player.tile_y)
}

/// Presses the left button at the centre of tile `(x, y)` for one tick, then lets go.
fn tap_tile(host: &mut EngineHost, (x, y): (i32, i32)) {
    let tile = host.tile_size() as i32;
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

/// Command 201 giving the hero (target -2) a route of `commands`.
fn hero_route(commands: Vec<RouteCommand>) -> EventCommand {
    EventCommand {
        command_type: 201,
        int_args: vec![-2],
        branch_depth: 0,
        str_args: Vec::new(),
        route: Some(MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 0x04,
            commands,
        }),
    }
}

fn route_command(id: u8, args: &[i32]) -> RouteCommand {
    RouteCommand {
        id,
        args: args.to_vec(),
    }
}

fn tap_walk_with_event_route(route: Vec<RouteCommand>) -> (EngineHost, (i32, i32)) {
    let (mut host, goal) = tap_with_event_route(route);
    assert!(host.is_tap_walking(), "the walk starts");
    support::run(&mut host, 300);
    (host, goal)
}

/// A parallel event gives the hero `route`, then the tap on a tile 4 to the right comes.
fn tap_with_event_route(route: Vec<RouteCommand>) -> (EngineHost, (i32, i32)) {
    let mut host = host();
    let start = hero(&host);
    let goal = (start.0 + 4, start.1);
    support::place_events(
        &mut host,
        vec![parallel_event(1, (0, 0), vec![hero_route(route)])],
    );
    support::run(&mut host, 10);
    tap_tile(&mut host, goal);
    (host, goal)
}

#[test]
fn a_settings_route_a_game_gives_does_not_end_the_tap_walk() {
    let (host, goal) = tap_walk_with_event_route(vec![route_command(SET_MOVE_SPEED, &[3])]);
    assert_eq!(hero(&host), goal, "the walk reached the tapped tile");
}

#[test]
fn a_route_that_moves_the_hero_is_not_replaced_by_a_tap_walk() {
    // One step up (route command 3), given over and over: the hero is walked off the row, and a
    // tap does not take the event's route over.
    let (mut host, goal) = tap_with_event_route(vec![route_command(3, &[])]);
    assert!(!host.is_tap_walking(), "the tap is refused");
    support::run(&mut host, 300);
    assert_ne!(hero(&host), goal);
}

/// A parallel event that shows a message over and over.
fn barrier_message() -> wolf_parsers::map::WolfMapEvent {
    parallel_event(
        1,
        (0, 0),
        vec![command_with_strings(
            101,
            &[],
            &["A mysterious power repels you."],
        )],
    )
}

fn hold_down(host: &mut EngineHost, ticks: u32) {
    host.input = InputSnapshot {
        down: true,
        ..InputSnapshot::NONE
    };
    support::run(host, ticks);
    host.input = InputSnapshot::NONE;
}

#[test]
fn a_parallel_message_is_shown_and_holds_the_hero() {
    let mut host = host();
    support::place_events(&mut host, vec![barrier_message()]);
    support::run(&mut host, 5);
    assert!(
        host.events.shown_message().is_some(),
        "the parallel event's message is shown"
    );
    assert_eq!(
        host.events
            .world
            .variables
            .system_var(SYSTEM_MESSAGE_SHOWING),
        1,
        "and the game sees it through system variable 12"
    );
    let before = hero(&host);
    hold_down(&mut host, 60);
    assert_eq!(hero(&host), before, "a held key does not walk the hero");
    assert!(
        !host.start_tap_to_walk((before.0 + 2, before.1)),
        "a tap walk does not start"
    );
}

#[test]
fn the_hero_walks_again_once_the_parallel_message_is_closed() {
    let mut host = host();
    support::place_events(&mut host, vec![barrier_message()]);
    support::run(&mut host, 5);
    assert!(host.events.shown_message().is_some());
    // The event is gone from the map: its message stays until the player closes it.
    support::place_events(&mut host, Vec::new());
    support::run(&mut host, 100);
    assert!(
        host.events.shown_message().is_some(),
        "the window stays after its event"
    );
    host.input = InputSnapshot {
        action: true,
        ..InputSnapshot::NONE
    };
    host.step();
    host.input = InputSnapshot::NONE;
    support::run(&mut host, 5);
    assert!(host.events.shown_message().is_none(), "confirm closes it");
    let before = hero(&host);
    hold_down(&mut host, 60);
    assert_ne!(hero(&host), before, "the hero walks");
}
