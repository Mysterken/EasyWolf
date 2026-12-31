//! Tile passability: the [`CollisionWorld`] interface and its map-backed implementation.

use std::sync::Arc;

use wolf_parsers::tileset::passability::{
    ALL_BLOCKED, COUNTER, DOWN_BLOCKED, LEFT_BLOCKED, MATCH_LAYER_BELOW, QUARTER_TILE,
    RIGHT_BLOCKED, UP_BLOCKED,
};
use wolf_parsers::tileset::{AUTOTILE_COUNT_V209, AUTOTILE_COUNT_V210, PAST_END_FLAGS};
use wolf_parsers::{WolfMap, WolfTileSet};

use crate::contact::{HalfPoint, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::map_info::MapGrid;
use crate::save::MapTileset;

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

/// True if `raw` on `layer` (0 = ground) is an unpainted cell, which is not
/// consulted for passability or map information. Drawing differs for one
/// value: see [`is_undrawn_tile`].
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

/// True if a cell holding `raw` on `layer` draws nothing.
///
/// This is [`is_empty_tile`] except for base tile 0, which is the tile set's
/// first chip and is drawn on every layer.
pub fn is_undrawn_tile(raw: u32, layer: usize) -> bool {
    raw != 0 && is_empty_tile(raw, layer)
}

/// A character taking a step in Game.exe's half-tile units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mover {
    /// Position units per step: 1 or 2.
    pub units: i32,
    /// "1x1 Hitbox".
    pub full_hitbox: bool,
}

/// Answers whether a character may take one step on a tile grid.
pub trait CollisionWorld {
    /// Returns true if a character can exit `(from_x, from_y)` in `direction`
    /// and enter the neighbouring tile (diagonally adjacent for a diagonal).
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool;

    /// Returns true if a character can land on `(x, y)` without walking
    /// there: the end of a jump (route command 21).
    fn can_land(&self, x: i32, y: i32) -> bool;

    /// Whether `mover` may land at `at` (half tiles) without walking there:
    /// the end of a jump. Worlds that do not model half tiles answer for the
    /// tile holding `at`.
    fn can_land_at(&self, at: HalfPoint, mover: Mover) -> bool {
        let _ = mover;
        let (x, y) = at.tile();
        self.can_land(x, y)
    }

    /// Whether `(x, y)` is a tile of the map: all a pass-through character
    /// is held by. Worlds without edges answer true.
    fn on_map(&self, x: i32, y: i32) -> bool {
        let _ = (x, y);
        true
    }

    /// Whether `mover` at `from` (half tiles) may step `mover.units` units
    /// toward `direction`: Game.exe. Worlds that do
    /// not model half tiles answer for the tile holding `from`.
    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        let _ = mover;
        let (x, y) = from.tile();
        self.is_passable(x, y, direction)
    }
}

/// Collision world backed by a [`WolfMap`] and its [`WolfTileSet`].
///
/// A step must leave the source tile through its `direction` edge and enter
/// the destination through its opposite edge. At each cell the topmost layer
/// holding a non-empty tile that is neither a star nor "match layer below"
/// decides; a cell with no such tile is open.
/// Steps off the map and tiles whose slot the tileset does not define are
/// blocked (for a 2.x game the layer below answers for such a slot,
/// [`crate::compat::CompatProfile::tiles_past_set_open`]). An autotile with no image file follows its flags like any other.
///
/// A diagonal step is open only when both of its L-shaped detours are: the
/// horizontal step then the vertical one, and the vertical step then the
/// horizontal one, each checked as cardinal steps. A blocked side tile is
/// solid all the way to its corner, so a diagonal past it is refused (the
/// player then slides, [`crate::player::Player`]). Observed in Game.exe, not
/// confirmed.
#[derive(Debug, Clone, Copy)]
pub struct MapCollision<'a> {
    /// The map whose tile grid is tested.
    pub map: &'a WolfMap,
    /// The tileset whose passability flags apply to the map's tiles.
    pub tileset: &'a WolfTileSet,
}

/// The tag number of the tile `raw` under a tileset's `tag_numbers` (indexed
/// by tile slot, [`MapCollision::tile_slot`]); 0 for a slot it does not define.
pub(crate) fn tile_tag(tag_numbers: &[u8], raw: u32) -> u8 {
    tag_numbers
        .get(MapCollision::tile_slot(raw))
        .copied()
        .unwrap_or(0)
}

/// The passability slots of a tile stack from the top layer down, or slot 0 alone when every layer
/// is empty: Game.exe takes slot 0 for the blank and default autotile ids (100000, 104444) and the
/// layer loop ends on layer 0 with that slot, so a cell with no tile takes slot 0's flags (the
/// border of a map filled with them is as solid as slot 0 says).
pub(crate) fn stack_slots_or_slot_zero(
    slots: impl Iterator<Item = usize>,
) -> impl Iterator<Item = usize> {
    let mut slots = slots.peekable();
    let empty = slots.peek().is_none();
    slots.chain(empty.then_some(0))
}

/// Whether a cell is open on all four edges, given the passability slots of
/// its non-empty tiles from the top layer down: each tile's own blocking
/// flags are checked first, and only an unblocked tile that matches the layer
/// below hands the decision to the next tile down. A cell with no tiles takes
/// slot 0's flags ([`stack_slots_or_slot_zero`]). A slot `flags` does not define blocks.
pub(crate) fn stack_fully_passable(
    slots: impl Iterator<Item = usize>,
    flags: PassabilityFlags<'_>,
    past_end_passes: bool,
) -> bool {
    for slot in slots {
        let Some(f) = flags.get_or_past_end(slot, past_end_passes) else {
            return false;
        };
        if f & ALL_BLOCKED != 0 {
            return false;
        }
        if f & MATCH_LAYER_BELOW == 0 {
            return true;
        }
    }
    true
}

/// A `u32` count or ID as an index (`usize` is at least 32 bits wide on every
/// supported target).
fn widen(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// Whether a tileset of `count` auto-tile files is one a save holds: the 31 of the later builds, or
/// the 15 of the v2 game's.
fn has_saved_autotile_count(count: usize) -> bool {
    count == AUTOTILE_COUNT_V210 || count == AUTOTILE_COUNT_V209
}

impl<'a> MapCollision<'a> {
    /// Creates the collision view of `map` under `tileset`.
    pub fn new(map: &'a WolfMap, tileset: &'a WolfTileSet) -> Self {
        Self { map, tileset }
    }

    /// Converts a packed map tile ID to a tileset passability slot index.
    pub fn tile_slot(raw: u32) -> usize {
        if raw >= AUTOTILE_ID_BASE {
            widen((raw / AUTOTILE_ID_BASE).saturating_sub(1))
        } else {
            BASE_TILE_SLOT_OFFSET.saturating_add(widen(raw))
        }
    }

    /// The map's layer count.
    fn layers(&self) -> usize {
        widen(self.map.layer_count)
    }

    /// The tiles of one layer; `None` for a map too large to count.
    fn stride(&self) -> Option<usize> {
        widen(self.map.width).checked_mul(widen(self.map.height))
    }

    /// Index of `(x, y)` within one layer, or `None` outside the map.
    fn cell_index(&self, x: i32, y: i32) -> Option<usize> {
        let x = usize::try_from(x).ok()?;
        let y = usize::try_from(y).ok()?;
        let width = widen(self.map.width);
        let height = widen(self.map.height);
        if x < width && y < height {
            y.checked_mul(width)?.checked_add(x)
        } else {
            None
        }
    }

    /// Passability slot of the tile at `cell` on `layer`, or `None` if empty
    /// ([`is_empty_tile`]). A map with an omitted grid has only empty cells.
    fn slot_at(&self, cell: usize, layer: usize) -> Option<usize> {
        let index = layer.checked_mul(self.stride()?)?.checked_add(cell)?;
        let raw = *self.map.tiles.get(index)?;
        (!is_empty_tile(raw, layer)).then(|| Self::tile_slot(raw))
    }

    /// Whether the tile stack at `(x, y)` can be crossed through its `edge` side.
    fn edge_open(&self, x: i32, y: i32, edge: Direction) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        for slot in stack_slots_or_slot_zero(
            (0..self.layers())
                .rev()
                .filter_map(|layer| self.slot_at(cell, layer)),
        ) {
            if !self.slot_open(slot, edge) {
                return false;
            }
            if !self.tileset.matches_layer_below(slot) {
                return true;
            }
        }
        true
    }

    /// Whether `slot` can be crossed through its `edge` side: the slot's
    /// passability flags alone decide, whether or not an autotile has an
    /// image (an unassigned one draws nothing and still walks by its flags,
    /// as in Game.exe).
    fn slot_open(&self, slot: usize, edge: Direction) -> bool {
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

    /// The tag number under a character standing at half-tile position
    /// `(x, y)`: of the two tiles a half-tile apart
    /// on the row below its position, the higher layer with a tag gives the
    /// larger of the two tags; 0 when no layer has one.
    pub fn tile_tag(&self, x: i32, y: i32) -> u8 {
        let row = y.wrapping_add(1).div_euclid(2);
        let columns = [x.div_euclid(2), x.wrapping_add(1).div_euclid(2)];
        (0..self.layers())
            .rev()
            .map(|layer| {
                columns
                    .iter()
                    .filter_map(|&column| self.tag_at(layer, column, row))
                    .max()
                    .unwrap_or(0)
            })
            .find(|&tag| tag > 0)
            .unwrap_or(0)
    }

    /// The tiles as command 124's map coordinate form reads them:
    /// raw IDs, each cell's tag (the highest layer with one), each layer's
    /// tags and whether
    /// it is open on all four edges ([`Self::is_fully_passable`]).
    pub fn grid(&self) -> MapGrid {
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let (width, height) = (size(self.map.width), size(self.map.height));
        let layers = self.layers();
        let cells = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let tags = cells
            .clone()
            .map(|(x, y)| {
                (0..layers)
                    .rev()
                    .filter_map(|layer| self.tag_at(layer, x, y))
                    .find(|&tag| tag > 0)
                    .unwrap_or(0)
            })
            .collect();
        let layer_tags = (0..layers)
            .flat_map(|layer| {
                cells
                    .clone()
                    .map(move |(x, y)| self.tag_at(layer, x, y).unwrap_or(0))
            })
            .collect();
        let passable = cells.map(|(x, y)| self.is_fully_passable(x, y)).collect();
        MapGrid {
            size: (width, height),
            layers,
            tiles: self.map.tiles.clone(),
            tags,
            layer_tags,
            passable,
            tag_numbers: Arc::from(self.tileset.tag_numbers.as_slice()),
            tileset: self.map_tileset(),
            past_end_passes: self.tileset.past_end_passes,
        }
    }

    /// Whether `grid` was built from this tileset: its base chip file and
    /// passability flags are the tileset's (cheap enough to ask every tick; a
    /// command 240 that changed a flag makes it false).
    pub fn is_tileset_of(&self, grid: &MapGrid) -> bool {
        match &grid.tileset {
            Some(held) => {
                held.chip == self.tileset.base_tileset_file.as_str()
                    && held.passability.len() == self.tileset.passability_flags.len()
                    && held
                        .passability
                        .iter()
                        .zip(&self.tileset.passability_flags)
                        .all(|(&held, &flags)| held.cast_unsigned() == flags)
            }
            None => !has_saved_autotile_count(self.tileset.auto_tile_files.len()),
        }
    }

    /// The tileset's chip files and passability flags as a save holds them: the base chip
    /// file, its auto-tile files (31, or the 15 of the v2 game's build) and the passability flags
    /// per tile slot. `None` for a tileset of any other count.
    fn map_tileset(&self) -> Option<MapTileset> {
        let tileset = self.tileset;
        has_saved_autotile_count(tileset.auto_tile_files.len()).then(|| MapTileset {
            chip: tileset.base_tileset_file.as_str().to_owned(),
            autotile_chips: tileset
                .auto_tile_files
                .iter()
                .map(|file| file.as_str().to_owned())
                .collect(),
            passability: tileset
                .passability_flags
                .iter()
                .map(|&flags| flags.cast_signed())
                .collect(),
        })
    }

    /// The tag number of the tile at `(x, y)` on `layer`.
    fn tag_at(&self, layer: usize, x: i32, y: i32) -> Option<u8> {
        let cell = self.cell_index(x, y)?;
        let raw = *self
            .map
            .tiles
            .get(layer.checked_mul(self.stride()?)?.checked_add(cell)?)?;
        Some(tile_tag(&self.tileset.tag_numbers, raw))
    }

    /// Whether `(x, y)` is on the map and open on all four edges: the tiles
    /// Auto Move paths may use ("all tiles fully passable (1x1)").
    pub fn is_fully_passable(&self, x: i32, y: i32) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        stack_fully_passable(
            stack_slots_or_slot_zero(
                (0..self.layers())
                    .rev()
                    .filter_map(|layer| self.slot_at(cell, layer)),
            ),
            PassabilityFlags::Unsigned(&self.tileset.passability_flags),
            self.tileset.past_end_passes,
        )
    }

    /// Whether a tile of any layer at `(x, y)` has the counter attribute
    /// (`0x80`): Game.exe with "1 Tile" movement, which reads
    /// every layer from the top, empty tiles included.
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
        let Some(stride) = self.stride() else {
            return false;
        };
        (0..self.layers()).rev().any(|layer| {
            layer
                .checked_mul(stride)
                .and_then(|base| base.checked_add(cell))
                .and_then(|index| self.map.tiles.get(index))
                .is_some_and(|&raw| self.tileset.is_counter(Self::tile_slot(raw)))
        })
    }

    /// Whether a drawn tile of any layer at `(x, y)` is a square (`0x40`,
    /// the editor's □): a character standing there is half submerged.
    /// Provisional: Game.exe's lookup is not confirmed; this reads every layer
    /// of the map tile itself (empty tiles are no square), and a position
    /// off the map has none.
    pub fn has_square(&self, x: i32, y: i32) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        (0..self.layers())
            .filter_map(|layer| self.slot_at(cell, layer))
            .any(|slot| self.tileset.is_square(slot))
    }

    /// Game.exe with "0.5 Tile" movement: whether a
    /// tile of any layer at one of the six half positions `(x + {−1, 0,
    /// 1}, y + {0, 1})` around `at` has the counter attribute. Each layer
    /// reads all six (wrapping, empty tiles included).
    pub fn has_counter_near(&self, at: HalfPoint) -> bool {
        let points = [(0, 0), (-1, 0), (1, 0), (0, 1), (-1, 1), (1, 1)]
            .map(|(dx, dy)| (at.x.wrapping_add(dx), at.y.wrapping_add(dy)));
        (0..self.layers()).rev().any(|layer| {
            points.iter().any(|&(x, y)| {
                self.unit_tile_flags(x, y, layer)
                    .is_some_and(|flags| flags & COUNTER != 0)
            })
        })
    }

    /// The tile stack as the half-tile tests read it.
    pub(crate) fn unit_tiles(&self) -> UnitTiles<'_> {
        UnitTiles {
            size: (
                i32::try_from(self.map.width).unwrap_or(0),
                i32::try_from(self.map.height).unwrap_or(0),
            ),
            layers: self.layers(),
            tiles: &self.map.tiles,
            flags: PassabilityFlags::Unsigned(&self.tileset.passability_flags),
            past_end_passes: self.tileset.past_end_passes,
        }
    }

    /// The flags of the tile under half position `(x, y)` on `layer`
    /// ([`UnitTiles::tile_flags`]).
    fn unit_tile_flags(&self, x: i32, y: i32, layer: usize) -> Option<u32> {
        self.unit_tiles().tile_flags(x, y, layer)
    }

    /// Game.exe: half position `(x, y)` is on the map, `y` one
    /// unit above it allowed for a 1x1 hitbox (no looping maps).
    fn unit_in_bounds(&self, x: i32, y: i32, full_hitbox: bool) -> bool {
        self.unit_tiles()
            .in_bounds(x, y, full_hitbox, (false, false))
    }

    /// Game.exe on this map ([`UnitTiles::tiles_open`], no
    /// looping axes).
    pub fn unit_tiles_open(&self, x: i32, y: i32, dir: i32, units: i32, full_hitbox: bool) -> bool {
        self.unit_tiles()
            .tiles_open(x, y, dir, units, full_hitbox, (false, false))
    }

    /// Game.exe's tile part of the step test: the destination is on
    /// the map (`x` in `0..2W − 1`, `y` in `−hitbox..2H − 1`), the tiles
    /// let the character leave ([`Self::unit_tiles_open`] with `dir`) and
    /// enter (at the destination with `10 − dir`). A 1x1 character moving
    /// one unit at a time then tests the same from one unit higher: its
    /// upper half too.
    ///
    /// Game.exe's movers never hand a diagonal to the tile test: they take
    /// it when four cardinal tests pass, `V` and `H` from `from` and each
    /// again from the position the other leads to
    ///. A
    /// diagonal step is open here under the same rule.
    fn unit_step_tiles_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        if let Some((horizontal, vertical)) = direction.components() {
            let beside_vertical = from.toward_units(vertical, mover.units);
            let beside_horizontal = from.toward_units(horizontal, mover.units);
            return self.unit_step_tiles_open(from, vertical, mover)
                && self.unit_step_tiles_open(beside_vertical, horizontal, mover)
                && self.unit_step_tiles_open(from, horizontal, mover)
                && self.unit_step_tiles_open(beside_horizontal, vertical, mover);
        }
        #[allow(
            clippy::as_conversions,
            reason = "Direction is #[repr(u8)] valued by its numpad key, so the cast reads the discriminant"
        )]
        let dir = i32::from(direction as u8);
        // The numpad key of the opposite side.
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "dir is a u8 widened to i32, so 10 - dir cannot overflow"
        )]
        let opposite = 10 - dir;
        let rows = if mover.units == 1 && mover.full_hitbox {
            2
        } else {
            1
        };
        (0..rows).all(|lift| {
            let at = HalfPoint {
                x: from.x,
                y: from.y.wrapping_sub(lift),
            };
            let to = at.toward_units(direction, mover.units);
            self.unit_in_bounds(to.x, to.y, mover.full_hitbox)
                && self.unit_tiles_open(at.x, at.y, dir, mover.units, mover.full_hitbox)
                && self.unit_tiles_open(to.x, to.y, opposite, mover.units, mover.full_hitbox)
        })
    }

    /// Whether half position `at` takes a character: Game.exe's floor test
    /// `(x, y, 0, …, units + 1, 0)` with
    /// half-tile movement.
    pub fn unit_takes_character(&self, at: HalfPoint, units: i32) -> bool {
        self.unit_tiles_open(at.x, at.y, 0, units.wrapping_add(1), false)
    }

    /// Whether `(x, y)` is on the map and its tile stack takes a landing character: Game.exe's tile
    /// check with direction 0. From the top layer down, a tile blocked on all four edges refuses,
    /// even when it matches the layer below; the first tile that does not match the layer below
    /// accepts.
    fn landing_open(&self, x: i32, y: i32) -> bool {
        let Some(cell) = self.cell_index(x, y) else {
            return false;
        };
        for slot in stack_slots_or_slot_zero(
            (0..self.layers())
                .rev()
                .filter_map(|layer| self.slot_at(cell, layer)),
        ) {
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

/// The tile stack under half-tile positions, as Game.exe and its
/// twin on the map object read it. It borrows the tiles and the
/// passability flags, so both a [`MapCollision`] and a [`MapGrid`] snapshot
/// can answer the half-tile tests.
#[derive(Debug, Clone, Copy)]
pub struct UnitTiles<'a> {
    /// Width and height in tiles.
    pub size: (i32, i32),
    /// Number of tile layers stacked per cell.
    pub layers: usize,
    /// Raw tile IDs, layer by layer, row by row.
    pub tiles: &'a [u32],
    /// Passability flags indexed by tile slot.
    pub flags: PassabilityFlags<'a>,
    /// A slot past the end of `flags` leaves the answer to the layer below
    /// ([`WolfTileSet::past_end_passes`]).
    pub past_end_passes: bool,
}

/// The passability flags per tile slot, as a tileset ([`WolfTileSet`]) or a
/// save's copy of it ([`MapTileset`]) holds them.
#[derive(Debug, Clone, Copy)]
pub enum PassabilityFlags<'a> {
    /// Flags as a tileset file stores them (`u32`).
    Unsigned(&'a [u32]),
    /// Flags as a save's copy of the tileset stores them (`i32`).
    Signed(&'a [i32]),
}

impl PassabilityFlags<'_> {
    /// The flags of `slot`; `None` for a slot the tileset does not define.
    fn get(&self, slot: usize) -> Option<u32> {
        match self {
            Self::Unsigned(flags) => flags.get(slot).copied(),
            Self::Signed(flags) => flags.get(slot).map(|&flags| flags.cast_unsigned()),
        }
    }

    /// [`Self::get`], with [`PAST_END_FLAGS`] past the end when `past_end_passes`.
    fn get_or_past_end(&self, slot: usize, past_end_passes: bool) -> Option<u32> {
        self.get(slot).or(past_end_passes.then_some(PAST_END_FLAGS))
    }
}

impl UnitTiles<'_> {
    /// Game.exe: the passability slot of the tile under half
    /// position `(x, y)` on `layer` (the position halved, wrapping around
    /// the map): `raw / 100000 − 1` for autotiles, `raw + 32` for base tiles,
    /// read as a signed number (an unset `-1` is slot 31). `None` off the
    /// layers.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "raw is an i64 widened from an i32: raw / base - 1 has raw >= base so the quotient is at least 1, and raw + 32 cannot overflow; the divisions are by the non-zero constants UNITS_PER_TILE and base"
    )]
    #[allow(
        clippy::as_conversions,
        reason = "BASE_TILE_SLOT_OFFSET is the constant 32, which an i64 holds"
    )]
    fn tile_slot(&self, x: i32, y: i32, layer: usize) -> Option<i64> {
        let (width, height) = self.size;
        if width <= 0 || height <= 0 {
            return None;
        }
        let half_width = width.checked_mul(UNITS_PER_TILE)?;
        let half_height = height.checked_mul(UNITS_PER_TILE)?;
        let column = usize::try_from(x.rem_euclid(half_width) / UNITS_PER_TILE).ok()?;
        let row = usize::try_from(y.rem_euclid(half_height) / UNITS_PER_TILE).ok()?;
        let (width, height) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        let cell = row.checked_mul(width)?.checked_add(column)?;
        let stride = width.checked_mul(height)?;
        let raw = *self
            .tiles
            .get(layer.checked_mul(stride)?.checked_add(cell)?)?;
        let raw = i64::from(raw.cast_signed());
        let base = i64::from(AUTOTILE_ID_BASE);
        Some(if raw >= base {
            raw / base - 1
        } else {
            raw + BASE_TILE_SLOT_OFFSET as i64
        })
    }

    /// The flags of `Self::tile_slot`; `None` for a slot the tileset does
    /// not define (Game.exe refuses those steps).
    pub fn tile_flags(&self, x: i32, y: i32, layer: usize) -> Option<u32> {
        let slot = usize::try_from(self.tile_slot(x, y, layer)?).ok()?;
        self.flags.get_or_past_end(slot, self.past_end_passes)
    }

    /// Game.exe: half position `(x, y)` is on the
    /// map, `y` one unit above it allowed for a 1x1 hitbox. An axis in
    /// `loops` has no edge; the tile lookup wraps it. (The trace gives the
    /// lower `y` bound without saying whether a looping `y` skips it; both
    /// bounds are skipped here.)
    pub fn in_bounds(&self, x: i32, y: i32, full_hitbox: bool, loops: (bool, bool)) -> bool {
        let (width, height) = self.size;
        let x_end = width.saturating_mul(UNITS_PER_TILE).saturating_sub(1);
        let y_end = height.saturating_mul(UNITS_PER_TILE).saturating_sub(1);
        let y_start = if full_hitbox { -1 } else { 0 };
        (loops.0 || (0..x_end).contains(&x)) && (loops.1 || (y_start..y_end).contains(&y))
    }

    /// Game.exe: the
    /// tiles under a character at half position `(x, y)` let it leave
    /// (or, called with the opposite direction at the destination, enter)
    /// toward numpad direction `dir`. It reads the character's feet: the
    /// half row `y + 1`, in both half columns `x` and `x + 1`. In each
    /// column, from the top layer down (empty slot 0 skipped), the first
    /// tile without "match layer below" decides:
    /// - a quarter tile (`0x20`) refuses with `units == 2` and any of its
    ///   four low bits, else when the quarter the half position falls in is
    ///   set (`1` lower right, `2` lower left, `4` upper right, `8` upper
    ///   left);
    /// - another tile refuses when fully blocked (`0xF`), and for a step
    ///   that crosses one of its edges when that edge is blocked: with
    ///   `units == 2` always; with `units == 1` only where the half
    ///   position lies on the tile's edge (left / right: by `x`'s parity
    ///   and the column; down: even `y`; up: odd `y`).
    ///
    /// Direction 0 (and 10) tests only full blocks. A diagonal direction (1, 3, 7, 9) is refused:
    /// the edge bits (`1 << (dir / 2 − 1)`) give it no edge to test, and its movers split a
    /// diagonal into cardinal tests instead ([`MapCollision::is_unit_step_open`]). `loops` are the
    /// axes that wrap ([`Self::in_bounds`]).
    pub fn tiles_open(
        &self,
        x: i32,
        y: i32,
        dir: i32,
        units: i32,
        full_hitbox: bool,
        loops: (bool, bool),
    ) -> bool {
        if matches!(dir, 1 | 3 | 7 | 9) || !self.in_bounds(x, y, full_hitbox, loops) {
            return false;
        }
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "dir / 2 is within +-2^30 so subtracting 1 cannot overflow"
        )]
        let shift = dir / 2 - 1;
        let dir_bit = if (0..4).contains(&shift) {
            1u32 << shift
        } else {
            0
        };
        let step = FootStep {
            x,
            y,
            dir,
            units,
            dir_bit,
        };
        let row = y.wrapping_add(1);
        (0..2).all(|column| self.column_open(&step, column, row))
    }

    /// Whether half column `column` (0 or 1) of the feet, half row `row`, lets `step`
    /// through: from the top layer down (empty slot 0 skipped), the first tile without
    /// "match layer below" decides ([`Self::tiles_open`]).
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the two `layer` decrements are guarded by `layer >= 1` and `layer == 0` before them"
    )]
    fn column_open(&self, step: &FootStep, column: i32, row: i32) -> bool {
        let cx = step.x.wrapping_add(column);
        let Some(mut layer) = self.layers.checked_sub(1) else {
            return true;
        };
        loop {
            let mut slot = self.tile_slot(cx, row, layer);
            while slot == Some(0) && layer >= 1 {
                layer -= 1;
                slot = self.tile_slot(cx, row, layer);
            }
            let Some(flags) = slot
                .and_then(|slot| usize::try_from(slot).ok())
                .and_then(|slot| self.flags.get_or_past_end(slot, self.past_end_passes))
            else {
                return false;
            };
            let refused = if flags & QUARTER_TILE != 0 {
                quarter_refuses(flags, step.units, cx, row)
            } else {
                edge_refuses(flags, step, column)
            };
            if refused {
                return false;
            }
            if flags & MATCH_LAYER_BELOW == 0 || layer == 0 {
                return true;
            }
            layer -= 1;
        }
    }
}

/// A step [`MapCollision::tiles_open`] tests: the character's half position, the numpad
/// direction, the length in half tiles, and the direction's edge bit (0 for none).
struct FootStep {
    x: i32,
    y: i32,
    dir: i32,
    units: i32,
    dir_bit: u32,
}

/// A quarter tile (`0x20`) refuses with `units == 2` and any of its four low bits, else
/// when the quarter the half position `(cx, row)` falls in is set.
fn quarter_refuses(flags: u32, units: i32, cx: i32, row: i32) -> bool {
    if units == 2 && flags & ALL_BLOCKED != 0 {
        return true;
    }
    let quarter = match (cx % 2 == 1, row % 2 == 1) {
        (false, true) => LEFT_BLOCKED,
        (false, false) => UP_BLOCKED,
        (true, false) => RIGHT_BLOCKED,
        (true, true) => DOWN_BLOCKED,
    };
    flags & quarter != 0
}

/// Another tile refuses when fully blocked (`0xF`), and for a step that crosses one of its
/// edges when that edge is blocked: with `units == 2` always; with `units == 1` only where
/// the half position lies on the tile's edge.
fn edge_refuses(flags: u32, step: &FootStep, column: i32) -> bool {
    let x_odd = step.x % 2 == 1;
    let edge = match (step.dir, column) {
        (6, 0) => flags & RIGHT_BLOCKED != 0 && x_odd,
        (4, 1) => flags & LEFT_BLOCKED != 0 && x_odd,
        _ => false,
    };
    if edge {
        return true;
    }
    let blocked = if flags & step.dir_bit == 0 || step.units != 1 {
        step.units == 2 && edge_blocked(flags, step.dir)
    } else {
        half_edge_blocked(flags, step, column)
    };
    blocked || flags & ALL_BLOCKED == ALL_BLOCKED
}

/// Whether the edge of the tile `flags` toward numpad direction `dir` is blocked.
fn edge_blocked(flags: u32, dir: i32) -> bool {
    match dir {
        2 => flags & DOWN_BLOCKED != 0,
        8 => flags & UP_BLOCKED != 0,
        4 => flags & LEFT_BLOCKED != 0,
        6 => flags & RIGHT_BLOCKED != 0,
        _ => false,
    }
}

/// A one-unit step's blocked edge, where the half position lies on the tile's edge
/// (left / right: by `x`'s parity and the column; down: even `y`; up: odd `y`).
fn half_edge_blocked(flags: u32, step: &FootStep, column: i32) -> bool {
    let x_even = step.x & 1 == 0;
    match step.dir {
        6 => column == 0 && flags & RIGHT_BLOCKED != 0 && x_even,
        4 => column == 0 && flags & LEFT_BLOCKED != 0 && x_even,
        2 => step.y & 1 == 0 && flags & DOWN_BLOCKED != 0,
        8 => step.y % 2 == 1 && flags & UP_BLOCKED != 0,
        _ => false,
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

    fn can_land_at(&self, at: HalfPoint, mover: Mover) -> bool {
        // Game.exe `can_move_or_land(target, 0)`: on the map and both tile
        // tests (leave with 0, enter with 10) open at the target itself.
        self.unit_in_bounds(at.x, at.y, mover.full_hitbox)
            && self.unit_tiles_open(at.x, at.y, 0, mover.units, mover.full_hitbox)
            && self.unit_tiles_open(at.x, at.y, 10, mover.units, mover.full_hitbox)
    }

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.cell_index(x, y).is_some()
    }

    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        self.unit_step_tiles_open(from, direction, mover)
    }
}

/// A character in another's way, in Game.exe's half-tile units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupant {
    /// Its position (where a step under way leads).
    pub at: HalfPoint,
    /// "1x1 Hitbox".
    pub full_hitbox: bool,
    /// Whether it shows a graphic (a sheet or a tile chip).
    pub has_graphic: bool,
    /// The hero rather than a map event.
    pub is_hero: bool,
}

/// `world` with the characters standing in a mover's way, as the step test
/// tests them after the tiles, for movement in half-tile units.
/// A character is in the way of a destination `T` when its `x` is within
/// one unit of `T.x` and its `y` equals `T.y`, or with its 1x1 hitbox
/// `T.y + 1` (it also holds the half row above its feet); a map event also
/// at `T.y − 1` when a 1x1 mover moves two units.
///
/// The hero is stopped only by events with a graphic; a map event by any
/// event, and by the hero only when it shows a graphic itself.
/// Pass-through characters and erased events are left out of
/// [`Self::occupants`] by the caller.
#[derive(Debug, Clone, Copy)]
pub struct UnitOccupants<'a, C> {
    /// The collision world the occupants stand in.
    pub world: &'a C,
    /// The characters that can block a step.
    pub occupants: &'a [Occupant],
    /// The mover is the hero.
    pub mover_is_hero: bool,
    /// The mover shows a graphic.
    pub mover_has_graphic: bool,
}

/// The half tiles a character at `at` is in the way from, on a map of `size` tiles that loops
/// on the axes `loops` says: `at` itself first. With `every_side` (editors before 3.739) a
/// position one half tile before or at the last half tile of an axis that does not loop is
/// also the one across the map.
pub(crate) fn edge_places(
    at: HalfPoint,
    size: (i32, i32),
    loops: (bool, bool),
    every_side: bool,
) -> impl Iterator<Item = HalfPoint> {
    let across = move |value: i32, tiles: i32, loops: bool| {
        let last = tiles.checked_mul(2)?.checked_sub(1)?;
        if !every_side || loops || last < 0 {
            None
        } else if value == -1 {
            Some(last)
        } else {
            (value == last).then_some(-1)
        }
    };
    let xs = [Some(at.x), across(at.x, size.0, loops.0)];
    let ys = [Some(at.y), across(at.y, size.1, loops.1)];
    ys.into_iter()
        .flatten()
        .flat_map(move |y| xs.into_iter().flatten().map(move |x| HalfPoint { x, y }))
}

impl Occupant {
    /// Whether the character lies over `to`, where `mover` would stand.
    fn covers(&self, to: HalfPoint, mover: Mover) -> bool {
        let rows = self.at.y == to.y
            || (self.full_hitbox
                && (self.at.y == to.y.wrapping_add(1)
                    || (!self.is_hero
                        && mover.units == 2
                        && mover.full_hitbox
                        && self.at.y == to.y.wrapping_sub(1))));
        rows && self.at.x.abs_diff(to.x) <= 1
    }

    /// The tiles a whole-tile step of `mover` cannot end on, for a mover
    /// standing `off` half tiles from its tiles. A character half a tile off
    /// a row or a column lies over two of them.
    pub(crate) fn covered_tiles(
        self,
        off: (i32, i32),
        mover: Mover,
    ) -> impl Iterator<Item = (i32, i32)> {
        let (x, y) = self.at.tile();
        let around = |n: i32| n.saturating_sub(1)..=n.saturating_add(1);
        around(x)
            .flat_map(move |x| around(y).map(move |y| (x, y)))
            .filter(move |&(x, y)| {
                let at = HalfPoint::of_tile(x, y);
                let to = HalfPoint {
                    x: at.x.saturating_add(off.0),
                    y: at.y.saturating_add(off.1),
                };
                self.covers(to, mover)
            })
    }
}

impl<C: CollisionWorld> UnitOccupants<'_, C> {
    fn in_the_way(&self, to: HalfPoint, mover: Mover) -> bool {
        self.occupants.iter().any(|other| {
            let blocks = if self.mover_is_hero {
                other.has_graphic
            } else {
                !other.is_hero || self.mover_has_graphic
            };
            other.covers(to, mover) && blocks
        })
    }
}

impl<C: CollisionWorld> CollisionWorld for UnitOccupants<'_, C> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        if !self.world.is_passable(from_x, from_y, direction) {
            return false;
        }
        // A whole-tile path test (auto-move) is two half-tile steps: the
        // half position between the tiles, then the tile itself.
        let from = HalfPoint::of_tile(from_x, from_y);
        let mid = from.toward_units(direction, 1);
        let end = from.toward_units(direction, 2);
        let mover = Mover {
            units: 1,
            full_hitbox: false,
        };
        if self.in_the_way(mid, mover) || self.in_the_way(end, mover) {
            return false;
        }
        // A diagonal does not cut the corner of a character either: the
        // tiles beside it, one on each axis, must be free too.
        direction.components().is_none_or(|(horizontal, vertical)| {
            !self.in_the_way(from.toward_units(horizontal, 2), mover)
                && !self.in_the_way(from.toward_units(vertical, 2), mover)
        })
    }

    fn can_land(&self, x: i32, y: i32) -> bool {
        let mover = Mover {
            units: 2,
            full_hitbox: false,
        };
        self.world.can_land(x, y) && !self.in_the_way(HalfPoint::of_tile(x, y), mover)
    }

    fn can_land_at(&self, at: HalfPoint, mover: Mover) -> bool {
        self.world.can_land_at(at, mover) && !self.in_the_way(at, mover)
    }

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }

    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        if !self.world.is_unit_step_open(from, direction, mover) {
            return false;
        }
        // A diagonal is the four cardinal tests of its detours, characters
        // included (`CanMove`): no cutting a character's corner.
        if let Some((horizontal, vertical)) = direction.components() {
            let beside_vertical = from.toward_units(vertical, mover.units);
            let beside_horizontal = from.toward_units(horizontal, mover.units);
            return self.is_unit_step_open(from, vertical, mover)
                && self.is_unit_step_open(beside_vertical, horizontal, mover)
                && self.is_unit_step_open(from, horizontal, mover)
                && self.is_unit_step_open(beside_horizontal, vertical, mover);
        }
        let rows = if mover.units == 1 && mover.full_hitbox {
            2
        } else {
            1
        };
        (0..rows).all(|lift| {
            let at = HalfPoint {
                x: from.x,
                y: from.y.wrapping_sub(lift),
            };
            !self.in_the_way(at.toward_units(direction, mover.units), mover)
        })
    }
}

/// `world` with tiles occupied by solid events: no step enters one, and no
/// diagonal passes its corner, as for a blocked tile.
#[derive(Debug, Clone, Copy)]
pub struct WithOccupants<'a, C> {
    /// The wrapped collision world.
    pub world: &'a C,
    /// Tile coordinates of the solid events.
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

    fn can_land_at(&self, at: HalfPoint, mover: Mover) -> bool {
        let (x, y) = at.tile();
        self.world.can_land_at(at, mover) && self.is_free(x, y)
    }

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }
}

/// `world` for a pass-through character (option): the
/// tiles and the characters in the way are ignored, only the map's edge
/// refuses a step.
#[derive(Debug, Clone, Copy)]
pub struct PassThrough<'a, C> {
    /// The wrapped collision world.
    pub world: &'a C,
}

impl<C: CollisionWorld> CollisionWorld for PassThrough<'_, C> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        let (dx, dy) = direction.to_delta();
        self.world
            .on_map(from_x.saturating_add(dx), from_y.saturating_add(dy))
    }

    fn can_land(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }

    fn can_land_at(&self, at: HalfPoint, _mover: Mover) -> bool {
        let (x, y) = at.tile();
        self.world.on_map(x, y)
    }

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }

    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        let (x, y) = from.toward_units(direction, mover.units).tile();
        self.world.on_map(x, y)
    }
}

/// `world`, or with `enabled` the developer no-clip mode ([`PassThrough`]
/// for the hero): Game.exe's test-play Ctrl bypass skips the tile and event
/// tests. The map's edge still refuses a step, so
/// the hero cannot leave the grid the renderer and the saves index.
#[derive(Debug, Clone, Copy)]
pub struct NoClip<'a, C> {
    /// The wrapped collision world.
    pub world: &'a C,
    /// Whether the no-clip mode is on.
    pub enabled: bool,
}

impl<C: CollisionWorld> CollisionWorld for NoClip<'_, C> {
    fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
        if !self.enabled {
            return self.world.is_passable(from_x, from_y, direction);
        }
        PassThrough { world: self.world }.is_passable(from_x, from_y, direction)
    }

    fn can_land(&self, x: i32, y: i32) -> bool {
        if !self.enabled {
            return self.world.can_land(x, y);
        }
        PassThrough { world: self.world }.can_land(x, y)
    }

    fn can_land_at(&self, at: HalfPoint, mover: Mover) -> bool {
        if !self.enabled {
            return self.world.can_land_at(at, mover);
        }
        PassThrough { world: self.world }.can_land_at(at, mover)
    }

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }

    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, mover: Mover) -> bool {
        if !self.enabled {
            return self.world.is_unit_step_open(from, direction, mover);
        }
        PassThrough { world: self.world }.is_unit_step_open(from, direction, mover)
    }
}

#[cfg(test)]
mod tests;
