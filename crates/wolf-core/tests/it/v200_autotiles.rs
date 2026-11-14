//! The autotile rule of command 242 on the cells of a v2.0x map (three fixed layers, Shift-JIS):
//! recomputing a cell from its neighbours gives the pattern the editor stores for it. The maps
//! are built in memory; the expected patterns are written out by hand from the rule (a quarter
//! is 0 outer corner, 1 vertical edge, 2 horizontal edge, 3 inner corner, 4 interior).

use wolf_core::collision::{AUTOTILE_ID_BASE, NO_TILE};
use wolf_core::map_edit::TileGrid;
use wolf_core::test_support::map;
use wolf_parsers::WolfMap;

const WIDTH: usize = 6;
const HEIGHT: usize = 5;
const CELLS: usize = WIDTH * HEIGHT;

/// An autotile cell of `group` with the stale pattern `4444`, as a freshly painted layer holds.
const fn stale(group: u32) -> u32 {
    group * AUTOTILE_ID_BASE + 4444
}

/// A three-layer v2.0x map of `WIDTH` by `HEIGHT` cells.
fn v200_map(layers: [Vec<u32>; 3]) -> WolfMap {
    let mut map = map(
        u32::try_from(WIDTH).unwrap(),
        u32::try_from(HEIGHT).unwrap(),
        &[&layers[0], &layers[1], &layers[2]],
    );
    // Before version 0x67 a map has no layer count in its file: it always holds three.
    map.version = 0x65;
    map.is_utf8 = false;
    map
}

/// Reconnects every autotile cell of `map` (group 2 and above) and returns the resulting tiles.
fn reconnected(map: &WolfMap) -> Vec<u32> {
    let mut tiles = map.tiles.clone();
    let mut grid = TileGrid {
        tiles: &mut tiles,
        width: map.width as i32,
        height: map.height as i32,
    };
    for layer in 0..map.layer_count as usize {
        for y in 0..map.height as i32 {
            for x in 0..map.width as i32 {
                grid.reconnect(layer, x, y);
            }
        }
    }
    tiles
}

fn layer(tiles: &[u32], index: usize) -> &[u32] {
    &tiles[index * CELLS..(index + 1) * CELLS]
}

/// A 4 by 3 plateau of group 2 in the middle of layer 0, base tiles around it.
fn plateau() -> Vec<u32> {
    let mut cells = vec![0; CELLS];
    for y in 1..=3 {
        for x in 1..=4 {
            cells[y * WIDTH + x] = stale(2);
        }
    }
    cells
}

#[test]
fn a_plateau_of_one_autotile_gets_its_edges_and_corners() {
    let map = v200_map([plateau(), vec![NO_TILE; CELLS], vec![NO_TILE; CELLS]]);
    let tiles = reconnected(&map);
    let g = 2 * AUTOTILE_ID_BASE;
    #[rustfmt::skip]
    let expected = [
        0,     0,        0,        0,        0,        0,
        0, g + 214, g + 2244, g + 2244, g + 2041, 0,
        0, g + 1414, g + 4444, g + 4444, g + 4141, 0,
        0, g + 1402, g + 4422, g + 4422, g + 4120, 0,
        0,     0,        0,        0,        0,        0,
    ];
    assert_eq!(layer(&tiles, 0), expected);
}

#[test]
fn an_l_shaped_region_gets_an_inner_corner_and_open_ends() {
    // Cells (1,1), (2,1) and (1,2) of group 3 on layer 1, the empty cells around them join nothing.
    let mut cells = vec![NO_TILE; CELLS];
    for (x, y) in [(1, 1), (2, 1), (1, 2)] {
        cells[y * WIDTH + x] = stale(3);
    }
    let map = v200_map([vec![NO_TILE; CELLS], cells, vec![NO_TILE; CELLS]]);
    let tiles = reconnected(&map);
    let g = 3 * AUTOTILE_ID_BASE;
    let at = |x: usize, y: usize| layer(&tiles, 1)[y * WIDTH + x];
    // The corner of the L: its bottom-right quarter sees both neighbours but not the cell between.
    assert_eq!(at(1, 1), g + 213);
    assert_eq!(at(2, 1), g + 2020);
    assert_eq!(at(1, 2), g + 1100);
    assert_eq!(at(0, 0), NO_TILE, "an empty cell stays empty");
}

#[test]
fn autotiles_of_another_group_do_not_join() {
    let mut cells = vec![NO_TILE; CELLS];
    cells[WIDTH + 1] = stale(2);
    cells[WIDTH + 2] = stale(3);
    let map = v200_map([vec![NO_TILE; CELLS], vec![NO_TILE; CELLS], cells]);
    let tiles = reconnected(&map);
    let at = |x: usize, y: usize| layer(&tiles, 2)[y * WIDTH + x];
    assert_eq!(at(1, 1), 2 * AUTOTILE_ID_BASE);
    assert_eq!(at(2, 1), 3 * AUTOTILE_ID_BASE);
}

#[test]
fn the_layers_are_connected_apart() {
    // The same plateau on the middle layer does not change what the layer below holds.
    let map = v200_map([plateau(), plateau(), vec![NO_TILE; CELLS]]);
    let tiles = reconnected(&map);
    assert_eq!(layer(&tiles, 0), layer(&tiles, 1));
    assert_ne!(layer(&tiles, 0), layer(&map.tiles, 0));
}

#[test]
fn a_stored_pattern_that_follows_the_rule_is_a_fixed_point() {
    // What the editor stores is what the rule gives, so recomputing it again changes nothing.
    let map = v200_map([plateau(), vec![NO_TILE; CELLS], vec![NO_TILE; CELLS]]);
    let once = reconnected(&map);
    let settled = WolfMap {
        tiles: once.clone(),
        ..map
    };
    assert_eq!(reconnected(&settled), once);
}

#[test]
fn a_neighbour_off_the_map_joins_the_edge_cell() {
    // A group-2 cell in the top-left corner of the map: the missing neighbours join, so it
    // shows only what its in-map neighbours say.
    let mut cells = vec![0; CELLS];
    cells[0] = stale(2);
    cells[1] = stale(2);
    let map = v200_map([cells, vec![NO_TILE; CELLS], vec![NO_TILE; CELLS]]);
    let tiles = reconnected(&map);
    let g = 2 * AUTOTILE_ID_BASE;
    // The map's edge joins above and beside the pair; below them are base tiles, and the pair's
    // right end faces a base tile.
    assert_eq!(layer(&tiles, 0)[0], g + 4422);
    assert_eq!(layer(&tiles, 0)[1], g + 4120);
}
