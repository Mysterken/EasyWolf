//! The bytes of a map file (`MapData/Map<id>.mps`), written the way the parser reads them: the
//! uncompressed Shift-JIS layout of the 0x64 format, three layers, event commands without a
//! footer. Lets a test give the engine a map it has to load from its `Data` folder, events and
//! all, as a transfer or a load does.

use wolf_core::collision::BLANK_AUTOTILE_ID;
use wolf_parsers::map::{
    MAP_EVENT_FOOTER_BYTE, MAP_EVENT_HEADER_BYTE, MAP_EVENT_MAGIC, MAP_EVENT_PAGES_PREFIX,
    MAP_FOOTER_BYTE, MAP_HEADER_PREFIX, MAP_MAGIC, PAGE_FOOTER_BYTE, PAGE_HEADER_BYTE,
    WolfEventPage, WolfMapEvent,
};
use wolf_parsers::{EventCommand, WolfString};

/// Layers of a map of this format.
pub const LAYERS: usize = 3;
/// The version byte of the uncompressed format with a fixed layer count.
const VERSION: u32 = 0x64;
/// The byte after the version, as the editor writes it.
const MARKER: u8 = 0x65;

fn put_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn put_i32(bytes: &mut Vec<u8>, value: i32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn put_count(bytes: &mut Vec<u8>, count: usize) {
    put_u32(bytes, u32::try_from(count).expect("a short list"));
}

fn put_string(bytes: &mut Vec<u8>, text: &WolfString) {
    put_count(bytes, text.as_str().len());
    bytes.extend_from_slice(text.as_str().as_bytes());
}

fn put_command(bytes: &mut Vec<u8>, command: &EventCommand) {
    bytes.push(u8::try_from(command.int_args.len() + 1).expect("a few arguments"));
    put_u32(bytes, command.command_type);
    for &arg in &command.int_args {
        put_i32(bytes, arg);
    }
    bytes.push(command.branch_depth);
    bytes.push(u8::try_from(command.str_args.len()).expect("a few strings"));
    for text in &command.str_args {
        put_string(bytes, text);
    }
    assert!(command.route.is_none(), "a command with a move route");
    // No route.
    bytes.push(0);
}

fn put_page(bytes: &mut Vec<u8>, page: &WolfEventPage) {
    bytes.push(PAGE_HEADER_BYTE);
    put_i32(bytes, page.graphic_tile_id);
    put_string(bytes, &page.graphic_name);
    bytes.extend([
        page.direction,
        page.frame,
        page.opacity,
        page.render_mode,
        page.trigger_type,
    ]);
    bytes.extend(page.condition_operators);
    for value in page
        .condition_variables
        .into_iter()
        .chain(page.condition_values)
    {
        put_i32(bytes, value);
    }
    bytes.extend(page.movement_settings);
    bytes.push(page.move_type);
    bytes.extend([page.flags, page.route_flags]);
    assert!(page.route.is_empty(), "a page with a move route");
    put_count(bytes, 0);
    put_count(bytes, page.commands.len());
    for command in &page.commands {
        put_command(bytes, command);
    }
    put_count(bytes, 3 + page.extra_settings.len());
    bytes.extend([page.shadow_graphic, page.contact_width, page.contact_height]);
    bytes.extend_from_slice(&page.extra_settings);
    bytes.push(PAGE_FOOTER_BYTE);
}

fn put_event(bytes: &mut Vec<u8>, event: &WolfMapEvent) {
    bytes.push(MAP_EVENT_HEADER_BYTE);
    put_u32(bytes, MAP_EVENT_MAGIC);
    put_u32(bytes, event.id);
    put_string(bytes, &event.name);
    put_i32(bytes, event.x);
    put_i32(bytes, event.y);
    put_count(bytes, event.pages.len());
    put_u32(bytes, MAP_EVENT_PAGES_PREFIX);
    for page in &event.pages {
        put_page(bytes, page);
    }
    bytes.push(MAP_EVENT_FOOTER_BYTE);
}

/// A `width` x `height` map of empty cells (the blank autotile, which a native save can hold) with
/// `events`.
pub fn map_file(width: u32, height: u32, events: &[WolfMapEvent]) -> Vec<u8> {
    let cells = width as usize * height as usize * LAYERS;
    map_file_with_tiles(width, height, &vec![BLANK_AUTOTILE_ID; cells], events)
}

/// [`map_file`] with `tiles`: the layers one after the other, each row by row, as
/// `WolfMap::tiles` holds them. The file stores each layer column by column.
pub fn map_file_with_tiles(
    width: u32,
    height: u32,
    tiles: &[u32],
    events: &[WolfMapEvent],
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    assert_eq!(tiles.len(), w * h * LAYERS, "one tile per cell and layer");
    let mut bytes = MAP_HEADER_PREFIX.to_vec();
    bytes.extend_from_slice(&MAP_MAGIC);
    // Shift-JIS text, then the version and its marker.
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    put_u32(&mut bytes, VERSION);
    bytes.push(MARKER);
    // The name (empty), tileset 0, the size, the event count.
    put_count(&mut bytes, 0);
    for word in [0, width, height] {
        put_u32(&mut bytes, word);
    }
    put_count(&mut bytes, events.len());
    for layer in tiles.chunks_exact(w * h) {
        for x in 0..w {
            for y in 0..h {
                put_u32(&mut bytes, layer[y * w + x]);
            }
        }
    }
    for event in events {
        put_event(&mut bytes, event);
    }
    bytes.push(MAP_FOOTER_BYTE);
    bytes
}
