//! Offscreen parity of the scene translators: a whole map scene (panorama, autotiles, star and
//! triangle tiles, characters with shadows, bush feet and tints, fog) and picture layers
//! (stretched, mirrored, tinted, blended, bilinear, rotated, free-transform), each drawn by the
//! CPU rasterizer and by the GPU from [`SceneQuads`]. Skips without a `wgpu` adapter.

use std::collections::HashMap;
use std::time::Duration;
use wolf_core::compat::PictureBox;

use wolf_core::collision::{AUTOTILE_ID_BASE, BASE_TILE_SLOT_OFFSET, NO_TILE};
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
use crate::gpu::scene::{SceneQuads, SceneTransform, SubpixelDrift};
use crate::gpu::{Filter, Paint, rule_mask};
use crate::panorama::Panorama;
use crate::picture::{InlineImages, PictureLayer, PictureOrder, PictureSlot};
use crate::scene::{PictureStack, Scene, render_scene, render_scene_stacked};
use crate::sprite::{SheetFacing, SheetLayout};
use crate::test_support::{bitmap_fonts, test_map, test_tileset};
use crate::texture::{Rect, Texture};
use crate::transition::{apply_rule_transition, apply_transition};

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
            _ => NO_TILE,
        })
        .collect();
    let top: Vec<u32> = (0..10 * 8)
        .map(|i| if i % 5 == 0 { 4 } else { NO_TILE })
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
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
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
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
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
            pattern_last_cell: true,
            picture_box: PictureBox::default(),
            pma_textures: false,
            centre_sampling: false,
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

/// A `width` x `height` opaque image no pixel of which is [`CLEAR`] and no two neighbors alike.
fn solid(width: u32, height: u32) -> Texture {
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let step = |at: u32| u8::try_from(at % 16).unwrap_or(0) * 12;
            Color::rgb(60 + step(x), 60 + step(y), 200)
        })
        .collect();
    Texture::from_rgba(width, height, pixels).unwrap()
}

/// Opaque tiles and autotiles over a map wider than the frame, and a hero.
fn opaque_assets() -> Assets {
    let ground: Vec<u32> = (0..12 * 8)
        .map(|i| [0, 1, 3, 2 * AUTOTILE_ID_BASE + 1234][i % 4])
        .collect();
    Assets {
        tiles: solid(8 * TILE, 2 * TILE),
        autotiles: (0..3).map(|_| Some(solid(3 * TILE, 5 * TILE))).collect(),
        map: test_map(12, 8, &[&ground]),
        ..assets()
    }
}

/// `scene` seen by a camera at `x`, drawn on a `target` the frame is scaled onto.
fn at_display(
    gpu: &mut GpuRenderer,
    scene: &Scene<'_>,
    (x, target): (f32, (u32, u32)),
    zoom: Option<((i32, i32), i32)>,
) -> FrameBuffer {
    let mut camera = Camera2D::new(FRAME.0, FRAME.1);
    camera.x = x;
    let transform = SceneTransform {
        scale: (
            target.0 as f32 / FRAME.0 as f32,
            target.1 as f32 / FRAME.1 as f32,
        ),
        filter: Filter::SharpBilinear,
    };
    let mut list = DrawList::new(CLEAR);
    let mut keys = TextureKey::of_texture;
    SceneQuads::new(&mut list, &mut keys)
        .map_zoom(zoom, false, FRAME)
        .subpixel(Some(transform))
        .scene(&camera, scene, FRAME);
    gpu.render(&list, target);
    gpu.read_back().unwrap()
}

#[test]
fn a_quarter_pixel_of_camera_scrolls_a_four_times_frame_one_pixel() {
    let Some(mut gpu) = renderer() else { return };
    let assets = opaque_assets();
    let hero = [entity(&assets.sheet, (4.0, 3.0))];
    let mut scene = scene(&assets, &hero);
    scene.panorama = None;
    scene.fog = None;
    let target = (FRAME.0 * 4, FRAME.1 * 4);
    let frames: Vec<FrameBuffer> = [10.0, 10.25, 10.5, 10.75]
        .into_iter()
        .map(|x| at_display(&mut gpu, &scene, (x, target), None))
        .collect();
    let width = target.0 as usize;
    for (step, frame) in frames.iter().enumerate() {
        assert!(
            frame.pixels.iter().all(|&pixel| pixel != CLEAR),
            "seam at {step}"
        );
        for (row, first) in frame
            .pixels
            .chunks(width)
            .zip(frames[0].pixels.chunks(width))
        {
            assert_eq!(row[..width - step], first[step..], "step {step}");
        }
        if step > 0 {
            assert_ne!(frame.pixels, frames[step - 1].pixels);
        }
    }
    // The hero is part of what scrolled.
    let empty = Scene {
        entities: &[],
        ..scene
    };
    let without = at_display(&mut gpu, &empty, (10.25, target), None);
    assert_ne!(without.pixels, frames[1].pixels);
}

#[test]
fn a_fractional_scale_or_map_zoom_leaves_no_gap_between_tiles() {
    let Some(mut gpu) = renderer() else { return };
    let assets = opaque_assets();
    let mut scene = scene(&assets, &[]);
    scene.panorama = None;
    scene.fog = None;
    for x in [10.0, 10.3, 11.71] {
        for zoom in [None, Some(((80, 64), 137))] {
            for target in [(523, 419), (FRAME.0 * 3, FRAME.1 * 3)] {
                let frame = at_display(&mut gpu, &scene, (x, target), zoom);
                let gaps = frame.pixels.iter().filter(|&&pixel| pixel == CLEAR).count();
                assert_eq!(gaps, 0, "camera {x}, zoom {zoom:?}, target {target:?}");
            }
        }
    }
}

/// A panorama and a fog scrolled by a quarter of a game pixel move one pixel of a 4x frame.
#[test]
fn a_panorama_and_a_fog_scroll_in_target_pixels() {
    let Some(mut gpu) = renderer() else { return };
    let image = solid(48, 40);
    let target = (FRAME.0 * 4, FRAME.1 * 4);
    let transform = SceneTransform {
        scale: (4.0, 4.0),
        filter: Filter::SharpBilinear,
    };
    let mut frames = |drift: f32| {
        let mut camera = Camera2D::new(FRAME.0, FRAME.1);
        let panorama = Panorama {
            texture: &image,
            accum: (drift, 0.0),
            scroll_flag: 1,
        };
        camera.x = 3.0;
        let fog = Fog {
            texture: &image,
            origin: (0, 0),
            shift: (5, 0),
            blend: FogBlend::Normal,
            alpha: 255,
        };
        let mut draw = |fogged: bool| {
            let mut list = DrawList::new(CLEAR);
            let mut keys = TextureKey::of_texture;
            let mut quads = SceneQuads::new(&mut list, &mut keys)
                .subpixel(Some(transform))
                .drift(SubpixelDrift {
                    fog: (drift, 0.0),
                    ..SubpixelDrift::default()
                });
            if fogged {
                quads.fog(&fog, FRAME);
            } else {
                quads.panorama(&camera, &panorama, FRAME);
            }
            gpu.render(&list, target);
            gpu.read_back().unwrap()
        };
        [draw(false), draw(true)]
    };
    let [panorama, fog] = frames(0.0);
    let [panorama_on, fog_on] = frames(0.25);
    let width = target.0 as usize;
    // The fog image covers its own box only; compare inside it.
    let fog_box = image.width as usize * 4;
    for y in 0..image.height as usize * 4 {
        let row = |frame: &FrameBuffer| frame.pixels[y * width..(y + 1) * width].to_vec();
        // More scroll moves the panorama left and the fog right.
        assert_eq!(row(&panorama_on)[..width - 1], row(&panorama)[1..]);
        assert_eq!(row(&fog_on)[1..fog_box], row(&fog)[..fog_box - 1]);
    }
}

/// The pipeline for quads at fractions of a pixel draws what the general one draws: the same quad
/// alone, then in one draw with a quad of another kind that lies off the frame.
#[test]
fn smooth_quads_look_the_same_through_their_own_pipeline() {
    let Some(mut gpu) = renderer() else { return };
    let image = patterned(48, 40, 7);
    let target = (FRAME.0 * 3 - 1, FRAME.1 * 3 - 1);
    let transform = SceneTransform {
        scale: (2.9, 2.9),
        filter: Filter::SharpBilinear,
    };
    let mut camera = Camera2D::new(FRAME.0, FRAME.1);
    camera.x = 3.0;
    let panorama = Panorama {
        texture: &image,
        accum: (0.3, 0.0),
        scroll_flag: 1,
    };
    let mut draw = |mixed: bool| {
        let mut list = DrawList::new(CLEAR);
        let mut keys = TextureKey::of_texture;
        SceneQuads::new(&mut list, &mut keys)
            .subpixel(Some(transform))
            .panorama(&camera, &panorama, FRAME);
        if mixed {
            let texture = list.texture_by_content(&image);
            list.blit(texture, Rect::new(0, 0, 8, 8), (-100, -100), Paint::PLAIN);
        }
        gpu.render(&list, target);
        (gpu.stats().draw_calls, gpu.read_back().unwrap())
    };
    let (alone_calls, alone) = draw(false);
    let (mixed_calls, mixed) = draw(true);
    assert_eq!((alone_calls, mixed_calls), (1, 1));
    assert_eq!(alone.pixels, mixed.pixels);
    let smooth = super::pipelines::PipelineKind::Smooth(BlendMode::Normal);
    assert!(gpu.pipelines.is_built(smooth));
}

/// `frozen` enlarged `scale` times, nearest pixel.
fn enlarged(frozen: &FrameBuffer, scale: u32) -> FrameBuffer {
    let mut out = FrameBuffer::new(frozen.width * scale, frozen.height * scale);
    frozen.upscale_into(scale, &mut out);
    out
}

#[test]
fn transitions_stretch_a_smaller_frozen_frame_over_the_target() {
    let Some(mut gpu) = renderer() else { return };
    let opaque = |mut frame: FrameBuffer| {
        for pixel in &mut frame.pixels {
            pixel.a = u8::MAX;
        }
        frame
    };
    let small = |seed| {
        let image = patterned(40, 32, seed);
        let mut frame = FrameBuffer::new(40, 32);
        frame.pixels.clone_from(&image.pixels);
        opaque(frame)
    };
    let (frozen, current) = (small(21), small(22));
    let rule = solid(50, 30);
    let rule_bytes = rule_mask(&rule);
    let target = (160, 128);
    gpu.load_capture(CaptureSlot(0), &frozen);
    let current_big = enlarged(&current, 4);
    let image = Texture::from_rgba(160, 128, current_big.pixels.clone()).unwrap();
    let base = |list: &mut DrawList<'_>, texref| {
        list.blit(texref, Rect::new(0, 0, 160, 128), (0, 0), Paint::PLAIN);
    };
    for alpha in [0, 90, 200, 255] {
        let mut list = DrawList::new(CLEAR);
        let texref = list.texture_by_content(&image);
        base(&mut list, texref);
        let mut ruled = list.clone();
        list.effect(Effect::Transition {
            frozen: CaptureSlot(0),
            alpha,
        });
        let mut plain = current_big.clone();
        apply_transition(&mut plain, &enlarged(&frozen, 4), alpha);
        gpu.render(&list, target);
        assert_close(&gpu.read_back().unwrap(), &plain, 0);

        let mut expected = current_big.clone();
        apply_rule_transition(&mut expected, &enlarged(&frozen, 4), &rule, alpha);
        let key = TextureKey::of_mask((50, 30), &rule_bytes);
        let rule_ref = ruled.mask(key, (50, 30), &rule_bytes);
        ruled.effect(Effect::RuleTransition {
            frozen: CaptureSlot(0),
            rule: rule_ref,
            alpha,
        });
        gpu.render(&ruled, target);
        assert_close(&gpu.read_back().unwrap(), &expected, 0);
    }
}

#[test]
fn prewarmed_sheets_are_resident_and_not_uploaded_again() {
    let Some(mut gpu) = renderer() else { return };
    let sheet = solid(64, 64);
    let key = TextureKey::of_texture(&sheet);
    gpu.prewarm_textures(&[(key, &sheet)], Duration::ZERO);
    assert_eq!(gpu.resident().0, 0, "no time, no upload");
    gpu.prewarm_textures(&[(key, &sheet)], Duration::from_secs(5));
    assert_eq!(gpu.resident().0, 1);
    let mut list = DrawList::new(CLEAR);
    let texref = list.texture(key, &sheet);
    list.blit(texref, Rect::new(0, 0, 64, 64), (0, 0), Paint::PLAIN);
    gpu.render(&list, FRAME);
    // The frame's count holds the prewarm's upload and no second one.
    assert_eq!(gpu.stats().uploads, 1);
}
