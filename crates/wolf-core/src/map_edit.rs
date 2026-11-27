//! Map chip overwrites (command 242): the
//! editor's chip numbers, the rectangle written into a layer, and the
//! autotile connection patterns Game.exe recomputes around it.
//!
//! An autotile cell is `group × 100,000 + tl × 1,000 + tr × 100 + bl × 10 +
//! br`: the group picks the autotile (1 is the blank one), each digit the
//! look of one quarter of the tile (0 outer corner, 1 vertical edge, 2
//! horizontal edge, 3 inner corner, 4 interior), from how many of its
//! neighbours belong to the same group.

use crate::collision::{AUTOTILE_ID_BASE, NO_TILE};

/// Autotile slots of a v2.x tileset (the blank one and 15 more); an
/// internal slot from here on is a base tile (`slot - 16`).
pub(crate) const V2_AUTOTILE_SLOTS: i32 = 16;
/// Autotile slots of a v3.00+ tileset (the blank one and 31 more); an
/// internal slot from here on is a base tile (`slot - 32`).
pub(crate) const V3_AUTOTILE_SLOTS: i32 = 32;
/// The cell value of an autotile with every quarter at the interior.
const INTERIOR_PATTERN: u32 = 4444;

/// The number of autotile slots before the base tiles:
/// [`V3_AUTOTILE_SLOTS`] when `extended_autotiles`
/// ([`crate::CompatProfile::extended_autotile_slots`]), else
/// [`V2_AUTOTILE_SLOTS`].
pub(crate) const fn autotile_slots(extended_autotiles: bool) -> i32 {
    if extended_autotiles {
        V3_AUTOTILE_SLOTS
    } else {
        V2_AUTOTILE_SLOTS
    }
}

/// The internal slot a literal chip number of command 242 stands for:
/// `0..=7` are autotiles 0..=7, from 8 up base tiles, and anything else
/// slot 0. With 16 autotile slots (v2.x) `-18..=-11` are autotiles 8..=15
/// and base tile chips map to `chip + 8`; with 32 (`extended_autotiles`,
/// v3.00+) `-34..=-11` are autotiles 8..=31 and base tiles `chip + 24`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`chip` is within -34..=-11 in the arm that negates it"
)]
pub fn literal_chip_slot(chip: i32, extended_autotiles: bool) -> i32 {
    let autotiles = autotile_slots(extended_autotiles);
    // The lowest negative chip (-18 or -34) stands for the last autotile slot.
    let lowest = -2 - autotiles;
    match chip {
        8.. => chip.saturating_add(autotiles - 8),
        _ if (lowest..=-11).contains(&chip) => -chip - 3,
        0..=7 => chip,
        _ => 0,
    }
}

/// The map cell an internal slot writes: an autotile at its interior
/// pattern (slot below the autotile count, 16 or 32 when
/// `extended_autotiles`), or a base tile. `None` for a negative slot.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`slot` is below 32 where it is multiplied (at most 32 * 100,000 + 4444) and at \
              least the autotile count where it is subtracted"
)]
pub fn slot_tile(slot: i32, extended_autotiles: bool) -> Option<u32> {
    let slot = u32::try_from(slot).ok()?;
    let autotiles = autotile_slots(extended_autotiles).unsigned_abs();
    Some(if slot < autotiles {
        (slot + 1) * AUTOTILE_ID_BASE + INTERIOR_PATTERN
    } else {
        slot - autotiles
    })
}

/// A rectangle of one layer to fill with one tile (command 242).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipOverwrite {
    /// 0-based layer.
    pub layer: usize,
    /// Left edge of the rectangle, in tiles.
    pub x: i32,
    /// Top edge of the rectangle, in tiles.
    pub y: i32,
    /// Width of the rectangle, in tiles.
    pub width: i32,
    /// Height of the rectangle, in tiles.
    pub height: i32,
    /// The raw tile ID written to every cell.
    pub tile: u32,
}

/// A map's tile grid: `layers` layers of `width × height` cells, row-major.
#[derive(Debug)]
pub struct TileGrid<'a> {
    /// The raw tile IDs, layer by layer, row by row.
    pub tiles: &'a mut [u32],
    /// Width in tiles.
    pub width: i32,
    /// Height in tiles.
    pub height: i32,
}

impl TileGrid<'_> {
    fn layers(&self) -> usize {
        let cells = usize::try_from(self.width)
            .unwrap_or(0)
            .checked_mul(usize::try_from(self.height).unwrap_or(0));
        cells
            .and_then(|cells| self.tiles.len().checked_div(cells))
            .unwrap_or(0)
    }

    fn index(&self, layer: usize, x: i32, y: i32) -> Option<usize> {
        let (column, row) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        let (width, height) = (
            usize::try_from(self.width).ok()?,
            usize::try_from(self.height).ok()?,
        );
        if column >= width || row >= height {
            return None;
        }
        layer
            .checked_mul(height)?
            .checked_add(row)?
            .checked_mul(width)?
            .checked_add(column)
    }

    /// Stores `tile` at `(x, y)` of `layer`; nothing happens off the grid.
    fn set(&mut self, layer: usize, x: i32, y: i32, tile: u32) {
        let at = self.index(layer, x, y);
        if let Some(cell) = at.and_then(|at| self.tiles.get_mut(at)) {
            *cell = tile;
        }
    }

    fn get(&self, layer: usize, x: i32, y: i32) -> Option<u32> {
        self.tiles.get(self.index(layer, x, y)?).copied()
    }

    /// Fills the rectangle (clamped to the map), then recomputes the
    /// autotile patterns of the cells in it and the ring around it. Returns
    /// false if the layer does not exist.
    pub fn overwrite(&mut self, op: &ChipOverwrite) -> bool {
        if op.layer >= self.layers() || op.width <= 0 || op.height <= 0 {
            return op.layer < self.layers();
        }
        let right = op.x.saturating_add(op.width).min(self.width);
        let bottom = op.y.saturating_add(op.height).min(self.height);
        for y in op.y.max(0)..bottom {
            for x in op.x.max(0)..right {
                self.set(op.layer, x, y, op.tile);
            }
        }
        let ring = (
            op.x.saturating_sub(1).max(0)..=right.min(self.width.saturating_sub(1)),
            op.y.saturating_sub(1).max(0)..=bottom.min(self.height.saturating_sub(1)),
        );
        for y in ring.1 {
            for x in ring.0.clone() {
                self.reconnect(op.layer, x, y);
            }
        }
        true
    }

    /// Recomputes the pattern of the autotile at `(x, y)` from its
    /// neighbours; blank autotiles (group 1) and base tiles stay as they
    /// are.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "each quarter is at most 4, so `pattern` is at most 4444, and `group * \
                  AUTOTILE_ID_BASE` is a multiple of 100,000 at most `raw`, so adding 4444 \
                  stays below `u32::MAX`"
    )]
    pub fn reconnect(&mut self, layer: usize, x: i32, y: i32) {
        let Some(raw) = self.get(layer, x, y).filter(|&raw| raw != NO_TILE) else {
            return;
        };
        let group = raw / AUTOTILE_ID_BASE;
        if group < 2 {
            return;
        }
        // A neighbour off the map joins the tile seamlessly.
        let same = |dx: i32, dy: i32| {
            self.get(layer, x.saturating_add(dx), y.saturating_add(dy))
                .is_none_or(|other| other != NO_TILE && other / AUTOTILE_ID_BASE == group)
        };
        let (up, down, left, right) = (same(0, -1), same(0, 1), same(-1, 0), same(1, 0));
        let top_left = quarter(up, left, same(-1, -1));
        let top_right = quarter(up, right, same(1, -1));
        let bottom_left = quarter(down, left, same(-1, 1));
        let bottom_right = quarter(down, right, same(1, 1));
        let pattern = top_left * 1000 + top_right * 100 + bottom_left * 10 + bottom_right;
        self.set(layer, x, y, group * AUTOTILE_ID_BASE + pattern);
    }
}

/// The look of one quarter of an autotile: `vertical` and `horizontal` say
/// whether the neighbours beside it vertically and horizontally join, and
/// `diagonal` whether the one in the corner does.
fn quarter(vertical: bool, horizontal: bool, diagonal: bool) -> u32 {
    match (vertical, horizontal, diagonal) {
        (false, false, _) => 0,
        (true, false, _) => 1,
        (false, true, _) => 2,
        (true, true, false) => 3,
        (true, true, true) => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A 5 × 4 single-layer grid of `tile`.
    fn grid(tiles: &mut [u32], width: i32, height: i32) -> TileGrid<'_> {
        TileGrid {
            tiles,
            width,
            height,
        }
    }

    #[test]
    fn literal_chips_map_to_internal_slots() {
        let slots = [8, 77, 0, 7, -11, -18, -10, -19, -1].map(|c| literal_chip_slot(c, false));
        assert_eq!(slots, [16, 85, 0, 7, 8, 15, 0, 0, 0]);
    }

    #[test]
    fn v3_literal_chips_map_past_32_autotile_slots() {
        let slots =
            [8, 77, 0, 7, -11, -18, -19, -34, -10, -35, -1].map(|c| literal_chip_slot(c, true));
        assert_eq!(slots, [32, 101, 0, 7, 8, 15, 16, 31, 0, 0, 0]);
    }

    #[test]
    fn slots_become_autotiles_or_base_tiles() {
        assert_eq!(slot_tile(0, false), Some(104_444));
        assert_eq!(slot_tile(15, false), Some(1_604_444));
        assert_eq!(slot_tile(16, false), Some(0));
        assert_eq!(slot_tile(85, false), Some(69));
        assert_eq!(slot_tile(-1, false), None);
    }

    #[test]
    fn v3_slots_become_autotiles_below_32() {
        assert_eq!(slot_tile(0, true), Some(104_444));
        assert_eq!(slot_tile(16, true), Some(1_704_444));
        assert_eq!(slot_tile(31, true), Some(3_204_444));
        assert_eq!(slot_tile(32, true), Some(0));
        assert_eq!(slot_tile(101, true), Some(69));
        assert_eq!(slot_tile(-1, true), None);
    }

    #[test]
    fn overwrites_fill_the_clamped_rectangle() {
        let mut tiles = vec![7; 5 * 4 * 2];
        let mut g = grid(&mut tiles, 5, 4);
        let op = ChipOverwrite {
            layer: 1,
            x: 3,
            y: -1,
            width: 4,
            height: 3,
            tile: 69,
        };
        assert!(g.overwrite(&op));
        let layer1: Vec<u32> = (0..4)
            .flat_map(|y| (0..5).map(move |x| (x, y)))
            .map(|(x, y)| g.get(1, x, y).unwrap())
            .collect();
        #[rustfmt::skip]
        let expected = [
            7, 7, 7, 69, 69,
            7, 7, 7, 69, 69,
            7, 7, 7, 7, 7,
            7, 7, 7, 7, 7,
        ];
        assert_eq!(layer1, expected);
        assert_eq!(g.get(0, 3, 0), Some(7), "the layer below is untouched");
        // Nothing to do for an empty rectangle or a layer the map lacks.
        assert!(g.overwrite(&ChipOverwrite { width: 0, ..op }));
        assert!(!g.overwrite(&ChipOverwrite { layer: 2, ..op }));
    }

    #[test]
    fn neighbours_reconnect_around_an_overwrite() {
        // A row of group-3 autotile with its middle cell replaced by a base
        // tile: its neighbours get a vertical edge facing the gap.
        let wall = 3 * AUTOTILE_ID_BASE;
        let mut tiles = vec![wall + INTERIOR_PATTERN; 5];
        let mut g = grid(&mut tiles, 5, 1);
        let op = ChipOverwrite {
            layer: 0,
            x: 2,
            y: 0,
            width: 1,
            height: 1,
            tile: 12,
        };
        g.overwrite(&op);
        // Off-map neighbours join, so only the gap shows: cell 1 has no
        // right neighbour, cell 3 no left one.
        assert_eq!(g.get(0, 0, 0), Some(wall + 4444));
        assert_eq!(g.get(0, 1, 0), Some(wall + 4141));
        assert_eq!(g.get(0, 2, 0), Some(12));
        assert_eq!(g.get(0, 3, 0), Some(wall + 1414));
        assert_eq!(g.get(0, 4, 0), Some(wall + 4444));
    }

    #[test]
    fn blank_autotiles_and_empty_cells_keep_their_pattern() {
        let mut tiles = vec![104_141, NO_TILE, 204_444, 3];
        let mut g = grid(&mut tiles, 4, 1);
        g.reconnect(0, 0, 0);
        g.reconnect(0, 1, 0);
        g.reconnect(0, 3, 0);
        assert_eq!(g.tiles, [104_141, NO_TILE, 204_444, 3]);
        // A neighbour that is empty does not join.
        g.reconnect(0, 2, 0);
        assert_eq!(g.get(0, 2, 0), Some(201_111));
    }

    #[test]
    fn a_layer_beyond_the_grid_is_off_the_grid_even_when_its_offset_overflows() {
        let mut tiles = vec![204_444; 4];
        let mut g = grid(&mut tiles, 2, 2);
        assert_eq!(g.get(usize::MAX, 0, 0), None);
        g.reconnect(usize::MAX, 1, 1);
        assert_eq!(g.tiles, [204_444; 4]);
    }

    #[test]
    fn neighbours_past_the_extremes_of_the_coordinates_are_off_the_map() {
        let mut tiles = vec![204_444; 4];
        let mut g = grid(&mut tiles, 2, 2);
        g.reconnect(0, i32::MAX, i32::MIN);
        assert_eq!(g.tiles, [204_444; 4]);
    }
}
