//! The map tiles a save carries: the tileset numbers and the per-cell chip words.

use super::*;

/// The tileset of a map as the state stream holds it (§B rows 5 and 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTileset {
    /// The base chip file (`MapChip/…png`).
    pub chip: String,
    /// The 31 auto-tile chip files.
    pub autotile_chips: Vec<String>,
    /// The passability flags of each tile slot (`WolfTileSet::passability_flags`):
    /// the "tag table" of the spec holds these, not the tag numbers.
    pub passability: Vec<i32>,
}

/// `n` as an index; a number no index holds (a `usize` narrower than `u32`) reads as past every
/// list.
pub(super) fn to_usize(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The place of the cell at `layer`, row `y` and column `x` in a grid held layer by layer, row by
/// row, of `h` rows and `w` columns; `None` when the index does not fit.
pub(super) fn cell_index(layer: usize, y: usize, x: usize, h: usize, w: usize) -> Option<usize> {
    layer
        .checked_mul(h)?
        .checked_add(y)?
        .checked_mul(w)?
        .checked_add(x)
}

/// The id of the global number `index` of bank `bank` (a bank holds [`BANK_SIZE`] numbers).
pub(crate) fn global_number(bank: u32, index: u32) -> Option<u32> {
    bank.checked_mul(BANK_SIZE)?.checked_add(index)
}

/// The place of word `index` of a run of 4-byte words that starts at `start`.
pub(super) fn word_offset(start: usize, index: usize) -> Option<usize> {
    start.checked_add(index.checked_mul(4)?)
}

/// The tiles of a map in the order of the state stream: layer, then column,
/// then row. The ids are the map file's (the Sample Game's map 1 saved by
/// Game.exe holds the ids of `SampleMapA.mps` unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTiles {
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    /// The tile IDs, layer by layer, then column by column, then row.
    pub ids: Vec<i32>,
}

impl MapTiles {
    /// The tiles of a map held layer by layer, row by row (`MapGrid`,
    /// `WolfMap`), in the stream's order; `None` when `tiles` is not a
    /// whole grid of the size, or holds an id a stream cannot (the stream
    /// then keeps its own tiles).
    pub fn from_rows(size: (u32, u32, u32), tiles: &[u32]) -> Option<Self> {
        let (w, h, layers) = (to_usize(size.0), to_usize(size.1), to_usize(size.2));
        let layer_len = w.checked_mul(h)?;
        if layer_len.checked_mul(layers)? != tiles.len() {
            return None;
        }
        let mut ids = Vec::with_capacity(tiles.len());
        // A grid with no cell has no tile, so no layer to walk (and `chunks_exact` takes no zero
        // size).
        for layer in tiles.chunks_exact(layer_len.max(1)) {
            // Column by column, each column read down the rows.
            for x in 0..w {
                for row in layer.chunks_exact(w) {
                    ids.push(i32::try_from(*row.get(x)?).ok()?);
                }
            }
        }
        Some(Self { size, ids })
    }

    /// Makes `map` the map this record describes: Game.exe loads the map file first,
    /// then the record overwrites the width, height, layer count and every tile, so the saved
    /// size wins. A saved id the engine cannot hold (below 0) keeps the map file's cell at the
    /// same layer, column and row; a cell the map file has no such place for (a larger saved
    /// map, or a file that omits its grid) is empty. Nothing changes when the record is not a
    /// whole grid of its size.
    pub fn apply_to(&self, map: &mut WolfMap) {
        let (w, h, layers) = (
            to_usize(self.size.0),
            to_usize(self.size.1),
            to_usize(self.size.2),
        );
        let Some(layer_len) = w.checked_mul(h) else {
            return;
        };
        if layer_len.checked_mul(layers) != Some(self.ids.len()) {
            return;
        }
        let kept = |layer: usize, x: usize, y: usize| {
            let (old_w, old_h) = (to_usize(map.width), to_usize(map.height));
            (x < old_w && y < old_h && layer < to_usize(map.layer_count))
                .then(|| {
                    let at = cell_index(layer, y, x, old_h, old_w)?;
                    map.tiles.get(at).copied()
                })
                .flatten()
                .unwrap_or(NO_TILE)
        };
        // Stream order is layer, column, row; the map's is layer, row, column.
        let mut tiles = vec![NO_TILE; self.ids.len()];
        // A grid with no cell holds no id: `ids` is empty then, and `chunks_exact` takes no
        // zero size.
        let columns = self
            .ids
            .chunks_exact(layer_len.max(1))
            .enumerate()
            .flat_map(|(layer, ids)| {
                ids.chunks_exact(h)
                    .enumerate()
                    .map(move |(x, column)| (layer, x, column))
            });
        for (layer, x, column) in columns {
            for (y, &id) in column.iter().enumerate() {
                let Some(slot) = cell_index(layer, y, x, h, w).and_then(|at| tiles.get_mut(at))
                else {
                    continue;
                };
                *slot = u32::try_from(id).unwrap_or_else(|_| kept(layer, x, y));
            }
        }
        map.width = self.size.0;
        map.height = self.size.1;
        map.layer_count = self.size.2;
        map.tiles = tiles;
    }
}
