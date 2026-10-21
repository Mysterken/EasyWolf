//! Three-pass scene compositing.

use crate::camera::Camera2D;
use crate::color::Color;
use crate::entity::{RenderEntity, render_entities};
use crate::framebuffer::FrameBuffer;
use crate::panorama::{Panorama, render_panorama};
use crate::tilemap::{StarFilter, TileMapView, render_layer};

/// Everything drawn in one frame.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    pub tilemap: TileMapView<'a>,
    /// The player and visible map events, in any order: they are drawn
    /// depth-sorted ([`crate::entity::depth_sorted`]).
    pub entities: &'a [RenderEntity<'a>],
    /// Drawn over the clear color, beneath every tile.
    pub panorama: Option<Panorama<'a>>,
}

/// Renders a full frame: clear, the panorama, non-star tiles of every layer, the entities
/// in depth order, then star tiles of every layer over them.
pub fn render_scene(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
) {
    framebuffer.clear(clear_color);
    if let Some(panorama) = &scene.panorama {
        render_panorama(
            framebuffer,
            panorama.texture,
            camera.x,
            camera.y,
            panorama.accum.0,
            panorama.accum.1,
            panorama.scroll_flag,
        );
    }
    let layers = scene.tilemap.map.layer_count as usize;

    for layer in 0..layers {
        render_layer(
            framebuffer,
            camera,
            &scene.tilemap,
            layer,
            StarFilter::NonStarOnly,
        );
    }
    render_entities(
        framebuffer,
        camera,
        scene.entities,
        scene.tilemap.texture,
        scene.tilemap.tile_size,
    );
    for layer in 0..layers {
        render_layer(
            framebuffer,
            camera,
            &scene.tilemap,
            layer,
            StarFilter::StarOnly,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::event_entities;
    use crate::test_support::{solid_tiles_texture, test_event, test_map, test_page, test_tileset};
    use crate::texture::Texture;
    use pretty_assertions::assert_eq;
    use std::collections::HashMap;
    use wolf_core::Player;

    const TILE: u32 = 4;
    const PLAYER: Color = Color::rgb(200, 0, 200);

    /// A 3 x 4 sheet of 4 x 4 frames, all `PLAYER`.
    fn player_sheet() -> Texture {
        let size = 3 * TILE * 4 * TILE;
        Texture::from_rgba(3 * TILE, 4 * TILE, vec![PLAYER; size as usize]).unwrap()
    }

    #[test]
    fn composites_ground_player_and_overhead_star() {
        // 2 x 2 ground of tile 1 (green). Layer 2 holds star tile 4 (blue, top
        // half only) at (1, 1), where the player stands.
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[0, 0, 0, 4]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            entities: &entities,
            panorama: None,
        };
        let camera = Camera2D::new(2 * TILE, 2 * TILE);
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        render_scene(&mut fb, &camera, &scene, Color::BLACK);

        // Ground everywhere the player and star are not.
        for (x, y) in [(0, 0), (7, 0), (0, 7), (3, 3)] {
            assert_eq!(
                fb.get_pixel(x, y),
                Some(Color::GREEN),
                "ground at ({x}, {y})"
            );
        }
        // The player covers the ground in the bottom half of tile (1, 1)...
        assert_eq!(fb.get_pixel(5, 6), Some(PLAYER));
        assert_eq!(fb.get_pixel(7, 7), Some(PLAYER));
        // ...and the star tile is drawn over the player in the top half.
        assert_eq!(fb.get_pixel(4, 4), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(7, 5), Some(Color::BLUE));
    }

    #[test]
    fn the_panorama_shows_through_transparent_ground_and_is_covered_by_tiles() {
        // Tile 5 is transparent, tile 1 green: the panorama fills only the
        // transparent cell and is cleared away by nothing else.
        let map = test_map(2, 1, &[&[5, 1]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let backdrop = Texture::from_rgba(1, 1, vec![Color::RED]).unwrap();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            entities: &[],
            panorama: Some(Panorama {
                texture: &backdrop,
                accum: (0.0, 0.0),
                scroll_flag: 1,
            }),
        };
        let mut fb = FrameBuffer::new(2 * TILE, TILE);
        render_scene(
            &mut fb,
            &Camera2D::new(2 * TILE, TILE),
            &scene,
            Color::BLACK,
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::GREEN));
    }

    #[test]
    fn clears_before_drawing() {
        // Only an empty (-1) cell: nothing but the clear color is drawn.
        let map = test_map(1, 1, &[&[u32::MAX]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(5, 5); // off-screen
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            entities: &entities,
            panorama: None,
        };
        let mut fb = FrameBuffer::new(TILE, TILE);
        fb.clear(Color::RED);
        let clear = Color::rgb(1, 2, 3);
        render_scene(&mut fb, &Camera2D::new(TILE, TILE), &scene, clear);
        assert!(fb.pixels.iter().all(|&p| p == clear));
    }

    #[test]
    fn events_sit_between_ground_and_overhead_passes() {
        // 3 x 2 ground of tile 1 (green); layer 2 holds star tile 2 (blue) at
        // (2, 1). An NPC with 4 x 8 frames stands at (0, 1), so its head
        // covers tile (0, 0), where the player stands. A red tile event
        // stands under the star tile; an event without a graphic at (1, 1).
        let map = test_map(3, 2, &[&[1; 6], &[0, 0, 0, 0, 0, 2]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let npc_color = Color::rgb(10, 20, 30);
        let mut textures = HashMap::new();
        textures.insert(
            "CharaChip/Npc.png".to_owned(),
            Texture::from_rgba(12, 32, vec![npc_color; 12 * 32]).unwrap(),
        );
        let events = [
            test_event(0, 0, 1, vec![test_page(-1, "CharaChip/Npc.png")]),
            test_event(1, 2, 1, vec![test_page(3, "")]),
            test_event(2, 1, 1, vec![test_page(-1, "")]),
        ];
        let player = Player::new(0, 0);
        let sheet = player_sheet();
        let mut entities =
            event_entities(&events, &[], |_| Some(0), &textures, &[], TILE, 0, false);
        assert_eq!(entities.len(), 2, "the blank page is skipped");
        entities.push(RenderEntity::player(&player, &sheet, TILE));
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            entities: &entities,
            panorama: None,
        };
        let mut fb = FrameBuffer::new(3 * TILE, 2 * TILE);
        render_scene(
            &mut fb,
            &Camera2D::new(3 * TILE, 2 * TILE),
            &scene,
            Color::BLACK,
        );

        // The NPC, lower on screen, is drawn over the player on tile (0, 0).
        assert_eq!(fb.get_pixel(1, 1), Some(npc_color));
        assert_eq!(fb.get_pixel(2, 6), Some(npc_color));
        // The tile event covers the ground but not the star tile above it.
        assert_eq!(fb.get_pixel(9, 5), Some(Color::BLUE));
        // The event without a graphic leaves the ground visible.
        assert_eq!(fb.get_pixel(5, 5), Some(Color::GREEN));
    }
}
