//! Three-pass scene compositing.

use crate::camera::Camera2D;
use crate::color::Color;
use crate::entity::{RenderEntity, render_entities};
use crate::fog::{Fog, render_fog};
use crate::framebuffer::FrameBuffer;
use crate::panorama::{Panorama, render_panorama};
use crate::tilemap::{StarFilter, TileMapView, render_layer};
use crate::zoom::{apply_map_zoom, zoom_layer};

/// Everything drawn in one frame.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    pub tilemap: TileMapView<'a>,
    /// The player and visible map events, in any order: they are drawn
    /// depth-sorted ([`crate::entity::depth_sorted`]).
    pub entities: &'a [RenderEntity<'a>],
    /// Drawn over the clear color, beneath every tile.
    pub panorama: Option<Panorama<'a>>,
    /// Drawn last, over every tile and character.
    pub fog: Option<Fog<'a>>,
}

/// Renders a full frame: clear, the panorama, non-star tiles of every layer, the entities
/// in depth order, then star tiles of every layer over them.
pub fn render_scene(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
) {
    clear_and_panorama(framebuffer, camera, scene, clear_color);
    draw_ground(framebuffer, camera, scene);
    draw_above_ground(framebuffer, camera, scene);
    draw_fog(framebuffer, scene);
}

/// The fog, the last thing of the map scene (Game.exe draws it after the
/// last tile layer). It is never zoomed with the map: the zoomed path
/// draws it over the zoomed layers.
fn draw_fog(framebuffer: &mut FrameBuffer, scene: &Scene<'_>) {
    if let Some(fog) = &scene.fog {
        render_fog(framebuffer, fog);
    }
}

/// The clear color and the panorama.
fn clear_and_panorama(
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
}

/// Tile layer 0, but for its star tiles.
fn draw_ground(framebuffer: &mut FrameBuffer, camera: &Camera2D, scene: &Scene<'_>) {
    render_layer(
        framebuffer,
        camera,
        &scene.tilemap,
        0,
        StarFilter::NonStarOnly,
    );
}

/// The other layers, the characters, then the star tiles of every layer.
fn draw_above_ground(framebuffer: &mut FrameBuffer, camera: &Camera2D, scene: &Scene<'_>) {
    let layers = scene.tilemap.map.layer_count as usize;
    for layer in 1..layers {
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

/// Tile pass 0: every layer, per cell, up to the first star or triangle tile.
fn draw_ground_pass(framebuffer: &mut FrameBuffer, camera: &Camera2D, scene: &Scene<'_>) {
    for layer in 0..scene.tilemap.map.layer_count as usize {
        render_layer(
            framebuffer,
            camera,
            &scene.tilemap,
            layer,
            StarFilter::GroundPass,
        );
    }
}

/// The characters, then what pass 0 left of every layer.
fn draw_after_ground_pass(framebuffer: &mut FrameBuffer, camera: &Camera2D, scene: &Scene<'_>) {
    render_entities(
        framebuffer,
        camera,
        scene.entities,
        scene.tilemap.texture,
        scene.tilemap.tile_size,
    );
    for layer in 0..scene.tilemap.map.layer_count as usize {
        render_layer(
            framebuffer,
            camera,
            &scene.tilemap,
            layer,
            StarFilter::AfterGroundPass,
        );
    }
}

/// What the host draws inside the scene's passes, which no tile or
/// character covers, and the map zoom those passes take.
/// Game.exe's legacy picture order draws pictures between the background,
/// tile pass 0 and the characters; the zoom scales the map layers and the
/// characters but not those pictures.
pub struct SceneInsets<'a> {
    /// After the clear and the panorama, before tile pass 0.
    pub behind_ground: &'a mut dyn FnMut(&mut FrameBuffer),
    /// After tile pass 0, before the characters and the rest of the tiles.
    pub over_ground: &'a mut dyn FnMut(&mut FrameBuffer),
    /// The map zoom, `(center, percent)`; none, or 100 %, draws the map as
    /// it is.
    pub zoom: Option<((i32, i32), i32)>,
}

/// [`render_scene`] in Game.exe's legacy order, with `insets` drawn at their
/// points. The ground is tile pass 0: per cell, every layer up to
/// the first star or triangle tile, so the layers of the tiles under the
/// `over_ground` inset are not just layer 0. The rest is the characters and
/// what pass 0 left. The panorama, the ground and the rest are zoomed one
/// by one and the insets drawn between them, so the zoom never scales an
/// inset.
pub fn render_scene_with(
    framebuffer: &mut FrameBuffer,
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    insets: &mut SceneInsets<'_>,
) {
    let zoom = insets.zoom.filter(|&(_, percent)| percent != 100);
    clear_and_panorama(framebuffer, camera, scene, clear_color);
    let Some((center, percent)) = zoom else {
        (insets.behind_ground)(framebuffer);
        draw_ground_pass(framebuffer, camera, scene);
        (insets.over_ground)(framebuffer);
        draw_after_ground_pass(framebuffer, camera, scene);
        draw_fog(framebuffer, scene);
        return;
    };
    apply_map_zoom(framebuffer, center, percent);
    (insets.behind_ground)(framebuffer);
    let mut layer = FrameBuffer::new(framebuffer.width, framebuffer.height);
    for (index, draw) in [draw_ground_pass, draw_after_ground_pass]
        .into_iter()
        .enumerate()
    {
        layer.clear(Color::TRANSPARENT);
        draw(&mut layer, camera, scene);
        zoom_layer(&mut layer, center, percent, Color::TRANSPARENT);
        composite(framebuffer, &layer);
        if index == 0 {
            (insets.over_ground)(framebuffer);
        }
    }
    draw_fog(framebuffer, scene);
}

/// `layer` over `dest`, pixel by pixel.
fn composite(dest: &mut FrameBuffer, layer: &FrameBuffer) {
    for y in 0..layer.height {
        for x in 0..layer.width {
            if let Some(color) = layer.get_pixel(x, y) {
                dest.blend_pixel(
                    i32::try_from(x).unwrap_or(i32::MAX),
                    i32::try_from(y).unwrap_or(i32::MAX),
                    color,
                );
            }
        }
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
            fog: None,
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

    /// The ground/player/star scene of `composites_ground_player_and_overhead_star`
    /// with a fog of one pixel adding `(10, 0, 0)`.
    fn fogged(draw: impl FnOnce(&mut FrameBuffer, &Camera2D, &Scene<'_>)) -> FrameBuffer {
        let map = test_map(2, 2, &[&[1, 1, 1, 1], &[0, 0, 0, 4]]);
        let tileset = test_tileset();
        let tiles = solid_tiles_texture(TILE);
        let player = Player::new(1, 1);
        let sheet = player_sheet();
        let entities = [RenderEntity::player(&player, &sheet, TILE)];
        let mist = Texture::from_rgba(1, 1, vec![Color::rgb(10, 0, 0)]).unwrap();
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
            fog: Some(Fog {
                texture: &mist,
                shift: (0, 0),
                blend: wolf_core::FogBlend::Add,
                alpha: 255,
            }),
        };
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        draw(&mut fb, &Camera2D::new(2 * TILE, 2 * TILE), &scene);
        fb
    }

    fn assert_fog_over_everything(fb: &FrameBuffer) {
        // Over the ground, the player (bottom half) and the star tile
        // (top half) alike.
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(10, 255, 0)));
        assert_eq!(fb.get_pixel(5, 6), Some(Color::rgb(210, 0, 200)));
        assert_eq!(fb.get_pixel(4, 4), Some(Color::rgb(10, 0, 255)));
    }

    #[test]
    fn the_fog_is_drawn_over_the_tiles_and_the_characters() {
        let fb = fogged(|fb, camera, scene| render_scene(fb, camera, scene, Color::BLACK));
        assert_fog_over_everything(&fb);
    }

    #[test]
    fn the_fog_is_drawn_last_in_the_layered_order_too() {
        let fb = fogged(|fb, camera, scene| {
            let mut nothing = |_: &mut FrameBuffer| {};
            let mut also_nothing = |_: &mut FrameBuffer| {};
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut nothing,
                    over_ground: &mut also_nothing,
                    zoom: None,
                },
            );
        });
        assert_fog_over_everything(&fb);
    }

    #[test]
    fn the_fog_is_drawn_over_the_picture_insets() {
        let fb = fogged(|fb, camera, scene| {
            let mut behind = |dest: &mut FrameBuffer| dest.set_pixel(0, 0, Color::rgb(0, 0, 90));
            let mut over = |dest: &mut FrameBuffer| dest.set_pixel(1, 0, Color::rgb(0, 0, 80));
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut behind,
                    over_ground: &mut over,
                    zoom: None,
                },
            );
        });
        // The inset behind the ground is covered by it; the one over the
        // ground shows, with the fog on it.
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(10, 255, 0)));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::rgb(10, 0, 80)));
    }

    #[test]
    fn the_fog_is_drawn_over_a_zoomed_map_without_being_zoomed() {
        let fb = fogged(|fb, camera, scene| {
            let mut nothing = |_: &mut FrameBuffer| {};
            let mut also_nothing = |_: &mut FrameBuffer| {};
            render_scene_with(
                fb,
                camera,
                scene,
                Color::BLACK,
                &mut SceneInsets {
                    behind_ground: &mut nothing,
                    over_ground: &mut also_nothing,
                    zoom: Some(((TILE as i32, TILE as i32), 200)),
                },
            );
        });
        // A one-pixel fog is the same everywhere: every pixel took it.
        assert!(fb.pixels.iter().all(|p| p.r >= 10));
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
            fog: None,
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
            fog: None,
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
        let mut entities = event_entities(&events, &[], |_| Some(0), &textures, &[], TILE, false);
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
            fog: None,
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

    /// The test floor: 4 x 4 pixels of green, a player at tile `(1, 1)` and a
    /// camera showing the whole map; `insets` are drawn into it.
    fn inset_scene(
        map_layers: &[&[u32]],
        zoom: Option<((i32, i32), i32)>,
        mut behind: impl FnMut(&mut FrameBuffer),
        mut over: impl FnMut(&mut FrameBuffer),
    ) -> FrameBuffer {
        let map = test_map(2, 2, map_layers);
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
            fog: None,
        };
        let mut fb = FrameBuffer::new(2 * TILE, 2 * TILE);
        render_scene_with(
            &mut fb,
            &Camera2D::new(2 * TILE, 2 * TILE),
            &scene,
            Color::BLACK,
            &mut SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom,
            },
        );
        fb
    }

    fn paint(color: Color) -> impl FnMut(&mut FrameBuffer) {
        move |fb| {
            for y in 0..fb.height {
                for x in 0..fb.width {
                    fb.set_pixel(x as i32, y as i32, color);
                }
            }
        }
    }

    fn nothing(_: &mut FrameBuffer) {}

    #[test]
    fn a_picture_over_the_ground_is_under_the_characters() {
        // The UTF-8 3.x game's -1825 over tile (13, 11): the event standing there is
        // drawn after it, so it shows through an opaque picture.
        let fb = inset_scene(&[&[1; 4]], None, nothing, paint(Color::RED));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "covers the ground");
        assert_eq!(fb.get_pixel(5, 6), Some(PLAYER), "the player is over it");
    }

    #[test]
    fn a_picture_behind_the_ground_is_covered_by_tile_layer_0() {
        // Tile 5 is transparent: the picture shows there only.
        let fb = inset_scene(&[&[5, 1, 1, 1]], None, paint(Color::RED), nothing);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::GREEN));
    }

    #[test]
    fn every_plain_layer_is_under_the_picture() {
        // Tile pass 0 draws all the priority 0 tiles of every layer before
        // a legacy picture: the red tile on layer 1 is covered.
        let gray = Color::rgb(9, 9, 9);
        let fb = inset_scene(&[&[1; 4], &[3, 0, 0, 0]], None, nothing, paint(gray));
        assert_eq!(fb.get_pixel(0, 0), Some(gray));
        assert_eq!(fb.get_pixel(TILE, 0), Some(gray));
    }

    #[test]
    fn a_star_tile_ends_the_cells_walk_in_pass_0() {
        // Layer 0 holds star tiles (blue) at (0, 0) and (1, 0); layer 1 a
        // plain red tile above the first. Both cells wait for the pass
        // after the characters, the red tile over its star tile; the plain
        // ground of the bottom row stays under the picture.
        let gray = Color::rgb(9, 9, 9);
        let fb = inset_scene(&[&[2, 2, 1, 1], &[3, 0, 0, 0]], None, nothing, paint(gray));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED), "above the star");
        assert_eq!(fb.get_pixel(TILE, 0), Some(Color::BLUE), "star tile");
        assert_eq!(fb.get_pixel(0, TILE), Some(gray), "plain ground");
    }

    #[test]
    fn the_map_zoom_does_not_scale_the_pictures_in_the_scene() {
        // 200 % around the top-left corner: the ground is enlarged, the
        // inset's marker pixel at (1, 1) stays one pixel.
        let marker = Color::rgb(9, 8, 7);
        let mut stamp = |fb: &mut FrameBuffer| fb.set_pixel(1, 1, marker);
        let fb = inset_scene(&[&[1; 4]], Some(((0, 0), 200)), nothing, &mut stamp);
        assert_eq!(fb.get_pixel(1, 1), Some(marker));
        assert_eq!(fb.get_pixel(2, 2), Some(Color::GREEN), "not enlarged");
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
    }

    #[test]
    fn the_map_zoom_scales_the_ground_and_the_characters() {
        // 200 % around (0, 0): the player's 4 x 4 sprite at (4, 4) is an 8 x 8
        // one at (8, 8), off the 8 x 8 screen; the ground fills it and the
        // zoomed player is not visible at (5, 6).
        let fb = inset_scene(&[&[1; 4]], Some(((0, 0), 200)), nothing, nothing);
        assert_eq!(fb.get_pixel(5, 6), Some(Color::GREEN));
        // Zoomed around the player's own corner instead, it is enlarged.
        let fb = inset_scene(&[&[1; 4]], Some(((4, 4), 200)), nothing, nothing);
        assert_eq!(fb.get_pixel(7, 7), Some(PLAYER));
        assert_eq!(fb.get_pixel(3, 3), Some(Color::GREEN));
    }
}
