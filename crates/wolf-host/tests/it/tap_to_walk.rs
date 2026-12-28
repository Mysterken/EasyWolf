//! Engine-level tap-to-walk: a click or tap on a tile walks the hero there by auto-move, in any
//! game, with no help from the game's own events. Runs on the synthetic game, so no local game folder
//! is needed.

use pretty_assertions::assert_eq;
use wolf_core::input::MouseState;
use wolf_core::{EventScope, InputSnapshot, NO_MAP_EVENT};
use wolf_host::{AssetLoader, EngineHost};
use wolf_parsers::{EventCommand, WolfString};

fn host() -> EngineHost {
    EngineHost::new(AssetLoader::load_from(None))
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

/// The hero's tile.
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

#[test]
fn a_tap_on_a_tile_walks_the_hero_there() {
    let mut host = host();
    let start = hero(&host);
    let goal = (start.0 + 3, start.1);
    tap_tile(&mut host, goal);
    assert!(host.is_tap_walking(), "the route is under way");
    for _ in 0..200 {
        host.step();
    }
    assert_eq!(hero(&host), goal);
    assert!(!host.is_tap_walking(), "arriving ends the walk");
}

#[test]
fn a_direction_key_cancels_the_walk() {
    let mut host = host();
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 6, start.1));
    assert!(host.is_tap_walking());
    host.input = InputSnapshot {
        up: true,
        ..InputSnapshot::NONE
    };
    host.step();
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

#[test]
fn cancel_stops_the_walk() {
    let mut host = host();
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 6, start.1));
    host.input = InputSnapshot {
        cancel: true,
        ..InputSnapshot::NONE
    };
    host.step();
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

#[test]
fn a_tap_while_a_message_is_open_starts_no_walk() {
    let mut host = host();
    let start = hero(&host);
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message("Hello")]);
    host.step();
    assert!(host.events.is_busy(), "the message is up");
    tap_tile(&mut host, (start.0 + 3, start.1));
    assert!(!host.is_tap_walking());
    assert!(!host.events.hero.has_forced_route());
}

#[test]
fn a_held_button_starts_one_walk_only() {
    let mut host = host();
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 3, start.1));
    host.cancel_tap_to_walk();
    // The button is still down on the next tick: not a new press.
    host.input.mouse.left = true;
    host.step();
    assert!(!host.is_tap_walking());
}

#[test]
fn nothing_starts_with_tap_to_walk_off() {
    let mut host = host();
    host.tap_to_walk = false;
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 3, start.1));
    assert!(!host.is_tap_walking());
}

#[test]
fn a_tap_pulses_a_ring_on_its_tile_for_sixteen_ticks() {
    let mut host = host();
    let start = hero(&host);
    let goal = (start.0 + 3, start.1);
    assert_eq!(host.tap_ring(), None);
    tap_tile(&mut host, goal);
    let tile = host.tile_size() as i32;
    let ring = host.tap_ring().expect("the tap started a ring");
    assert_eq!(
        ring.center(),
        (goal.0 * tile + tile / 2, goal.1 * tile + tile / 2)
    );
    assert_eq!(ring.frame(), 0);
    for tick in 1..16 {
        host.step();
        assert_eq!(host.tap_ring().map(|ring| ring.frame()), Some(tick));
    }
    host.step();
    assert_eq!(host.tap_ring(), None, "the pulse is over after 16 ticks");
}

#[test]
fn a_new_tap_restarts_the_ring_on_its_own_tile() {
    let mut host = host();
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 3, start.1));
    for _ in 0..5 {
        host.step();
    }
    host.cancel_tap_to_walk();
    tap_tile(&mut host, (start.0 + 4, start.1));
    let tile = host.tile_size() as i32;
    let ring = *host.tap_ring().expect("a ring");
    assert_eq!(ring.frame(), 0);
    assert_eq!(ring.center().0, (start.0 + 4) * tile + tile / 2);
}

#[test]
fn no_ring_without_a_walk() {
    let mut host = host();
    let start = hero(&host);
    host.tap_to_walk = false;
    tap_tile(&mut host, (start.0 + 3, start.1));
    assert_eq!(host.tap_ring(), None, "tap-to-walk off");

    let mut host = self::host();
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message("Hello")]);
    host.step();
    tap_tile(&mut host, (start.0 + 3, start.1));
    assert_eq!(
        host.tap_ring(),
        None,
        "a message is open: the tap did nothing"
    );
}

#[test]
fn the_ring_is_drawn_over_the_map() {
    let mut host = host();
    let start = hero(&host);
    tap_tile(&mut host, (start.0 + 3, start.1));
    let ring = *host.tap_ring().expect("a ring");
    host.render();
    let with_ring = host.framebuffer.clone();
    *host.tap_ring_mut() = None;
    host.render();
    assert_ne!(with_ring, host.framebuffer, "the ring changed the frame");
    // Only pixels near the ring differ: within its reach of the tile's centre.
    let camera = host.camera().clone();
    let (cx, cy) = camera.world_to_screen(ring.center().0 as f32, ring.center().1 as f32);
    let reach = 8 + 3;
    for y in 0..with_ring.height {
        for x in 0..with_ring.width {
            let near = (x as i32 - cx).abs() <= reach && (y as i32 - cy).abs() <= reach;
            if !near {
                assert_eq!(
                    with_ring.get_pixel(x, y),
                    host.framebuffer.get_pixel(x, y),
                    "({x}, {y})"
                );
            }
        }
    }
}
