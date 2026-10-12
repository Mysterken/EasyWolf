//! Synthetic maps and tilesets for unit tests.

use wolf_parsers::{WolfMap, WolfString, WolfTileSet};

use crate::collision::BASE_TILE_SLOT_OFFSET;

/// Passability slots in a test tileset: 32 autotile slots and 32 base tiles.
const SLOT_COUNT: usize = 64;

/// A tileset whose slots are all passable floor, except `flags` given as
/// `(base tile ID, passability bits)`.
pub fn tileset(flags: &[(u32, u32)]) -> WolfTileSet {
    let mut passability_flags = vec![0; SLOT_COUNT];
    for &(tile_id, bits) in flags {
        passability_flags[BASE_TILE_SLOT_OFFSET + tile_id as usize] = bits;
    }
    WolfTileSet {
        name: WolfString::new("test"),
        base_tileset_file: WolfString::default(),
        auto_tile_files: Vec::new(),
        tag_numbers: vec![0; SLOT_COUNT],
        passability_flags,
    }
}

/// A `width` x `height` map whose layers are given bottom to top, row-major.
pub fn map(width: u32, height: u32, layers: &[&[u32]]) -> WolfMap {
    let cells = (width * height) as usize;
    assert!(
        layers.iter().all(|l| l.len() == cells),
        "layer size mismatch"
    );
    WolfMap {
        is_utf8: true,
        version: 0x67,
        name: WolfString::default(),
        tileset_id: 0,
        width,
        height,
        layer_count: u32::try_from(layers.len()).unwrap(),
        tiles: layers.concat(),
        events: Vec::new(),
        footer_byte: 0x66,
    }
}
