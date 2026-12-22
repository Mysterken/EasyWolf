use std::collections::HashMap;
use wolf_core::compat::PictureBox;

use pretty_assertions::assert_eq;
use wolf_core::picture::{
    AttachOp, PictureAction, PictureAttach, PictureChange, PictureCommand, PictureSource,
};

use super::*;
use crate::color::Color;
use crate::entity::RenderEntity;
use crate::framebuffer::FrameBuffer;
use crate::picture::{InlineImages, PictureLayer, PictureOrder, PictureSlot};
use crate::scene::{PictureStack, Scene, render_scene_stacked};
use crate::test_support::{bitmap_fonts, solid_tiles_texture, test_map, test_tileset};
use crate::texture::Texture;
use crate::tilemap::TileMapView;

const TILE: u32 = 8;
const PLAYER: Color = Color::rgb(200, 0, 200);
const RED: Color = Color::rgb(250, 10, 10);
const BLUE: Color = Color::rgb(10, 10, 250);

fn show(pictures: &mut Pictures, id: i32, file: &str, change: PictureChange) {
    pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File(file.to_owned()),
            change,
        },
    });
}

fn at(x: i32, y: i32) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        ..PictureChange::default()
    }
}

fn attach(pictures: &mut Pictures, owner: RouteTarget, id: i32, layer: i32, no_map_zoom: bool) {
    pictures.attachments_mut().apply(
        owner,
        PictureAttach {
            picture: id,
            op: AttachOp::from_layer(layer),
            no_map_zoom,
        },
    );
}

fn solid(width: u32, height: u32, color: Color) -> Texture {
    Texture::from_rgba(width, height, vec![color; (width * height) as usize]).unwrap()
}

/// A character standing on tile `(x, y)`, drawing nothing.
fn character(x: f32, y: f32, lift: f32) -> RenderEntity<'static> {
    RenderEntity::anchor_only(x * TILE as f32, y * TILE as f32, lift)
}

fn view(camera: &Camera2D, zoom: ((i32, i32), i32)) -> AttachView<'_> {
    AttachView {
        camera,
        tile_size: TILE,
        zoom,
    }
}

#[test]
fn a_picture_is_placed_at_the_characters_feet_relative_to_the_camera() {
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, "a", at(5, -10));
    attach(&mut pictures, RouteTarget::Event(3), 1, 0, false);
    let mut camera = Camera2D::new(64, 64);
    camera.x = 8.0;
    let entities = [character(2.0, 3.0, 0.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Event(3)],
        &view(&camera, ((0, 0), 100)),
    );
    assert!(placed.excludes(1), "drawn in the character pass");
    let behind = placed.behind(0);
    assert_eq!(behind.len(), 1);
    // Anchor (16 - 8 + 4, 24 + 8) = (12, 32), plus the picture's own position.
    assert_eq!((behind[0].1.look.x, behind[0].1.look.y), (17, 22));
    assert!(placed.front(0).is_empty());
}

#[test]
fn the_ground_layer_ignores_the_lift_and_the_others_take_it() {
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, "a", at(0, 0));
    show(&mut pictures, 2, "a", at(0, 0));
    attach(&mut pictures, RouteTarget::Hero, 1, -1, false);
    attach(&mut pictures, RouteTarget::Hero, 2, 1, false);
    let camera = Camera2D::new(64, 64);
    let entities = [character(1.0, 1.0, 6.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, ((0, 0), 100)),
    );
    assert_eq!(placed.under()[0].1.look.y, 16, "on the ground");
    assert_eq!(placed.front(0)[0].1.look.y, 10, "lifted with the character");
}

#[test]
fn the_picture_layer_projects_the_anchor_and_scales_with_the_map_zoom() {
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, "a", at(3, -4));
    show(&mut pictures, 2, "a", at(3, -4));
    attach(&mut pictures, RouteTarget::Hero, 1, 2, false);
    attach(&mut pictures, RouteTarget::Hero, 2, 2, true);
    let camera = Camera2D::new(64, 64);
    let entities = [character(1.0, 1.0, 0.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, ((10, 6), 200)),
    );
    // Anchor (12, 16) moved by the zoom: 12 + (12 - 10) = 14, 16 + (16 - 6) = 26.
    assert!(!placed.excludes(1), "drawn in its own slot");
    let zoomed = placed.placed(1).unwrap();
    assert_eq!((zoomed.look.x, zoomed.look.y), (20, 18));
    assert_eq!(
        (zoomed.look.zoom_width, zoomed.look.zoom_height),
        (200, 200)
    );
    assert!(!zoomed.link_to_scroll);
    let fixed = placed.placed(2).unwrap();
    assert_eq!((fixed.look.x, fixed.look.y), (17, 22));
    assert_eq!((fixed.look.zoom_width, fixed.look.zoom_height), (100, 100));
}

#[test]
fn free_transform_corners_are_scaled_and_moved_to_the_anchor() {
    let mut pictures = Pictures::new();
    let corners = [(-2, -2), (2, -2), (-2, 2), (2, 2)];
    show(
        &mut pictures,
        1,
        "a",
        PictureChange {
            free_transform: Some(corners),
            ..at(0, 0)
        },
    );
    attach(&mut pictures, RouteTarget::Hero, 1, 2, false);
    let camera = Camera2D::new(64, 64);
    let entities = [character(1.0, 1.0, 0.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, ((12, 16), 150)),
    );
    let look = placed.placed(1).unwrap().look;
    // The anchor (12, 16) is the zoom's center: it stays, and the corners grow by 1.5.
    assert_eq!(
        look.free_transform,
        Some([(9, 13), (15, 13), (9, 19), (15, 19)])
    );
}

#[test]
fn a_zoom_in_places_character_pass_pictures_at_the_zoomed_anchor() {
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, "a", at(-2, -4));
    show(&mut pictures, 2, "a", at(-2, -4));
    attach(&mut pictures, RouteTarget::Hero, 1, 1, false);
    attach(&mut pictures, RouteTarget::Hero, 2, 1, true);
    let camera = Camera2D::new(64, 64);
    let entities = [character(1.0, 1.0, 0.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, ((0, 0), 200)),
    );
    let front = placed.front(0);
    // The anchor (12, 16) moves to (24, 32), as the character does; the character pass is
    // drawn straight at its zoomed places, so the offset and size are doubled here.
    assert_eq!((front[0].1.look.x, front[0].1.look.y), (20, 24));
    assert_eq!(front[0].1.look.zoom_width, 200);
    // Not scaled: its own offset and size from the zoomed anchor.
    assert_eq!((front[1].1.look.x, front[1].1.look.y), (22, 28));
    assert_eq!(front[1].1.look.zoom_width, 100);
}

#[test]
fn slots_are_ordered_by_z_order_then_id_and_missing_characters_draw_nothing() {
    let mut pictures = Pictures::new();
    for id in [1, 2, 3] {
        show(&mut pictures, id, "a", at(0, 0));
    }
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Effect(wolf_core::picture_effect::PictureEffect::ZOrder(5)),
    });
    attach(&mut pictures, RouteTarget::Hero, 1, 0, false);
    attach(&mut pictures, RouteTarget::Hero, 2, 0, false);
    attach(&mut pictures, RouteTarget::Event(9), 3, 0, false);
    let camera = Camera2D::new(64, 64);
    let entities = [character(1.0, 1.0, 0.0)];
    let placed = AttachedPictures::place(
        &pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, ((0, 0), 100)),
    );
    let ids: Vec<i32> = placed.behind(0).iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [2, 1]);
    assert!(
        placed.excludes(3),
        "a character pass picture of no character is not drawn"
    );
}

/// The frame of the scene tests: a 4 x 4 map of green ground, the hero on tile (1, 1) and the
/// pictures `pictures` of the textures `red` and `blue`, drawn in the Ver 2 order.
fn render_with(pictures: &Pictures, zoom: Option<((i32, i32), i32)>) -> FrameBuffer {
    let map = test_map(4, 4, &[&[1; 16]]);
    let tileset = test_tileset();
    let tiles = solid_tiles_texture(TILE);
    let sheet = solid(3 * TILE, 4 * TILE, PLAYER);
    let player = wolf_core::Player::new(1, 1);
    let entities = [RenderEntity::player(&player, &sheet, TILE)];
    let camera = Camera2D::new(4 * TILE, 4 * TILE);
    let percent = zoom.map_or(100, |(_, percent)| percent);
    let center = zoom.map_or((0, 0), |(center, _)| center);
    let placed = AttachedPictures::place(
        pictures,
        &entities,
        &[RouteTarget::Hero],
        &view(&camera, (center, percent)),
    );
    let fonts = bitmap_fonts();
    let textures = HashMap::from([
        ("red".to_owned(), solid(2, 2, RED)),
        ("blue".to_owned(), solid(2, 2, BLUE)),
    ]);
    let images = InlineImages::new();
    let layer = PictureLayer {
        fonts: &fonts,
        pictures,
        textures: &textures,
        images: &images,
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::AfterScene,
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: Some(&placed),
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
    };
    let scene = Scene {
        tilemap: TileMapView {
            map: &map,
            tileset: &tileset,
            texture: &tiles,
            autotile_textures: &[],
            autotile_frame: 0,
            tile_size: TILE,
            map_loop: (false, false),
        },
        entities: &entities,
        panorama: None,
        mask: None,
        fog: None,
        character_pictures: Some(layer),
    };
    let mut fb = FrameBuffer::new(4 * TILE, 4 * TILE);
    let mut draw = |frame: &mut FrameBuffer, slot: PictureSlot| layer.draw(frame, slot);
    let mut stack = PictureStack {
        pictures: &mut draw,
        zoom,
        bilinear_zoom: false,
    };
    render_scene_stacked(&mut fb, &camera, &scene, Color::BLACK, &mut stack);
    fb
}

#[test]
fn behind_and_in_front_pictures_sandwich_their_character() {
    let mut pictures = Pictures::new();
    // The hero covers (8..16, 8..16); its anchor is (12, 16).
    show(&mut pictures, 1, "red", at(-5, -2));
    show(&mut pictures, 2, "blue", at(-1, -2));
    attach(&mut pictures, RouteTarget::Hero, 1, 0, false);
    attach(&mut pictures, RouteTarget::Hero, 2, 1, false);
    let fb = render_with(&pictures, None);
    assert_eq!(fb.get_pixel(7, 14), Some(RED), "behind, past the sprite");
    assert_eq!(fb.get_pixel(8, 14), Some(PLAYER), "the sprite covers it");
    assert_eq!(fb.get_pixel(11, 14), Some(BLUE), "in front of the sprite");
    // Neither is drawn at its own position (`(-5, -2)` and `(-1, -2)` are off screen, so
    // look at the screen-space slot: nothing of them at the origin).
    let mut plain = Pictures::new();
    show(&mut plain, 1, "red", at(0, 0));
    attach(&mut plain, RouteTarget::Event(4), 1, 0, false);
    let fb = render_with(&plain, None);
    assert_ne!(fb.get_pixel(0, 0), Some(RED), "left out of its own slot");
}

#[test]
fn a_picture_layer_attachment_keeps_its_slot_and_follows_the_character() {
    let mut pictures = Pictures::new();
    show(&mut pictures, -150_000, "red", at(2, 0));
    attach(&mut pictures, RouteTarget::Hero, -150_000, 2, false);
    let fb = render_with(&pictures, None);
    // Drawn in the slot above the characters, at the anchor plus its position.
    assert_eq!(fb.get_pixel(14, 16), Some(RED));
    assert_ne!(fb.get_pixel(2, 0), Some(RED));
}

#[test]
fn a_zoomed_in_map_scales_attached_pictures_unless_told_not_to() {
    let mut pictures = Pictures::new();
    show(&mut pictures, 1, "blue", at(-2, -4));
    attach(&mut pictures, RouteTarget::Hero, 1, 1, false);
    let fb = render_with(&pictures, Some(((0, 0), 200)));
    // Anchor (12, 16) -> (24, 32): the picture at (24 - 4, 32 - 8), 4 x 4.
    assert_eq!(fb.get_pixel(20, 24), Some(BLUE));
    assert_eq!(fb.get_pixel(23, 27), Some(BLUE));
    assert_eq!(fb.get_pixel(24, 28), Some(PLAYER));
    let mut fixed = Pictures::new();
    show(&mut fixed, 1, "blue", at(-2, -4));
    attach(&mut fixed, RouteTarget::Hero, 1, 1, true);
    let fb = render_with(&fixed, Some(((0, 0), 200)));
    // Not scaled: at (24 - 2, 32 - 4), 2 x 2.
    assert_eq!(fb.get_pixel(22, 28), Some(BLUE));
    assert_eq!(fb.get_pixel(23, 29), Some(BLUE));
    assert_eq!(fb.get_pixel(21, 27), Some(PLAYER));
    assert_eq!(fb.get_pixel(24, 30), Some(PLAYER));
}
