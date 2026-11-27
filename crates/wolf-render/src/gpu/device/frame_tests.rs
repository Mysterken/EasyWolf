//! Offscreen parity tests of the frame pieces a host assembles: the UI
//! scale's upscale, capture slots loaded from and read back to the CPU, VRAM trimming and the
//! frame's figures, the legacy picture order, and text and window pictures drawn on the CPU
//! (baked) between file pictures. They run on any adapter, a software one included, and skip
//! without one.

use std::collections::HashMap;

use wolf_core::picture::{
    BlendMode, PictureAction, PictureChange, PictureCommand, PictureSource, Pictures,
};
use wolf_core::text_codes::{InlineImage, expand};

use super::tests::{assert_close, patterned, renderer};
use super::*;
use crate::gpu::draw_list::Paint;
use crate::gpu::key::TextureKey;
use crate::gpu::scene::SceneQuads;
use crate::picture::{InlineImages, PictureBakes, PictureLayer, PictureOrder, PictureSlot};
use crate::test_support::bitmap_fonts;
use crate::texture::{Rect, Texture};

const FRAME: (u32, u32) = (120, 90);
const CLEAR: Color = Color::rgb(30, 60, 90);

fn rendered(gpu: &mut GpuRenderer, list: &DrawList<'_>, size: (u32, u32)) -> FrameBuffer {
    gpu.render(list, size);
    gpu.read_back().expect("a frame")
}

#[test]
fn the_ui_scale_upscale_matches_the_cpu_exactly() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(30, 20, 5);
    let whole = Rect::new(0, 0, 30, 20);
    let mut list = DrawList::new(CLEAR);
    let texref = list.texture_by_content(&texture);
    list.blit(texref, whole, (7, 9), Paint::PLAIN);
    let nominal = rendered(&mut gpu, &list, FRAME);
    let mut enlarged = FrameBuffer::default();
    nominal.upscale_into(3, &mut enlarged);
    list.effect(Effect::Upscale(3));
    let size = (FRAME.0 * 3, FRAME.1 * 3);
    assert_close(&rendered(&mut gpu, &list, size), &enlarged, 0);
}

#[test]
fn a_frame_loaded_into_a_capture_reads_back_and_shows_through_a_transition() {
    let Some(mut gpu) = renderer() else { return };
    let mut frozen = FrameBuffer::new(FRAME.0, FRAME.1);
    frozen.clear(Color::rgb(200, 10, 40));
    patterned(16, 16, 9).blit_rect(&mut frozen, 50, 30, Rect::new(0, 0, 16, 16));
    let slot = CaptureSlot(3);
    gpu.load_capture(slot, &frozen);
    assert!(gpu.has_capture(slot));
    assert_close(&gpu.read_capture(slot).unwrap(), &frozen, 0);
    // At full strength the transition shows the frozen frame as it is.
    let mut list = DrawList::new(CLEAR);
    list.effect(Effect::Transition {
        frozen: slot,
        alpha: 255,
    });
    assert_close(&rendered(&mut gpu, &list, FRAME), &frozen, 0);
    gpu.drop_capture(slot);
    assert!(!gpu.has_capture(slot));
}

#[test]
fn a_paste_lands_the_capture_where_the_cpu_copy_does() {
    let Some(mut gpu) = renderer() else { return };
    let mut inner = FrameBuffer::new(40, 30);
    inner.clear(Color::rgb(200, 10, 40));
    patterned(16, 16, 9).blit_rect(&mut inner, 10, 6, Rect::new(0, 0, 16, 16));
    let slot = CaptureSlot(4);
    gpu.load_capture(slot, &inner);
    for at in [(25, 17), (-12, -5), (100, 3)] {
        let mut list = DrawList::new(CLEAR);
        let background = patterned(FRAME.0, FRAME.1, 2);
        let texref = list.texture_by_content(&background);
        list.blit(
            texref,
            Rect::new(0, 0, FRAME.0, FRAME.1),
            (0, 0),
            Paint::PLAIN,
        );
        list.effect(Effect::Paste { slot, at });
        let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
        cpu.clear(CLEAR);
        background.blit_rect(&mut cpu, 0, 0, Rect::new(0, 0, FRAME.0, FRAME.1));
        cpu.copy_from(&inner, at.0, at.1);
        // The pasted texels are copied; the background's translucent ones round within 2.
        assert_close(&rendered(&mut gpu, &list, FRAME), &cpu, 2);
    }
}

#[test]
fn a_paste_copies_only_what_lands_on_the_target() {
    let region = |at| super::paste_region((40, 30), (120, 90), at);
    let full = super::PasteRegion {
        from: (0, 0),
        to: (25, 17),
        size: (40, 30),
    };
    assert_eq!(region((25, 17)), Some(full));
    let cut = super::PasteRegion {
        from: (12, 5),
        to: (0, 0),
        size: (28, 25),
    };
    assert_eq!(region((-12, -5)), Some(cut));
    let edge = super::PasteRegion {
        from: (0, 0),
        to: (100, 80),
        size: (20, 10),
    };
    assert_eq!(region((100, 80)), Some(edge));
    assert_eq!(region((120, 0)), None);
    assert_eq!(region((-40, 0)), None);
}

#[test]
fn the_frame_figures_count_draws_uploads_and_vram() {
    let Some(mut gpu) = renderer() else { return };
    let (a, b) = (patterned(8, 8, 1), patterned(8, 8, 2));
    let whole = Rect::new(0, 0, 8, 8);
    let mut list = DrawList::new(CLEAR);
    let first = list.texture_by_content(&a);
    let second = list.texture_by_content(&b);
    list.blit(first, whole, (0, 0), Paint::PLAIN);
    list.blit(second, whole, (10, 0), Paint::PLAIN);
    list.effect(Effect::Tone([10, 0, -10]));
    list.blit(first, whole, (20, 0), Paint::with_opacity(100));
    gpu.render(&list, FRAME);
    let stats = gpu.stats();
    assert_eq!((stats.instances, stats.effects), (3, 1));
    assert_eq!(
        stats.draw_calls, 2,
        "the tone splits the frame in two passes"
    );
    assert_eq!((stats.uploads, stats.upload_bytes), (2, 2 * 8 * 8 * 4));
    assert_eq!((stats.color_pages, stats.resident), (1, 2));
    assert!(stats.vram_bytes >= 2048 * 2048 * 4);
    gpu.render(&list, FRAME);
    assert_eq!(
        gpu.stats().uploads,
        0,
        "resident textures are not uploaded again"
    );
}

#[test]
fn trimming_and_the_budget_give_back_what_the_last_frame_did_not_draw() {
    let Some(mut gpu) = renderer() else { return };
    let (a, b) = (patterned(8, 8, 1), patterned(8, 8, 2));
    fn frame_of(texture: &Texture) -> DrawList<'_> {
        let mut list = DrawList::new(CLEAR);
        let texref = list.texture_by_content(texture);
        list.blit(texref, Rect::new(0, 0, 8, 8), (0, 0), Paint::PLAIN);
        list
    }
    gpu.render(&frame_of(&a), FRAME);
    gpu.render(&frame_of(&b), FRAME);
    assert_eq!(gpu.resident(), (2, 0));
    assert_eq!(gpu.trim(), 1);
    assert_eq!(gpu.resident(), (1, 0));
    // A budget below one page evicts after every frame what that frame did not draw.
    gpu.set_budget(Some(1));
    gpu.render(&frame_of(&a), FRAME);
    assert_eq!(gpu.resident(), (1, 0));
    assert_eq!(gpu.budget(), Some(1));
}

fn show(pictures: &mut Pictures, id: i32, source: PictureSource, change: PictureChange) {
    pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show { source, change },
    });
}

fn at(x: i32, y: i32) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        ..PictureChange::default()
    }
}

fn file(name: &str) -> PictureSource {
    PictureSource::File(name.to_owned())
}

fn text(raw: &str) -> PictureSource {
    PictureSource::Text(expand(raw, |_, _| None))
}

/// File, text and window pictures interleaved over the scene slots and the screen.
fn mixed_pictures() -> Pictures {
    let mut pictures = Pictures::default();
    show(&mut pictures, 1, file("a"), at(4, 4));
    show(&mut pictures, 2, text("Hello"), at(10, 12));
    let window = PictureSource::Window {
        file: "skin".to_owned(),
        width: 50,
        height: 30,
    };
    let faded = PictureChange {
        opacity: Some(170),
        ..at(30, 40)
    };
    show(&mut pictures, 3, window, faded);
    show(&mut pictures, 4, file("a"), at(40, 44));
    let tinted_text = PictureChange {
        opacity: Some(200),
        color: Some([150, 80, 100]),
        ..at(36, 50)
    };
    show(&mut pictures, 5, text("Wolf"), tinted_text);
    show(&mut pictures, -3, text("map"), at(2, 70));
    show(&mut pictures, 100_002, text("late"), at(70, 4));
    pictures
}

fn picture_textures() -> HashMap<String, Texture> {
    HashMap::from([
        ("a".to_owned(), patterned(20, 16, 21)),
        ("skin".to_owned(), patterned(24, 24, 7)),
    ])
}

/// `pictures` drawn by the CPU and by the GPU (text and window pictures baked) over a
/// patterned background, slot by slot: (gpu, cpu, bakes).
fn draw_both_baked(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    bakes: &mut PictureBakes,
    images: &InlineImages,
) -> (FrameBuffer, FrameBuffer) {
    draw_both_masked(gpu, pictures, bakes, images, None)
}

/// [`draw_both_baked`] with the screen mask `mask` clipping the masked pictures.
fn draw_both_masked(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    bakes: &mut PictureBakes,
    images: &InlineImages,
    mask: Option<&crate::screen_mask::ScreenMask>,
) -> (FrameBuffer, FrameBuffer) {
    let fonts = bitmap_fonts();
    let textures = picture_textures();
    let background = patterned(FRAME.0, FRAME.1, 3);
    let layer = PictureLayer {
        fonts: &fonts,
        pictures,
        textures: &textures,
        images,
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::Legacy,
        bilinear: false,
        bilinear_cache: None,
        text_cache: None,
        mask,
        attached: None,
    };
    let slots = [
        PictureSlot::BehindGround,
        PictureSlot::OverGround,
        PictureSlot::AfterScene,
        PictureSlot::AfterWindows,
    ];
    let whole = Rect::new(0, 0, FRAME.0, FRAME.1);
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    cpu.clear(CLEAR);
    background.blit_rect(&mut cpu, 0, 0, whole);
    for slot in slots {
        layer.draw(&mut cpu, slot);
        bakes.prepare(&layer, slot, FRAME, 0);
    }
    let mut list = DrawList::new(CLEAR);
    let texref = list.texture_by_content(&background);
    list.blit(texref, whole, (0, 0), Paint::PLAIN);
    let mut keys = |_: &str, texture: &Texture| TextureKey::of_texture(texture);
    for slot in slots {
        layer.gpu_quads_baked(&mut list, slot, FRAME, &mut keys, bakes);
    }
    (rendered(gpu, &list, FRAME), cpu)
}

#[test]
fn baked_text_and_window_pictures_match_the_cpu_in_order() {
    let Some(mut gpu) = renderer() else { return };
    let mut bakes = PictureBakes::new();
    let pictures = mixed_pictures();
    let images = InlineImages::new();
    let (on_gpu, on_cpu) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
    // Source-over is associative: the layer drawn apart lands within the rounding of two blends.
    assert_close(&on_gpu, &on_cpu, 3);
    let draws = bakes.draws();
    assert_eq!(draws, 5, "four text pictures and the window");
    // Unchanged pictures are not drawn again.
    let (again, _) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
    assert_eq!(bakes.draws(), draws);
    assert_close(&again, &on_cpu, 3);
    for _ in 0..200 {
        bakes.end_frame();
    }
    assert!(bakes.is_empty(), "idle bakes are let go");
}

/// Text and window pictures added, subtracted and multiplied: plain text (the CPU composites its
/// glyphs normally and blends its icon), stretched and turned text and a window (the CPU blends
/// each as one image).
fn blended_pictures() -> Pictures {
    let mut pictures = Pictures::default();
    let blended = |blend, x, y| PictureChange {
        blend: Some(blend),
        ..at(x, y)
    };
    show(
        &mut pictures,
        1,
        text("Add\\i[1]x"),
        blended(BlendMode::Add, 4, 4),
    );
    let faded = PictureChange {
        opacity: Some(180),
        ..blended(BlendMode::Subtract, 40, 10)
    };
    show(&mut pictures, 2, text("Sub\\i[1]"), faded);
    let stretched = PictureChange {
        zoom_width: Some(150),
        zoom_height: Some(150),
        ..blended(BlendMode::Multiply, 10, 40)
    };
    show(&mut pictures, 3, text("Mul"), stretched);
    let turned = PictureChange {
        angle: Some(30),
        ..blended(BlendMode::Add, 60, 50)
    };
    show(&mut pictures, 4, text("Turn"), turned);
    let window = PictureSource::Window {
        file: "skin".to_owned(),
        width: 40,
        height: 24,
    };
    show(
        &mut pictures,
        5,
        window,
        blended(BlendMode::Subtract, 70, 60),
    );
    show(&mut pictures, 6, text("Over"), at(30, 30));
    pictures
}

#[test]
fn blended_text_and_window_pictures_match_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let images = InlineImages::from([(InlineImage::Icon(1), patterned(8, 8, 13))]);
    let mut bakes = PictureBakes::new();
    let pictures = blended_pictures();
    let (on_gpu, on_cpu) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
    let background = patterned(FRAME.0, FRAME.1, 3);
    assert!(
        on_cpu
            .pixels
            .iter()
            .zip(&background.pixels)
            .any(|(a, b)| a != b),
        "the pictures drew"
    );
    assert_close(&on_gpu, &on_cpu, 3);
    // Each blended picture is drawn twice (what its blend applies to, and the rest), the
    // normal one once.
    assert_eq!(bakes.draws(), 5 * 2 + 1);
}

#[test]
fn a_legacy_scene_with_its_inset_pictures_matches_the_cpu() {
    use crate::scene::{SceneInsets, render_scene_with};
    let Some(mut gpu) = renderer() else { return };
    let assets = super::scene_tests::assets();
    let entities = super::scene_tests::entities(&assets);
    let scene = super::scene_tests::scene(&assets, &entities);
    let frame = super::scene_tests::FRAME;
    let camera = super::scene_tests::camera();
    let fonts = bitmap_fonts();
    let textures = picture_textures();
    let images = InlineImages::new();
    let mut pictures = Pictures::default();
    show(&mut pictures, -5, file("a"), at(12, 20));
    show(&mut pictures, -100_004, file("a"), at(60, 30));
    let layer = PictureLayer {
        fonts: &fonts,
        pictures: &pictures,
        textures: &textures,
        images: &images,
        scroll: (0, 0),
        origin: (0, 0),
        scale: 1,
        order: PictureOrder::Legacy,
        bilinear: false,
        bilinear_cache: None,
        text_cache: None,
        mask: None,
        attached: None,
    };
    let mut cpu = FrameBuffer::new(frame.0, frame.1);
    let mut behind = |dest: &mut FrameBuffer| layer.draw(dest, PictureSlot::BehindGround);
    let mut over = |dest: &mut FrameBuffer| layer.draw(dest, PictureSlot::OverGround);
    let mut insets = SceneInsets {
        behind_ground: &mut behind,
        over_ground: &mut over,
        zoom: None,
        bilinear_zoom: false,
    };
    let clear = Color::rgb(12, 34, 56);
    render_scene_with(&mut cpu, &camera, &scene, clear, &mut insets);
    let mut list = DrawList::new(clear);
    let mut keys = TextureKey::of_texture;
    SceneQuads::new(&mut list, &mut keys).legacy(&camera, &scene, frame, &mut |quads, slot| {
        assert!(quads.pictures(&layer, slot, frame).is_empty());
    });
    assert_close(&rendered(&mut gpu, &list, frame), &cpu, 2);
}

/// The scene of the scene tests with pictures between its passes, zoomed in by `percent` around
/// a point off center, in both picture orders, drawn by the CPU and the GPU: (gpu, cpu) pairs.
fn zoomed_scenes(
    gpu: &mut GpuRenderer,
    percent: i32,
    bilinear: bool,
) -> Vec<(FrameBuffer, FrameBuffer)> {
    use crate::scene::{PictureStack, SceneInsets, render_scene_stacked, render_scene_with};
    let assets = super::scene_tests::assets();
    let entities = super::scene_tests::entities(&assets);
    let scene = super::scene_tests::scene(&assets, &entities);
    let frame = super::scene_tests::FRAME;
    let camera = super::scene_tests::camera();
    let clear = Color::rgb(12, 34, 56);
    let fonts = bitmap_fonts();
    let textures = picture_textures();
    let images = InlineImages::new();
    let mut pictures = Pictures::default();
    for (id, x) in [
        (-5, 12),
        (-100_004, 60),
        (7, 30),
        (100_007, 80),
        (200_007, 50),
    ] {
        show(&mut pictures, id, file("a"), at(x, 20));
    }
    let zoom = ((70, 50), percent);
    let mut drawn = Vec::new();
    for order in [PictureOrder::AfterScene, PictureOrder::Legacy] {
        let layer = PictureLayer {
            fonts: &fonts,
            pictures: &pictures,
            textures: &textures,
            images: &images,
            scroll: (0, 0),
            origin: (0, 0),
            scale: 1,
            order,
            bilinear: false,
            bilinear_cache: None,
            text_cache: None,
            mask: None,
            attached: None,
        };
        let mut cpu = FrameBuffer::new(frame.0, frame.1);
        if order == PictureOrder::AfterScene {
            let mut draw = |dest: &mut FrameBuffer, slot: PictureSlot| layer.draw(dest, slot);
            let mut stack = PictureStack {
                pictures: &mut draw,
                zoom: Some(zoom),
                bilinear_zoom: bilinear,
            };
            render_scene_stacked(&mut cpu, &camera, &scene, clear, &mut stack);
        } else {
            let mut behind = |dest: &mut FrameBuffer| layer.draw(dest, PictureSlot::BehindGround);
            let mut over = |dest: &mut FrameBuffer| layer.draw(dest, PictureSlot::OverGround);
            let mut insets = SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom: Some(zoom),
                bilinear_zoom: bilinear,
            };
            render_scene_with(&mut cpu, &camera, &scene, clear, &mut insets);
        }
        let mut list = DrawList::new(clear);
        let mut keys = TextureKey::of_texture;
        let mut quads = SceneQuads::new(&mut list, &mut keys).map_zoom(Some(zoom), bilinear, frame);
        if order == PictureOrder::AfterScene {
            quads.stacked(&camera, &scene, frame, &mut |quads, slot| {
                assert!(quads.pictures(&layer, slot, frame).is_empty());
            });
        } else {
            quads.legacy(&camera, &scene, frame, &mut |quads, slot| {
                assert!(quads.pictures(&layer, slot, frame).is_empty());
            });
        }
        drawn.push((rendered(gpu, &list, frame), cpu));
    }
    drawn
}

#[test]
fn a_zoomed_in_scene_matches_the_cpu_in_both_orders() {
    let Some(mut gpu) = renderer() else { return };
    for (percent, bilinear) in [(150, false), (200, false), (130, true), (175, true)] {
        for (on_gpu, on_cpu) in zoomed_scenes(&mut gpu, percent, bilinear) {
            // Nearest zooms copy texels; the bilinear ones mix a premultiplied layer straight
            // again, a rounding step the CPU's straight layer does not take.
            assert_close(&on_gpu, &on_cpu, if bilinear { 3 } else { 2 });
        }
    }
}

#[test]
fn a_zoomed_out_scene_matches_the_cpu_in_both_orders() {
    let Some(mut gpu) = renderer() else { return };
    // The panorama, the tiles, a shadow, a tinted and a lifted character, a tile character and
    // one with its feet half see-through on a square tile, each stretched to its zoomed place.
    for (percent, bilinear) in [
        (50, false),
        (75, false),
        (33, false),
        (60, true),
        (85, true),
    ] {
        for (on_gpu, on_cpu) in zoomed_scenes(&mut gpu, percent, bilinear) {
            assert_close(&on_gpu, &on_cpu, if bilinear { 3 } else { 2 });
        }
    }
}

#[test]
fn no_layer_zoom_without_a_zoom_in() {
    use crate::gpu::scene::LayerZoom;
    assert_eq!(LayerZoom::zoom_in(None, false), None);
    assert_eq!(LayerZoom::zoom_in(Some(((0, 0), 100)), false), None);
    assert_eq!(LayerZoom::zoom_in(Some(((0, 0), 60)), true), None);
    assert_eq!(
        LayerZoom::zoom_in(Some(((5, 6), 150)), true),
        Some(LayerZoom {
            center: (5, 6),
            percent: 150,
            bilinear: true
        })
    );
}

#[test]
fn masked_pictures_are_clipped_alike_on_the_gpu_and_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let mut bakes = PictureBakes::new();
    let mut pictures = mixed_pictures();
    // Every other picture masked: runs open and close between them.
    let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
    for id in ids.iter().step_by(2) {
        pictures.set_mask_range(*id, *id, true);
    }
    // Hidden: a checkerboard of 8 x 8 blocks.
    let bytes = (0..FRAME.1)
        .flat_map(|y| (0..FRAME.0).map(move |x| if (x / 8 + y / 8) % 2 == 0 { 0 } else { 0xFF }))
        .collect();
    let mask = crate::screen_mask::ScreenMask::from_bytes(FRAME, bytes);
    let images = InlineImages::new();
    let (on_gpu, on_cpu) = draw_both_masked(&mut gpu, &pictures, &mut bakes, &images, Some(&mask));
    assert_close(&on_gpu, &on_cpu, 3);
    let (unmasked, _) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
    assert_ne!(unmasked.pixels, on_cpu.pixels, "the mask hides something");
}
