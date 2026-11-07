//! Tilemap drawing: 8-column base tileset layout, autotile quarter slicing,
//! viewport culling, and star-attribute pass filtering.

use std::ops::Range;

use wolf_core::collision::{AUTOTILE_ID_BASE, NO_TILE};
use wolf_core::{MapCollision, is_empty_tile};
use wolf_parsers::{WolfMap, WolfTileSet};

use crate::camera::{Camera2D, ceil_to_i32, floor_to_i32};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};

/// Base tileset images are 8 tiles wide.
pub const BASE_TILESET_COLUMNS: u32 = 8;

/// Rows of an autotile image, each one tile tall: outer corner, vertical
/// strip, horizontal strip, inner corner, solid center.
pub const AUTOTILE_ROWS: u32 = 5;

/// Which tiles a layer pass draws, by the tileset's star (★) and triangle (▲)
/// drawn-above attributes ([`WolfTileSet::is_drawn_above_characters`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarFilter {
    /// Ground, walls and low decorations, drawn under characters.
    NonStarOnly,
    /// Roofs, canopies and archways, drawn over characters.
    StarOnly,
    /// Game.exe's tile pass 0: per cell, the
    /// layers from the bottom, up to the first star or triangle tile. A
    /// plain tile above such a tile is left to the later passes.
    GroundPass,
    /// What [`Self::GroundPass`] leaves: star and triangle tiles, and the
    /// tiles above one in their cell.
    AfterGroundPass,
    /// The star (★) tiles only: always drawn over the characters and the
    /// triangle tiles.
    StarChipsOnly,
    /// The triangle (▲) tiles that are not stars: drawn with the
    /// characters, by row ([`render_layer_rows`]).
    TriangleChipsOnly,
}

/// A map together with the assets needed to draw it.
#[derive(Debug, Clone, Copy)]
pub struct TileMapView<'a> {
    pub map: &'a WolfMap,
    pub tileset: &'a WolfTileSet,
    /// The base tileset image, [`BASE_TILESET_COLUMNS`] tiles wide.
    pub texture: &'a Texture,
    /// Autotile images by autotile number - 1, i.e. parallel to the tileset's
    /// `auto_tile_files`. Autotiles without an image are not drawn.
    pub autotile_textures: &'a [Option<Texture>],
    /// Animation frame of every autotile; wraps at each image's frame count.
    pub autotile_frame: u32,
    pub tile_size: u32,
}

/// Source rectangle of base tile `base_id` in an 8-column tileset image.
pub fn tile_source_rect(base_id: u32, tile_size: u32) -> Rect {
    let col = base_id % BASE_TILESET_COLUMNS;
    let row = base_id / BASE_TILESET_COLUMNS;
    Rect::new(
        col.saturating_mul(tile_size),
        row.saturating_mul(tile_size),
        tile_size,
        tile_size,
    )
}

/// Draws autotile `raw` (`AUTOTILE_ID_BASE * n + pattern`) from its image
/// `texture` with its top-left at `(screen_x, screen_y)`.
///
/// The image holds [`AUTOTILE_ROWS`] rows of one tile each, and one column
/// per animation frame. The four decimal digits of the pattern pick, for the
/// top-left, top-right, bottom-left and bottom-right quarter in that order,
/// the row that quarter is cut from (digits above 4 read as 4). Each quarter
/// keeps its own position within the tile.
pub fn render_autotile(
    dest: &mut FrameBuffer,
    texture: &Texture,
    raw: u32,
    screen_x: i32,
    screen_y: i32,
    tile_size: u32,
    frame_index: u32,
) {
    let half = tile_size / 2;
    let offset = i32::try_from(half).unwrap_or(i32::MAX);
    let Some(quarters) = autotile_quarters(texture, raw, tile_size, frame_index) else {
        return;
    };
    for (source, qx, qy) in quarters {
        let dx = if qx == 0 { 0 } else { offset };
        let dy = if qy == 0 { 0 } else { offset };
        texture.blit_rect(
            dest,
            screen_x.saturating_add(dx),
            screen_y.saturating_add(dy),
            source,
        );
    }
}

/// The four quarters of the autotile `raw` in `texture`, top-left first: the source rectangle
/// and the quarter's offset `(qx, qy)` inside the tile; `None` when the tile is too small to
/// have quarters.
fn autotile_quarters(
    texture: &Texture,
    raw: u32,
    tile_size: u32,
    frame_index: u32,
) -> Option<[(Rect, u32, u32); 4]> {
    let half = tile_size / 2;
    if half == 0 {
        return None;
    }
    let pattern = raw % AUTOTILE_ID_BASE;
    let row = |divisor: u32| ((pattern / divisor) % 10).min(AUTOTILE_ROWS - 1);
    let frames = (texture.width / tile_size).max(1);
    let frame_x = (frame_index % frames).saturating_mul(tile_size);
    let quarter = |divisor: u32, qx: u32, qy: u32| {
        let source = Rect::new(
            frame_x.saturating_add(qx),
            row(divisor).saturating_mul(tile_size).saturating_add(qy),
            half,
            half,
        );
        (source, qx, qy)
    };
    Some([
        quarter(1000, 0, 0),    // top-left
        quarter(100, half, 0),  // top-right
        quarter(10, 0, half),   // bottom-left
        quarter(1, half, half), // bottom-right
    ])
}

/// True when the four quarters of the autotile `raw` are fully opaque and cover the whole tile,
/// so that nothing drawn under it shows.
fn autotile_covers_tile_opaquely(
    texture: &Texture,
    raw: u32,
    tile_size: u32,
    frame_index: u32,
) -> bool {
    // With an odd size the quarters leave the last row and column uncovered.
    if tile_size == 0 || !tile_size.is_multiple_of(2) {
        return false;
    }
    autotile_quarters(texture, raw, tile_size, frame_index).is_some_and(|quarters| {
        quarters
            .iter()
            .all(|&(source, _, _)| texture.is_rect_opaque(source))
    })
}

/// Column and row ranges of the tiles that intersect the camera's viewport,
/// clipped to a `map_width` x `map_height` tile map.
pub fn visible_tiles(
    camera: &Camera2D,
    tile_size: u32,
    map_width: u32,
    map_height: u32,
) -> (Range<u32>, Range<u32>) {
    let tile = tile_size as f32;
    let axis = |pos: f32, viewport: u32, len: u32| {
        let first = clamp_to_u32(floor_to_i32(pos / tile)).min(len);
        let end = clamp_to_u32(ceil_to_i32((pos + viewport as f32) / tile)).min(len);
        first..end.max(first)
    };
    (
        axis(camera.x, camera.viewport_width, map_width),
        axis(camera.y, camera.viewport_height, map_height),
    )
}

/// Draws the tiles of `layer_index` that pass `filter` and intersect the viewport.
///
/// Empty cells ([`is_empty_tile`]) are skipped; an omitted grid draws base
/// tile 0 on the ground layer. Autotiles are sliced by [`render_autotile`],
/// and skipped when their image is missing. In the non-star pass of the
/// ground layer, base tile 0 is drawn under each autotile that has an image.
pub fn render_layer(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
) {
    render_layer_rows(dest, camera, view, layer_index, filter, None);
}

/// [`render_layer`] limited to the map rows in `only_rows` (all the
/// visible rows for `None`).
pub fn render_layer_rows(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
    only_rows: Option<Range<u32>>,
) {
    let (map, tile_size) = (view.map, view.tile_size);
    if layer_index >= map.layer_count as usize || tile_size == 0 {
        return;
    }
    let Some(layer_start) = (map.width as usize)
        .checked_mul(map.height as usize)
        .and_then(|stride| stride.checked_mul(layer_index))
    else {
        return;
    };

    // Nothing to draw: an omitted grid has no tiles above the ground, and a set without star or
    // triangle tiles has no tile for those passes.
    let tileset = view.tileset;
    let nothing = match filter {
        _ if layer_index > 0 && map.tiles.is_empty() => true,
        StarFilter::StarChipsOnly => !tileset.has_star_tiles(),
        StarFilter::TriangleChipsOnly => !tileset.has_triangle_tiles(),
        StarFilter::StarOnly => !tileset.has_star_tiles() && !tileset.has_triangle_tiles(),
        _ => false,
    };
    if nothing {
        return;
    }
    // Base tile 0 shows through the autotiles of the ground layer, unless it is transparent.
    let ground_source = tile_source_rect(0, tile_size);
    let need_ground_under_autotile = layer_index == 0
        && matches!(filter, StarFilter::NonStarOnly | StarFilter::GroundPass)
        && !view.texture.is_rect_transparent(ground_source);

    let (cols, rows) = visible_tiles(camera, tile_size, map.width, map.height);
    for row in rows {
        if only_rows.as_ref().is_some_and(|only| !only.contains(&row)) {
            continue;
        }
        for col in cols.clone() {
            let cell = row as usize * map.width as usize + col as usize;
            let raw = raw_tile(map, layer_index, layer_start + cell);
            if is_empty_tile(raw, layer_index) {
                continue;
            }
            let slot = MapCollision::tile_slot(raw);
            let above = view.tileset.is_drawn_above_characters(slot);
            let accepted = match filter {
                StarFilter::NonStarOnly => !above,
                StarFilter::StarOnly => above,
                StarFilter::GroundPass => !above && !stopped_below(view, layer_index, cell),
                StarFilter::AfterGroundPass => above || stopped_below(view, layer_index, cell),
                StarFilter::StarChipsOnly => view.tileset.is_star_above(slot),
                StarFilter::TriangleChipsOnly => view.tileset.is_triangle_above(slot),
            };
            if !accepted {
                continue;
            }

            let world_x = col as f32 * tile_size as f32;
            let world_y = row as f32 * tile_size as f32;
            let (screen_x, screen_y) = camera.world_to_screen(world_x, world_y);
            if raw >= AUTOTILE_ID_BASE {
                // Autotile slots are 1-based; their images are 0-based.
                let texture = slot
                    .checked_sub(1)
                    .and_then(|index| view.autotile_textures.get(index))
                    .and_then(Option::as_ref);
                if let Some(texture) = texture {
                    // On the ground, base tile 0 shows through the
                    // autotile's transparent pixels.
                    if need_ground_under_autotile
                        && !autotile_covers_tile_opaquely(
                            texture,
                            raw,
                            tile_size,
                            view.autotile_frame,
                        )
                    {
                        view.texture
                            .blit_rect(dest, screen_x, screen_y, ground_source);
                    }
                    render_autotile(
                        dest,
                        texture,
                        raw,
                        screen_x,
                        screen_y,
                        tile_size,
                        view.autotile_frame,
                    );
                }
            } else {
                let source = tile_source_rect(raw, tile_size);
                view.texture.blit_rect(dest, screen_x, screen_y, source);
            }
        }
    }
}

/// The raw tile at `index` (layer offset plus cell) of `layer`; an omitted
/// grid is base tile 0 on the ground layer.
fn raw_tile(map: &WolfMap, layer: usize, index: usize) -> u32 {
    if map.tiles.is_empty() {
        if layer == 0 { 0 } else { NO_TILE }
    } else {
        map.tiles.get(index).copied().unwrap_or(NO_TILE)
    }
}

/// True when a layer below `layer` holds a star or triangle tile at `cell`,
/// which ends the cell's walk in [`StarFilter::GroundPass`].
fn stopped_below(view: &TileMapView<'_>, layer: usize, cell: usize) -> bool {
    let map = view.map;
    let stride = map.width as usize * map.height as usize;
    (0..layer).any(|below| {
        let raw = raw_tile(map, below, below * stride + cell);
        !is_empty_tile(raw, below)
            && view
                .tileset
                .is_drawn_above_characters(MapCollision::tile_slot(raw))
    })
}

fn clamp_to_u32(value: i32) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::test_support::{
        autotile_color, autotile_texture, solid_tiles_texture, test_map, test_tileset,
    };
    use pretty_assertions::assert_eq;
    use wolf_core::collision::{BASE_TILE_SLOT_OFFSET, BLANK_AUTOTILE_ID, DEFAULT_AUTOTILE_ID};
    use wolf_parsers::tileset::passability::STAR_ABOVE;

    #[test]
    fn eight_column_layout() {
        let cases = [
            (0, (0, 0)),
            (1, (16, 0)),
            (7, (112, 0)),
            (8, (0, 16)),
            (13, (80, 16)),
            (63, (112, 112)),
        ];
        for (id, (x, y)) in cases {
            assert_eq!(
                tile_source_rect(id, 16),
                Rect::new(x, y, 16, 16),
                "tile {id}"
            );
        }
        assert_eq!(tile_source_rect(9, 32), Rect::new(32, 32, 32, 32));
    }

    #[test]
    fn culls_to_the_viewport() {
        let mut camera = Camera2D::new(64, 48);
        assert_eq!(visible_tiles(&camera, 16, 100, 100), (0..4, 0..3));
        // A subpixel offset exposes one more partial tile on each axis.
        camera.x = 8.0;
        camera.y = 20.0;
        assert_eq!(visible_tiles(&camera, 16, 100, 100), (0..5, 1..5));
        // Clipped to the map, including a camera left of / above it.
        camera.x = -40.0;
        camera.y = 1000.0;
        assert_eq!(visible_tiles(&camera, 16, 3, 100), (0..2, 62..66));
        camera.y = 5000.0;
        assert_eq!(visible_tiles(&camera, 16, 3, 100).1, 100..100);
    }

    #[test]
    fn star_filter_separates_passes() {
        // Ground tile 1 (green) at (0, 0), star tile 2 (blue) at (1, 0).
        let map = test_map(2, 1, &[&[1, 2]]);
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(8, 4);

        let mut fb = FrameBuffer::new(8, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(
            fb.get_pixel(0, 0),
            Some(Color::GREEN),
            "non-star drawn in pass 1"
        );
        assert_eq!(
            fb.get_pixel(4, 0),
            Some(Color::BLACK),
            "star skipped in pass 1"
        );

        let mut fb = FrameBuffer::new(8, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
        assert_eq!(
            fb.get_pixel(0, 0),
            Some(Color::BLACK),
            "non-star skipped in pass 3"
        );
        assert_eq!(
            fb.get_pixel(4, 0),
            Some(Color::BLUE),
            "star drawn in pass 3"
        );
    }

    #[test]
    fn triangle_tiles_are_drawn_in_the_star_pass() {
        // Tile 3 (red) carries the sample game's tree-canopy flags: the ▲
        // attribute plus passability from the layer below (0x300).
        let map = test_map(1, 1, &[&[3]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 3] = 0x300;
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(4, 4);
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK), "skipped in pass 1");
        render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "drawn in pass 3");
    }

    #[test]
    fn the_passes_split_each_cell_at_its_first_star_tile() {
        // One cell: plain green, star blue, plain red. Pass 0 takes the
        // green layer only; the rest takes the star and the red above it.
        let map = test_map(1, 1, &[&[1], &[2], &[3]]);
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(4, 4);
        let drawn = |filter| {
            let mut fb = FrameBuffer::new(4, 4);
            (0..3).for_each(|layer| render_layer(&mut fb, &camera, &view, layer, filter));
            fb.get_pixel(0, 0)
        };
        assert_eq!(drawn(StarFilter::GroundPass), Some(Color::GREEN));
        assert_eq!(drawn(StarFilter::AfterGroundPass), Some(Color::RED));
    }

    /// The color of each quarter of a `tile`-sized tile drawn at the origin,
    /// sampled at the quarter's top-left pixel, in digit order: TL, TR, BL, BR.
    fn quarters(fb: &FrameBuffer, tile: u32) -> [Color; 4] {
        let half = tile / 2;
        [(0, 0), (half, 0), (0, half), (half, half)].map(|(x, y)| fb.get_pixel(x, y).unwrap())
    }

    /// The colors [`quarters`] reads when each quarter, in digit order, comes
    /// from the given row of frame 0.
    fn rows_of_frame_0(rows: [u32; 4]) -> [Color; 4] {
        [0, 1, 2, 3].map(|q| autotile_color(0, rows[q as usize], q))
    }

    #[test]
    fn autotile_digits_pick_each_quarters_row() {
        let texture = autotile_texture(4, 1);
        // TL from row 1, TR from row 2, BL from row 3, BR from row 4.
        let mut fb = FrameBuffer::new(4, 4);
        render_autotile(&mut fb, &texture, 3 * AUTOTILE_ID_BASE + 1234, 0, 0, 4, 0);
        assert_eq!(
            quarters(&fb, 4),
            [
                autotile_color(0, 1, 0),
                autotile_color(0, 2, 1),
                autotile_color(0, 3, 2),
                autotile_color(0, 4, 3),
            ]
        );
        // Each quarter is a full 2 x 2 block from its own source quarter.
        assert_eq!(fb.get_pixel(1, 1), Some(autotile_color(0, 1, 0)));
        assert_eq!(fb.get_pixel(3, 3), Some(autotile_color(0, 4, 3)));
        // 0000 is the outer corner; digits above 4 read as the solid center.
        render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 9, 0, 0, 4, 0);
        let expected = [0, 0, 0, 4];
        for (quarter, color) in quarters(&fb, 4).into_iter().enumerate() {
            let q = u32::try_from(quarter).unwrap();
            assert_eq!(
                color,
                autotile_color(0, expected[quarter], q),
                "quarter {q}"
            );
        }
    }

    #[test]
    fn autotile_edges_follow_the_digit_order() {
        // A top edge (2244) runs the horizontal strip across both top
        // quarters; a left edge (1414) runs the vertical strip down both left
        // quarters. The sample game's ponds store their edges this way.
        let texture = autotile_texture(4, 1);
        let mut fb = FrameBuffer::new(4, 4);
        render_autotile(&mut fb, &texture, 4 * AUTOTILE_ID_BASE + 2244, 0, 0, 4, 0);
        assert_eq!(quarters(&fb, 4), rows_of_frame_0([2, 2, 4, 4]));
        render_autotile(&mut fb, &texture, 4 * AUTOTILE_ID_BASE + 1414, 0, 0, 4, 0);
        assert_eq!(quarters(&fb, 4), rows_of_frame_0([1, 4, 1, 4]));
    }

    #[test]
    fn autotile_frames_advance_and_wrap() {
        let texture = autotile_texture(4, 3);
        for (frame, column) in [(0, 0), (1, 1), (2, 2), (3, 0), (7, 1)] {
            let mut fb = FrameBuffer::new(4, 4);
            render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 4444, 0, 0, 4, frame);
            assert_eq!(
                quarters(&fb, 4),
                [0, 1, 2, 3].map(|q| autotile_color(column, 4, q)),
                "frame {frame}"
            );
        }
        // An image narrower than one tile is treated as a single frame.
        let narrow = Texture::from_rgba(2, 20, vec![Color::RED; 40]).unwrap();
        let mut fb = FrameBuffer::new(4, 4);
        render_autotile(&mut fb, &narrow, AUTOTILE_ID_BASE + 4444, 0, 0, 4, 5);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(
            fb.get_pixel(2, 0),
            Some(Color::BLACK),
            "clipped to the image"
        );
    }

    #[test]
    fn autotile_is_clipped_and_placed_on_screen() {
        let texture = autotile_texture(4, 1);
        let mut fb = FrameBuffer::new(4, 4);
        // Shifted up-left by 2: only the bottom-right quarter is visible.
        render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE + 4444, -2, -2, 4, 0);
        assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(0, 4, 3)));
        assert_eq!(fb.get_pixel(2, 2), Some(Color::BLACK));
        // Far off-screen positions and a tile too small to halve draw nothing.
        let mut fb = FrameBuffer::new(4, 4);
        render_autotile(
            &mut fb,
            &texture,
            AUTOTILE_ID_BASE,
            i32::MAX,
            i32::MIN,
            4,
            0,
        );
        render_autotile(&mut fb, &texture, AUTOTILE_ID_BASE, 0, 0, 1, 0);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn layers_draw_autotiles_by_slot() {
        // Ground: autotile 1 (solid center), autotile 2 (outer corner), and
        // autotile 3, which has no image.
        let map = test_map(
            3,
            1,
            &[&[
                2 * AUTOTILE_ID_BASE + 4444,
                3 * AUTOTILE_ID_BASE + 1,
                4 * AUTOTILE_ID_BASE + 4444,
            ]],
        );
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let autotiles = [
            Some(autotile_texture(4, 2)),
            Some(autotile_texture(4, 1)),
            None,
        ];
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &autotiles,
            autotile_frame: 1,
            tile_size: 4,
        };
        let mut fb = FrameBuffer::new(12, 4);
        render_layer(
            &mut fb,
            &Camera2D::new(12, 4),
            &view,
            0,
            StarFilter::NonStarOnly,
        );
        // Autotile 1 is image 0 (2 frames: frame 1), autotile 2 is image 1.
        assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(1, 4, 0)));
        assert_eq!(fb.get_pixel(4, 0), Some(autotile_color(0, 0, 0)));
        assert_eq!(fb.get_pixel(7, 3), Some(autotile_color(0, 1, 3)));
        assert_eq!(fb.get_pixel(8, 0), Some(Color::BLACK), "no image: skipped");
    }

    #[test]
    fn ground_autotiles_are_drawn_over_base_tile_zero() {
        // One-frame autotile image: the left half of every tile is
        // transparent, the right half red.
        let half_clear = Texture::from_rgba(
            4,
            AUTOTILE_ROWS * 4,
            (0..AUTOTILE_ROWS * 4 * 4)
                .map(|i| {
                    if i % 4 < 2 {
                        Color::TRANSPARENT
                    } else {
                        Color::RED
                    }
                })
                .collect(),
        )
        .unwrap();
        // Autotiles 1, 3 and 4 have that image, autotile 2 has none;
        // autotile 3 is a star tile.
        let mut tileset = test_tileset();
        tileset.passability_flags[3] = STAR_ABOVE;
        let texture = solid_tiles_texture(4);
        let autotiles = [
            Some(half_clear.clone()),
            None,
            Some(half_clear.clone()),
            Some(half_clear),
        ];
        let camera = Camera2D::new(12, 4);
        let render = |map: &WolfMap, layer: usize, filter: StarFilter| {
            let view = TileMapView {
                map,
                tileset: &tileset,
                texture: &texture,
                autotile_textures: &autotiles,
                autotile_frame: 0,
                tile_size: 4,
            };
            let mut fb = FrameBuffer::new(12, 4);
            render_layer(&mut fb, &camera, &view, layer, filter);
            [0, 2, 4, 6, 8, 10].map(|x| fb.get_pixel(x, 0).unwrap())
        };

        // Ground: autotile 1, autotile 2 (no image), the star autotile 3.
        // Layer 1: autotile 4, nothing, the star autotile 3.
        let map = test_map(
            3,
            1,
            &[
                &[
                    2 * AUTOTILE_ID_BASE + 4444,
                    3 * AUTOTILE_ID_BASE + 4444,
                    4 * AUTOTILE_ID_BASE + 4444,
                ],
                &[
                    5 * AUTOTILE_ID_BASE + 4444,
                    NO_TILE,
                    4 * AUTOTILE_ID_BASE + 4444,
                ],
            ],
        );
        let (b, r, w) = (Color::BLACK, Color::RED, Color::WHITE);
        assert_eq!(
            render(&map, 0, StarFilter::NonStarOnly),
            [w, r, b, b, b, b],
            "ground pass: underlay only under an autotile with an image"
        );
        assert_eq!(
            render(&map, 0, StarFilter::StarOnly),
            [b, b, b, b, b, r],
            "star pass: no underlay"
        );
        assert_eq!(
            render(&map, 1, StarFilter::NonStarOnly),
            [b, r, b, b, b, b],
            "upper layer: no underlay"
        );
        assert_eq!(
            render(&map, 1, StarFilter::StarOnly),
            [b, b, b, b, b, r],
            "upper layer star pass: no underlay"
        );
    }

    #[test]
    fn star_autotiles_are_drawn_in_the_star_pass() {
        let map = test_map(1, 1, &[&[2 * AUTOTILE_ID_BASE + 4444]]);
        let mut tileset = test_tileset();
        tileset.passability_flags[1] = STAR_ABOVE;
        let texture = solid_tiles_texture(4);
        let autotiles = [Some(autotile_texture(4, 1))];
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &autotiles,
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(4, 4);
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        render_layer(&mut fb, &camera, &view, 0, StarFilter::StarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(autotile_color(0, 4, 0)));
    }

    #[test]
    fn unpainted_autotile_cells_are_transparent_above_the_ground() {
        // Ground: base tile 1 (green), the blank chip, autotile 1's solid
        // center and one of its edges (real tiles on this layer). Layer 1:
        // autotile 1 in three patterns (transparent there) and autotile 2.
        let map = test_map(
            4,
            1,
            &[
                &[
                    1,
                    BLANK_AUTOTILE_ID,
                    2 * AUTOTILE_ID_BASE + 4444,
                    2 * AUTOTILE_ID_BASE + 1414,
                ],
                &[
                    DEFAULT_AUTOTILE_ID,
                    BLANK_AUTOTILE_ID,
                    AUTOTILE_ID_BASE + 2244,
                    3 * AUTOTILE_ID_BASE + 4444,
                ],
            ],
        );
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let autotiles = [Some(autotile_texture(4, 1)), Some(autotile_texture(4, 2))];
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &autotiles,
            autotile_frame: 1,
            tile_size: 4,
        };
        let camera = Camera2D::new(16, 4);
        let mut fb = FrameBuffer::new(16, 4);
        render_layer(&mut fb, &camera, &view, 1, StarFilter::NonStarOnly);
        let drawn: Vec<_> = (0..16)
            .filter(|&x| fb.get_pixel(x, 0) != Some(Color::BLACK))
            .collect();
        assert_eq!(drawn, vec![12, 13, 14, 15], "only autotile 2 on layer 1");
        assert_eq!(fb.get_pixel(12, 0), Some(autotile_color(1, 4, 0)));

        let mut fb = FrameBuffer::new(16, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
        assert_eq!(
            fb.get_pixel(4, 0),
            Some(Color::BLACK),
            "100000 is never drawn"
        );
        assert_eq!(fb.get_pixel(8, 0), Some(autotile_color(0, 4, 0)));
        assert_eq!(fb.get_pixel(12, 0), Some(autotile_color(0, 1, 0)));
    }

    #[test]
    fn skips_empty_cells_and_autotiles_without_an_image() {
        // Upper layer: 0 and -1 are empty; autotile 2 has no image.
        let map = test_map(3, 1, &[&[1, 1, 1], &[0, NO_TILE, 3 * AUTOTILE_ID_BASE]]);
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let mut fb = FrameBuffer::new(12, 4);
        render_layer(
            &mut fb,
            &Camera2D::new(12, 4),
            &view,
            1,
            StarFilter::NonStarOnly,
        );
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));

        // Out-of-range layers and a zero tile size draw nothing.
        render_layer(
            &mut fb,
            &Camera2D::new(12, 4),
            &view,
            2,
            StarFilter::NonStarOnly,
        );
        let zero = TileMapView {
            tile_size: 0,
            ..view
        };
        render_layer(
            &mut fb,
            &Camera2D::new(12, 4),
            &zero,
            0,
            StarFilter::NonStarOnly,
        );
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn omitted_grid_draws_base_tile_zero_on_the_ground_layer() {
        let mut map = test_map(2, 1, &[&[0, 0], &[0, 0]]);
        map.tiles.clear();
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(8, 4);
        let mut fb = FrameBuffer::new(8, 4);
        render_layer(&mut fb, &camera, &view, 1, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(7, 3), Some(Color::WHITE));
    }

    #[test]
    fn draws_relative_to_the_camera() {
        let map = test_map(2, 1, &[&[1, 3]]);
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let mut camera = Camera2D::new(4, 4);
        camera.x = 2.0;
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        // Half of tile 1 (green), then half of tile 3 (red).
        let row: Vec<_> = (0..4).map(|x| fb.get_pixel(x, 0).unwrap()).collect();
        assert_eq!(
            row,
            vec![Color::GREEN, Color::GREEN, Color::RED, Color::RED]
        );
    }

    /// What the ground layer drew before the shortcut: base tile 0, then every autotile.
    fn ground_with_base_tile_zero_always(
        view: &TileMapView<'_>,
        camera: &Camera2D,
        size: (u32, u32),
    ) -> FrameBuffer {
        let mut fb = FrameBuffer::new(size.0, size.1);
        let tile = view.tile_size;
        for col in 0..view.map.width {
            let (x, y) = camera.world_to_screen((col * tile) as f32, 0.0);
            let raw = view.map.tiles[col as usize];
            if raw >= AUTOTILE_ID_BASE {
                view.texture
                    .blit_rect(&mut fb, x, y, tile_source_rect(0, tile));
                let slot = MapCollision::tile_slot(raw);
                if let Some(Some(texture)) = view.autotile_textures.get(slot - 1) {
                    render_autotile(&mut fb, texture, raw, x, y, tile, view.autotile_frame);
                }
            }
        }
        fb
    }

    #[test]
    fn base_tile_zero_is_skipped_only_under_opaque_autotiles() {
        let half_clear = |tile: u32| {
            Texture::from_rgba(
                tile,
                AUTOTILE_ROWS * tile,
                (0..AUTOTILE_ROWS * tile * tile)
                    .map(|i| {
                        if i % tile < tile / 2 {
                            Color::TRANSPARENT
                        } else {
                            Color::RED
                        }
                    })
                    .collect(),
            )
            .unwrap()
        };
        let translucent = |tile: u32| {
            Texture::from_rgba(
                tile,
                AUTOTILE_ROWS * tile,
                vec![Color::rgba(255, 0, 0, 128); (AUTOTILE_ROWS * tile * tile) as usize],
            )
            .unwrap()
        };
        for tile in [4, 5] {
            let opaque = autotile_texture(tile, 1);
            // Whether the shortcut may hold: opaque quarters over an even tile only.
            for (name, texture, covers) in [
                ("opaque", opaque, tile % 2 == 0),
                ("half clear", half_clear(tile), false),
                ("translucent", translucent(tile), false),
            ] {
                assert_eq!(
                    autotile_covers_tile_opaquely(&texture, 2 * AUTOTILE_ID_BASE + 4321, tile, 0),
                    covers,
                    "{name} at tile size {tile}"
                );
                let map = test_map(
                    2,
                    1,
                    &[&[2 * AUTOTILE_ID_BASE + 4321, 2 * AUTOTILE_ID_BASE + 1]],
                );
                let tileset = test_tileset();
                let ground = solid_tiles_texture(tile);
                let autotiles = [Some(texture)];
                let view = TileMapView {
                    map: &map,
                    tileset: &tileset,
                    texture: &ground,
                    autotile_textures: &autotiles,
                    autotile_frame: 0,
                    tile_size: tile,
                };
                let camera = Camera2D::new(2 * tile, tile);
                let mut fb = FrameBuffer::new(2 * tile, tile);
                render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
                assert_eq!(
                    fb,
                    ground_with_base_tile_zero_always(&view, &camera, (2 * tile, tile)),
                    "{name} at tile size {tile}"
                );
            }
        }
    }

    #[test]
    fn a_transparent_base_tile_zero_is_never_drawn_under_autotiles() {
        // The image's first tile is clear: nothing for the autotile's holes to show.
        let mut ground = solid_tiles_texture(4);
        for y in 0..4 {
            for x in 0..4 {
                ground.pixels[(y * ground.width + x) as usize] = Color::TRANSPARENT;
            }
        }
        let hole = Texture::from_rgba(
            4,
            AUTOTILE_ROWS * 4,
            vec![Color::TRANSPARENT; (AUTOTILE_ROWS * 16) as usize],
        )
        .unwrap();
        let map = test_map(1, 1, &[&[2 * AUTOTILE_ID_BASE + 4444]]);
        let tileset = test_tileset();
        let autotiles = [Some(hole)];
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &ground,
            autotile_textures: &autotiles,
            autotile_frame: 0,
            tile_size: 4,
        };
        let mut fb = FrameBuffer::new(4, 4);
        render_layer(
            &mut fb,
            &Camera2D::new(4, 4),
            &view,
            0,
            StarFilter::NonStarOnly,
        );
        assert_eq!(fb, FrameBuffer::new(4, 4));
    }

    #[test]
    fn passes_without_their_tiles_or_layers_draw_nothing() {
        // No star or triangle in the set: those passes draw nothing, tiles 1 and 2 are still
        // drawn by the others.
        let mut plain = test_tileset();
        plain.passability_flags.fill(0);
        let map = test_map(2, 1, &[&[1, 2]]);
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &plain,
            texture: &texture,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: 4,
        };
        let camera = Camera2D::new(8, 4);
        for filter in [
            StarFilter::StarOnly,
            StarFilter::StarChipsOnly,
            StarFilter::TriangleChipsOnly,
        ] {
            let mut fb = FrameBuffer::new(8, 4);
            render_layer(&mut fb, &camera, &view, 0, filter);
            assert_eq!(fb, FrameBuffer::new(8, 4), "{filter:?}");
        }
        let mut fb = FrameBuffer::new(8, 4);
        render_layer(&mut fb, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
        assert_eq!(fb.get_pixel(4, 0), Some(Color::BLUE));
        // A map that omits its tiles has only the ground layer: base tile 0.
        let empty = WolfMap {
            tiles: Vec::new(),
            layer_count: 2,
            ..test_map(2, 1, &[&[0, 0]])
        };
        let view = TileMapView {
            map: &empty,
            ..view
        };
        let mut upper = FrameBuffer::new(8, 4);
        render_layer(&mut upper, &camera, &view, 1, StarFilter::NonStarOnly);
        assert_eq!(upper, FrameBuffer::new(8, 4));
        let mut ground = FrameBuffer::new(8, 4);
        render_layer(&mut ground, &camera, &view, 0, StarFilter::NonStarOnly);
        assert_eq!(ground.get_pixel(0, 0), Some(Color::WHITE));
    }
}
