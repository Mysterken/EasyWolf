//! Synthetic maps, tilesets and textures for unit tests.

use wolf_core::collision::BASE_TILE_SLOT_OFFSET;
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::tileset::passability::STAR_ABOVE;
use wolf_parsers::{WolfMap, WolfString, WolfTileSet};

use crate::color::Color;
use crate::font_engine::FontEngine;
pub use crate::test_font::synthetic_font;
use crate::texture::Texture;
use crate::tilemap::{AUTOTILE_ROWS, BASE_TILESET_COLUMNS};

/// Base tiles of [`solid_tiles_texture`] that carry the star attribute.
const STAR_TILES: [u32; 2] = [2, 4];

/// A tileset of 8 base tiles where [`STAR_TILES`] are star tiles.
pub fn test_tileset() -> WolfTileSet {
    let mut passability_flags = vec![0; BASE_TILE_SLOT_OFFSET + 8];
    for tile in STAR_TILES {
        passability_flags[BASE_TILE_SLOT_OFFSET + tile as usize] = STAR_ABOVE;
    }
    WolfTileSet {
        name: WolfString::new("test"),
        base_tileset_file: WolfString::default(),
        auto_tile_files: Vec::new(),
        tag_numbers: Vec::new(),
        passability_flags,
        past_end_passes: false,
    }
}

/// An 8-column, 1-row base tileset image of `tile` x `tile` tiles:
/// 0 white, 1 green, 2 blue (star), 3 red, 4 blue top half over a transparent
/// bottom half (star), 5..8 transparent.
pub fn solid_tiles_texture(tile: u32) -> Texture {
    let width = BASE_TILESET_COLUMNS * tile;
    let pixels = (0..tile)
        .flat_map(|y| {
            (0..width).map(move |x| match x / tile {
                0 => Color::WHITE,
                1 => Color::GREEN,
                2 => Color::BLUE,
                3 => Color::RED,
                4 if y < tile / 2 => Color::BLUE,
                _ => Color::TRANSPARENT,
            })
        })
        .collect();
    Texture::from_rgba(width, tile, pixels).unwrap()
}

/// The color [`autotile_texture`] uses for quarter `quarter` (0 top-left,
/// 1 top-right, 2 bottom-left, 3 bottom-right) of `row` in `frame`.
pub fn autotile_color(frame: u32, row: u32, quarter: u32) -> Color {
    let channel = |value: u32, step: u32| u8::try_from(10 + value * step).unwrap();
    Color::rgb(channel(frame, 100), channel(row, 40), channel(quarter, 60))
}

/// An autotile image of `frames` columns and [`AUTOTILE_ROWS`] rows of
/// `tile` x `tile` tiles, each quarter painted [`autotile_color`].
pub fn autotile_texture(tile: u32, frames: u32) -> Texture {
    let (width, height) = (frames * tile, AUTOTILE_ROWS * tile);
    let half = tile / 2;
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let quarter = u32::from(y % tile >= half) * 2 + u32::from(x % tile >= half);
            autotile_color(x / tile, y / tile, quarter)
        })
        .collect();
    Texture::from_rgba(width, height, pixels).unwrap()
}

/// A `width` x `height` map whose layers are given bottom to top, row-major.
pub fn test_map(width: u32, height: u32, layers: &[&[u32]]) -> WolfMap {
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

/// An event page drawn as `graphic_name` (if not empty) or base tile
/// `graphic_tile_id`, facing down, neutral frame, opaque, with the Sample
/// Game's defaults elsewhere.
pub fn test_page(graphic_tile_id: i32, graphic_name: &str) -> WolfEventPage {
    WolfEventPage {
        graphic_tile_id,
        graphic_name: WolfString::new(graphic_name),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type: 0,
        condition_operators: [0x20; 4],
        condition_variables: [0; 4],
        condition_values: [0; 4],
        movement_settings: [3; 3],
        move_type: 0,
        flags: 0x23,
        route_flags: 0,
        route: Vec::new(),
        commands: Vec::new(),
        shadow_graphic: 0,
        contact_width: 0,
        contact_height: 0,
        extra_settings: Vec::new(),
    }
}

/// Event `id` at tile `(x, y)` with `pages`.
pub fn test_event(id: u32, x: i32, y: i32, pages: Vec<WolfEventPage>) -> WolfMapEvent {
    WolfMapEvent {
        id,
        name: WolfString::new("test"),
        x,
        y,
        pages,
    }
}

/// The built-in bitmap font with 8-pixel text: the 8 x 8 glyph cells most
/// pixel-exact tests were written for, before fonts and the 16-pixel base
/// size.
pub fn bitmap_fonts() -> FontEngine {
    FontEngine::new().with_base_size(8)
}

/// [`synthetic_font`] as the primary font and first sub-font, at the Sample
/// Game's base size, 16.
pub fn vector_fonts() -> FontEngine {
    let mut fonts = FontEngine::new();
    fonts
        .load_font_bytes(0, &synthetic_font("Primary"))
        .unwrap();
    fonts.load_font_bytes(1, &synthetic_font("Sub")).unwrap();
    fonts
}
