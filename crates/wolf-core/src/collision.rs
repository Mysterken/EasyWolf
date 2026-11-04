//! Tile passability: the [`CollisionWorld`] interface and its map-backed implementation.

use wolf_parsers::tileset::passability::{
    ALL_BLOCKED, COUNTER, DOWN_BLOCKED, LEFT_BLOCKED, MATCH_LAYER_BELOW, QUARTER_TILE,
    RIGHT_BLOCKED, UP_BLOCKED,
};
use wolf_parsers::tileset::{AUTOTILE_COUNT_V209, AUTOTILE_COUNT_V210};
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

/// Whether a tileset of `count` auto-tile files is one a save holds: the 31 of the later builds, or
/// the 15 of the v2 game's.
fn has_saved_autotile_count(count: usize) -> bool {
    count == AUTOTILE_COUNT_V210 || count == AUTOTILE_COUNT_V209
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

    /// The tag number under a character standing at half-tile position
    /// `(x, y)`: of the two tiles a half-tile apart
    /// on the row below its position, the higher layer with a tag gives the
    /// larger of the two tags; 0 when no layer has one.
    pub fn tile_tag(&self, x: i32, y: i32) -> u8 {
        let row = y.wrapping_add(1).div_euclid(2);
        let columns = [x.div_euclid(2), x.wrapping_add(1).div_euclid(2)];
        (0..self.map.layer_count as usize)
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
        let layers = self.map.layer_count as usize;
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
            tileset: self.map_tileset(),
        }
    }

    /// Whether `grid` was built from this tileset: its base chip file and
    /// flag count are the tileset's (cheap enough to ask every tick).
    pub fn is_tileset_of(&self, grid: &MapGrid) -> bool {
        match &grid.tileset {
            Some(held) => {
                held.chip == self.tileset.base_tileset_file.as_str()
                    && held.passability.len() == self.tileset.passability_flags.len()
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
        let stride = (self.map.width as usize).checked_mul(self.map.height as usize)?;
        let raw = *self
            .map
            .tiles
            .get(layer.checked_mul(stride)?.checked_add(cell)?)?;
        self.tileset.tag_number(Self::tile_slot(raw))
    }

    /// Whether `(x, y)` is on the map and open on all four edges: the tiles
    /// Auto Move paths may use ("all tiles fully passable (1x1)").
    pub fn is_fully_passable(&self, x: i32, y: i32) -> bool {
        Direction::CARDINAL
            .iter()
            .all(|&edge| self.edge_open(x, y, edge))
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
        let stride = self.map.width as usize * self.map.height as usize;
        (0..self.map.layer_count as usize).rev().any(|layer| {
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
        (0..self.map.layer_count as usize)
            .filter_map(|layer| self.slot_at(cell, layer))
            .any(|slot| self.tileset.is_square(slot))
    }

    /// Game.exe with "0.5 Tile" movement: whether a
    /// tile of any layer at one of the six half positions `(x + {−1, 0,
    /// 1}, y + {0, 1})` around `at` has the counter attribute. Each layer
    /// reads all six (wrapping, empty tiles included).
    pub fn has_counter_near(&self, at: HalfPoint) -> bool {
        let points = [
            (at.x, at.y),
            (at.x - 1, at.y),
            (at.x + 1, at.y),
            (at.x, at.y + 1),
            (at.x - 1, at.y + 1),
            (at.x + 1, at.y + 1),
        ];
        (0..self.map.layer_count as usize).rev().any(|layer| {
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
            layers: self.map.layer_count as usize,
            tiles: &self.map.tiles,
            flags: PassabilityFlags::Unsigned(&self.tileset.passability_flags),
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
    /// (`native_click_move_trace.md` 12.4). A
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
        let dir = i32::from(direction as u8);
        let rows = if mover.units == 1 && mover.full_hitbox {
            2
        } else {
            1
        };
        (0..rows).all(|lift| {
            let at = HalfPoint {
                x: from.x,
                y: from.y - lift,
            };
            let to = at.toward_units(direction, mover.units);
            self.unit_in_bounds(to.x, to.y, mover.full_hitbox)
                && self.unit_tiles_open(at.x, at.y, dir, mover.units, mover.full_hitbox)
                && self.unit_tiles_open(to.x, to.y, 10 - dir, mover.units, mover.full_hitbox)
        })
    }

    /// Whether half position `at` takes a character: Game.exe's floor test
    /// `(x, y, 0, …, units + 1, 0)` with
    /// half-tile movement.
    pub fn unit_takes_character(&self, at: HalfPoint, units: i32) -> bool {
        self.unit_tiles_open(at.x, at.y, 0, units + 1, false)
    }

    /// Whether `(x, y)` is on the map and its tile stack takes a landing
    /// character: Game.exe's tile check with direction 0 (from the
    /// step test). From the top layer down, a tile blocked on all four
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

/// The tile stack under half-tile positions, as Game.exe and its
/// twin on the map object read it. It borrows the tiles and the
/// passability flags, so both a [`MapCollision`] and a [`MapGrid`] snapshot
/// can answer the half-tile tests.
pub struct UnitTiles<'a> {
    /// Width and height in tiles.
    pub size: (i32, i32),
    pub layers: usize,
    /// Raw tile IDs, layer by layer, row by row.
    pub tiles: &'a [u32],
    pub flags: PassabilityFlags<'a>,
}

/// The passability flags per tile slot, as a tileset ([`WolfTileSet`]) or a
/// save's copy of it ([`MapTileset`]) holds them.
#[derive(Debug, Clone, Copy)]
pub enum PassabilityFlags<'a> {
    Unsigned(&'a [u32]),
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
}

impl UnitTiles<'_> {
    /// Game.exe: the passability slot of the tile under half
    /// position `(x, y)` on `layer` (the position halved, wrapping around
    /// the map): `raw / 100000 − 1` for autotiles, `raw + 32` for base tiles,
    /// read as a signed number (an unset `-1` is slot 31). `None` off the
    /// layers.
    fn tile_slot(&self, x: i32, y: i32, layer: usize) -> Option<i64> {
        let (width, height) = self.size;
        if width <= 0 || height <= 0 {
            return None;
        }
        let column = usize::try_from(x.rem_euclid(width * UNITS_PER_TILE) / UNITS_PER_TILE).ok()?;
        let row = usize::try_from(y.rem_euclid(height * UNITS_PER_TILE) / UNITS_PER_TILE).ok()?;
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

    /// The flags of [`Self::tile_slot`]; `None` for a slot the tileset does
    /// not define (Game.exe refuses those steps).
    pub fn tile_flags(&self, x: i32, y: i32, layer: usize) -> Option<u32> {
        let slot = usize::try_from(self.tile_slot(x, y, layer)?).ok()?;
        self.flags.get(slot)
    }

    /// Game.exe: half position `(x, y)` is on the
    /// map, `y` one unit above it allowed for a 1x1 hitbox. An axis in
    /// `loops` has no edge; the tile lookup wraps it. (The trace gives the
    /// lower `y` bound without saying whether a looping `y` skips it; both
    /// bounds are skipped here.)
    pub fn in_bounds(&self, x: i32, y: i32, full_hitbox: bool, loops: (bool, bool)) -> bool {
        let (width, height) = self.size;
        (loops.0 || (0..width * UNITS_PER_TILE - 1).contains(&x))
            && (loops.1 || (-i32::from(full_hitbox)..height * UNITS_PER_TILE - 1).contains(&y))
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
    /// Direction 0 (and 10) tests only full blocks. A diagonal direction
    /// (1, 3, 7, 9) is refused: Game.exe's bit table (`1 << (dir / 2 − 1)`)
    /// gives it no edge to test, and its movers split a diagonal into
    /// cardinal tests instead ([`MapCollision::is_unit_step_open`]).
    /// `loops` are the axes that wrap ([`Self::in_bounds`]).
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
        let row = y + 1;
        let shift = dir / 2 - 1;
        let dir_bit = if (0..4).contains(&shift) {
            1u32 << shift
        } else {
            0
        };
        let x_odd = x % 2 == 1;
        let x_even = x & 1 == 0;
        let layers = self.layers;
        for column in 0..2 {
            let cx = x + column;
            let Some(mut layer) = layers.checked_sub(1) else {
                continue;
            };
            loop {
                let mut slot = self.tile_slot(cx, row, layer);
                while slot == Some(0) && layer >= 1 {
                    layer -= 1;
                    slot = self.tile_slot(cx, row, layer);
                }
                let Some(flags) = slot
                    .and_then(|slot| usize::try_from(slot).ok())
                    .and_then(|slot| self.flags.get(slot))
                else {
                    return false;
                };
                if flags & QUARTER_TILE != 0 {
                    if units == 2 && flags & ALL_BLOCKED != 0 {
                        return false;
                    }
                    let quarter = match (cx % 2 == 1, row % 2 == 1) {
                        (false, true) => LEFT_BLOCKED,
                        (false, false) => UP_BLOCKED,
                        (true, false) => RIGHT_BLOCKED,
                        (true, true) => DOWN_BLOCKED,
                    };
                    if flags & quarter != 0 {
                        return false;
                    }
                } else {
                    let edge = match (dir, column) {
                        (6, 0) => flags & RIGHT_BLOCKED != 0 && x_odd,
                        (4, 1) => flags & LEFT_BLOCKED != 0 && x_odd,
                        _ => false,
                    };
                    if edge {
                        return false;
                    }
                    let blocked = if flags & dir_bit == 0 || units != 1 {
                        units == 2
                            && match dir {
                                2 => flags & DOWN_BLOCKED != 0,
                                8 => flags & UP_BLOCKED != 0,
                                4 => flags & LEFT_BLOCKED != 0,
                                6 => flags & RIGHT_BLOCKED != 0,
                                _ => false,
                            }
                    } else {
                        match dir {
                            6 => column == 0 && flags & RIGHT_BLOCKED != 0 && x_even,
                            4 => column == 0 && flags & LEFT_BLOCKED != 0 && x_even,
                            2 => y & 1 == 0 && flags & DOWN_BLOCKED != 0,
                            8 => y % 2 == 1 && flags & UP_BLOCKED != 0,
                            _ => false,
                        }
                    };
                    if blocked || flags & ALL_BLOCKED == ALL_BLOCKED {
                        return false;
                    }
                }
                if flags & MATCH_LAYER_BELOW == 0 || layer == 0 {
                    break;
                }
                layer -= 1;
            }
        }
        true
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
    pub world: &'a C,
    pub occupants: &'a [Occupant],
    /// The mover is the hero.
    pub mover_is_hero: bool,
    /// The mover shows a graphic.
    pub mover_has_graphic: bool,
}

impl<C: CollisionWorld> UnitOccupants<'_, C> {
    fn in_the_way(&self, to: HalfPoint, mover: Mover) -> bool {
        self.occupants.iter().any(|other| {
            let rows = other.at.y == to.y
                || (other.full_hitbox
                    && (other.at.y == to.y + 1
                        || (!other.is_hero
                            && mover.units == 2
                            && mover.full_hitbox
                            && other.at.y == to.y - 1)));
            let blocks = if self.mover_is_hero {
                other.has_graphic
            } else {
                !other.is_hero || self.mover_has_graphic
            };
            rows && (other.at.x - to.x).abs() <= 1 && blocks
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
                y: from.y - lift,
            };
            !self.in_the_way(at.toward_units(direction, mover.units), mover)
        })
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

    fn on_map(&self, x: i32, y: i32) -> bool {
        self.world.on_map(x, y)
    }
}

/// `world` for a pass-through character (option): the
/// tiles and the characters in the way are ignored, only the map's edge
/// refuses a step.
#[derive(Debug, Clone, Copy)]
pub struct PassThrough<'a, C> {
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
    pub world: &'a C,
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
        // of its two L-shaped detours pass (native_click_move_trace.md 12.4).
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
        // units 0 (event_dispatch.md), and by any low bit at units 2.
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
}
