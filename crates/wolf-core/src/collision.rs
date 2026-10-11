//! Tile passability: the [`CollisionWorld`] interface and its map-backed implementation.

use wolf_parsers::{WolfMap, WolfTileSet};

use crate::direction::Direction;

/// Map tile IDs at or above this value are autotiles; `id / AUTOTILE_ID_BASE`
/// is the autotile number and selects passability slot 1..=31.
pub const AUTOTILE_ID_BASE: u32 = 100_000;
/// Base tile `n` uses passability slot `BASE_TILE_SLOT_OFFSET + n`, after the
/// 32 autotile slots.
pub const BASE_TILE_SLOT_OFFSET: usize = 32;

/// Map tile IDs that mark an empty cell: 0, and -1 stored as `u32`.
const EMPTY_TILE_IDS: [u32; 2] = [0, u32::MAX];

/// Answers whether a character may take one step on a tile grid.
pub trait CollisionWorld {
    /// Returns true if a character can exit `(from_x, from_y)` in `direction`
    /// and enter the neighbouring tile.
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool;
}

/// Collision world backed by a [`WolfMap`] and its [`WolfTileSet`].
///
/// A step must leave the source tile through its `direction` edge and enter
/// the destination through its opposite edge. At each cell the topmost layer
/// holding a non-empty, non-star tile decides; a cell with no such tile is open.
/// Steps off the map, and tiles whose slot the tileset does not define, are blocked.
#[derive(Debug, Clone, Copy)]
pub struct MapCollision<'a> {
    pub map: &'a WolfMap,
    pub tileset: &'a WolfTileSet,
}

impl<'a> MapCollision<'a> {
    pub fn new(map: &'a WolfMap, tileset: &'a WolfTileSet) -> Self {
        Self { map, tileset }
    }

    /// Converts a packed map tile ID to a tileset passability slot index.
    pub fn tile_slot(raw: u32) -> usize {
        if raw >= AUTOTILE_ID_BASE {
            (raw / AUTOTILE_ID_BASE) as usize
        } else {
            BASE_TILE_SLOT_OFFSET + raw as usize
        }
    }

    /// Index of `(x, y)` within one layer, or `None` outside the map.
    fn cell_index(&self, x: i32, y: i32) -> Option<usize> {
        let x = usize::try_from(x).ok()?;
        let y = usize::try_from(y).ok()?;
        let width = self.map.width as usize;
        let height = self.map.height as usize;
        (x < width && y < height).then(|| y * width + x)
    }

    /// Passability slot of the tile at `cell` on `layer`, or `None` if empty.
    /// A map with an omitted grid has only empty cells.
    fn slot_at(&self, cell: usize, layer: usize) -> Option<usize> {
        let stride = (self.map.width as usize).checked_mul(self.map.height as usize)?;
        let index = layer.checked_mul(stride)?.checked_add(cell)?;
        let raw = *self.map.tiles.get(index)?;
        (!EMPTY_TILE_IDS.contains(&raw)).then(|| Self::tile_slot(raw))
    }

    /// Whether the tile stack at `(x, y)` can be crossed through its `edge` side.
    fn edge_open(&self, x: i32, y: i32, edge: Direction) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        (0..self.map.layer_count as usize)
            .rev()
            .filter_map(|layer| self.slot_at(cell, layer))
            .find(|&slot| !self.tileset.is_star_above(slot))
            .is_none_or(|slot| self.slot_open(slot, edge))
    }

    fn slot_open(&self, slot: usize, edge: Direction) -> bool {
        match edge {
            Direction::Down => self.tileset.is_passable_down(slot),
            Direction::Left => self.tileset.is_passable_left(slot),
            Direction::Right => self.tileset.is_passable_right(slot),
            Direction::Up => self.tileset.is_passable_up(slot),
        }
    }
}

impl CollisionWorld for MapCollision<'_> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        let (dx, dy) = direction.to_delta();
        let (Some(to_x), Some(to_y)) = (from_x.checked_add(dx), from_y.checked_add(dy)) else {
            return false;
        };
        self.edge_open(from_x, from_y, direction)
            && self.edge_open(to_x, to_y, direction.opposite())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{map, tileset};
    use wolf_parsers::tileset::passability::{
        ALL_BLOCKED, DOWN_BLOCKED, LEFT_BLOCKED, STAR_ABOVE, UP_BLOCKED,
    };

    const FLOOR: u32 = 1;
    const WALL: u32 = 2;
    /// Blocks crossing its bottom edge only.
    const LEDGE: u32 = 3;
    /// Star tile that would be a wall if it counted.
    const STAR: u32 = 4;
    /// Undefined in the test tileset.
    const UNDEFINED: u32 = 99;
    const NO_TILE: u32 = u32::MAX;

    fn test_tileset() -> WolfTileSet {
        tileset(&[
            (WALL, ALL_BLOCKED),
            (LEDGE, DOWN_BLOCKED),
            (STAR, STAR_ABOVE | ALL_BLOCKED),
        ])
    }

    fn passable(map: &WolfMap, from: (i32, i32), direction: Direction) -> bool {
        let tileset = test_tileset();
        MapCollision::new(map, &tileset).is_passable(from.0, from.1, direction)
    }

    #[test]
    fn maps_tile_ids_to_slots() {
        assert_eq!(MapCollision::tile_slot(1), 33);
        assert_eq!(MapCollision::tile_slot(99_999), 32 + 99_999);
        assert_eq!(MapCollision::tile_slot(100_000), 1);
        assert_eq!(MapCollision::tile_slot(3_100_046), 31);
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
        // 0 and -1 on the upper layers defer to layer 1.
        let m = map(2, 1, &[&[FLOOR, WALL], &[0, NO_TILE], &[NO_TILE, 0]]);
        assert!(!passable(&m, (0, 0), Direction::Right));
        let m = map(2, 1, &[&[FLOOR, FLOOR], &[0, NO_TILE], &[NO_TILE, 0]]);
        assert!(passable(&m, (0, 0), Direction::Right));
        // A cell empty on every layer is open.
        let m = map(2, 1, &[&[0, NO_TILE]]);
        assert!(passable(&m, (0, 0), Direction::Right));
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
}
