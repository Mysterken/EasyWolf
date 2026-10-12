//! Synthetic maps and tilesets for unit tests.

use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::{EventCommand, WolfMap, WolfString, WolfTileSet};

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

/// Command `opcode` with `int_args` at branch depth 0.
pub fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// Command 101 showing `text`.
pub fn message(text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(101, &[])
    }
}

/// Event `id` at tile `(x, y)` with one page of `trigger_type` running
/// `commands`, without a graphic or contact range extension.
pub fn test_event(
    id: u32,
    x: i32,
    y: i32,
    trigger_type: u8,
    commands: Vec<EventCommand>,
) -> WolfMapEvent {
    let page = WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type,
        condition_operators: [0x20; 4],
        condition_variables: [0; 4],
        condition_values: [0; 4],
        movement_settings: [3; 3],
        move_type: 0,
        flags: 0x23,
        route_flags: 0,
        route: Vec::new(),
        commands,
        shadow_graphic: 0,
        contact_width: 0,
        contact_height: 0,
        extra_settings: Vec::new(),
    };
    WolfMapEvent {
        id,
        name: WolfString::new("test"),
        x,
        y,
        pages: vec![page],
    }
}
