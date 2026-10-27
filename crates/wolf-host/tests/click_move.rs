//! Common event 40 "■左クリック自動移動切り替え" of the Woditor 3.733 sample (the click-move
//! the 自動移動海賊 of `SampleMapA` switches on): turned on with the call the pirate makes, it
//! turns a click into a destination tile, asks `<<FIND_PATH_DIR…>>` for the way, and walks the
//! hero there.. Skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::collision::{PassabilityFlags, UnitTiles};
use wolf_core::find_path::{PathTiles, run_find_path};
use wolf_core::input::MouseState;
use wolf_core::{EventScope, InputSnapshot, NO_MAP_EVENT};
use wolf_host::{
    AssetLoader, EngineHost, MappedPoint, POINTER_LEFT, PointerInput, ViewRect, open_dir_files,
};
use wolf_parsers::tileset::passability::{ALL_BLOCKED, QUARTER_TILE};
use wolf_parsers::{EventCommand, WolfString};

/// `SampleMapA`'s ID and the common event of the click-move.
const MAP: u32 = 1;
const CLICK_MOVE: u32 = 40;

fn sample() -> Option<EngineHost> {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v3/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    Some(EngineHost::new(AssetLoader::load_from(Some(
        open_dir_files(&data),
    ))))
}

/// The pirate's `300 [0, 1, 1] "■左クリック自動移動切り替え"`: switch the click-move on.
fn switch_on() -> EventCommand {
    EventCommand {
        command_type: 300,
        int_args: vec![0, 1, 1],
        branch_depth: 0,
        str_args: vec![WolfString::new("■左クリック自動移動切り替え")],
        route: None,
    }
}

fn cself(host: &EngineHost, n: usize) -> i32 {
    host.events
        .world
        .common_selves
        .get(CLICK_MOVE)
        .map_or(0, |event| event.int(n))
}

/// The pirate's event on `SampleMapA`, which makes the call in the sample.
const PIRATE: u32 = 24;

/// The click-move on, with the hero on tile `(13, 18)` of `SampleMapA` (open ground).
fn switched_on() -> Option<EngineHost> {
    switched_on_from(NO_MAP_EVENT)
}

/// [`switched_on`] with the call made from map event `event_id`'s scope.
fn switched_on_from(event_id: u32) -> Option<EngineHost> {
    let mut host = sample()?;
    host.transfer(MAP, 13, 18).expect("SampleMapA");
    let scope = EventScope {
        map_id: MAP,
        event_id,
    };
    host.events.interpreter.start(scope, &[switch_on()]);
    for _ in 0..10 {
        host.step();
    }
    Some(host)
}

/// Presses the left button at the centre of tile `(x, y)`.
fn click_on_tile(host: &mut EngineHost, (x, y): (i32, i32)) {
    let tile = host.tile_size as i32;
    let camera = host.events.world.variables.camera;
    host.input = InputSnapshot {
        mouse: MouseState {
            x: x * tile + tile / 2 - camera.0,
            y: y * tile + tile / 2 - camera.1,
            left: true,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    host.step();
    host.input.mouse.left = false;
}

#[test]
fn switching_the_click_move_on_starts_its_parallel_run() {
    let Some(host) = switched_on() else {
        return;
    };
    assert_eq!(cself(&host, 99), 1, "the parallel run is on");
    assert_eq!(cself(&host, 0), 0, "the mode is spent");
    assert_eq!(
        host.events.world.variables.system_var(155),
        8,
        "8 directions"
    );
}

/// What CE 40 asks for that the engine does not play yet: the white target
/// marker's auto-scale (`290` type 7), which no specification decodes.
fn unsupported(host: &EngineHost) -> Vec<String> {
    host.skipped
        .iter()
        .map(|command| format!("{} {:?}", command.opcode, command.int_args))
        .collect()
}

fn hero_tile(host: &EngineHost) -> (i32, i32) {
    (host.player.tile_x, host.player.tile_y)
}

#[test]
fn a_click_makes_a_destination_and_a_first_step() {
    let Some(mut host) = switched_on() else {
        return;
    };
    click_on_tile(&mut host, (18, 20));
    for _ in 0..3 {
        host.step();
    }
    // Only the marker's auto-scale is left out.
    assert_eq!(
        unsupported(&host),
        ["290 [112, 10, 1600090, 1600090, 12, 12, 2]"]
    );
    // The map's size and loop mode, read by `124` and `250`.
    assert_eq!((cself(&host, 44), cself(&host, 45)), (40, 30));
    assert_eq!(
        host.events
            .world
            .common_selves
            .get(CLICK_MOVE)
            .unwrap()
            .string(6),
        "/NO_LOOP"
    );
    // The tile that was clicked, and the first tile of the way there.
    assert_eq!((cself(&host, 20), cself(&host, 21)), (18, 20));
    assert_eq!(cself(&host, 36), 1, "a move is pending");
    assert_eq!(
        (cself(&host, 54), cself(&host, 55)),
        (14, 19),
        "one step toward (18, 20)"
    );
}

#[test]
fn the_hero_walks_to_the_clicked_tile() {
    let Some(mut host) = switched_on() else {
        return;
    };
    click_on_tile(&mut host, (18, 20));
    for _ in 0..600 {
        host.step();
        if hero_tile(&host) == (18, 20) && !host.player.is_moving {
            break;
        }
    }
    assert_eq!(hero_tile(&host), (18, 20));
}

/// Clicks tile `target` and runs up to 900 frames; whether the hero stood still on it by then.
fn walks_to(host: &mut EngineHost, target: (i32, i32)) -> bool {
    click_on_tile(host, target);
    for _ in 0..900 {
        host.step();
        if hero_tile(host) == target && !host.player.is_moving {
            return true;
        }
    }
    false
}

/// Targets off the diagonal from the hero's tile (13, 18): CE 40 steps the hero with
/// `201 [-2]` and `54 [CSelf54, CSelf55]`, and a route that reads those two raw walks a diagonal
/// toward the bottom right, which is the only way (18, 20) was ever reached. The old
/// `the_hero_walks_to_the_clicked_tile` target lay on that diagonal.
const REACHABLE: [(i32, i32); 7] = [
    (5, 8),
    (3, 18),
    (25, 12),
    (3, 25),
    (13, 25),
    (13, 10),
    (30, 20),
];

#[test]
fn the_hero_walks_to_each_clicked_tile_not_down_the_diagonal() {
    for target in REACHABLE {
        let Some(mut host) = switched_on() else {
            return;
        };
        assert!(
            walks_to(&mut host, target),
            "{target:?}: the hero ended on {:?}",
            hero_tile(&host)
        );
    }
}

/// Clicks tile `target` and records each position (in half tiles) the hero's step reaches until it
/// stands still on the tile.
fn walked_path(host: &mut EngineHost, target: (i32, i32)) -> Vec<(i32, i32)> {
    click_on_tile(host, target);
    let mut path = Vec::new();
    for _ in 0..900 {
        host.step();
        let at = host.player.target_position();
        if path.last() != Some(&(at.x, at.y)) {
            path.push((at.x, at.y));
        }
        if hero_tile(host) == target && !host.player.is_moving {
            break;
        }
    }
    path
}

#[test]
fn the_hero_steps_diagonally_on_its_way() {
    // Game.exe's approach (route command 54) steps in all eight directions: the cells the
    // pathfinder joins diagonally are walked with steps that change both coordinates at once (even
    // the way left along the hero's row cuts a corner round the obstacles there).
    for target in [(5, 8), (25, 12), (3, 18), (30, 20)] {
        let Some(mut host) = switched_on() else {
            return;
        };
        let path = walked_path(&mut host, target);
        assert_eq!(hero_tile(&host), target, "{target:?}");
        let diagonals = path
            .windows(2)
            .filter(|pair| pair[0].0 != pair[1].0 && pair[0].1 != pair[1].1)
            .count();
        assert!(diagonals > 0, "{target:?} has no diagonal step: {path:?}");
    }
}

#[test]
fn the_hero_walks_to_the_clicked_tile_whichever_scope_switched_it_on() {
    for event_id in [PIRATE, NO_MAP_EVENT] {
        for target in [(5, 8), (13, 25)] {
            let Some(mut host) = switched_on_from(event_id) else {
                return;
            };
            assert!(
                walks_to(&mut host, target),
                "from event {event_id}, {target:?}: the hero ended on {:?}",
                hero_tile(&host)
            );
        }
    }
}

/// Map event 11 stands on (20, 18) and is solid: the way there ends beside it, and CE 40 gives up
/// when the last step is refused.
#[test]
fn a_click_on_a_solid_character_ends_beside_it() {
    let Some(mut host) = switched_on() else {
        return;
    };
    assert!(!walks_to(&mut host, (20, 18)));
    assert_eq!(hero_tile(&host), (19, 18));
    assert_eq!(cself(&host, 36), 0, "the move is dropped");
}

#[test]
fn the_witch_does_not_attract_the_hero() {
    let Some(mut host) = switched_on() else {
        return;
    };
    // The 合成音声魔法使い (event 23) stands on (23, 25).
    click_on_tile(&mut host, (5, 8));
    for _ in 0..900 {
        host.step();
        assert_ne!(hero_tile(&host), (23, 24), "next to the witch");
    }
}

#[test]
fn a_click_with_no_way_there_walks_nowhere() {
    let Some(mut host) = switched_on() else {
        return;
    };
    // (30, 5) has no path from (13, 18): CSelf36 stays 0.
    click_on_tile(&mut host, (30, 5));
    for _ in 0..300 {
        host.step();
    }
    assert_eq!(cself(&host, 36), 0, "no move is pending");
    assert_eq!(hero_tile(&host), (13, 18), "the hero stays");
}

#[test]
fn a_click_on_a_wall_makes_no_path() {
    let Some(mut host) = switched_on() else {
        return;
    };
    // The map's top-left corner is a wall.
    click_on_tile(&mut host, (0, 0));
    for _ in 0..5 {
        host.step();
    }
    assert_eq!(cself(&host, 36), 0, "no move is pending");
    assert_eq!(hero_tile(&host), (13, 18), "the hero stays");
}

#[test]
fn an_event_that_starts_drops_the_pending_move() {
    let Some(mut host) = switched_on() else {
        return;
    };
    click_on_tile(&mut host, (18, 20));
    for _ in 0..3 {
        host.step();
    }
    assert_eq!(cself(&host, 36), 1, "a move is pending");
    // Any event running (system variable 13) cancels it, as `111 [1, Sys13]`
    // at the top of the parallel run says.
    let message = EventCommand {
        command_type: 101,
        int_args: vec![0],
        branch_depth: 0,
        str_args: vec![WolfString::new("stop")],
        route: None,
    };
    let scope = EventScope {
        map_id: MAP,
        event_id: NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &[message]);
    for _ in 0..3 {
        host.step();
    }
    assert_eq!(cself(&host, 36), 0, "the move is dropped");
    assert_eq!(cself(&host, 39), 0);
}

/// The window pixel at the centre of tile `(x, y)` for a game drawn in `view`.
fn window_point(host: &EngineHost, view: &ViewRect, (x, y): (i32, i32)) -> (f64, f64) {
    let tile = host.tile_size as i32;
    let camera = host.events.world.variables.camera;
    let screen = (
        f64::from(host.framebuffer.width),
        f64::from(host.framebuffer.height),
    );
    let logical = (
        f64::from(x * tile + tile / 2 - camera.0),
        f64::from(y * tile + tile / 2 - camera.1),
    );
    (
        view.left + logical.0 * view.width / screen.0,
        view.top + logical.1 * view.height / screen.1,
    )
}

#[test]
fn a_click_in_a_letterboxed_window_picks_the_tile_under_it() {
    let Some(mut host) = switched_on() else {
        return;
    };
    // A 1600 x 900 window: the 4:3 game is 1200 x 900 with 200 px bars.
    let (width, height) = (
        f64::from(host.framebuffer.width),
        f64::from(host.framebuffer.height),
    );
    let scale = (1600.0 / width).min(900.0 / height);
    let view = ViewRect {
        left: (1600.0 - width * scale) / 2.0,
        top: (900.0 - height * scale) / 2.0,
        width: width * scale,
        height: height * scale,
    };
    let screen = (host.framebuffer.width, host.framebuffer.height);
    let mut pointer = PointerInput::new();
    let at = |point| view.map(point, screen);
    // A press in the left bar is no click: the destination stays unset.
    pointer.button(POINTER_LEFT, true, at((100.0, 450.0)));
    host.input.mouse = pointer.mouse();
    host.step();
    pointer.button(POINTER_LEFT, false, at((100.0, 450.0)));
    host.input.mouse = pointer.mouse();
    host.step();
    assert_eq!((cself(&host, 20), cself(&host, 21)), (0, 0), "the bar");
    // A click on a tile of the game, however short.
    let point = window_point(&host, &view, (18, 20));
    pointer.button(POINTER_LEFT, true, at(point));
    pointer.button(POINTER_LEFT, false, at(point));
    host.input.mouse = pointer.mouse();
    host.step();
    pointer.end_frame();
    assert_eq!((cself(&host, 20), cself(&host, 21)), (18, 20));
}

#[test]
fn a_tap_with_one_finger_picks_the_tile_under_it() {
    let Some(mut host) = switched_on() else {
        return;
    };
    let screen = (host.framebuffer.width, host.framebuffer.height);
    // A phone held wide: 2400 x 1080 with the game scaled to fit.
    let scale = (2400.0 / f64::from(screen.0)).min(1080.0 / f64::from(screen.1));
    let view = ViewRect {
        left: (2400.0 - f64::from(screen.0) * scale) / 2.0,
        top: (1080.0 - f64::from(screen.1) * scale) / 2.0,
        width: f64::from(screen.0) * scale,
        height: f64::from(screen.1) * scale,
    };
    let mut pointer = PointerInput::new();
    let point = window_point(&host, &view, (16, 19));
    let at: Option<MappedPoint> = view.map(point, screen);
    assert!(pointer.touch_start(1, at));
    host.input.mouse = pointer.mouse();
    host.step();
    // A second finger does not move it.
    assert!(!pointer.touch_start(2, view.map((10.0, 10.0), screen)));
    pointer.touch_end(1);
    pointer.end_frame();
    host.input.mouse = pointer.mouse();
    host.step();
    assert_eq!((cself(&host, 20), cself(&host, 21)), (16, 19));
}

/// The half-tile test with the quarter-tile rule of `native_click_move_trace.md` §7.4: a quarter
/// tile (`0x20`) refuses only with `units == 2`, so any other `units` sees it with its four low
/// bits clear. The engine's own test (`UnitTiles::tiles_open`) also refuses a quarter tile at
/// other `units` when the quarter the half position falls in is set. Only the search's `units`
/// of 0 (the destination check) and 2 (the edges) are asked, so that is the only place the two
/// readings can part. Neither reading is declared right here: see the test below.
struct SpecQuarterTiles<'a> {
    engine: UnitTiles<'a>,
    /// The tileset with the low four bits of every quarter tile cleared.
    stripped: &'a [i32],
}

impl PathTiles for SpecQuarterTiles<'_> {
    fn size(&self) -> (i32, i32) {
        self.engine.size
    }

    fn tile_open(
        &self,
        x: i32,
        y: i32,
        dir: i32,
        units: i32,
        full_hitbox: bool,
        loops: (bool, bool),
    ) -> bool {
        if units == 2 {
            return self.engine.tiles_open(x, y, dir, units, full_hitbox, loops);
        }
        let spec = UnitTiles {
            size: self.engine.size,
            layers: self.engine.layers,
            tiles: self.engine.tiles,
            flags: PassabilityFlags::Signed(self.stripped),
        };
        spec.tiles_open(x, y, dir, units, full_hitbox, loops)
    }
}

/// Where the engine's quarter-tile rule and the spec's §7.4 reading part on `SampleMapA`, asked
/// the way CE 40 asks (from the pirate's tile (17, 16), no obstacles, every tile of the map as
/// the destination, 4 and 8 directions, with and without `/v2`). This pins the divergence as it
/// is; it does not say which reading is Game.exe's, and changing the engine to match either one
/// should change this test with it.
///
/// The destination check is the only place the search asks `units` other than 2. Without `/v2`
/// a refused destination is opened (spec §7.3), with `/v2` it is `<<NoPath>>`. On these nine
/// tiles (all quarter tiles with a partial block, flags 0x23 / 0x25 / 0x2a) the engine refuses
/// the destination and so opens it and finds a path; under the spec reading it is not refused,
/// stays closed (its edges refuse a step in), and there is no path. With `/v2` both readings
/// give `<<NoPath>>` on all of them.
#[test]
fn the_quarter_tile_readings_part_on_nine_tiles_of_the_sample_map() {
    let Some(host) = switched_on() else {
        return;
    };
    let grid = host.events.world.map_info.grid.clone();
    let (Some(engine), Some(tileset)) = (grid.unit_tiles(), grid.tileset.as_ref()) else {
        panic!("SampleMapA has no tileset");
    };
    let stripped: Vec<i32> = tileset
        .passability
        .iter()
        .map(|&flags| {
            if flags.cast_unsigned() & QUARTER_TILE != 0 {
                (flags.cast_unsigned() & !ALL_BLOCKED).cast_signed()
            } else {
                flags
            }
        })
        .collect();
    let spec = SpecQuarterTiles {
        engine: UnitTiles {
            size: engine.size,
            layers: engine.layers,
            tiles: engine.tiles,
            flags: PassabilityFlags::Signed(&tileset.passability),
        },
        stripped: &stripped,
    };
    let (width, height) = engine.size;
    let every_tile = || (0..width).flat_map(|x| (0..height).map(move |y| (x, y)));

    // The comparison is not vacuous: quarter tiles are on the map.
    let quarters = every_tile()
        .filter(|&(x, y)| {
            (0..engine.layers).any(|layer| {
                engine
                    .tile_flags(x * 2, y * 2, layer)
                    .is_some_and(|flags| flags & QUARTER_TILE != 0)
            })
        })
        .count();
    assert_eq!(quarters, 15, "cells holding a quarter tile");

    // The search asks the half-tile test with `units` other than 2 only to check the
    // destination (`units` 0), and asks it the same way for the edges in both readings, so two
    // searches can part only at a destination the check answers differently for. Find those on
    // every tile of the map, then run the searches for them (and for a tile both readings
    // agree on, as a control).
    let destination_open = |tiles: &dyn PathTiles, (x, y): (i32, i32)| {
        tiles.tile_open(x * 2, y * 2, 10, 0, false, (false, false))
    };
    let parting: Vec<_> = every_tile()
        .filter(|&at| destination_open(&engine, at) != destination_open(&spec, at))
        .collect();

    // (directions, v2, x, y) of each search the readings answer differently, with both answers.
    let mut differences = Vec::new();
    for directions in [4, 8] {
        for v2 in [false, true] {
            for (x, y) in parting.iter().copied().chain([(13, 20)]) {
                let command = format!(
                    "<<FIND_PATH_DIR{directions}{}/SX=17/SY=16/EX={x}/EY={y}/EXE=20000/MOVE_EV=-999>>",
                    if v2 { "/v2" } else { "" }
                );
                let ours = run_find_path(&command, Some(&engine), &[], None);
                let theirs = run_find_path(&command, Some(&spec), &[], None);
                if ours != theirs {
                    differences.push((directions, v2, x, y, ours, theirs));
                }
            }
        }
    }

    let tiles = [
        (29, 5),
        (29, 6),
        (29, 7),
        (29, 8),
        (35, 5),
        (35, 6),
        (35, 7),
        (35, 8),
        (37, 18),
    ];
    assert_eq!(
        parting, tiles,
        "the destination check parts on these tiles only"
    );
    let spots: Vec<_> = differences.iter().map(|d| (d.0, d.1, d.2, d.3)).collect();
    let expected: Vec<_> = [4, 8]
        .into_iter()
        .flat_map(|directions| tiles.map(|(x, y)| (directions, false, x, y)))
        .collect();
    assert_eq!(spots, expected);
    for (.., theirs) in &differences {
        assert_eq!(theirs, "<<NoPath>>");
    }
    // Two of the engine's answers, in full.
    let path = |directions, x, y| {
        let (_, _, _, _, ours, _) = differences
            .iter()
            .find(|d| (d.0, d.2, d.3) == (directions, x, y))
            .expect("a difference");
        ours.clone()
    };
    assert_eq!(path(4, 29, 5), "66688888668868886686666/END");
    assert_eq!(path(8, 37, 18), "36666666336666666696/END");
}
