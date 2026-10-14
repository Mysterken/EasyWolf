//! Tile passability: the [`CollisionWorld`] interface and its map-backed implementation.

use wolf_parsers::{WolfMap, WolfTileSet};

use crate::direction::Direction;

/// Map tile IDs at or above this value are autotiles. In the WOLF RPG tile
/// format, `id / AUTOTILE_ID_BASE` is 1 for the blank autotile chip (slot 0),
/// and `n + 1` for autotile `n` (selecting passability slot `n` and graphic file `n - 1`).
pub const AUTOTILE_ID_BASE: u32 = 100_000;
/// Base tile `n` uses passability slot `BASE_TILE_SLOT_OFFSET + n`, after the
/// 32 autotile slots (slot 0 for blank chip, slots 1..=31 for autotiles 1..=31).
pub const BASE_TILE_SLOT_OFFSET: usize = 32;

/// Map tile ID marking an empty cell on any layer (-1 stored as `u32`).
pub const NO_TILE: u32 = u32::MAX;
/// Autotile 1 with every quarter at row 0, skipped by the runtime on any layer.
pub const BLANK_AUTOTILE_ID: u32 = AUTOTILE_ID_BASE;
/// Autotile 1 with every quarter at the solid center (row 4): the editor's
/// default chip, which fills unpainted cells of the upper layers.
pub const DEFAULT_AUTOTILE_ID: u32 = AUTOTILE_ID_BASE + 4444;
/// The autotile number that is transparent above the ground layer.
///
/// The editor fills the upper layers with [`DEFAULT_AUTOTILE_ID`] and, like
/// any autotile, recomputes its quarter pattern around every painted cell. In
/// the sample game those recomputed cells ring every object on layers 1 and 2;
/// drawn, they paint autotile 1's image over roofs and walls below.
pub const TRANSPARENT_AUTOTILE: u32 = 1;

/// True if `raw` on `layer` (0 = ground) is an unpainted cell, which is
/// neither drawn nor consulted for passability.
///
/// Empty are -1 and [`BLANK_AUTOTILE_ID`] on every layer, and base tile 0 and
/// every pattern of [`TRANSPARENT_AUTOTILE`] above the ground layer. On the
/// ground layer those are real tiles.
pub fn is_empty_tile(raw: u32, layer: usize) -> bool {
    match raw {
        NO_TILE | BLANK_AUTOTILE_ID => true,
        _ if layer == 0 => false,
        0 => true,
        _ => raw / AUTOTILE_ID_BASE == TRANSPARENT_AUTOTILE,
    }
}

/// Answers whether a character may take one step on a tile grid.
pub trait CollisionWorld {
    /// Returns true if a character can exit `(from_x, from_y)` in `direction`
    /// and enter the neighbouring tile (diagonally adjacent for a diagonal).
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool;

    /// Returns true if a character can land on `(x, y)` without walking
    /// there: the end of a jump (route command 21).
    fn can_land(&self, x: i32, y: i32) -> bool;
}

/// Collision world backed by a [`WolfMap`] and its [`WolfTileSet`].
///
/// A step must leave the source tile through its `direction` edge and enter
/// the destination through its opposite edge. At each cell the topmost layer
/// holding a non-empty tile that is neither a star nor "match layer below"
/// decides; a cell with no such tile is open.
/// Steps off the map, tiles whose slot the tileset does not define, and
/// autotiles without an image file are blocked.
///
/// A diagonal step is open only when both of its L-shaped detours are: the
/// horizontal step then the vertical one, and the vertical step then the
/// horizontal one, each checked as cardinal steps. A blocked side tile is
/// solid all the way to its corner, so a diagonal past it is refused (the
/// player then slides, [`crate::player::Player`]). Observed in Game.exe, not
/// confirmed.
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
            (raw / AUTOTILE_ID_BASE).saturating_sub(1) as usize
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

    /// Passability slot of the tile at `cell` on `layer`, or `None` if empty
    /// ([`is_empty_tile`]). A map with an omitted grid has only empty cells.
    fn slot_at(&self, cell: usize, layer: usize) -> Option<usize> {
        let stride = (self.map.width as usize).checked_mul(self.map.height as usize)?;
        let index = layer.checked_mul(stride)?.checked_add(cell)?;
        let raw = *self.map.tiles.get(index)?;
        (!is_empty_tile(raw, layer)).then(|| Self::tile_slot(raw))
    }

    /// Whether the tile stack at `(x, y)` can be crossed through its `edge` side.
    fn edge_open(&self, x: i32, y: i32, edge: Direction) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        (0..self.map.layer_count as usize)
            .rev()
            .filter_map(|layer| self.slot_at(cell, layer))
            .find(|&slot| {
                !self.tileset.is_star_above(slot) && !self.tileset.matches_layer_below(slot)
            })
            .is_none_or(|slot| self.slot_open(slot, edge))
    }

    /// Whether `slot` can be crossed through its `edge` side. An autotile
    /// slot with no image file assigned in the tileset is a wall.
    fn slot_open(&self, slot: usize, edge: Direction) -> bool {
        if slot > 0 && slot < BASE_TILE_SLOT_OFFSET {
            // Autotile slots 1..=31 correspond to auto_tile_files 0..=30.
            let has_image = self
                .tileset
                .auto_tile_files
                .get(slot - 1)
                .is_some_and(|file| !file.as_str().is_empty());
            if !has_image {
                return false;
            }
        }
        match edge {
            Direction::Down => self.tileset.is_passable_down(slot),
            Direction::Left => self.tileset.is_passable_left(slot),
            Direction::Right => self.tileset.is_passable_right(slot),
            Direction::Up => self.tileset.is_passable_up(slot),
            // Tiles only have cardinal edges; diagonal steps cross two of
            // them ([`Self::is_passable`]) and never ask for a corner.
            Direction::DownLeft | Direction::DownRight | Direction::UpLeft | Direction::UpRight => {
                false
            }
        }
    }

    /// Whether `(x, y)` is on the map and open on all four edges: the tiles
    /// Auto Move paths may use ("all tiles fully passable (1x1)").
    pub fn is_fully_passable(&self, x: i32, y: i32) -> bool {
        Direction::CARDINAL
            .iter()
            .all(|&edge| self.edge_open(x, y, edge))
    }

    /// Whether a tile of any layer at `(x, y)` has the counter attribute
    /// (`0x80`): Game.exe's with "1 Tile" movement, which reads
    /// every layer from the top, empty tiles included, through.
    /// That lookup wraps the position around the map's edges, so a
    /// position off the map reads the tile on the other side.
    pub fn has_counter(&self, x: i32, y: i32) -> bool {
        let (width, height) = (
            i32::try_from(self.map.width).unwrap_or(0),
            i32::try_from(self.map.height).unwrap_or(0),
        );
        if width == 0 || height == 0 {
            return false;
        }
        let Some(cell) = self.cell_index(x.rem_euclid(width), y.rem_euclid(height)) else {
            return false;
        };
        let stride = self.map.width as usize * self.map.height as usize;
        (0..self.map.layer_count as usize).rev().any(|layer| {
            layer
                .checked_mul(stride)
                .and_then(|base| base.checked_add(cell))
                .and_then(|index| self.map.tiles.get(index))
                .is_some_and(|&raw| self.tileset.is_counter(Self::tile_slot(raw)))
        })
    }

    /// Whether `(x, y)` is on the map and its tile stack takes a landing
    /// character: Game.exe's tile check with direction 0. From the top layer down, a tile blocked on all four
    /// edges refuses, even when it matches the layer below; the first tile
    /// that does not match the layer below accepts. Star tiles are skipped,
    /// as for steps (provisional for landings).
    fn landing_open(&self, x: i32, y: i32) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        for slot in (0..self.map.layer_count as usize)
            .rev()
            .filter_map(|layer| self.slot_at(cell, layer))
            .filter(|&slot| !self.tileset.is_star_above(slot))
        {
            if !Direction::CARDINAL
                .iter()
                .any(|&edge| self.slot_open(slot, edge))
            {
                return false;
            }
            if !self.tileset.matches_layer_below(slot) {
                return true;
            }
        }
        true
    }

    /// A cardinal step: out through `direction`'s edge, in through the
    /// opposite edge of the neighbour.
    fn cardinal_step_open(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        let (dx, dy) = direction.to_delta();
        let (Some(to_x), Some(to_y)) = (from_x.checked_add(dx), from_y.checked_add(dy)) else {
            return false;
        };
        self.edge_open(from_x, from_y, direction)
            && self.edge_open(to_x, to_y, direction.opposite())
    }

    /// Two cardinal steps, `first` then `second`.
    fn detour_open(&self, from_x: i32, from_y: i32, first: Direction, second: Direction) -> bool {
        let (dx, dy) = first.to_delta();
        // The first step succeeding implies the corner tile is on the map.
        self.cardinal_step_open(from_x, from_y, first)
            && self.cardinal_step_open(from_x.saturating_add(dx), from_y.saturating_add(dy), second)
    }
}

impl CollisionWorld for MapCollision<'_> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        match direction.components() {
            None => self.cardinal_step_open(from_x, from_y, direction),
            Some((horizontal, vertical)) => {
                self.detour_open(from_x, from_y, horizontal, vertical)
                    && self.detour_open(from_x, from_y, vertical, horizontal)
            }
        }
    }

    fn can_land(&self, x: i32, y: i32) -> bool {
        self.landing_open(x, y)
    }
}

/// `world` with tiles occupied by solid events: no step enters one, and no
/// diagonal passes its corner, as for a blocked tile.
#[derive(Debug, Clone, Copy)]
pub struct WithOccupants<'a, C> {
    pub world: &'a C,
    pub occupied: &'a [(i32, i32)],
}

impl<C: CollisionWorld> WithOccupants<'_, C> {
    fn is_free(&self, x: i32, y: i32) -> bool {
        !self.occupied.contains(&(x, y))
    }
}

impl<C: CollisionWorld> CollisionWorld for WithOccupants<'_, C> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        if !self.world.is_passable(from_x, from_y, direction) {
            return false;
        }
        // The inner world accepted the step, so its tiles are on the grid.
        let (dx, dy) = direction.to_delta();
        let (to_x, to_y) = (from_x.saturating_add(dx), from_y.saturating_add(dy));
        self.is_free(to_x, to_y)
            && (direction.components().is_none()
                || (self.is_free(to_x, from_y) && self.is_free(from_x, to_y)))
    }

    fn can_land(&self, x: i32, y: i32) -> bool {
        self.world.can_land(x, y) && self.is_free(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{map, tileset};
    use wolf_parsers::WolfString;
    use wolf_parsers::tileset::passability::{
        self, ALL_BLOCKED, DOWN_BLOCKED, LEFT_BLOCKED, MATCH_LAYER_BELOW, STAR_ABOVE, UP_BLOCKED,
    };

    const FLOOR: u32 = 1;
    const WALL: u32 = 2;
    /// Blocks crossing its bottom edge only.
    const LEDGE: u32 = 3;
    /// Star tile that would be a wall if it counted.
    const STAR: u32 = 4;
    /// "Match layer below" decoration, such as a window on a wall.
    const WINDOW: u32 = 5;
    /// Undefined in the test tileset.
    const UNDEFINED: u32 = 99;

    fn test_tileset() -> WolfTileSet {
        tileset(&[
            (WALL, ALL_BLOCKED),
            (LEDGE, DOWN_BLOCKED),
            (STAR, STAR_ABOVE | ALL_BLOCKED),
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
        // The blank chip is empty everywhere, ground included.
        let m = map(
            2,
            1,
            &[&[FLOOR, BLANK_AUTOTILE_ID], &[0, BLANK_AUTOTILE_ID]],
        );
        assert!(passable(&m));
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
    fn autotiles_without_an_image_block_every_edge() {
        // Autotiles 1..=15 have images; 16 (slot 16, raw 17 * BASE) is unassigned
        // (empty name at file 15) and 17 (slot 17, raw 18 * BASE) lies past the
        // end of the file list. All slots are passable floor.
        let mut t = test_tileset();
        assign_autotile_files(&mut t, 16);
        t.auto_tile_files[15] = WolfString::default();
        for autotile in [17, 18] {
            let raw = autotile * AUTOTILE_ID_BASE + 4444;
            // The autotile sits in the middle of a 3 x 3 floor.
            let mut ground = [FLOOR; 9];
            ground[4] = raw;
            let m = map(3, 3, &[&ground]);
            let world = MapCollision::new(&m, &t);
            for (from, direction) in [
                ((1, 0), Direction::Down),
                ((1, 2), Direction::Up),
                ((0, 1), Direction::Right),
                ((2, 1), Direction::Left),
            ] {
                assert!(
                    !world.is_passable(from.0, from.1, direction),
                    "enter autotile {autotile} going {direction:?}"
                );
            }
            for direction in [
                Direction::Down,
                Direction::Up,
                Direction::Left,
                Direction::Right,
            ] {
                assert!(
                    !world.is_passable(1, 1, direction),
                    "leave autotile {autotile} going {direction:?}"
                );
            }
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
        // Stars are skipped; a "match layer below" tile defers to the wall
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
}
