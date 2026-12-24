//! Unit tests of the `collision` module.

use super::*;
use crate::test_support::{map, tileset};
use wolf_parsers::WolfString;
use wolf_parsers::tileset::passability::{
    self, ALL_BLOCKED, DOWN_BLOCKED, LEFT_BLOCKED, MATCH_LAYER_BELOW, RIGHT_BLOCKED, STAR_ABOVE,
    UP_BLOCKED,
};

const FLOOR: u32 = 1;
const WALL: u32 = 2;
/// Blocks crossing its bottom edge only.
const LEDGE: u32 = 3;
/// Star tile that defers to the layer below.
const STAR: u32 = 4;
/// "Match layer below" decoration, such as a window on a wall.
const WINDOW: u32 = 5;
/// Blocks up, right and down but not left, and matches the layer below.
const BARRIER: u32 = 6;
/// Undefined in the test tileset.
const UNDEFINED: u32 = 99;

fn test_tileset() -> WolfTileSet {
    tileset(&[
        (WALL, ALL_BLOCKED),
        (LEDGE, DOWN_BLOCKED),
        (STAR, STAR_ABOVE | MATCH_LAYER_BELOW),
        (
            BARRIER,
            MATCH_LAYER_BELOW | UP_BLOCKED | RIGHT_BLOCKED | DOWN_BLOCKED,
        ),
        (WINDOW, MATCH_LAYER_BELOW),
    ])
}

/// Assigns an image file to autotiles `1..=count` of `tileset`.
fn assign_autotile_files(tileset: &mut WolfTileSet, count: usize) {
    tileset.auto_tile_files = (1..=count)
        .map(|n| WolfString::new(format!("MapChip/Auto{n}.png")))
        .collect();
}

fn passable(map: &WolfMap, from: (i32, i32), direction: Direction) -> bool {
    let tileset = test_tileset();
    MapCollision::new(map, &tileset).is_passable(from.0, from.1, direction)
}

#[test]
fn maps_tile_ids_to_slots() {
    assert_eq!(MapCollision::tile_slot(1), 33);
    assert_eq!(MapCollision::tile_slot(99_999), 32 + 99_999);
    assert_eq!(MapCollision::tile_slot(100_000), 0);
    assert_eq!(MapCollision::tile_slot(200_000), 1);
    assert_eq!(MapCollision::tile_slot(3_100_046), 30);
    assert_eq!(MapCollision::tile_slot(3_200_000), 31);
}

#[test]
fn tile_tags_come_from_the_top_layer_with_one_at_the_feet() {
    // the highest layer with a tag wins; of the two
    // tiles a half-tile apart under the feet, the larger tag counts.
    let mut tileset = test_tileset();
    tileset.tag_numbers[BASE_TILE_SLOT_OFFSET + 2] = 5;
    tileset.tag_numbers[BASE_TILE_SLOT_OFFSET + 3] = 9;
    tileset.tag_numbers[1] = 4; // autotile group 2
    // Row 1 is the one under the feet at half row 2.
    let layer0 = [FLOOR, FLOOR, FLOOR, 2, 3, 3];
    let layer1 = [FLOOR, FLOOR, FLOOR, NO_TILE, NO_TILE, 200_000];
    let m = map(3, 2, &[&layer0, &layer1]);
    let world = MapCollision::new(&m, &tileset);
    assert_eq!(world.tile_tag(0, 2), 5, "layer 0 shows through");
    assert_eq!(world.tile_tag(1, 2), 9, "the larger of two tiles");
    assert_eq!(world.tile_tag(4, 2), 4, "layer 1 beats layer 0's 9");
    assert_eq!(world.tile_tag(0, 0), 0, "no tag");
    assert_eq!((world.tile_tag(-10, 2), world.tile_tag(0, 10)), (0, 0));
}

#[test]
fn counters_are_read_on_every_layer_and_wrap_around_the_map() {
    const COUNTER: u32 = 6;
    let tileset = tileset(&[
        (WALL, ALL_BLOCKED),
        (COUNTER, ALL_BLOCKED | passability::COUNTER),
    ]);
    // Layer 0: walls; layer 1: a counter over the middle one.
    let m = map(3, 1, &[&[WALL, WALL, WALL], &[0, COUNTER, 0]]);
    let world = MapCollision::new(&m, &tileset);
    assert!(world.has_counter(1, 0));
    assert!(!world.has_counter(0, 0), "a plain wall is no counter");
    assert!(world.has_counter(4, 0), "x 4 wraps to 1");
    assert!(world.has_counter(-2, 3), "x -2 wraps to 1, y 3 to 0");
}

#[test]
fn square_tiles_are_read_on_every_layer_without_wrapping() {
    const BUSH: u32 = 6;
    let tileset = tileset(&[(FLOOR, 0), (BUSH, passability::SQUARE)]);
    // Layer 0: a bush in the middle; layer 1: a bush over the right tile.
    let m = map(3, 1, &[&[FLOOR, BUSH, FLOOR], &[0, 0, BUSH]]);
    let world = MapCollision::new(&m, &tileset);
    assert!(!world.has_square(0, 0));
    assert!(world.has_square(1, 0), "a bush on layer 0");
    assert!(world.has_square(2, 0), "a bush on layer 1 over a floor");
    assert!(!world.has_square(3, 0), "off the map");
    assert!(!world.has_square(-1, 0), "no wrapping");
}

#[test]
fn map_bounds_block() {
    let m = map(2, 2, &[&[FLOOR; 4]]);
    assert!(!passable(&m, (0, 0), Direction::Up));
    assert!(!passable(&m, (0, 0), Direction::Left));
    assert!(!passable(&m, (1, 1), Direction::Down));
    assert!(!passable(&m, (1, 1), Direction::Right));
    assert!(passable(&m, (0, 0), Direction::Right));
    assert!(passable(&m, (0, 0), Direction::Down));
    // Off-map sources and coordinate overflow are blocked, not a panic.
    assert!(!passable(&m, (-1, 0), Direction::Right));
    assert!(!passable(&m, (i32::MAX, 0), Direction::Right));
    assert!(!passable(&m, (i32::MIN, 0), Direction::Left));
}

#[test]
fn no_clip_walks_through_walls_but_not_off_the_map() {
    let m = map(3, 1, &[&[FLOOR, WALL, FLOOR]]);
    let tileset = test_tileset();
    let map_world = MapCollision::new(&m, &tileset);
    let off = NoClip {
        world: &map_world,
        enabled: false,
    };
    let on = NoClip {
        world: &map_world,
        enabled: true,
    };
    assert!(!off.is_passable(0, 0, Direction::Right), "wall holds");
    assert!(on.is_passable(0, 0, Direction::Right), "wall bypassed");
    assert!(on.can_land(1, 0));
    assert!(!off.can_land(1, 0));
    assert!(!on.is_passable(0, 0, Direction::Left), "map edge holds");
    let mover = Mover {
        units: 2,
        full_hitbox: false,
    };
    let from = HalfPoint { x: 0, y: 0 };
    assert!(on.is_unit_step_open(from, Direction::Right, mover));
}

#[test]
fn walls_block_entry_and_exit() {
    // [FLOOR, WALL, FLOOR]
    let m = map(3, 1, &[&[FLOOR, WALL, FLOOR]]);
    assert!(!passable(&m, (0, 0), Direction::Right));
    assert!(!passable(&m, (2, 0), Direction::Left));
    assert!(!passable(&m, (1, 0), Direction::Left));
    assert!(!passable(&m, (1, 0), Direction::Right));
}

#[test]
fn edges_are_checked_per_direction() {
    // Column: FLOOR above LEDGE above FLOOR. LEDGE blocks its bottom edge.
    let m = map(1, 3, &[&[FLOOR, LEDGE, FLOOR]]);
    assert!(
        passable(&m, (0, 0), Direction::Down),
        "enter ledge from above"
    );
    assert!(passable(&m, (0, 1), Direction::Up), "leave ledge upward");
    assert!(
        !passable(&m, (0, 1), Direction::Down),
        "leave ledge downward"
    );
    assert!(
        !passable(&m, (0, 2), Direction::Up),
        "enter ledge from below"
    );
}

#[test]
fn topmost_tile_decides() {
    // A floor on layer 3 makes the wall on layer 1 walkable.
    let m = map(2, 1, &[&[FLOOR, WALL], &[0, 0], &[0, FLOOR]]);
    assert!(passable(&m, (0, 0), Direction::Right));
    // And a wall on layer 3 blocks a floor below.
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, 0], &[0, WALL]]);
    assert!(!passable(&m, (0, 0), Direction::Right));
}

#[test]
fn empty_tiles_fall_through() {
    // 0 and -1 on the upper layers defer to the ground layer.
    let m = map(2, 1, &[&[FLOOR, WALL], &[0, NO_TILE], &[NO_TILE, 0]]);
    assert!(!passable(&m, (0, 0), Direction::Right));
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, NO_TILE], &[NO_TILE, 0]]);
    assert!(passable(&m, (0, 0), Direction::Right));
    // A cell empty on every layer is open.
    let m = map(2, 1, &[&[NO_TILE, BLANK_AUTOTILE_ID], &[0, NO_TILE]]);
    assert!(passable(&m, (0, 0), Direction::Right));
    // Base tile 0 on the ground layer is a real tile.
    let t = tileset(&[(0, ALL_BLOCKED)]);
    let m = map(2, 1, &[&[FLOOR, 0]]);
    assert!(!MapCollision::new(&m, &t).is_passable(0, 0, Direction::Right));
}

#[test]
fn empty_tile_rule() {
    for layer in [0, 1, 2] {
        assert!(is_empty_tile(NO_TILE, layer), "-1 on layer {layer}");
        assert!(is_empty_tile(BLANK_AUTOTILE_ID, layer), "100000 on {layer}");
        assert!(!is_empty_tile(FLOOR, layer));
        assert!(!is_empty_tile(2 * AUTOTILE_ID_BASE, layer));
        assert!(!is_empty_tile(2 * AUTOTILE_ID_BASE + 4444, layer));
    }
    // Base tile 0 and autotile 1 are real on the ground layer...
    for raw in [0, DEFAULT_AUTOTILE_ID, AUTOTILE_ID_BASE + 4422] {
        assert!(!is_empty_tile(raw, 0), "{raw} on the ground");
    }
    // ...and transparent above it, whatever autotile 1's pattern.
    for raw in [0, DEFAULT_AUTOTILE_ID, AUTOTILE_ID_BASE + 1414, 199_999] {
        assert!(is_empty_tile(raw, 1), "{raw} on layer 1");
        assert!(is_empty_tile(raw, 2), "{raw} on layer 2");
    }
}

#[test]
fn upper_layer_tile_zero_passability_is_unchanged() {
    // Chip 0 blocks, but above the ground it is skipped for the floor below.
    let t = tileset(&[(0, ALL_BLOCKED)]);
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[NO_TILE, 0], &[NO_TILE, 0]]);
    assert!(MapCollision::new(&m, &t).is_passable(0, 0, Direction::Right));
}

#[test]
fn unpainted_autotile_cells_fall_through() {
    // Chip 0 (DEFAULT_AUTOTILE_ID, slot 0) blocks on the ground layer when its flag is set.
    let mut t = test_tileset();
    assign_autotile_files(&mut t, 2);
    t.passability_flags[0] = ALL_BLOCKED;
    let passable = |m: &WolfMap| MapCollision::new(m, &t).is_passable(0, 0, Direction::Right);
    // The default chip above the ground defers to the floor below...
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, DEFAULT_AUTOTILE_ID]]);
    assert!(passable(&m));
    // ...and to a wall below.
    let m = map(2, 1, &[&[FLOOR, WALL], &[0, DEFAULT_AUTOTILE_ID]]);
    assert!(!passable(&m));
    // On the ground layer it is a real, blocking tile.
    let m = map(2, 1, &[&[FLOOR, DEFAULT_AUTOTILE_ID]]);
    assert!(!passable(&m));
    // The blank chip is empty everywhere, ground included: a cell of nothing else takes slot 0's
    // flags (here ALL_BLOCKED), as Game.exe's slot lookup answers 0 for it.
    let m = map(
        2,
        1,
        &[&[FLOOR, BLANK_AUTOTILE_ID], &[0, BLANK_AUTOTILE_ID]],
    );
    assert!(!passable(&m));
    t.passability_flags[0] = 0;
    let passable = |m: &WolfMap| MapCollision::new(m, &t).is_passable(0, 0, Direction::Right);
    assert!(passable(&m));
    t.passability_flags[0] = ALL_BLOCKED;
    let passable = |m: &WolfMap| MapCollision::new(m, &t).is_passable(0, 0, Direction::Right);
    // So does every other quarter pattern of autotile 1 above the ground.
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, AUTOTILE_ID_BASE + 4422]]);
    assert!(passable(&m));
    // Other autotiles count on any layer (autotile 1 = 2 * BASE, slot 1).
    t.passability_flags[1] = ALL_BLOCKED;
    let passable = |m: &WolfMap| MapCollision::new(m, &t).is_passable(0, 0, Direction::Right);
    let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, 2 * AUTOTILE_ID_BASE + 4444]]);
    assert!(!passable(&m));
}

#[test]
fn all_empty_stack_takes_slot_zero_flags() {
    // The border of a map painted with blank (100000) and default (104444) chips: every layer is
    // empty, Game.exe's lookup answers slot 0, and slot 0's flags decide (the border of one game's map).
    let mut t = test_tileset();
    assign_autotile_files(&mut t, 2);
    t.passability_flags[0] = 0x0F;
    let m = map(
        2,
        1,
        &[
            &[FLOOR, BLANK_AUTOTILE_ID],
            &[0, BLANK_AUTOTILE_ID],
            &[0, DEFAULT_AUTOTILE_ID],
        ],
    );
    let all_empty = map(
        2,
        1,
        &[
            &[BLANK_AUTOTILE_ID, BLANK_AUTOTILE_ID],
            &[BLANK_AUTOTILE_ID, BLANK_AUTOTILE_ID],
            &[DEFAULT_AUTOTILE_ID, DEFAULT_AUTOTILE_ID],
        ],
    );
    let c = MapCollision::new(&m, &t);
    assert!(
        !c.is_passable(0, 0, Direction::Right),
        "step into the border"
    );
    assert!(!c.can_land(1, 0), "landing on the border");
    assert!(!c.is_fully_passable(1, 0));
    let c = MapCollision::new(&all_empty, &t);
    assert!(!c.is_passable(0, 0, Direction::Right));
    assert!(!c.is_passable(1, 0, Direction::Left));
    assert!(!c.is_fully_passable(0, 0));
    // Slot 0 open: the same cells are open.
    t.passability_flags[0] = 0;
    let c = MapCollision::new(&all_empty, &t);
    assert!(c.is_passable(0, 0, Direction::Right));
    assert!(c.can_land(1, 0));
    assert!(c.is_fully_passable(0, 0));
}

#[test]
fn autotiles_without_an_image_follow_their_flags() {
    // A reference game's map paints autotile slot 8 on layer 1 over floor.
    // The tileset assigns it no image and leaves its flags open, and the
    // native game walks there. A slot past the end of the file list is the
    // same.
    let mut t = test_tileset();
    assign_autotile_files(&mut t, 10);
    t.auto_tile_files[7] = WolfString::default();
    for slot in [8usize, 17] {
        let mut over = [0; 9];
        over[4] = (u32::try_from(slot).unwrap() + 1) * AUTOTILE_ID_BASE + 4444;
        let m = map(3, 3, &[&[FLOOR; 9], &over]);
        t.passability_flags[slot] = 0;
        let open = MapCollision::new(&m, &t);
        for (from, direction) in [
            ((1, 0), Direction::Down),
            ((1, 2), Direction::Up),
            ((0, 1), Direction::Right),
            ((2, 1), Direction::Left),
        ] {
            assert!(
                open.is_passable(from.0, from.1, direction),
                "enter slot {slot} going {direction:?}"
            );
        }
        // Its flags still decide: blocked on every edge, it is a wall.
        t.passability_flags[slot] = ALL_BLOCKED;
        let wall = MapCollision::new(&m, &t);
        assert!(
            !wall.is_passable(1, 0, Direction::Down),
            "slot {slot} walled"
        );
    }
}

#[test]
fn autotiles_with_an_image_follow_their_flags() {
    let mut t = test_tileset();
    assign_autotile_files(&mut t, 16);
    let passable = |t: &WolfTileSet, direction: Direction| {
        let m = map(2, 1, &[&[FLOOR, 16 * AUTOTILE_ID_BASE + 4444]]);
        MapCollision::new(&m, t).is_passable(0, 0, direction)
    };
    assert!(passable(&t, Direction::Right), "open by default");
    t.passability_flags[15] = LEFT_BLOCKED;
    assert!(!passable(&t, Direction::Right), "left edge blocked");
    t.passability_flags[15] = DOWN_BLOCKED;
    assert!(
        passable(&t, Direction::Right),
        "only the bottom edge blocked"
    );
}

#[test]
fn star_tiles_defer_to_the_layer_below() {
    let over_floor = map(2, 1, &[&[FLOOR, FLOOR], &[0, 0], &[0, STAR]]);
    assert!(passable(&over_floor, (0, 0), Direction::Right));
    let over_wall = map(2, 1, &[&[FLOOR, WALL], &[0, 0], &[0, STAR]]);
    assert!(!passable(&over_wall, (0, 0), Direction::Right));
    // A star alone in its cell is open.
    let alone = map(2, 1, &[&[FLOOR, STAR]]);
    assert!(passable(&alone, (0, 0), Direction::Right));
}

#[test]
fn blocked_edges_of_a_match_layer_below_tile_count_over_a_floor() {
    // Its own blocking flags decide before it defers to the floor below.
    let row = map(3, 1, &[&[FLOOR, FLOOR, FLOOR], &[0, BARRIER, 0]]);
    assert!(!passable(&row, (1, 0), Direction::Right), "right edge");
    assert!(
        !passable(&row, (2, 0), Direction::Left),
        "enter by its right edge"
    );
    assert!(passable(&row, (1, 0), Direction::Left), "left edge is open");
    assert!(
        passable(&row, (0, 0), Direction::Right),
        "enter by its left edge"
    );
    let column = map(1, 3, &[&[FLOOR, FLOOR, FLOOR], &[0, BARRIER, 0]]);
    assert!(!passable(&column, (0, 1), Direction::Down), "down edge");
    assert!(
        !passable(&column, (0, 0), Direction::Down),
        "enter by its up edge"
    );
    assert!(!passable(&column, (0, 1), Direction::Up), "up edge");
}

#[test]
fn match_layer_below_tiles_defer_to_the_layer_below() {
    // The inn's south wall: a window over a wall stays a wall.
    let over_wall = map(2, 1, &[&[FLOOR, FLOOR], &[0, WALL], &[0, WINDOW]]);
    assert!(!passable(&over_wall, (0, 0), Direction::Right));
    let over_floor = map(2, 1, &[&[FLOOR, FLOOR], &[0, 0], &[0, WINDOW]]);
    assert!(passable(&over_floor, (0, 0), Direction::Right));
    // Alone in its cell, nothing below decides: open.
    let alone = map(2, 1, &[&[FLOOR, WINDOW]]);
    assert!(passable(&alone, (0, 0), Direction::Right));
}

#[test]
fn landings_need_a_tile_not_blocked_on_every_edge() {
    let tileset = test_tileset();
    // A ledge (only its bottom edge blocked) takes a landing; a wall,
    // the map's outside and an undefined slot do not.
    let m = map(4, 1, &[&[LEDGE, WALL, UNDEFINED, FLOOR]]);
    let world = MapCollision::new(&m, &tileset);
    let lands: Vec<bool> = (-1..5).map(|x| world.can_land(x, 0)).collect();
    assert_eq!(lands, [false, true, false, false, true, false]);
    // A star defers to the floor below; a "match layer below" tile defers to the wall
    // beneath it.
    let m = map(2, 1, &[&[FLOOR, WALL], &[STAR, WINDOW]]);
    let world = MapCollision::new(&m, &tileset);
    assert_eq!((world.can_land(0, 0), world.can_land(1, 0)), (true, false));
    // A solid character's tile takes none.
    let m = map(2, 1, &[&[FLOOR, FLOOR]]);
    let occupied = [(1, 0)];
    let world = WithOccupants {
        world: &MapCollision::new(&m, &tileset),
        occupied: &occupied,
    };
    assert_eq!((world.can_land(0, 0), world.can_land(1, 0)), (true, false));
}

#[test]
fn undefined_slots_block() {
    let m = map(2, 1, &[&[FLOOR, UNDEFINED]]);
    assert!(!passable(&m, (0, 0), Direction::Right));
}

#[test]
fn omitted_grid_is_open_within_bounds() {
    let mut m = map(2, 2, &[&[0; 4], &[0; 4], &[0; 4]]);
    m.tiles.clear();
    assert!(passable(&m, (0, 0), Direction::Right));
    assert!(passable(&m, (0, 0), Direction::Down));
    assert!(!passable(&m, (0, 0), Direction::Up));
}

#[test]
fn up_blocked_tile_rejects_entry_from_above() {
    let t = tileset(&[(5, UP_BLOCKED), (6, LEFT_BLOCKED)]);
    let m = map(1, 2, &[&[FLOOR, 5]]);
    let world = MapCollision::new(&m, &t);
    assert!(!world.is_passable(0, 0, Direction::Down));
    let m = map(2, 1, &[&[FLOOR, 6]]);
    let world = MapCollision::new(&m, &t);
    assert!(!world.is_passable(0, 0, Direction::Right));
    assert!(!world.is_passable(1, 0, Direction::Left));
}

/// A 3 x 3 grid of `cells`, row-major.
fn grid(cells: [u32; 9]) -> WolfMap {
    map(3, 3, &[&cells])
}

#[test]
fn diagonals_need_both_sides_open() {
    use Direction::*;
    const F: u32 = FLOOR;
    const W: u32 = WALL;
    // Walls on both sides of (0, 0) -> (1, 1): a corner squeeze.
    let squeeze = grid([F, W, F, W, F, F, F, F, F]);
    assert!(!passable(&squeeze, (0, 0), DownRight));
    assert!(!passable(&squeeze, (1, 1), UpLeft));
    // One side a wall: blocked, the step would cut across its corner.
    let one_side = grid([F, W, F, F, F, F, F, F, F]);
    assert!(!passable(&one_side, (0, 0), DownRight));
    assert!(!passable(&one_side, (1, 1), UpLeft));
    let other_side = grid([F, F, F, W, F, F, F, F, F]);
    assert!(!passable(&other_side, (0, 0), DownRight));
    assert!(!passable(&other_side, (1, 1), UpLeft));
    // The cardinal steps beside the wall stay open.
    assert!(passable(&one_side, (0, 0), Down));
    assert!(passable(&one_side, (1, 1), Left));
    // Both open; or a wall diagonally beyond the destination.
    let open = grid([F; 9]);
    for d in Direction::DIAGONAL {
        assert!(passable(&open, (1, 1), d), "{d:?}");
    }
    // The destination itself must be enterable.
    let walled_target = grid([F, F, F, F, W, F, F, F, F]);
    assert!(!passable(&walled_target, (0, 0), DownRight));
    assert!(!passable(&walled_target, (2, 2), UpLeft));
    // Beside it, a diagonal is refused too: the wall is a side tile.
    assert!(!passable(&walled_target, (0, 1), UpRight));
}

#[test]
fn diagonals_respect_edge_flags_and_bounds() {
    use Direction::*;
    const F: u32 = FLOOR;
    // (1, 0) is a ledge: its bottom edge blocks, so the detour right then
    // down fails, and with it the diagonal, even with (0, 1) open.
    let ledge = grid([F, LEDGE, F, F, F, F, F, F, F]);
    assert!(!passable(&ledge, (0, 0), DownRight));
    assert!(passable(&ledge, (0, 0), Right));
    // Into the ledge from below-left: the detour right then up enters
    // through its blocked bottom edge, so the diagonal is refused.
    assert!(!passable(&ledge, (0, 1), UpRight));
    assert!(passable(&ledge, (0, 1), Up));
    // Off the map, at every corner.
    let open = grid([F; 9]);
    assert!(!passable(&open, (0, 0), UpLeft));
    assert!(!passable(&open, (0, 0), UpRight));
    assert!(!passable(&open, (0, 0), DownLeft));
    assert!(!passable(&open, (2, 2), DownRight));
    assert!(!passable(&open, (i32::MAX, 0), DownRight));
    assert!(!passable(&open, (i32::MIN, i32::MIN), UpLeft));
}

fn half(full_hitbox: bool) -> Mover {
    Mover {
        units: 1,
        full_hitbox,
    }
}

fn at(x: i32, y: i32) -> HalfPoint {
    HalfPoint { x, y }
}

#[test]
fn half_steps_test_both_feet_columns() {
    // a 4 x 3 floor with a wall at
    // tile (2, 1). A character reads its feet's half row, both columns.
    let mut ground = vec![FLOOR; 12];
    ground[4 + 2] = WALL;
    let map = map(4, 3, &[&ground]);
    let tileset = test_tileset();
    let world = MapCollision::new(&map, &tileset);
    // On tile (1, 1): half a step right puts the right column on the wall.
    assert!(!world.is_unit_step_open(at(2, 2), Direction::Right, half(false)));
    // Half a tile up, the feet are still in row 1.
    assert!(!world.is_unit_step_open(at(2, 1), Direction::Right, half(false)));
    // A row higher, the way is open, and half a tile further too.
    assert!(world.is_unit_step_open(at(2, 0), Direction::Right, half(false)));
    assert!(world.is_unit_step_open(at(3, 0), Direction::Right, half(false)));
    // Half a tile down, the feet are in row 2: open beside the wall...
    assert!(world.is_unit_step_open(at(2, 3), Direction::Right, half(false)));
    // ...unless a 1x1 character also tests its upper half (row 1).
    assert!(!world.is_unit_step_open(at(2, 3), Direction::Right, half(true)));
    // The map's edge: x below 2W − 1, y below 2H − 1, y ≥ −1 with a
    // 1x1 hitbox.
    assert!(!world.is_unit_step_open(at(6, 0), Direction::Right, half(false)));
    assert!(world.is_unit_step_open(at(0, 1), Direction::Up, half(false)));
    assert!(!world.is_unit_step_open(at(0, 0), Direction::Up, half(false)));
}

#[test]
fn half_diagonals_need_both_cardinal_detours_open() {
    // A cliff face: a wall at tile (0, 1) west of the hero's tile (1, 1)
    // and a ledge (bottom edge blocked) at tile (2, 0). Game.exe's
    // diagonal movers take a diagonal only when the four cardinal tests
    // of its two L-shaped detours pass.
    const F: u32 = FLOOR;
    let cliff = map(3, 3, &[&[F, F, LEDGE, WALL, F, F, F, F, F]]);
    let tileset = test_tileset();
    let world = MapCollision::new(&cliff, &tileset);
    for full_hitbox in [false, true] {
        let mover = Mover {
            units: 2,
            full_hitbox,
        };
        // Up-left of (1, 1) passes the wall's corner: Left is refused.
        assert!(world.is_unit_step_open(at(2, 2), Direction::Up, mover));
        assert!(!world.is_unit_step_open(at(2, 2), Direction::Left, mover));
        assert!(
            !world.is_unit_step_open(at(2, 2), Direction::UpLeft, mover),
            "diagonal past a wall, full_hitbox {full_hitbox}"
        );
        // Up-right of (1, 1) enters the ledge's tile from below, over
        // its blocked bottom edge: the detour Right then Up is refused.
        assert!(world.is_unit_step_open(at(2, 2), Direction::Right, mover));
        assert!(!world.is_unit_step_open(at(4, 2), Direction::Up, mover));
        assert!(
            !world.is_unit_step_open(at(2, 2), Direction::UpRight, mover),
            "diagonal into a ledge, full_hitbox {full_hitbox}"
        );
    }
    // Open ground keeps every diagonal, in both step sizes.
    let open = map(3, 3, &[&[F; 9]]);
    let world = MapCollision::new(&open, &tileset);
    for units in [1, 2] {
        for direction in Direction::DIAGONAL {
            let mover = Mover {
                units,
                full_hitbox: false,
            };
            assert!(
                world.is_unit_step_open(at(2, 2), direction, mover),
                "{direction:?} at {units} unit(s)"
            );
        }
    }
}

#[test]
fn the_tile_test_refuses_a_diagonal_direction() {
    let ground = map(3, 3, &[&[FLOOR; 9]]);
    let tileset = test_tileset();
    let world = MapCollision::new(&ground, &tileset);
    // Cardinals, 0 (the floor test) and 10 (none) read the tiles.
    for dir in [0, 2, 4, 6, 8, 10] {
        assert!(world.unit_tiles_open(2, 2, dir, 2, false), "dir {dir}");
    }
    // A diagonal is never a tile test's direction: the movers split it.
    for dir in [1, 3, 7, 9] {
        assert!(!world.unit_tiles_open(2, 2, dir, 2, false), "dir {dir}");
    }
}

#[test]
fn half_steps_cross_blocked_edges_only_at_the_tile_boundary() {
    // A ledge (down edge blocked) at tile (1, 1).
    let mut ground = vec![FLOOR; 9];
    ground[3 + 1] = LEDGE;
    let map = map(3, 3, &[&ground]);
    let tileset = test_tileset();
    let world = MapCollision::new(&map, &tileset);
    // Feet in the ledge's lower half (y = 2): stepping down crosses its
    // bottom edge.
    assert!(!world.is_unit_step_open(at(2, 2), Direction::Down, half(false)));
    // Feet in its upper half (y = 1): the step stays inside the tile.
    assert!(world.is_unit_step_open(at(2, 1), Direction::Down, half(false)));
    // A whole step crosses the edge too.
    let whole = Mover {
        units: 2,
        full_hitbox: false,
    };
    assert!(!world.is_unit_step_open(at(2, 2), Direction::Down, whole));
    assert!(world.is_unit_step_open(at(2, 2), Direction::Right, whole));
}

#[test]
fn the_path_search_tests_read_the_tiles_at_units_0_and_2() {
    // The v2 destination check is `(2x, 2y, 10, .., 0, 0)` and
    // the static grid's `(2x, 2y, dir, .., 2, 1)`: a ledge (down edge
    // blocked) at (1, 1), a wall at (2, 1), a quarter tile at (3, 1).
    const QUARTERED: u32 = 6;
    let mut ground = [FLOOR; 20];
    ground[5 + 1] = LEDGE;
    ground[5 + 2] = WALL;
    ground[5 + 3] = QUARTERED;
    let map = map(5, 4, &[&ground]);
    let tileset = tileset(&[
        (WALL, ALL_BLOCKED),
        (LEDGE, DOWN_BLOCKED),
        (QUARTERED, QUARTER_TILE | DOWN_BLOCKED),
    ]);
    let tiles = MapCollision::new(&map, &tileset);
    let tiles = tiles.unit_tiles();
    let open =
        |x, y, dir, units, hitbox| tiles.tiles_open(x, y, dir, units, hitbox, (false, false));
    // Units 0, no direction: only a fully blocked tile refuses.
    assert!(open(2, 2, 10, 0, false), "the ledge is a destination");
    assert!(!open(4, 2, 10, 0, false), "the wall is not");
    // A quarter tile refuses by the quarter under the half position at
    // units 0, and by any low bit at units 2.
    assert!(!open(6, 2, 10, 0, false), "(6, 3): the lower left quarter");
    assert!(open(6, 1, 10, 0, false), "(6, 2): the upper half is open");
    assert!(!open(6, 1, 2, 2, true), "units 2: any low bit refuses");
    // Units 2 refuses only the edge the character crosses.
    assert!(!open(2, 2, 2, 2, true), "down through the ledge");
    assert!(open(2, 2, 8, 2, true), "up out of the ledge");
    assert!(open(2, 2, 6, 2, true), "sideways across it");
    // Rows from -1 (1x1 hitbox) and columns to 2W - 2.
    assert!(open(0, -1, 2, 2, true));
    assert!(!open(0, -1, 2, 2, false));
    assert!(open(8, 0, 6, 2, true), "x = 2W - 2 is the last column");
    assert!(!open(9, 0, 6, 2, true));
    assert!(
        tiles.in_bounds(-7, 0, true, (true, false)),
        "a looping x has no edge"
    );
}

#[test]
fn a_path_is_found_over_real_tiles_and_over_a_saved_grid() {
    use crate::find_path::run_find_path;
    // A wall column at x = 2 with a gap in row 1.
    let mut ground = [FLOOR; 15];
    ground[2] = WALL;
    ground[5 + 2] = FLOOR;
    ground[10 + 2] = WALL;
    let map = map(5, 3, &[&ground]);
    let mut tileset = tileset(&[(WALL, ALL_BLOCKED)]);
    assign_autotile_files(&mut tileset, AUTOTILE_COUNT_V210);
    let world = MapCollision::new(&map, &tileset);
    let command = "<<FIND_PATH_DIR4/v2/NO_LOOP/SX=0/SY=0/EX=4/EY=0/POS>>";
    let direct = run_find_path(
        command,
        Some(&world.unit_tiles()),
        &[],
        None,
        (false, false),
    );
    // Six steps (several routes tie), through the gap at (2, 1) only.
    let cells: Vec<&str> = direct
        .trim_end_matches("END")
        .split_terminator('/')
        .collect();
    assert_eq!(cells.len(), 6, "{direct}");
    assert!(cells.contains(&"2,1"), "{direct}");
    assert!(
        !cells.contains(&"2,0") && !cells.contains(&"2,2"),
        "{direct}"
    );
    assert_eq!(cells.last(), Some(&"4,0"));
    // The snapshot command 124 and the path search read gives the same.
    let grid = world.grid();
    let from_grid = run_find_path(
        command,
        grid.unit_tiles().as_ref().map(|t| t as _),
        &[],
        None,
        (false, false),
    );
    assert_eq!(from_grid, direct);
}

#[test]
fn a_kept_path_grid_answers_as_a_fresh_one_through_map_edits() {
    use crate::find_path::{PathTiles, run_find_path};
    /// The same tiles without a key: the grid is built for every search.
    struct Fresh<'a>(UnitTiles<'a>);
    impl PathTiles for Fresh<'_> {
        fn size(&self) -> (i32, i32) {
            self.0.size
        }
        fn tile_open(
            &self,
            x: i32,
            y: i32,
            dir: i32,
            units: i32,
            hb: bool,
            l: (bool, bool),
        ) -> bool {
            self.0.tiles_open(x, y, dir, units, hb, l)
        }
    }
    let mut ground = [FLOOR; 15];
    ground[2] = WALL;
    ground[10 + 2] = WALL;
    let mut map = map(5, 3, &[&ground]);
    let mut tileset = tileset(&[(WALL, ALL_BLOCKED)]);
    assign_autotile_files(&mut tileset, AUTOTILE_COUNT_V210);
    let commands = [
        "<<FIND_PATH_DIR4/v2/NO_LOOP/SX=0/SY=0/EX=4/EY=0/POS>>",
        "<<FIND_PATH_DIR8/NO_LOOP/SX=0/SY=0/EX=2/EY=0/POS>>",
        "<<FIND_PATH_DIR4/LOOP_XY/SX=0/SY=0/EX=4/EY=2/POS>>",
        "<<FIND_PATH_DIR4/v2/NO_LOOP/SX=0/SY=0/EX=4/EY=0/POS>>",
    ];
    // The gap at (2, 1) open, closed in place, open again.
    for gap in [FLOOR, WALL, FLOOR] {
        map.tiles[5 + 2] = gap;
        let world = MapCollision::new(&map, &tileset);
        for command in commands {
            let kept = run_find_path(
                command,
                Some(&world.unit_tiles()),
                &[],
                None,
                (false, false),
            );
            let fresh = Fresh(world.unit_tiles());
            let fresh = run_find_path(command, Some(&fresh), &[], None, (false, false));
            assert_eq!(kept, fresh, "{command}, gap {gap}");
        }
    }
    // The blocked destination (2, 0) opened by the second command stays out of the kept grid.
    let world = MapCollision::new(&map, &tileset);
    let through_gap = run_find_path(
        commands[0],
        Some(&world.unit_tiles()),
        &[],
        None,
        (false, false),
    );
    assert!(through_gap.contains("2,1"), "{through_gap}");
    assert!(!through_gap.contains("2,0"), "{through_gap}");
}

#[test]
fn quarter_tiles_block_by_quarter() {
    // Tile (2, 1) blocks its lower right quarter only (`0x20 | 1`).
    const QUARTERED: u32 = 6;
    let mut ground = [FLOOR; 12];
    ground[4 + 2] = QUARTERED;
    let map = map(4, 3, &[&ground]);
    let tileset = tileset(&[(QUARTERED, QUARTER_TILE | DOWN_BLOCKED)]);
    let world = MapCollision::new(&map, &tileset);
    // Feet over its left half (columns 3, 4): open.
    assert!(world.is_unit_step_open(at(2, 2), Direction::Right, half(false)));
    // Columns 4, 5: the lower right quarter refuses.
    assert!(!world.is_unit_step_open(at(3, 2), Direction::Right, half(false)));
    // In the upper half row (feet row 2 = its top) both halves are open.
    assert!(world.is_unit_step_open(at(3, 1), Direction::Right, half(false)));
    // Whole steps refuse any quarter tile with a low bit set.
    let whole = Mover {
        units: 2,
        full_hitbox: false,
    };
    assert!(!world.is_unit_step_open(at(2, 2), Direction::Right, whole));
}

#[test]
fn whole_tile_steps_refuse_a_quarter_tile_with_a_quarter_blocked_from_every_side() {
    // A fence column at (1, 1): quarter attribute, top-left and bottom-left
    // quarters blocked (0x2A). Entering it from the left edge or the right
    // edge, or from above or below, is refused alike.
    const FENCE: u32 = 6;
    const OPEN_QUARTERS: u32 = 7;
    let mut ground = [FLOOR; 9];
    ground[3 + 1] = FENCE;
    let map = map(3, 3, &[&ground]);
    let tileset = tileset(&[
        (FENCE, QUARTER_TILE | UP_BLOCKED | LEFT_BLOCKED),
        (OPEN_QUARTERS, QUARTER_TILE),
    ]);
    let world = MapCollision::new(&map, &tileset);
    assert!(!world.is_passable(0, 1, Direction::Right), "from the left");
    assert!(!world.is_passable(2, 1, Direction::Left), "from the right");
    assert!(!world.is_passable(1, 0, Direction::Down), "from above");
    assert!(!world.is_passable(1, 2, Direction::Up), "from below");
    // Leaving the fence tile is refused too.
    assert!(!world.is_passable(1, 1, Direction::Left));
    assert!(!world.is_passable(1, 1, Direction::Right));

    // A quarter tile with no quarter blocked is open on every side.
    let mut ground = [FLOOR; 9];
    ground[3 + 1] = OPEN_QUARTERS;
    let map = self::map(3, 3, &[&ground]);
    let world = MapCollision::new(&map, &tileset);
    assert!(world.is_passable(0, 1, Direction::Right));
    assert!(world.is_passable(2, 1, Direction::Left));
    assert!(world.is_passable(1, 0, Direction::Down));
    assert!(world.is_passable(1, 2, Direction::Up));
}

#[test]
fn counters_near_a_half_position_read_six_points() {
    // Settings byte 8 = 0: (x + {−1, 0, 1},
    // y + {0, 1}).
    const DESK: u32 = 7;
    let mut ground = vec![FLOOR; 16];
    ground[4 + 1] = DESK;
    let map = map(4, 4, &[&ground]);
    let tileset = tileset(&[(DESK, ALL_BLOCKED | passability::COUNTER)]);
    let world = MapCollision::new(&map, &tileset);
    // The faced position on tile (2, 1) also reads x − 1, on the desk.
    assert!(world.has_counter_near(at(4, 2)));
    assert!(!world.has_counter(2, 1));
    // y + 1 reaches the row below a position half a tile up.
    assert!(world.has_counter_near(at(2, 1)));
    assert!(!world.has_counter_near(at(6, 2)));
    assert!(!world.has_counter_near(at(2, 4)));
}

#[test]
fn characters_in_the_way_of_a_half_step() {
    let ground = vec![FLOOR; 40];
    let map = map(8, 5, &[&ground]);
    let tileset = test_tileset();
    let open = MapCollision::new(&map, &tileset);
    let event = |x, y, full_hitbox, has_graphic| Occupant {
        at: at(x, y),
        full_hitbox,
        has_graphic,
        is_hero: false,
    };
    let others = [event(6, 2, false, true), event(10, 2, false, false)];
    let hero = UnitOccupants {
        world: &open,
        occupants: &others,
        mover_is_hero: true,
        mover_has_graphic: true,
    };
    // Within one unit of x: in the way.
    assert!(hero.is_unit_step_open(at(3, 2), Direction::Right, half(false)));
    assert!(!hero.is_unit_step_open(at(4, 2), Direction::Right, half(false)));
    // A graphic-less event does not stop the hero...
    assert!(hero.is_unit_step_open(at(8, 2), Direction::Right, half(false)));
    // ...but stops another event.
    let npc = UnitOccupants {
        mover_is_hero: false,
        ..hero
    };
    assert!(!npc.is_unit_step_open(at(8, 2), Direction::Right, half(false)));
    // Rows: only the same y, or y + 1 for a 1x1 event.
    assert!(hero.is_unit_step_open(at(5, 1), Direction::Right, half(false)));
    let tall = [event(6, 3, true, true)];
    let below = UnitOccupants {
        occupants: &tall,
        ..hero
    };
    assert!(!below.is_unit_step_open(at(5, 2), Direction::Right, half(false)));
    // The hero stops an event only when the event shows a graphic; a
    // 1x1 hero also holds the half row above its feet.
    let hero_there = [Occupant {
        at: at(6, 3),
        full_hitbox: true,
        has_graphic: true,
        is_hero: true,
    }];
    let ghost = UnitOccupants {
        world: &open,
        occupants: &hero_there,
        mover_is_hero: false,
        mover_has_graphic: false,
    };
    assert!(ghost.is_unit_step_open(at(5, 3), Direction::Right, half(false)));
    let walker = UnitOccupants {
        mover_has_graphic: true,
        ..ghost
    };
    assert!(!walker.is_unit_step_open(at(5, 3), Direction::Right, half(false)));
    assert!(!walker.is_unit_step_open(at(5, 2), Direction::Right, half(false)));
    assert!(walker.is_unit_step_open(at(5, 4), Direction::Right, half(false)));
}

#[test]
fn a_whole_tile_path_test_sees_the_characters_on_tiles() {
    let ground = vec![FLOOR; 40];
    let map = map(8, 5, &[&ground]);
    let tileset = test_tileset();
    let open = MapCollision::new(&map, &tileset);
    let door = [Occupant {
        at: HalfPoint::of_tile(3, 2),
        full_hitbox: false,
        has_graphic: true,
        is_hero: false,
    }];
    let npc = UnitOccupants {
        world: &open,
        occupants: &door,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    // The tile with the character is not entered, from any side.
    assert!(!npc.is_passable(2, 2, Direction::Right));
    assert!(!npc.is_passable(4, 2, Direction::Left));
    assert!(!npc.is_passable(3, 1, Direction::Down));
    // Other tiles stay open, and walls still stop the step.
    assert!(npc.is_passable(2, 1, Direction::Right));
    assert!(npc.is_passable(2, 2, Direction::Left));
    assert!(!npc.is_passable(0, 0, Direction::Left));
}

#[test]
fn a_whole_tile_path_test_sees_a_character_on_the_half_tile_seam() {
    let ground = vec![FLOOR; 40];
    let map = map(8, 5, &[&ground]);
    let tileset = test_tileset();
    let open = MapCollision::new(&map, &tileset);
    // Tile (3, 1) down to (3, 2) passes the half row (6, 3) before it
    // reaches (6, 4); a character standing on that seam is in the way.
    let seam = [Occupant {
        at: at(6, 3),
        full_hitbox: false,
        has_graphic: true,
        is_hero: false,
    }];
    let npc = UnitOccupants {
        world: &open,
        occupants: &seam,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    assert!(!npc.is_passable(3, 1, Direction::Down));
    // The same character does not hold the tiles it is not near.
    assert!(npc.is_passable(4, 1, Direction::Down));
    assert!(npc.is_passable(3, 3, Direction::Down));
    // Landing on a tile counts the character standing on it, too.
    let on_tile = [Occupant {
        at: HalfPoint::of_tile(5, 2),
        ..seam[0]
    }];
    let blocked = UnitOccupants {
        occupants: &on_tile,
        ..npc
    };
    assert!(!blocked.can_land(5, 2));
    assert!(blocked.can_land(2, 2));
}

#[test]
fn the_save_icon_stops_the_hero_at_feet_row_20_beside_it() {
    // The UTF-8 3.x game map 151: event 10 stands at half (26, 22), with a
    // graphic and the 1x1 hitbox; the hero has the 1x1 hitbox and steps
    // one unit. Tile (14, 10) is solid.
    let mut ground = vec![FLOOR; 16 * 13];
    ground[10 * 16 + 14] = WALL;
    let map = map(16, 13, &[&ground]);
    let tileset = test_tileset();
    let open = MapCollision::new(&map, &tileset);
    let icon = [Occupant {
        at: at(26, 22),
        full_hitbox: true,
        has_graphic: true,
        is_hero: false,
    }];
    let hero = UnitOccupants {
        world: &open,
        occupants: &icon,
        mover_is_hero: true,
        mover_has_graphic: true,
    };
    let step = |from: (i32, i32), direction| {
        hero.is_unit_step_open(at(from.0, from.1), direction, half(true))
    };
    // The icon's rows are 22 and 23; the destination row and the one
    // below it (a 1x1 icon holds `y + 1`) reach 22 from feet row 21.
    for x in [25, 26] {
        assert!(step((x, 19), Direction::Down), "19 -> 20 at x {x}");
    }
    for x in [25, 26, 27] {
        assert!(!step((x, 20), Direction::Down), "20 -> 21 at x {x}");
    }
    // Two columns away, the icon is not in the way.
    assert!(step((24, 20), Direction::Down));
    assert!(step((23, 20), Direction::Down));
    // Along row 20: (25, 20) -> (26, 20) is open; (26, 20) -> (27, 20)
    // is refused by tile (14, 10) under the hero's second half column.
    assert!(step((25, 20), Direction::Right));
    assert!(!step((26, 20), Direction::Right));
}

#[test]
fn a_whole_tile_diagonal_test_refuses_an_occupied_corner() {
    let ground = vec![FLOOR; 40];
    let map = map(8, 5, &[&ground]);
    let tileset = test_tileset();
    let open = MapCollision::new(&map, &tileset);
    let occupant = |tile: (i32, i32)| Occupant {
        at: HalfPoint::of_tile(tile.0, tile.1),
        full_hitbox: false,
        has_graphic: true,
        is_hero: false,
    };
    let passable = |occupants: &[Occupant]| {
        let world = UnitOccupants {
            world: &open,
            occupants,
            mover_is_hero: false,
            mover_has_graphic: true,
        };
        world.is_passable(3, 1, Direction::DownRight)
    };
    // (3, 1) down-right to (4, 2) passes the tiles (4, 1) and (3, 2).
    assert!(passable(&[]));
    assert!(!passable(&[occupant((4, 1))]), "horizontal corner");
    assert!(!passable(&[occupant((3, 2))]), "vertical corner");
    assert!(passable(&[occupant((2, 1))]), "off the corners");
}

#[test]
fn a_map_too_wide_to_double_has_no_tile_under_a_position() {
    // Twice the width does not fit an i32: no slot, so no step, where the
    // half-tile arithmetic used to overflow.
    let tiles = UnitTiles {
        size: (i32::MAX, 1),
        layers: 1,
        tiles: &[],
        flags: PassabilityFlags::Unsigned(&[]),
    };
    assert_eq!(tiles.tile_flags(0, 0, 0), None);
    assert!(!tiles.tiles_open(0, 0, 2, 1, false, (true, true)));
    assert!(!tiles.in_bounds(-1, 0, false, (false, false)));
}

#[test]
fn a_grid_is_stale_once_a_passability_flag_changes() {
    // A save-shaped tileset (31 autotile files): the grid holds a copy of the flags.
    let mut tileset = test_tileset();
    tileset.auto_tile_files = vec![WolfString::new("auto.png"); 31];
    let map = map(2, 1, &[&[FLOOR, WALL]]);
    let grid = MapCollision::new(&map, &tileset).grid();
    assert!(MapCollision::new(&map, &tileset).is_tileset_of(&grid));
    // Same length and chip file, one flag different: command 240's change.
    tileset.passability_flags[1] = STAR_ABOVE;
    let changed = MapCollision::new(&map, &tileset);
    assert!(!changed.is_tileset_of(&grid));
    assert!(changed.is_tileset_of(&changed.grid()));
}

#[test]
fn half_tile_landings_test_the_tiles_under_the_target() {
    // A 4 x 3 floor with a wall at tile (2, 1): units x 4..=5, y 2..=3. A
    // character reads its feet (row `y + 1`) in columns `x` and `x + 1`.
    let mut ground = vec![FLOOR; 12];
    ground[4 + 2] = WALL;
    let map = map(4, 3, &[&ground]);
    let tileset = test_tileset();
    let world = MapCollision::new(&map, &tileset);
    assert!(world.can_land_at(at(2, 2), half(false)));
    assert!(world.can_land_at(at(3, 3), half(false)));
    assert!(!world.can_land_at(at(4, 2), half(false)));
    assert!(!world.can_land_at(at(5, 1), half(false)));
    assert!(!world.can_land_at(at(3, 2), half(false)));
    assert!(world.can_land_at(at(6, 2), half(false)));
    assert!(world.can_land_at(at(4, 0), half(false)));
    // Off the map: x below 2W - 1, y below 2H - 1.
    assert!(!world.can_land_at(at(7, 0), half(false)));
    assert!(!world.can_land_at(at(0, 5), half(false)));
    assert!(!world.can_land_at(at(-1, 0), half(false)));
}

#[test]
fn half_tile_landings_through_the_wrappers() {
    let mut ground = vec![FLOOR; 12];
    ground[4 + 2] = WALL;
    let map = map(4, 3, &[&ground]);
    let tileset = test_tileset();
    let world = MapCollision::new(&map, &tileset);
    // NoClip: the wall no longer refuses a landing, the map's edge does.
    let clip = NoClip {
        world: &world,
        enabled: true,
    };
    assert!(clip.can_land_at(at(4, 2), half(false)));
    assert!(!clip.can_land_at(at(8, 2), half(false)));
    let solid = NoClip {
        world: &world,
        enabled: false,
    };
    assert!(!solid.can_land_at(at(4, 2), half(false)));
    // An occupant within one unit of the landing in the same row refuses it.
    let occupants = [Occupant {
        at: at(2, 2),
        full_hitbox: false,
        has_graphic: true,
        is_hero: false,
    }];
    let crowded = UnitOccupants {
        world: &world,
        occupants: &occupants,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    assert!(!crowded.can_land_at(at(3, 2), half(false)));
    assert!(crowded.can_land_at(at(3, 0), half(false)));
    // Solid events hold whole tiles.
    let events = [(0, 0)];
    let held = WithOccupants {
        world: &world,
        occupied: &events,
    };
    assert!(!held.can_land_at(at(1, 1), half(false)));
    assert!(held.can_land_at(at(2, 0), half(false)));
}
