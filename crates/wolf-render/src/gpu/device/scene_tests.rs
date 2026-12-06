//! Offscreen parity of the scene translators: a whole map scene (panorama, autotiles, star and
//! triangle tiles, characters with shadows, bush feet and tints, fog) and picture layers
//! (stretched, mirrored, tinted, blended, bilinear, rotated, free-transform), each drawn by the
//! CPU rasterizer and by the GPU from [`SceneQuads`]. Skips without a `wgpu` adapter.

use std::collections::HashMap;

use wolf_core::collision::{AUTOTILE_ID_BASE, BASE_TILE_SLOT_OFFSET};
use wolf_core::fog::FogBlend;
use wolf_core::picture::{
    BlendMode, PictureAction, PictureChange, PictureCommand, PictureSource, Pictures,
};
use wolf_parsers::tileset::passability::{STAR_ABOVE, TRIANGLE_ABOVE};

use super::tests::{assert_close, patterned, renderer};
use super::*;
use crate::camera::Camera2D;
use crate::entity::{EntityGraphic, RenderEntity, Shadow};
use crate::fog::Fog;
use crate::gpu::key::TextureKey;
use crate::gpu::scene::SceneQuads;
use crate::panorama::Panorama;
use crate::picture::{InlineImages, PictureLayer, PictureOrder, PictureSlot};
use crate::scene::{PictureStack, Scene, render_scene, render_scene_stacked};
use crate::sprite::{SheetFacing, SheetLayout};
use crate::test_support::{bitmap_fonts, test_map, test_tileset};
use crate::texture::Texture;

const TILE: u32 = 16;
pub(super) const FRAME: (u32, u32) = (160, 128);
const CLEAR: Color = Color::rgb(12, 34, 56);

fn tileset() -> wolf_parsers::WolfTileSet {
    let mut tileset = test_tileset();
    // Base tile 5 is a triangle tile, autotile 3 a star.
    tileset.passability_flags[BASE_TILE_SLOT_OFFSET + 5] = TRIANGLE_ABOVE;
    tileset.passability_flags[3] = STAR_ABOVE;
    tileset
}

fn entity<'a>(sheet: &'a Texture, (x, y): (f32, f32)) -> RenderEntity<'a> {
    RenderEntity {
        world_x: x * TILE as f32,
        world_y: y * TILE as f32,
        graphic: EntityGraphic::Sheet {
            texture: sheet,
            column: 1,
            facing: SheetFacing::default(),
        },
        opacity: u8::MAX,
        tint: [0; 3],
        lift: 0.0,
        shadow: None,
        diagonal_sprites: false,
        pattern_count: 3,
        layout: SheetLayout::Normal,
        idle: true,
        walk_animation: true,
        bush: false,
        masked: false,
        blend: BlendMode::Normal,
        above_characters: false,
        pass_through: false,
        overlays: None,
    }
}

pub(super) struct Assets {
    tiles: Texture,
    autotiles: Vec<Option<Texture>>,
    sheet: Texture,
    shadow: Texture,
    panorama: Texture,
    fog: Texture,
    map: wolf_parsers::WolfMap,
    tileset: wolf_parsers::WolfTileSet,
}

pub(super) fn assets() -> Assets {
    let ground: Vec<u32> = (0..10 * 8)
        .map(|i| [0, 1, 3, 2 * AUTOTILE_ID_BASE + 1234][i % 4])
        .collect();
    let middle: Vec<u32> = (0..10 * 8)
        .map(|i| match i % 7 {
            0 => 5,
            1 => 2,
            2 => 3 * AUTOTILE_ID_BASE + 4321,
            3 => 6,
            _ => 0,
        })
        .collect();
    let top: Vec<u32> = (0..10 * 8)
        .map(|i| if i % 5 == 0 { 4 } else { 0 })
        .collect();
    Assets {
        tiles: patterned(8 * TILE, 2 * TILE, 11),
        autotiles: vec![
            None,
            Some(patterned(3 * TILE, 5 * TILE, 12)),
            Some(patterned(TILE * 2, 5 * TILE, 13)),
        ],
        sheet: patterned(3 * 24, 4 * 32, 14),
        shadow: patterned(3 * 24, 4 * 32, 15),
        panorama: patterned(48, 40, 16),
        fog: patterned(40, 24, 17),
        map: test_map(10, 8, &[&ground, &middle, &top]),
        tileset: tileset(),
    }
}

pub(super) fn entities(assets: &Assets) -> Vec<RenderEntity<'_>> {
    let mut walker = entity(&assets.sheet, (2.0, 3.0));
    walker.shadow = Some(Shadow {
        texture: &assets.shadow,
        height: 12,
    });
    let mut bushed = entity(&assets.sheet, (5.0, 2.0));
    bushed.bush = true;
    bushed.opacity = 220;
    let mut tinted = entity(&assets.sheet, (7.0, 4.5));
    tinted.tint = [-90, 40, 255];
    tinted.lift = 6.0;
    let mut tile = entity(&assets.sheet, (3.0, 6.0));
    tile.graphic = EntityGraphic::Tile(9);
    tile.tint = [30, -30, 0];
    vec![walker, bushed, tinted, tile]
}

pub(super) fn scene<'a>(assets: &'a Assets, entities: &'a [RenderEntity<'a>]) -> Scene<'a> {
    Scene {
        tilemap: crate::tilemap::TileMapView {
            map: &assets.map,
            tileset: &assets.tileset,
            texture: &assets.tiles,
            autotile_textures: &assets.autotiles,
            autotile_frame: 1,
            tile_size: TILE,
            map_loop: (false, false),
        },
        entities,
        panorama: Some(Panorama {
            texture: &assets.panorama,
            accum: (7.0, -3.0),
            scroll_flag: 2,
        }),
        mask: None,
        fog: Some(Fog {
            texture: &assets.fog,
            origin: (0, 0),
            shift: (5, -9),
            blend: FogBlend::Normal,
            alpha: 150,
        }),
        character_pictures: None,
    }
}

pub(super) fn camera() -> Camera2D {
    let mut camera = Camera2D::new(FRAME.0, FRAME.1);
    camera.x = 9.0;
    camera.y = -5.0;
    camera
}

#[test]
fn a_map_scene_matches_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let assets = assets();
    let entities = entities(&assets);
    let scene = scene(&assets, &entities);
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    render_scene(&mut cpu, &camera(), &scene, CLEAR);
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    SceneQuads::new(&mut list, &mut keys).scene(&camera(), &scene, FRAME);
    gpu.render(&list, FRAME);
    assert_close(&gpu.read_back().unwrap(), &cpu, 2);
}

/// The scene of [`scene`] on a map that loops on `loops`, without the panorama and the fog (which
/// do not depend on the map's edges).
fn looping_scene<'a>(
    assets: &'a Assets,
    entities: &'a [RenderEntity<'a>],
    loops: (bool, bool),
) -> Scene<'a> {
    let mut scene = scene(assets, entities);
    scene.tilemap.map_loop = loops;
    scene.panorama = None;
    scene.fog = None;
    scene
}

#[test]
fn a_looping_map_scene_wraps_its_tiles_and_characters_like_the_cpu() {
    // The 10 x 8 map is the frame's size.
    let map_size = ((10 * TILE) as f32, (8 * TILE) as f32);
    let assets = assets();
    // On the CPU, a whole map left of and below the map shows the map itself.
    let plain_entities = entities(&assets);
    let mut plain = FrameBuffer::new(FRAME.0, FRAME.1);
    let origin = Camera2D::new(FRAME.0, FRAME.1);
    let unlooped = looping_scene(&assets, &plain_entities, (false, false));
    render_scene(&mut plain, &origin, &unlooped, CLEAR);
    let mut copy = Camera2D::new(FRAME.0, FRAME.1);
    copy.x = -map_size.0;
    copy.y = map_size.1;
    let mut wrapped = entities(&assets);
    crate::entity::wrap_into_view(&mut wrapped, &copy, map_size, (true, true));
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    render_scene(
        &mut cpu,
        &copy,
        &looping_scene(&assets, &wrapped, (true, true)),
        CLEAR,
    );
    assert_eq!(cpu, plain);
    // Across both edges at once, the GPU draws what the CPU does.
    let Some(mut gpu) = renderer() else { return };
    let mut across = Camera2D::new(FRAME.0, FRAME.1);
    across.x = -41.0;
    across.y = 70.0;
    let mut wrapped = entities(&assets);
    crate::entity::wrap_into_view(&mut wrapped, &across, map_size, (true, true));
    let scene = looping_scene(&assets, &wrapped, (true, true));
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    render_scene(&mut cpu, &across, &scene, CLEAR);
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    SceneQuads::new(&mut list, &mut keys).scene(&across, &scene, FRAME);
    gpu.render(&list, FRAME);
    assert_close(&gpu.read_back().unwrap(), &cpu, 2);
}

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

/// Axis-aligned pictures: every one of them must match within the blend unit's rounding.
fn axis_pictures() -> Pictures {
    let mut pictures = Pictures::default();
    show(&mut pictures, 1, "a", at(5, 5));
    show(
        &mut pictures,
        2,
        "a",
        PictureChange {
            zoom_width: Some(150),
            zoom_height: Some(-120),
            color: Some([100, 60, 150]),
            ..at(30, 40)
        },
    );
    show(
        &mut pictures,
        3,
        "b",
        PictureChange {
            blend: Some(BlendMode::Add),
            opacity: Some(180),
            ..at(60, 10)
        },
    );
    show(
        &mut pictures,
        4,
        "b",
        PictureChange {
            blend: Some(BlendMode::Multiply),
            zoom_width: Some(-80),
            ..at(90, 50)
        },
    );
    show(
        &mut pictures,
        5,
        "a",
        PictureChange {
            blend: Some(BlendMode::Subtract),
            divisions: Some((2, 2)),
            pattern: Some(3),
            zoom_width: Some(250),
            zoom_height: Some(170),
            ..at(10, 70)
        },
    );
    show(
        &mut pictures,
        6,
        "b",
        PictureChange {
            color: Some([200, 200, 30]),
            opacity: Some(90),
            ..at(-7, 100)
        },
    );
    pictures
}

/// Rotated and free-transform pictures: affine quads.
fn affine_pictures() -> Pictures {
    let mut pictures = Pictures::default();
    show(
        &mut pictures,
        1,
        "a",
        PictureChange {
            angle: Some(900),
            ..at(40, 40)
        },
    );
    show(
        &mut pictures,
        2,
        "b",
        PictureChange {
            angle: Some(1800),
            zoom_width: Some(200),
            ..at(110, 40)
        },
    );
    show(
        &mut pictures,
        3,
        "a",
        PictureChange {
            free_transform: Some([(70, 70), (130, 80), (60, 120), (140, 125)]),
            ..at(0, 0)
        },
    );
    show(
        &mut pictures,
        4,
        "b",
        PictureChange {
            angle: Some(300),
            blend: Some(BlendMode::Add),
            ..at(30, 100)
        },
    );
    pictures
}

fn picture_textures() -> HashMap<String, Texture> {
    HashMap::from([
        ("a".to_owned(), patterned(20, 16, 21)),
        ("b".to_owned(), patterned(17, 23, 22)),
    ])
}

const SLOTS: [PictureSlot; 9] = [
    PictureSlot::BehindGround,
    PictureSlot::OverGround,
    PictureSlot::UnderneathAll,
    PictureSlot::AbovePanorama,
    PictureSlot::AboveBaseTiles,
    PictureSlot::AboveCharacters,
    PictureSlot::AboveStars,
    PictureSlot::AfterScene,
    PictureSlot::AfterWindows,
];

/// The pictures drawn by the CPU and the GPU over the clear color: (gpu, cpu).
fn draw_both(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    bilinear: bool,
) -> (FrameBuffer, FrameBuffer) {
    let fonts = bitmap_fonts();
    let textures = picture_textures();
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
        bilinear,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
    };
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    cpu.clear(CLEAR);
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    let mut quads = SceneQuads::new(&mut list, &mut keys);
    for slot in SLOTS {
        layer.draw(&mut cpu, slot);
        assert!(
            quads.pictures(&layer, slot, FRAME).is_empty(),
            "file pictures only"
        );
    }
    gpu.render(&list, FRAME);
    (gpu.read_back().unwrap(), cpu)
}

#[test]
fn stretched_mirrored_tinted_and_blended_pictures_match_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let (on_gpu, on_cpu) = draw_both(&mut gpu, &axis_pictures(), false);
    assert_close(&on_gpu, &on_cpu, 2);
}

#[test]
fn bilinear_stretches_clamp_to_the_cell_like_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let (on_gpu, on_cpu) = draw_both(&mut gpu, &axis_pictures(), true);
    assert_close(&on_gpu, &on_cpu, 2);
}

#[test]
fn over_bright_pictures_draw_their_excess_as_an_additive_pass_like_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let mut pictures = Pictures::default();
    // Color 108 / 100 / 103 % is brightness 275 / 255 / 262: above 255 in two channels.
    for (id, blend, opacity, (x, y)) in [
        (1, BlendMode::Multiply, 255, (5, 5)),
        (2, BlendMode::Subtract, 255, (60, 5)),
        (3, BlendMode::Add, 255, (110, 5)),
        (4, BlendMode::Normal, 140, (5, 60)),
        (5, BlendMode::Multiply, 140, (60, 60)),
    ] {
        let change = PictureChange {
            color: Some([108, 100, 103]),
            blend: Some(blend),
            opacity: Some(opacity),
            ..at(x, y)
        };
        show(&mut pictures, id, "a", change);
    }
    let (on_gpu, on_cpu) = draw_both(&mut gpu, &pictures, false);
    assert_close(&on_gpu, &on_cpu, 2);
}

/// Pixels of `gpu` more than `tolerance` off `cpu`.
fn pixels_off(gpu: &FrameBuffer, cpu: &FrameBuffer, tolerance: u8) -> usize {
    gpu.pixels
        .iter()
        .zip(&cpu.pixels)
        .filter(|(g, c)| {
            g.r.abs_diff(c.r) > tolerance
                || g.g.abs_diff(c.g) > tolerance
                || g.b.abs_diff(c.b) > tolerance
                || g.a.abs_diff(c.a) > tolerance
        })
        .count()
}

#[test]
fn rotated_and_free_transform_pictures_match_the_cpu_but_for_edge_texels() {
    let Some(mut gpu) = renderer() else { return };
    let (on_gpu, on_cpu) = draw_both(&mut gpu, &affine_pictures(), false);
    // The quads' texel coordinates are interpolated in f32 (the CPU's in f64): a pixel center
    // exactly on a texel or triangle edge may take the neighbouring texel. The quarter turns
    // land on exact coordinates; the 30-degree turn and the free transform have such edges.
    let off = pixels_off(&on_gpu, &on_cpu, 2);
    let total = (FRAME.0 * FRAME.1) as usize;
    assert!(
        off * 200 <= total,
        "{off} of {total} pixels differ (over 0.5 %)"
    );
    eprintln!("affine pictures: {off} of {total} pixels differ by more than 2");
}

#[test]
fn a_stacked_scene_with_pictures_between_its_passes_matches_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let assets = assets();
    let entities = entities(&assets);
    let scene = scene(&assets, &entities);
    let fonts = bitmap_fonts();
    let textures = picture_textures();
    let images = InlineImages::new();
    let mut pictures = axis_pictures();
    // One picture per Ver 2 layer of the scene (IDs by hundred thousands).
    for (i, id) in [0, 100_000, 200_000, 300_000, 400_000]
        .into_iter()
        .enumerate()
    {
        let offset = i32::try_from(i).unwrap() * 20;
        show(&mut pictures, id + 7, "b", at(offset, offset));
    }
    let layer = PictureLayer {
        fonts: &fonts,
        pictures: &pictures,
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
        attached: None,
    };
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    let mut draw = |frame: &mut FrameBuffer, slot: PictureSlot| layer.draw(frame, slot);
    let mut stack = PictureStack {
        pictures: &mut draw,
        zoom: None,
        bilinear_zoom: false,
    };
    render_scene_stacked(&mut cpu, &camera(), &scene, CLEAR, &mut stack);
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    SceneQuads::new(&mut list, &mut keys).stacked(&camera(), &scene, FRAME, &mut |quads, slot| {
        assert!(quads.pictures(&layer, slot, FRAME).is_empty());
    });
    gpu.render(&list, FRAME);
    assert_close(&gpu.read_back().unwrap(), &cpu, 2);
}

/// Pictures attached to the scene's characters (command 290 type 52) in every layer: under the
/// characters, behind and in front of one, and in the picture layer of the Ver 2 order.
fn attached_pictures() -> Pictures {
    use wolf_core::actor::RouteTarget;
    use wolf_core::picture::{AttachOp, PictureAttach};
    let mut pictures = Pictures::default();
    show(&mut pictures, 1, "a", at(-10, -8));
    show(&mut pictures, 2, "b", at(-4, -30));
    show(&mut pictures, 3, "a", at(2, -12));
    show(&mut pictures, -150_000, "b", at(6, 4));
    show(&mut pictures, 5, "b", at(20, 20));
    for (id, owner, layer, no_map_zoom) in [
        (1, RouteTarget::Hero, -1, false),
        (2, RouteTarget::Hero, 0, false),
        (3, RouteTarget::Event(2), 1, true),
        (-150_000, RouteTarget::Event(1), 2, false),
        (5, RouteTarget::Event(3), 2, true),
    ] {
        pictures.attachments_mut().apply(
            owner,
            PictureAttach {
                picture: id,
                op: AttachOp::from_layer(layer),
                no_map_zoom,
            },
        );
    }
    pictures
}

#[test]
fn attached_pictures_are_drawn_with_their_characters_like_the_cpu() {
    use wolf_core::actor::RouteTarget;
    let Some(mut gpu) = renderer() else { return };
    let assets = assets();
    let entities = entities(&assets);
    let owners = [
        RouteTarget::Hero,
        RouteTarget::Event(1),
        RouteTarget::Event(2),
        RouteTarget::Event(3),
    ];
    let fonts = bitmap_fonts();
    let textures = picture_textures();
    let images = InlineImages::new();
    let pictures = attached_pictures();
    for percent in [100, 200, 60] {
        let zoom = ((70, 50), percent);
        let placed = crate::AttachedPictures::place(
            &pictures,
            &entities,
            &owners,
            &crate::AttachView {
                camera: &camera(),
                tile_size: TILE,
                zoom,
            },
        );
        assert!(placed.excludes(2) && !placed.excludes(5));
        let layer = PictureLayer {
            fonts: &fonts,
            pictures: &pictures,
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
        };
        let mut scene = scene(&assets, &entities);
        scene.character_pictures = Some(layer);
        let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
        let mut draw = |frame: &mut FrameBuffer, slot: PictureSlot| layer.draw(frame, slot);
        let mut stack = PictureStack {
            pictures: &mut draw,
            zoom: Some(zoom),
            bilinear_zoom: false,
        };
        render_scene_stacked(&mut cpu, &camera(), &scene, CLEAR, &mut stack);
        layer.draw(&mut cpu, PictureSlot::AfterScene);
        let mut list = DrawList::new(CLEAR);
        let mut keys = TextureKey::of_texture;
        let mut quads = SceneQuads::new(&mut list, &mut keys).map_zoom(Some(zoom), false, FRAME);
        quads.stacked(&camera(), &scene, FRAME, &mut |quads, slot| {
            assert!(quads.pictures(&layer, slot, FRAME).is_empty());
        });
        let mut picture_keys = |_: &str, texture: &Texture| TextureKey::of_texture(texture);
        assert!(
            layer
                .gpu_quads(&mut list, PictureSlot::AfterScene, FRAME, &mut picture_keys)
                .is_empty()
        );
        gpu.render(&list, FRAME);
        assert_close(&gpu.read_back().unwrap(), &cpu, 2);
    }
}

/// The quads of `entities` drawn under a 50 % map zoom that carry the Multiply blend.
fn zoomed_multiply_quads(assets: &Assets, entities: &[RenderEntity<'_>]) -> usize {
    let scene = scene(assets, entities);
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    let mut quads =
        SceneQuads::new(&mut list, &mut keys).map_zoom(Some(((0, 0), 50)), false, FRAME);
    quads.stacked(&camera(), &scene, FRAME, &mut |_, _| {});
    list.commands()
        .iter()
        .filter(|command| {
            matches!(command, Command::Quad(quad) if quad.paint.blend == BlendMode::Multiply)
        })
        .count()
}

#[test]
fn zoomed_entities_carry_their_blend_mode_to_the_quads() {
    let assets = assets();
    let mut entities = entities(&assets);
    assert_eq!(zoomed_multiply_quads(&assets, &entities), 0);
    for entity in &mut entities {
        entity.blend = BlendMode::Multiply;
    }
    assert!(zoomed_multiply_quads(&assets, &entities) > 0);
}
