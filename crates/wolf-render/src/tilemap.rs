//! Tilemap drawing: 8-column base tileset layout, viewport culling, and
//! star-attribute pass filtering.

use std::ops::Range;

use wolf_core::MapCollision;
use wolf_core::collision::AUTOTILE_ID_BASE;
use wolf_parsers::{WolfMap, WolfTileSet};

use crate::camera::{Camera2D, ceil_to_i32, floor_to_i32};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};

/// Base tileset images are 8 tiles wide.
pub const BASE_TILESET_COLUMNS: u32 = 8;

/// Map tile ID marking an empty cell on any layer (-1 stored as `u32`).
const NO_TILE: u32 = u32::MAX;

/// Which tiles a layer pass draws, by the tileset's star (drawn-above) attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarFilter {
    /// Ground, walls and low decorations, drawn under characters.
    NonStarOnly,
    /// Roofs, canopies and archways, drawn over characters.
    StarOnly,
}

impl StarFilter {
    fn accepts(self, is_star: bool) -> bool {
        match self {
            Self::NonStarOnly => !is_star,
            Self::StarOnly => is_star,
        }
    }
}

/// A map together with the assets needed to draw it.
#[derive(Debug, Clone, Copy)]
pub struct TileMapView<'a> {
    pub map: &'a WolfMap,
    pub tileset: &'a WolfTileSet,
    /// The base tileset image, [`BASE_TILESET_COLUMNS`] tiles wide.
    pub texture: &'a Texture,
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
/// Empty cells (-1, and 0 above the ground layer) are skipped; an omitted grid
/// draws base tile 0 on the ground layer. Autotiles are not drawn yet.
pub fn render_layer(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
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

    let (cols, rows) = visible_tiles(camera, tile_size, map.width, map.height);
    for row in rows {
        for col in cols.clone() {
            let cell = row as usize * map.width as usize + col as usize;
            let raw = if map.tiles.is_empty() {
                if layer_index == 0 { 0 } else { NO_TILE }
            } else {
                map.tiles
                    .get(layer_start + cell)
                    .copied()
                    .unwrap_or(NO_TILE)
            };
            if raw == NO_TILE || (layer_index > 0 && raw == 0) || raw >= AUTOTILE_ID_BASE {
                continue;
            }
            let is_star = view.tileset.is_star_above(MapCollision::tile_slot(raw));
            if !filter.accepts(is_star) {
                continue;
            }

            let world_x = col as f32 * tile_size as f32;
            let world_y = row as f32 * tile_size as f32;
            let (screen_x, screen_y) = camera.world_to_screen(world_x, world_y);
            let source = tile_source_rect(raw, tile_size);
            view.texture.blit_rect(dest, screen_x, screen_y, source);
        }
    }
}

fn clamp_to_u32(value: i32) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::test_support::{solid_tiles_texture, test_map, test_tileset};
    use pretty_assertions::assert_eq;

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
    fn skips_empty_cells_and_autotiles() {
        // Upper layer: 0 and -1 are empty; an autotile is not drawn yet.
        let map = test_map(3, 1, &[&[1, 1, 1], &[0, NO_TILE, 2 * AUTOTILE_ID_BASE]]);
        let tileset = test_tileset();
        let texture = solid_tiles_texture(4);
        let view = TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &texture,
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
}
