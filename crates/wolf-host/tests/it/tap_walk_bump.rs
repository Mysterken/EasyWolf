//! `EASYWolf` host rule: a tap walk that ends because its last step was refused runs the bump
//! check a held direction key runs for that step, so an event with a player-touch range over
//! impassable tiles starts. Game.exe has no tap input; this is the host's own walk
//! (`EngineHost::start_tap_to_walk`). Runs on the v3.691 sample game (map 1): event 4 at tile
//! (5, 22) is a player-touch page with a 4 x 4 half-unit range, and the field around it is
//! impassable. Skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::InputSnapshot;
use wolf_core::input::MouseState;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

const MAP_A: u32 = 1;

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

/// Steps until the main event runs; the tick count, or `None` after `limit` ticks.
fn ticks_until_busy(host: &mut EngineHost, limit: usize) -> Option<usize> {
    (0..limit).find(|_| {
        host.step();
        host.events.is_busy()
    })
}

/// A tap on `target` from `from`: whether the touch event starts within 300 ticks.
fn tap_starts_the_event(from: (i32, i32), target: (i32, i32)) -> Option<bool> {
    let mut host = on_map_a(from.0, from.1)?;
    press_on_tile(&mut host, target);
    assert!(host.is_tap_walking(), "the tap started a walk");
    Some(ticks_until_busy(&mut host, 300).is_some())
}

#[test]
fn a_tap_on_the_field_from_the_right_starts_the_touch_event() {
    if let Some(started) = tap_starts_the_event((9, 22), (7, 22)) {
        assert!(started, "tile (7, 22)");
    }
}

#[test]
fn a_tap_on_a_tile_with_no_path_walks_nowhere_and_bumps_nothing() {
    // Tile (6, 22) is inside the field: the route's search finds no path to it, so the hero does
    // not move and no step is tried, refused or not. There is nothing to bump. Recorded as it
    // is; whether the host should walk to the nearest free tile is the owner's call.
    let Some(mut host) = on_map_a(9, 22) else {
        return;
    };
    press_on_tile(&mut host, (6, 22));
    assert_eq!(ticks_until_busy(&mut host, 300), None);
    assert_eq!(half_tiles(&host), (18, 44), "the hero did not move");
    assert!(!host.is_tap_walking());
}

#[test]
fn a_tap_on_the_field_from_above_and_below_starts_the_touch_event() {
    if let Some(started) = tap_starts_the_event((5, 17), (5, 24)) {
        assert!(started, "from above");
    }
    if let Some(started) = tap_starts_the_event((5, 27), (5, 24)) {
        assert!(started, "from below");
    }
}

#[test]
fn the_held_left_key_starts_the_touch_event_as_the_reference() {
    let Some(mut host) = on_map_a(9, 22) else {
        return;
    };
    host.input = InputSnapshot {
        left: true,
        ..InputSnapshot::NONE
    };
    assert!(ticks_until_busy(&mut host, 300).is_some());
}

#[test]
fn a_tap_on_open_ground_marks_nothing() {
    let Some(mut host) = on_map_a(15, 8) else {
        return;
    };
    press_on_tile(&mut host, (15, 4));
    assert!(host.is_tap_walking());
    for _ in 0..300 {
        host.step();
        assert!(!host.events.is_busy(), "no event starts");
    }
    assert_eq!((half_tiles(&host)), (30, 8), "the hero arrived");
    assert_eq!(
        host.events.find_marked_event(&host.map.events),
        None,
        "nothing is marked"
    );
}

#[test]
fn a_walk_that_arrives_on_a_free_tile_does_not_bump() {
    // Tile (8, 22) is the last free tile before the field: the hero arrives on it, the area of the
    // event is not under it, and no step is refused.
    let Some(mut host) = on_map_a(9, 22) else {
        return;
    };
    press_on_tile(&mut host, (8, 22));
    assert_eq!(ticks_until_busy(&mut host, 300), None);
    assert_eq!(half_tiles(&host), (16, 44));
    assert!(!host.is_tap_walking());
}

#[test]
fn a_key_that_cancels_the_walk_does_not_bump() {
    let Some(mut host) = on_map_a(14, 22) else {
        return;
    };
    press_on_tile(&mut host, (7, 22));
    for _ in 0..4 {
        host.step();
    }
    assert!(host.is_tap_walking());
    // A direction key (the cancel key opens the game's menu, which is an event too).
    host.input = InputSnapshot {
        up: true,
        ..InputSnapshot::NONE
    };
    host.step();
    host.input = InputSnapshot::NONE;
    assert!(!host.is_tap_walking(), "the key ended the walk");
    assert_eq!(ticks_until_busy(&mut host, 300), None);
    assert!(host.player.tile_x >= 8, "the hero never reached the field");
}

#[test]
fn one_refused_step_starts_the_event_once() {
    // The message is dismissed with Confirm every few ticks. A bump check that ran on every tick
    // of an idle hero would start the event again each time.
    let Some(mut host) = on_map_a(9, 22) else {
        return;
    };
    press_on_tile(&mut host, (7, 22));
    let (mut starts, mut was_busy) = (0, false);
    for tick in 0..900 {
        host.input = InputSnapshot {
            action: tick % 6 == 0,
            ..InputSnapshot::NONE
        };
        host.step();
        let busy = host.events.is_busy();
        starts += usize::from(busy && !was_busy);
        was_busy = busy;
    }
    assert_eq!(starts, 1);
    assert_eq!(host.events.find_marked_event(&host.map.events), None);
}

#[test]
fn the_walk_leaves_the_hero_turned_to_the_field_as_the_key_does() {
    let (Some(mut walked), Some(mut keyed)) = (on_map_a(9, 22), on_map_a(9, 22)) else {
        return;
    };
    press_on_tile(&mut walked, (7, 22));
    ticks_until_busy(&mut walked, 300).expect("the event starts");
    keyed.input = InputSnapshot {
        left: true,
        ..InputSnapshot::NONE
    };
    ticks_until_busy(&mut keyed, 300).expect("the event starts");
    assert_eq!(walked.player.facing, keyed.player.facing);
    assert_eq!(half_tiles(&walked), half_tiles(&keyed));
}
