//! Offscreen parity tests of the frame pieces a host assembles: the UI
//! scale's upscale, capture slots loaded from and read back to the CPU, VRAM trimming and the
//! frame's figures, the legacy picture order, and text and window pictures drawn on the CPU
//! (baked) between file pictures. They run on any adapter, a software one included, and skip
//! without one.

use std::collections::HashMap;
use wolf_core::compat::PictureBox;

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
    // The first page opens at a quarter of the full page.
    assert!(stats.vram_bytes >= 1024 * 1024 * 4);
    assert!(stats.vram_bytes < 2048 * 2048 * 4);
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

#[test]
fn a_picture_whose_texture_was_let_go_draws_the_same_when_it_comes_back() {
    let Some(mut gpu) = renderer() else { return };
    // Full screens, each large enough to get a texture of its own.
    let screens: Vec<Texture> = (0..16).map(|seed| patterned(640, 480, seed)).collect();
    fn frame_of(texture: &Texture) -> DrawList<'_> {
        let mut list = DrawList::new(CLEAR);
        let texref = list.texture_by_content(texture);
        list.blit(texref, Rect::new(0, 0, 640, 480), (-100, -80), Paint::PLAIN);
        list
    }
    let size = (320, 240);
    let first = rendered(&mut gpu, &frame_of(&screens[0]), size);
    for screen in &screens {
        gpu.render(&frame_of(screen), size);
    }
    let held = gpu.resident().1;
    for _ in 0..400 {
        gpu.render(&frame_of(&screens[15]), size);
    }
    assert!(
        gpu.resident().1 < held,
        "idle screens give their memory back"
    );
    assert_close(&rendered(&mut gpu, &frame_of(&screens[0]), size), &first, 0);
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
    let background = patterned(FRAME.0, FRAME.1, 3);
    draw_both_over(gpu, pictures, bakes, images, (mask, &background))
}

/// [`draw_both_masked`] over `background`.
fn draw_both_over(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    bakes: &mut PictureBakes,
    images: &InlineImages,
    (mask, background): (Option<&crate::screen_mask::ScreenMask>, &Texture),
) -> (FrameBuffer, FrameBuffer) {
    let fonts = bitmap_fonts();
    let textures = picture_textures();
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
        filtered: None,
        text_cache: None,
        mask,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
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
    let texref = list.texture_by_content(background);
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
    assert_eq!(
        draws, 6,
        "three plain text pictures, two layers of the over-bright one, and the window"
    );
    // Unchanged pictures are not drawn again.
    let (again, _) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
    assert_eq!(bakes.draws(), draws);
    assert_close(&again, &on_cpu, 3);
    for _ in 0..200 {
        bakes.end_frame();
    }
    assert!(bakes.is_empty(), "idle bakes are let go");
}

/// Text and window pictures added, subtracted and multiplied: plain, stretched and turned text and
/// a window (the CPU blends each as one image).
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
    // Each picture is one layer.
    assert_eq!(bakes.draws(), 6);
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
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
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

/// The scene of the scene tests with pictures between its passes, zoomed by `percent` around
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
            filtered: None,
            text_cache: None,
            mask: None,
            attached: None,
            pattern_last_cell: true,
            picture_box: PictureBox::default(),
            pma_textures: false,
            centre_sampling: false,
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
    for (percent, bilinear) in [
        (150, false),
        (200, false),
        (300, false),
        (130, true),
        (175, true),
        (300, true),
    ] {
        for (on_gpu, on_cpu) in zoomed_scenes(&mut gpu, percent, bilinear) {
            // The translucent fog over a translucent stretched piece rounds once more on the
            // GPU, which blends premultiplied colors.
            assert_close(&on_gpu, &on_cpu, 3);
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

/// The patterned background with every pixel opaque, as a scene frame is.
fn opaque_background() -> Texture {
    let pattern = patterned(FRAME.0, FRAME.1, 3);
    let pixels = pattern
        .pixels
        .iter()
        .map(|&pixel| Color {
            a: u8::MAX,
            ..pixel
        })
        .collect();
    Texture::from_rgba(FRAME.0, FRAME.1, pixels).expect("a frame-sized texture")
}

/// Picture 1 from `source` under `change`.
fn one(source: PictureSource, change: PictureChange) -> Pictures {
    let mut pictures = Pictures::default();
    show(&mut pictures, 1, source, change);
    pictures
}

fn window(file: &str, width: i32, height: i32) -> PictureSource {
    PictureSource::Window {
        file: file.to_owned(),
        width,
        height,
    }
}

/// Pictures whose CPU draw writes each pixel once, with the change that shapes them.
fn single_coverage_sources() -> Vec<(PictureSource, PictureChange)> {
    let plain = PictureChange::default;
    let stretched = PictureChange {
        zoom_width: Some(170),
        zoom_height: Some(130),
        ..plain()
    };
    let turned = PictureChange {
        angle: Some(300),
        ..plain()
    };
    vec![
        (window("skin", 50, 30), plain()),
        (window("<GRADX-999-111>", 40, 20), plain()),
        (window("<GRADY-111-999>", 40, 20), plain()),
        (window("<CIRCLE>", 31, 21), plain()),
        (window("<TRI-DOWN>", 31, 21), plain()),
        (window("<LINE>", 41, 17), plain()),
        (text("Wolf"), stretched),
        (text("Wolf"), turned),
    ]
}

/// The states one unpainted bake serves: moved, faded, colored and blended.
fn repaints(base: PictureChange) -> Vec<PictureChange> {
    let placed = |x, y| PictureChange {
        x: Some(x),
        y: Some(y),
        ..base.clone()
    };
    let faded = |opacity, color, blend| PictureChange {
        opacity: Some(opacity),
        color: Some(color),
        blend: Some(blend),
        ..placed(37, 29)
    };
    vec![
        placed(30, 30),
        placed(41, 27),
        faded(100, [100, 100, 100], BlendMode::Normal),
        faded(1, [100, 100, 100], BlendMode::Normal),
        faded(255, [60, 100, 31], BlendMode::Normal),
        faded(173, [99, 1, 77], BlendMode::Normal),
        faded(200, [100, 70, 100], BlendMode::Add),
        faded(128, [100, 100, 50], BlendMode::Subtract),
        faded(230, [80, 100, 100], BlendMode::Multiply),
        faded(0, [100, 100, 100], BlendMode::Normal),
        faded(255, [100, 100, 100], BlendMode::Normal),
    ]
}

#[test]
fn a_moved_faded_colored_or_blended_bake_draws_the_cpus_pixels() {
    let Some(mut gpu) = renderer() else { return };
    let images = InlineImages::new();
    let map = opaque_background();
    for (source, base) in single_coverage_sources() {
        let mut bakes = PictureBakes::new();
        for (step, change) in repaints(base).into_iter().enumerate() {
            let pictures = one(source.clone(), change);
            let (on_gpu, on_cpu) =
                draw_both_over(&mut gpu, &pictures, &mut bakes, &images, (None, &map));
            // The blend unit may round a translucent texel one off the CPU's integers.
            // Opaque texels are the CPU's; the blend unit may round a translucent one a step
            // off its integers (the skin's texels are translucent).
            let skin = source.file() == Some("skin");
            if step < 2 && !skin {
                assert_eq!(on_gpu.pixels, on_cpu.pixels, "{source:?} step {step}");
            }
            assert_close(&on_gpu, &on_cpu, 1);
            let (fresh, _) = draw_both_over(
                &mut gpu,
                &pictures,
                &mut PictureBakes::new(),
                &images,
                (None, &map),
            );
            assert_eq!(on_gpu.pixels, fresh.pixels, "{source:?} step {step}");
            assert_eq!(bakes.draws(), 1, "{source:?} step {step}");
        }
    }
}

#[test]
fn pictures_whose_strokes_overlap_or_brighten_past_255_hold_their_paint() {
    let Some(mut gpu) = renderer() else { return };
    let images = InlineImages::new();
    let plain = PictureChange::default;
    // Outlines, wide diagonals, a window under two corners wide and plain text paint some
    // pixels twice; a brightness above 255 is two passes.
    let cases = [
        (window("<SQUARE>FRAME", 30, 20), [100, 100, 100]),
        (window("<LINE-5>", 41, 27), [100, 100, 100]),
        (window("skin", 10, 30), [100, 100, 100]),
        (text("Wolf"), [100, 100, 100]),
        (window("skin", 50, 30), [200, 150, 100]),
        (window("<GRADY-111-999>", 40, 20), [180, 100, 100]),
    ];
    for (source, color) in cases {
        let mut bakes = PictureBakes::new();
        let mut draws = 0;
        for opacity in [255, 120] {
            let change = PictureChange {
                opacity: Some(opacity),
                color: Some(color),
                x: Some(30),
                y: Some(30),
                ..plain()
            };
            let pictures = one(source.clone(), change);
            let (on_gpu, on_cpu) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
            assert_close(&on_gpu, &on_cpu, 3);
            assert!(bakes.draws() > draws, "{source:?} is painted on the CPU");
            draws = bakes.draws();
        }
    }
}

#[test]
fn a_bake_shifted_across_the_frames_edges_draws_the_cpus_pixels() {
    let Some(mut gpu) = renderer() else { return };
    let images = InlineImages::new();
    // Inside, partly past each edge and back: what a move brings in is drawn again, what it
    // only takes out is shifted.
    let path = [
        (30, 30),
        (-9, 30),
        (-15, 30),
        (30, -7),
        (101, 30),
        (109, 30),
        (30, 81),
        (-4, -4),
        (30, 30),
        (33, 31),
    ];
    let sources = [
        window("skin", 40, 26),
        window("<GRADX-999-111>", 40, 20),
        window("<CIRCLE>", 31, 21),
        window("<TRI-LEFT>", 31, 21),
        window("<LINE-7>", 41, 17),
        text("Wolf"),
    ];
    for source in sources {
        let mut bakes = PictureBakes::new();
        for (x, y) in path {
            let pictures = one(source.clone(), at(x, y));
            let (on_gpu, _) = draw_both_baked(&mut gpu, &pictures, &mut bakes, &images);
            let (fresh, on_cpu) =
                draw_both_baked(&mut gpu, &pictures, &mut PictureBakes::new(), &images);
            assert_eq!(on_gpu.pixels, fresh.pixels, "{source:?} at {x},{y}");
            assert_close(&on_gpu, &on_cpu, 3);
        }
    }
}

/// A texture of the given size whose alpha steps across its columns (`0` to `255`) over varied
/// colors, so a premultiplication shows in every row.
fn translucent_texture(width: u32, height: u32) -> Texture {
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| Color {
            r: u8::try_from((x * 37 + y * 11) % 256).unwrap_or(0),
            g: u8::try_from((x * 13 + y * 29 + 90) % 256).unwrap_or(0),
            b: u8::try_from(255 - (x * 17 + y * 5) % 256).unwrap_or(0),
            a: u8::try_from(x * 255 / (width - 1)).unwrap_or(255),
        })
        .collect();
    Texture::from_rgba(width, height, pixels).expect("a sized texture")
}

/// File and window pictures of every blend, at full and partial opacity and over-bright, with
/// translucent textures.
fn pma_pictures() -> Pictures {
    let mut pictures = Pictures::default();
    let look = |blend, color, opacity, (x, y)| PictureChange {
        blend: Some(blend),
        color: Some(color),
        opacity: Some(opacity),
        ..at(x, y)
    };
    let cases = [
        (BlendMode::Multiply, [100, 150, 80], 255),
        (BlendMode::Multiply, [100, 150, 80], 128),
        (BlendMode::Multiply, [150, 100, 80], 255),
        (BlendMode::Normal, [150, 100, 120], 255),
        (BlendMode::Add, [120, 160, 190], 200),
        (BlendMode::Subtract, [160, 100, 100], 255),
        (BlendMode::Normal, [100, 100, 100], 255),
        (BlendMode::Add, [100, 100, 100], 255),
    ];
    for (n, (blend, color, opacity)) in (1..).zip(cases) {
        let row = (n - 1) / 4;
        let column = (n - 1) % 4;
        let place = (4 + column * 28, 4 + row * 40);
        show(
            &mut pictures,
            n,
            file("alpha"),
            look(blend, color, opacity, place),
        );
        let window = PictureSource::Window {
            file: "alpha".to_owned(),
            width: 24,
            height: 18,
        };
        show(
            &mut pictures,
            n + 10,
            window,
            look(blend, color, opacity, (place.0, place.1 + 20)),
        );
    }
    pictures
}

/// `pictures` drawn by the CPU and the GPU with premultiplied picture textures on or off:
/// (gpu, cpu).
fn draw_pma(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    pma_textures: bool,
) -> (FrameBuffer, FrameBuffer) {
    draw_sampled(gpu, pictures, (pma_textures, false))
}

/// `pictures` drawn by the CPU and the GPU with premultiplied picture textures and centre
/// sampling on or off: (gpu, cpu).
fn draw_sampled(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    (pma_textures, centre_sampling): (bool, bool),
) -> (FrameBuffer, FrameBuffer) {
    let fonts = bitmap_fonts();
    let images = InlineImages::new();
    let textures = HashMap::from([("alpha".to_owned(), translucent_texture(24, 18))]);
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
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures,
        centre_sampling,
    };
    let background = opaque_background();
    let whole = Rect::new(0, 0, FRAME.0, FRAME.1);
    let mut cpu = FrameBuffer::new(FRAME.0, FRAME.1);
    cpu.clear(CLEAR);
    background.blit_rect(&mut cpu, 0, 0, whole);
    layer.draw(&mut cpu, PictureSlot::AfterScene);
    let mut bakes = PictureBakes::new();
    bakes.prepare(&layer, PictureSlot::AfterScene, FRAME, 0);
    let mut list = DrawList::new(CLEAR);
    let texref = list.texture_by_content(&background);
    list.blit(texref, whole, (0, 0), Paint::PLAIN);
    let mut keys = |_: &str, texture: &Texture| TextureKey::of_texture(texture);
    layer.gpu_quads_baked(&mut list, PictureSlot::AfterScene, FRAME, &mut keys, &bakes);
    (rendered(gpu, &list, FRAME), cpu)
}

#[test]
fn premultiplied_picture_textures_draw_alike_on_the_gpu_and_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let pictures = pma_pictures();
    let (plain_gpu, plain_cpu) = draw_pma(&mut gpu, &pictures, false);
    assert_close(&plain_gpu, &plain_cpu, 3);
    let (on_gpu, on_cpu) = draw_pma(&mut gpu, &pictures, true);
    assert!(
        on_cpu.pixels != plain_cpu.pixels,
        "the premultiplication changes the draw"
    );
    assert_close(&on_gpu, &on_cpu, 3);
}

#[test]
fn zoomed_pictures_sample_the_pixel_centre_alike_on_the_gpu_and_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let mut pictures = Pictures::default();
    let zooms = [(50, (4, 4)), (150, (40, 4)), (70, (4, 40)), (130, (40, 40))];
    for (n, (zoom, place)) in (1..).zip(zooms) {
        show(
            &mut pictures,
            n,
            file("alpha"),
            PictureChange {
                zoom_width: Some(zoom),
                zoom_height: Some(zoom),
                ..at(place.0, place.1)
            },
        );
    }
    let (corner_gpu, corner_cpu) = draw_sampled(&mut gpu, &pictures, (false, false));
    assert_close(&corner_gpu, &corner_cpu, 3);
    let (centre_gpu, centre_cpu) = draw_sampled(&mut gpu, &pictures, (false, true));
    assert!(
        centre_cpu.pixels != corner_cpu.pixels,
        "the sampling convention changes the draw"
    );
    assert_close(&centre_gpu, &centre_cpu, 3);
}
