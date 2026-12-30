//! `EasyWolf` host rule: a tap walk cannot get past a player-touch barrier, and cannot overwrite a
//! forced route an event issued. Game.exe checks the player-touch events of the tile a forced route
//! brings the hero to rest on before the route steps again, and the host's tap walk is such a route.
//! Runs on the synthetic game, so no local game folder is needed.

use pretty_assertions::assert_eq;
use wolf_core::InputSnapshot;
use wolf_core::input::MouseState;
use wolf_parsers::{EventCommand, MovementRoute, RouteCommand};

use crate::support::{self, command_with_strings, event, page};
use wolf_host::{AssetLoader, EngineHost};

/// Route command 20, "step backward".
const STEP_BACKWARD: u8 = 20;
/// The trigger of a player-touch event.
const PLAYER_TOUCH: u8 = 3;

fn host() -> EngineHost {
    EngineHost::new(AssetLoader::load_from(None))
}

fn hero(host: &EngineHost) -> (i32, i32) {
    (host.player.tile_x, host.player.tile_y)
}

/// Presses the left button at the centre of tile `(x, y)` for one tick, then lets go.
fn tap_tile(host: &mut EngineHost, (x, y): (i32, i32)) -> bool {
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
    host.is_tap_walking()
}

/// Command 201 giving the hero (target -2) a route of `commands`, not waited for.
fn hero_route(commands: Vec<RouteCommand>) -> EventCommand {
    EventCommand {
        command_type: 201,
        int_args: vec![-2],
        branch_depth: 0,
        str_args: Vec::new(),
        route: Some(MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 0x02,
            commands,
        }),
    }
}

fn route_command(id: u8) -> RouteCommand {
    RouteCommand {
        id,
        args: Vec::new(),
    }
}

#[test]
fn spam_tapping_past_a_player_touch_barrier_does_not_get_through() {
    let mut host = host();
    let start = hero(&host);
    let barrier = (start.0 + 2, start.1);
    let goal = (start.0 + 6, start.1);
    // A repelling barrier: the hero is stepped back, with no wait for the step, and told so.
    let commands = vec![
        hero_route(vec![route_command(STEP_BACKWARD)]),
        command_with_strings(101, &[], &["A mysterious power repels you."]),
    ];
    support::place_events(
        &mut host,
        vec![event(1, barrier, page(PLAYER_TOUCH, commands))],
    );
    support::run(&mut host, 10);
    let mut farthest = start.0;
    let mut repelled = false;
    for tick in 0..1500 {
        if host.events.shown_message().is_some() {
            repelled = true;
            // Confirm the message away.
            host.input = InputSnapshot {
                action: tick % 4 < 2,
                ..InputSnapshot::NONE
            };
            host.step();
            host.input = InputSnapshot::NONE;
        } else {
            tap_tile(&mut host, goal);
        }
        farthest = farthest.max(hero(&host).0);
    }
    assert!(repelled, "the barrier spoke");
    assert!(
        farthest <= barrier.0,
        "the hero got to x = {farthest}, past the barrier at {}",
        barrier.0
    );
}

#[test]
fn a_tap_does_not_overwrite_a_forced_route_an_event_gave_the_hero() {
    let mut host = host();
    let start = hero(&host);
    // An autorun-less setup: the route is the event's, started by hand and not waited for.
    support::start(&mut host, &[hero_route(vec![route_command(2); 8])]);
    support::run(&mut host, 2);
    assert!(!host.events.is_busy(), "the event is over");
    assert!(host.events.hero.has_forced_route(), "its route is not");
    let route = host.events.hero.forced_route().cloned();
    assert!(!host.is_tap_walking());
    assert!(!host.start_tap_to_walk((start.0 + 1, start.1 + 3)));
    assert!(!host.is_tap_walking(), "no walk started");
    assert_eq!(
        host.events.hero.forced_route().cloned(),
        route,
        "the event's route stands"
    );
}
