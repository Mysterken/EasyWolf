//! An autotile whose tileset slot names no image and leaves its passability flags open is
//! walkable: the native game lets the hero cross a stepped pattern of such autotiles on layer 1,
//! and the engine must not wall every autotile that has no image. An autotile of a slot whose
//! flags block still blocks.

use wolf_core::collision::{AUTOTILE_ID_BASE, MapCollision, NO_TILE};
use wolf_host::AssetLoader;
use wolf_parsers::tileset::passability::ALL_BLOCKED;
use wolf_parsers::{WolfMap, WolfString, WolfTileSet};

/// The map tile IDs of autotile `n`, painted with its middle pattern, are
/// `(n + 1) * AUTOTILE_ID_BASE + 4444`; its passability slot is `n`.
const fn autotile(n: u32) -> u32 {
    (n + 1) * AUTOTILE_ID_BASE + 4444
}

/// The autotile with no image and open flags.
const UNASSIGNED: u32 = autotile(9);
/// The autotile with an image and blocking flags.
const WALL: u32 = autotile(2);
const WIDTH: u32 = 8;
const HEIGHT: u32 = 6;
const LAYERS: u32 = 3;

/// The tiles of the pattern the hero walks: a step down and to the right.
const WALKABLE: [(i32, i32); 6] = [(1, 1), (1, 2), (2, 2), (2, 3), (3, 3), (4, 3)];
/// The row of walls below it.
const WALL_ROW: i32 = 5;

/// A map whose layer 1 paints the pattern and the wall row, on a tileset where autotile 9 has no
/// image and open flags and autotile 2 has an image and blocking flags.
fn world() -> (WolfMap, WolfTileSet) {
    let mut tileset = AssetLoader::create_synthetic_tileset();
    tileset.auto_tile_files[9] = WolfString::default();
    tileset.passability_flags[9] = 0;
    tileset.auto_tile_files[2] = WolfString::new("Wall.png");
    tileset.passability_flags[2] = ALL_BLOCKED;

    let cells = (WIDTH * HEIGHT) as usize;
    let mut tiles = vec![NO_TILE; cells * LAYERS as usize];
    let layer_1 = |x: i32, y: i32| {
        cells
            + usize::try_from(y * i32::try_from(WIDTH).expect("a small map") + x)
                .expect("a cell of the map")
    };
    for (x, y) in WALKABLE {
        tiles[layer_1(x, y)] = UNASSIGNED;
    }
    for x in 0..i32::try_from(WIDTH).expect("a small map") {
        tiles[layer_1(x, WALL_ROW)] = WALL;
    }
    let map = WolfMap {
        width: WIDTH,
        height: HEIGHT,
        layer_count: LAYERS,
        tiles,
        ..AssetLoader::create_synthetic_map(WIDTH, HEIGHT)
    };
    (map, tileset)
}

#[test]
fn the_hero_walks_on_autotiles_without_an_image() {
    let (map, tileset) = world();
    let collision = MapCollision::new(&map, &tileset);
    for (x, y) in WALKABLE {
        assert!(collision.is_fully_passable(x, y), "tile ({x}, {y}) is open");
    }
}

#[test]
fn an_autotile_whose_flags_block_still_blocks() {
    let (map, tileset) = world();
    let collision = MapCollision::new(&map, &tileset);
    for x in 0..i32::try_from(WIDTH).expect("a small map") {
        assert!(
            !collision.is_fully_passable(x, WALL_ROW),
            "tile ({x}, {WALL_ROW}) is a wall"
        );
    }
}
