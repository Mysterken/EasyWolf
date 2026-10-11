//! Three-pass scene compositing.

use wolf_core::Player;

use crate::camera::Camera2D;
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::sprite::draw_player;
use crate::texture::Texture;
use crate::tilemap::{StarFilter, TileMapView, render_layer};

/// Everything drawn in one frame.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    pub tilemap: TileMapView<'a>,
    pub player: &'a Player,
    /// The player's 3 x 4 character sheet.
    pub player_texture: &'a Texture,
}

/// Renders a full frame: clear, non-star tiles of every layer, the player,
/// then star tiles of every layer over it.
pub fn render_scene(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
) {
    framebuffer.clear(clear_color);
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
    draw_player(
        framebuffer,
        camera,
        scene.player,
        scene.player_texture,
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
    use crate::test_support::{solid_tiles_texture, test_map, test_tileset};
    use pretty_assertions::assert_eq;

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
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            player: &player,
            player_texture: &sheet,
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
    fn clears_before_drawing() {
        // Only an empty (-1) cell: nothing but the clear color is drawn.
        let map = test_map(1, 1, &[&[u32::MAX]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(5, 5); // off-screen
        let sheet = player_sheet();
        let scene = Scene {
            tilemap: TileMapView {
                map: &map,
                tileset: &tileset,
                texture: &tiles,
                autotile_textures: &[],
                autotile_frame: 0,
                tile_size: TILE,
            },
            player: &player,
            player_texture: &sheet,
        };
        let mut fb = FrameBuffer::new(TILE, TILE);
        fb.clear(Color::RED);
        let clear = Color::rgb(1, 2, 3);
        render_scene(&mut fb, &Camera2D::new(TILE, TILE), &scene, clear);
        assert!(fb.pixels.iter().all(|&p| p == clear));
    }
}
