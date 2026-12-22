//! Offscreen parity of the GPU renderer's primitives and effects against the CPU rasterizer.
//! Every test skips (passing, with a note) on a machine with no `wgpu` adapter at all; llvmpipe or
//! lavapipe count as one.

use std::collections::HashMap;
use wolf_core::compat::PictureBox;

use super::*;
use crate::gpu::atlas::AtlasConfig;
use crate::gpu::draw_list::{Filter, Paint, Shape, rule_mask};
use crate::gpu::key::{KeyCache, TextureKey};
use crate::picture::{InlineImages, PictureLayer, PictureOrder, PictureSlot};
use crate::test_support::bitmap_fonts;
use crate::texture::{Rect, Texture, TextureStream};
use crate::tone::{apply_screen_flash, apply_screen_tone};
use crate::transition::{apply_rule_transition, apply_transition};
use crate::yuv::{self, YuvFrame};
use wolf_core::picture::{
    BlendMode, PictureAction, PictureChange, PictureCommand, PictureSource, Pictures,
};

pub(crate) fn renderer() -> Option<GpuRenderer> {
    let Some((device, queue)) = headless_device() else {
        eprintln!("skipped: no wgpu adapter (GPU or software rasterizer) on this machine");
        return None;
    };
    Some(GpuRenderer::new(&device, &queue))
}

/// Asserts `gpu` and `cpu` hold the same pixels within `tolerance` per channel; reports the
/// worst pixel otherwise.
pub(crate) fn assert_close(gpu: &FrameBuffer, cpu: &FrameBuffer, tolerance: u8) {
    assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height));
    let mut worst = (0u8, 0usize);
    let mut off = 0usize;
    for (i, (g, c)) in gpu.pixels.iter().zip(&cpu.pixels).enumerate() {
        let diff = [
            g.r.abs_diff(c.r),
            g.g.abs_diff(c.g),
            g.b.abs_diff(c.b),
            g.a.abs_diff(c.a),
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        if diff > tolerance {
            off += 1;
        }
        if diff > worst.0 {
            worst = (diff, i);
        }
    }
    let (x, y) = (worst.1 % gpu.width as usize, worst.1 / gpu.width as usize);
    assert!(
        off == 0,
        "{off} pixels off by more than {tolerance}; worst {} at ({x}, {y}): gpu {:?} cpu {:?}",
        worst.0,
        gpu.pixels[worst.1],
        cpu.pixels[worst.1]
    );
}

/// A `width` x `height` texture of varied colors: opaque, translucent and transparent texels.
pub(crate) fn patterned(width: u32, height: u32, seed: u32) -> Texture {
    let pixels = (0..width * height)
        .map(|i| {
            let v = i
                .wrapping_mul(2_654_435_761)
                .wrapping_add(seed.wrapping_mul(40_503));
            let byte = |shift: u32| u8::try_from((v >> shift) & 0xFF).unwrap_or(0);
            let alpha = match v % 5 {
                0 => 0,
                1 => byte(3),
                _ => 255,
            };
            Color::rgba(byte(8), byte(16), byte(24), alpha)
        })
        .collect();
    Texture::from_rgba(width, height, pixels).expect("sized")
}

/// [`patterned`] with every translucent texel made opaque: blending it is exact on both sides,
/// so an effect over it can be held to zero difference.
pub(crate) fn patterned_binary(width: u32, height: u32, seed: u32) -> Texture {
    let mut texture = patterned(width, height, seed);
    for pixel in &mut texture.pixels {
        if pixel.a != 0 {
            pixel.a = 255;
        }
    }
    texture.refresh_content_bounds();
    texture
}

fn cleared(size: (u32, u32), color: Color) -> FrameBuffer {
    let mut frame = FrameBuffer::new(size.0, size.1);
    frame.clear(color);
    frame
}

fn rendered(renderer: &mut GpuRenderer, list: &DrawList<'_>, size: (u32, u32)) -> FrameBuffer {
    renderer.render(list, size);
    renderer.read_back().expect("the frame reads back")
}

const SIZE: (u32, u32) = (96, 64);
const BACKGROUND: Color = Color::rgb(40, 90, 160);

#[test]
fn blits_stretches_and_tones_match_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(24, 20, 1);
    let mut cpu = cleared(SIZE, BACKGROUND);
    let mut list = DrawList::new(BACKGROUND);
    let t = list.texture(TextureKey::of_texture(&texture), &texture);
    let src = Rect::new(2, 3, 16, 14);
    for (at, opacity) in [
        ((-5, -4), 255),
        ((30, 10), 255),
        ((50, 30), 140),
        ((88, 56), 255),
    ] {
        texture.blit_rect_with_opacity(&mut cpu, at.0, at.1, src, opacity);
        list.blit(t, src, at, Paint::with_opacity(opacity));
    }
    texture.blit_rect_toned(&mut cpu, 4, 30, src, 200, [-120, 0, 255]);
    list.blit(t, src, (4, 30), Paint::toned(200, [-120, 0, 255]));
    texture.blit_rect_stretched(&mut cpu, (60, 2, 93, 25), src, 180);
    list.stretch(t, src, (60, 2), (33, 23), Paint::with_opacity(180));
    assert_close(&rendered(&mut gpu, &list, SIZE), &cpu, 1);
}

#[test]
fn mask_quads_paint_their_color_by_coverage() {
    let Some(mut gpu) = renderer() else { return };
    let coverage: Vec<u8> = (0..12u32 * 9)
        .map(|i| u8::try_from(i * 7 % 256).unwrap())
        .collect();
    let color = [250, 200, 20];
    let as_texture = Texture::from_rgba(
        12,
        9,
        coverage
            .iter()
            .map(|&a| Color::rgba(color[0], color[1], color[2], a))
            .collect(),
    )
    .unwrap();
    let mut cpu = cleared(SIZE, BACKGROUND);
    as_texture.blit_rect(&mut cpu, 7, 5, Rect::new(0, 0, 12, 9));
    let mut list = DrawList::new(BACKGROUND);
    let mask = list.mask(TextureKey::of_mask((12, 9), &coverage), (12, 9), &coverage);
    list.push(Quad {
        texture: mask,
        cell: Rect::new(0, 0, 12, 9),
        shape: Shape::Axis {
            at: (7, 5),
            size: (12, 9),
            flip: (false, false),
        },
        filter: Filter::Nearest,
        paint: Paint::PLAIN,
        mask_color: color,
        band: None,
    });
    assert_close(&rendered(&mut gpu, &list, SIZE), &cpu, 1);
}

#[test]
fn a_texture_taller_than_the_device_takes_still_draws_the_cells_asked_for() {
    let Some(mut gpu) = renderer() else { return };
    let limit = gpu.max_texture_size();
    let texture = patterned(3, limit + 2, 5);
    let mut cpu = cleared(SIZE, BACKGROUND);
    let mut list = DrawList::new(BACKGROUND);
    let t = list.texture(TextureKey::of_texture(&texture), &texture);
    for (src, at) in [
        (Rect::new(0, 0, 3, 4), (4, 3)),
        (Rect::new(1, limit - 2, 2, 4), (20, 9)),
        (Rect::new(0, limit - 2, 3, 4), (40, 20)),
    ] {
        texture.blit_rect(&mut cpu, at.0, at.1, src);
        list.blit(t, src, at, Paint::PLAIN);
    }
    assert_close(&rendered(&mut gpu, &list, SIZE), &cpu, 1);
}

#[test]
fn atlas_pages_that_grow_between_frames_draw_the_same_pixels() {
    let Some(mut full) = renderer() else { return };
    let small = AtlasConfig {
        initial_page_size: 32,
        page_size: 64,
        standalone_min: (65, 65),
        ..AtlasConfig::default()
    };
    let mut growing = GpuRenderer::with_atlases(&full.device, &full.queue, small, small);
    let textures = [patterned(32, 32, 1), patterned(32, 32, 2)];
    let coverage: Vec<Vec<u8>> = (1..3_u8)
        .map(|seed| {
            (0..32 * 32)
                .map(|i| u8::try_from(i % 251).unwrap() ^ seed)
                .collect()
        })
        .collect();
    // The first frame fills the first pages and caches their bind groups; the second no longer
    // fits them.
    for count in [1, 2] {
        let mut list = DrawList::new(BACKGROUND);
        for (index, texture) in textures.iter().take(count).enumerate() {
            let x = 33 * i32::try_from(index).unwrap();
            let color = list.texture_by_content(texture);
            list.blit(color, Rect::new(0, 0, 32, 32), (x, 0), Paint::PLAIN);
            let bytes = &coverage[index];
            let mask = list.mask(TextureKey::of_mask((32, 32), bytes), (32, 32), bytes);
            list.push(Quad {
                texture: mask,
                cell: Rect::new(0, 0, 32, 32),
                shape: Shape::Axis {
                    at: (x, 32),
                    size: (32, 32),
                    flip: (false, false),
                },
                filter: Filter::Nearest,
                paint: Paint::PLAIN,
                mask_color: [250, 200, 20],
                band: None,
            });
        }
        let expected = rendered(&mut full, &list, SIZE);
        assert!(rendered(&mut growing, &list, SIZE) == expected, "{count}");
    }
    assert_eq!(growing.colors.atlas.page_edge(0), Some(64));
    assert_eq!(growing.masks.atlas.page_edge(0), Some(64));
    assert_eq!(
        (growing.stats().color_pages, growing.stats().mask_pages),
        (1, 1)
    );
}

#[test]
fn the_output_view_is_named_by_its_targets_and_follows_the_frame() {
    let Some(mut gpu) = renderer() else { return };
    assert!(gpu.output_view(TARGET_FORMAT).is_none(), "no frame yet");
    let list = DrawList::new(BACKGROUND);
    let named = |gpu: &GpuRenderer| {
        let view = gpu.output_view(TARGET_FORMAT).expect("a frame");
        (view.targets, view.target, view.size)
    };
    gpu.render(&list, SIZE);
    let first = named(&gpu);
    assert_eq!((first.1, first.2), (0, SIZE));
    gpu.render(&list, SIZE);
    assert_eq!(named(&gpu), first, "the same targets");

    let mut toned = DrawList::new(BACKGROUND);
    toned.effect(Effect::Tone([10, 0, 0]));
    gpu.render(&toned, SIZE);
    assert_eq!(named(&gpu), (first.0, 1, SIZE), "an effect moves the frame");

    gpu.render(&list, (8, 8));
    let resized = named(&gpu);
    assert_ne!(resized.0, first.0);
    assert_eq!(resized.2, (8, 8));
    let mut other = GpuRenderer::new(&gpu.device, &gpu.queue);
    other.render(&list, (8, 8));
    assert_ne!(named(&other).0, resized.0, "unique across renderers");

    let srgb = wgpu::TextureFormat::Rgba8UnormSrgb;
    assert_eq!(gpu.output_view(srgb).is_some(), gpu.srgb_views);
    assert!(
        gpu.output_view(wgpu::TextureFormat::Bgra8Unorm).is_none(),
        "no such view"
    );
}

/// A renderer given no cache is [`GpuRenderer::new`], for the pipeline built with it and for
/// those a frame or the warm-up builds later. A real cache needs `unsafe`, which this crate
/// forbids: the front end that makes one checks the frames drawn through it.
#[test]
fn a_renderer_without_a_pipeline_cache_draws_as_a_new_one() {
    let Some(mut plain) = renderer() else {
        return;
    };
    let mut uncached = GpuRenderer::new_with_cache(&plain.device, &plain.queue, None);
    let pixels = (0..32 * 32_u32)
        .map(|i| Color::rgb((i % 251) as u8, (i % 13) as u8 * 19, 90))
        .collect();
    let texture = Texture::from_rgba(32, 32, pixels).unwrap();
    let mut list = DrawList::new(BACKGROUND);
    let t = list.texture(TextureKey::of_texture(&texture), &texture);
    let src = Rect::new(0, 0, 32, 32);
    list.blit(t, src, (3, 5), Paint::PLAIN);
    list.effect(Effect::Tone([20, -10, 5]));

    for gpu in [&mut plain, &mut uncached] {
        while !gpu.warm_next_pipeline() {}
        gpu.render(&list, SIZE);
    }
    assert_eq!(
        uncached.read_back().unwrap().pixels,
        plain.read_back().unwrap().pixels
    );
}

/// A few blits of `texture`, drawn onto `cpu` and into `list`.
fn blits<'a>(texture: &'a Texture, cpu: &mut FrameBuffer, list: &mut DrawList<'a>) {
    let t = list.texture(TextureKey::of_texture(texture), texture);
    for (i, at) in [(0, 0), (20, 8), (44, 30), (70, 4)].into_iter().enumerate() {
        let width = (24 + 4 * u32::try_from(i).unwrap()).min(texture.width);
        let src = Rect::new(0, 0, width, texture.height.min(20));
        texture.blit_rect(cpu, at.0, at.1, src);
        list.blit(t, src, at, Paint::PLAIN);
    }
}

/// [`blits`] over the cleared background.
fn base_scene<'a>(texture: &'a Texture, list: &mut DrawList<'a>) -> FrameBuffer {
    let mut cpu = cleared(SIZE, BACKGROUND);
    blits(texture, &mut cpu, list);
    cpu
}

#[test]
fn tone_and_flash_match_the_cpu_exactly() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned_binary(32, 20, 2);
    for (tone, flash) in [
        ([-178, 0, 255], ([255, 255, 255], 242)),
        ([60, -300, 0], ([10, 20, 30], 77)),
        ([25, 25, 255], ([10, 20, 30], 1)),
    ] {
        let mut list = DrawList::new(BACKGROUND);
        let mut cpu = base_scene(&texture, &mut list);
        apply_screen_tone(&mut cpu, tone);
        apply_screen_flash(&mut cpu, flash.0, flash.1);
        list.effect(Effect::Tone(tone));
        list.effect(Effect::Flash {
            color: flash.0,
            alpha: flash.1,
        });
        assert_close(&rendered(&mut gpu, &list, SIZE), &cpu, 0);
    }
}

#[test]
fn transitions_mix_a_frame_captured_in_vram() {
    let Some(mut gpu) = renderer() else { return };
    let before = patterned_binary(32, 20, 3);
    let after = patterned_binary(32, 20, 4);
    let rule = patterned_binary(40, 30, 5);
    let rule_bytes = rule_mask(&rule);
    for alpha in [0, 90, 200, 255] {
        let mut list = DrawList::new(BACKGROUND);
        let frozen = base_scene(&before, &mut list);
        list.effect(Effect::Capture(CaptureSlot(1)));
        // The next scene is drawn over the captured one.
        let mut current = frozen.clone();
        blits(&after, &mut current, &mut list);
        let mut rule_list = list.clone();

        let mut plain = current.clone();
        apply_transition(&mut plain, &frozen, alpha);
        list.effect(Effect::Transition {
            frozen: CaptureSlot(1),
            alpha,
        });
        assert_close(&rendered(&mut gpu, &list, SIZE), &plain, 0);

        let mut ruled = current.clone();
        apply_rule_transition(&mut ruled, &frozen, &rule, alpha);
        let key = TextureKey::of_mask((40, 30), &rule_bytes);
        let rule_ref = rule_list.mask(key, (40, 30), &rule_bytes);
        rule_list.effect(Effect::RuleTransition {
            frozen: CaptureSlot(1),
            rule: rule_ref,
            alpha,
        });
        assert_close(&rendered(&mut gpu, &rule_list, SIZE), &ruled, 0);
    }
}

#[test]
fn textures_are_uploaded_once_across_frames() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 8);
    for _ in 0..3 {
        let mut list = DrawList::new(BACKGROUND);
        let t = list.texture_by_content(&texture);
        list.blit(t, Rect::new(0, 0, 16, 16), (1, 1), Paint::PLAIN);
        gpu.render(&list, SIZE);
    }
    assert_eq!(gpu.resident(), (1, 0));
}

#[test]
fn the_warm_order_lists_every_pipeline_once_with_normal_quads_first() {
    use pipelines::{PIPELINE_COUNT, PipelineKind, WARM_ORDER, next_to_warm};
    assert_eq!(WARM_ORDER[0], PipelineKind::Quad(BlendMode::Normal));
    for (i, kind) in WARM_ORDER.iter().enumerate() {
        assert!(!WARM_ORDER[i + 1..].contains(kind), "{kind:?} listed twice");
    }
    for blend in [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Subtract,
        BlendMode::Multiply,
    ] {
        assert!(WARM_ORDER.contains(&PipelineKind::Quad(blend)), "{blend:?}");
    }
    assert_eq!(WARM_ORDER.len(), PIPELINE_COUNT);
    // Warming goes down the order, skipping what a frame has built already.
    assert_eq!(next_to_warm(|_| false), Some(WARM_ORDER[0]));
    let built = [WARM_ORDER[0], WARM_ORDER[2]];
    assert_eq!(
        next_to_warm(|kind| built.contains(&kind)),
        Some(WARM_ORDER[1])
    );
    let built = [WARM_ORDER[0], WARM_ORDER[1]];
    assert_eq!(
        next_to_warm(|kind| built.contains(&kind)),
        Some(WARM_ORDER[2])
    );
    assert_eq!(next_to_warm(|_| true), None);
}

#[test]
fn a_new_renderer_builds_only_the_normal_quads_and_warms_the_rest_one_per_step() {
    let Some(gpu) = renderer() else { return };
    let (built, total) = gpu.pipelines_built();
    assert_eq!(built, 1, "only the normal-blend quads are built up front");
    assert!(
        gpu.pipelines
            .is_built(pipelines::PipelineKind::Quad(BlendMode::Normal))
    );
    assert!(!gpu.pipelines_warm());
    let mut steps = 0;
    while !gpu.warm_next_pipeline() {
        steps += 1;
        assert_eq!(gpu.pipelines_built().0, 1 + steps, "one pipeline per step");
    }
    assert_eq!(steps + 2, total, "the last step reports the warmup done");
    assert!(gpu.pipelines_warm());
    assert!(gpu.warm_next_pipeline(), "warm stays warm");
    assert_eq!(gpu.pipelines_built(), (total, total));
}

#[test]
fn a_frame_builds_just_the_pipelines_it_draws_with() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 9);
    let mut list = DrawList::new(BACKGROUND);
    let t = list.texture_by_content(&texture);
    list.blit(t, Rect::new(0, 0, 16, 16), (1, 1), Paint::PLAIN);
    list.effect(Effect::Capture(CaptureSlot(2)));
    list.effect(Effect::Tone([10, 0, -10]));
    gpu.render(&list, SIZE);
    // The capture draws nothing and builds nothing; the tone builds its own pipeline.
    assert_eq!(gpu.pipelines_built().0, 2);
    assert!(
        gpu.pipelines
            .is_built(pipelines::PipelineKind::Effect(pipelines::EffectKind::Tone))
    );
    // Rendered again, the frame builds nothing more.
    gpu.render(&list, SIZE);
    assert_eq!(gpu.pipelines_built().0, 2);
}

#[test]
fn every_blend_mode_matches_the_cpu_whether_warmed_ahead_or_built_on_demand() {
    let texture = patterned_binary(20, 16, 11);
    let scene = |gpu: &mut GpuRenderer, blend: BlendMode| {
        let mut list = DrawList::new(BACKGROUND);
        let t = list.texture_by_content(&texture);
        list.blit(
            t,
            Rect::new(0, 0, 20, 16),
            (6, 4),
            Paint {
                blend,
                ..Paint::PLAIN
            },
        );
        rendered(gpu, &list, SIZE)
    };
    let Some(mut lazy) = renderer() else { return };
    let Some(mut warmed) = renderer() else { return };
    while !warmed.warm_next_pipeline() {}
    for blend in [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Subtract,
        BlendMode::Multiply,
    ] {
        assert_close(&scene(&mut lazy, blend), &scene(&mut warmed, blend), 0);
    }
}

#[test]
fn a_streams_frames_stay_one_resident_texture_beside_static_ones() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // A page-sized stream and one above the standalone size.
    for size in [(64, 32), (1024, 768)] {
        let mut stream = TextureStream::new();
        let mut keys = KeyCache::new();
        let background = patterned(16, 16, 1);
        let mut held = None;
        for seed in 2..7 {
            let mut frame = patterned_binary(size.0, size.1, seed);
            stream.stamp(&mut frame);
            let mut list = DrawList::new(Color::BLACK);
            let video = list.texture(keys.key(&frame), &frame);
            list.blit(video, Rect::new(0, 0, SIZE.0, 32), (0, 0), Paint::PLAIN);
            let still = list.texture(keys.key(&background), &background);
            list.blit(still, Rect::new(0, 0, 16, 16), (0, 40), Paint::PLAIN);
            let shown = rendered(&mut renderer, &list, SIZE);
            let mut wanted = FrameBuffer::new(SIZE.0, SIZE.1);
            wanted.clear(Color::BLACK);
            frame.blit_rect(&mut wanted, 0, 0, Rect::new(0, 0, SIZE.0, 32));
            background.blit_rect(&mut wanted, 0, 40, Rect::new(0, 0, 16, 16));
            assert_close(&shown, &wanted, 0);

            let stats = renderer.stats();
            let places = (stats.resident, stats.standalone, stats.color_pages);
            if let Some(before) = held.replace((places, stats.vram_bytes)) {
                assert_eq!(before, (places, stats.vram_bytes), "{size:?} frame {seed}");
                assert_eq!(stats.uploads, 1, "only the stream is written again");
                assert_eq!(
                    stats.upload_bytes,
                    u64::from(size.0) * u64::from(size.1) * 4
                );
            }
        }
    }
}

/// A planar frame of varied samples over the whole byte range, out-of-range combinations of
/// luma and chroma (which clamp) included.
fn planar_frame((width, height): (u32, u32), seed: u32) -> YuvFrame {
    let len = u32::try_from(yuv::packed_len(width, height)).expect("small");
    let planes = (0..len)
        .map(|i| {
            let v = i
                .wrapping_add(seed.wrapping_mul(7_919))
                .wrapping_mul(2_654_435_761);
            u8::try_from(v >> 24).unwrap_or(0)
        })
        .collect();
    YuvFrame::from_packed(width, height, planes).expect("sized")
}

/// The texture a planar frame's stream shows the GPU: the frame's size, its pixels never read.
fn stale_texture((width, height): (u32, u32), stream: &mut TextureStream) -> Texture {
    let pixels = vec![Color::rgb(255, 0, 255); (width * height) as usize];
    let mut texture = Texture::from_opaque_rgba(width, height, pixels).expect("sized");
    stream.stamp(&mut texture);
    texture
}

fn show_video(pictures: &mut Pictures, id: i32, change: PictureChange) {
    pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("video".to_owned()),
            change,
        },
    });
}

fn placed((x, y): (i32, i32)) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        ..PictureChange::default()
    }
}

/// Pictures of one video that do not overlap on a `4 * cell` wide screen: plain, stretched,
/// mirrored, translucent, over-bright, every blend mode and two quarter turns.
fn video_pictures((width, height): (u32, u32)) -> Pictures {
    let cell = |column: i32, row: i32| {
        let edge = i32::try_from(width.max(height)).expect("small") * 2;
        (column * edge + 3, row * edge + 3)
    };
    let mut pictures = Pictures::default();
    show_video(&mut pictures, 1, placed(cell(0, 0)));
    show_video(
        &mut pictures,
        2,
        PictureChange {
            zoom_width: Some(170),
            zoom_height: Some(135),
            ..placed(cell(1, 0))
        },
    );
    show_video(
        &mut pictures,
        3,
        PictureChange {
            zoom_width: Some(-60),
            zoom_height: Some(80),
            opacity: Some(170),
            ..placed(cell(3, 0))
        },
    );
    show_video(
        &mut pictures,
        4,
        PictureChange {
            color: Some([180, 40, 100]),
            zoom_width: Some(150),
            zoom_height: Some(150),
            ..placed(cell(0, 1))
        },
    );
    for (id, column, blend) in [
        (5, 1, BlendMode::Normal),
        (6, 2, BlendMode::Add),
        (7, 3, BlendMode::Subtract),
        (8, 0, BlendMode::Multiply),
    ] {
        show_video(
            &mut pictures,
            id,
            PictureChange {
                color: Some([108, 100, 55]),
                blend: Some(blend),
                opacity: Some(140),
                ..placed(cell(column, if id == 8 { 2 } else { 1 }))
            },
        );
    }
    for (id, column, angle) in [(9, 2, 900), (10, 3, 1800)] {
        let (x, y) = cell(column, 2);
        let half = i32::try_from(width.max(height)).expect("small");
        show_video(
            &mut pictures,
            id,
            PictureChange {
                angle: Some(angle),
                ..placed((x + half, y + half))
            },
        );
    }
    pictures
}

/// The video pictures drawn by the GPU from `frame`'s planes and by the CPU from its RGBA
/// conversion: (gpu, cpu).
fn draw_video(
    gpu: &mut GpuRenderer,
    pictures: &Pictures,
    (frame, stale): (&YuvFrame, &Texture),
    (screen, bilinear): ((u32, u32), bool),
) -> (FrameBuffer, FrameBuffer) {
    let fonts = bitmap_fonts();
    let images = InlineImages::new();
    let converted = HashMap::from([(
        "video".to_owned(),
        frame.to_texture(Vec::new()).expect("converts"),
    )]);
    let unread = HashMap::from([("video".to_owned(), stale.clone())]);
    let layer = |textures| PictureLayer {
        fonts: &fonts,
        pictures,
        textures,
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
    let mut cpu = cleared(screen, BACKGROUND);
    layer(&converted).draw(&mut cpu, PictureSlot::AfterScene);
    let mut list = DrawList::new(BACKGROUND);
    list.planar(frame).expect("a stamped frame");
    let stream_key = KeyCache::new().key(stale);
    let mut keys = |_: &str, _: &Texture| stream_key;
    let layer = layer(&unread);
    assert!(
        layer
            .gpu_quads(&mut list, PictureSlot::AfterScene, screen, &mut keys)
            .is_empty()
    );
    (rendered(gpu, &list, screen), cpu)
}

#[test]
fn planar_pictures_convert_every_texel_like_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    // Even, odd, and one-sample-wide pictures, drawn as they are.
    for (size, seed) in [((256, 256), 1), ((255, 127), 2), ((1, 1), 3), ((2, 5), 4)] {
        let mut stream = TextureStream::new();
        let mut frame = planar_frame(size, seed);
        stream.stamp_yuv(&mut frame);
        let mut list = DrawList::new(BACKGROUND);
        let video = list.planar(&frame).expect("stamped");
        list.blit(video, Rect::new(0, 0, size.0, size.1), (0, 0), Paint::PLAIN);
        let shown = rendered(&mut gpu, &list, size);
        let mut wanted = cleared(size, BACKGROUND);
        let texture = frame.to_texture(Vec::new()).expect("converts");
        texture.blit_rect(&mut wanted, 0, 0, Rect::new(0, 0, size.0, size.1));
        assert_close(&shown, &wanted, 0);
    }
}

#[test]
fn stretched_tinted_and_blended_planar_pictures_match_the_cpu() {
    let Some(mut gpu) = renderer() else { return };
    for size in [(48, 32), (33, 27)] {
        let mut stream = TextureStream::new();
        let stale = stale_texture(size, &mut stream);
        let pictures = video_pictures(size);
        let edge = size.0.max(size.1) * 2;
        let screen = (edge * 4 + 6, edge * 3 + 6);
        let mut first = None;
        for (seed, bilinear) in [(5, false), (6, true), (7, false)] {
            let mut frame = planar_frame(size, seed);
            stream.stamp_yuv(&mut frame);
            let (on_gpu, on_cpu) =
                draw_video(&mut gpu, &pictures, (&frame, &stale), (screen, bilinear));
            assert_close(&on_gpu, &on_cpu, 1);
            // Every frame is written over the planes of the one before.
            let stats = gpu.stats();
            assert_eq!((stats.uploads, stats.standalone), (1, 1), "{size:?} {seed}");
            assert_eq!(stats.upload_bytes, yuv::packed_len(size.0, size.1) as u64);
            let held = (stats.resident, stats.vram_bytes);
            assert_eq!(*first.get_or_insert(held), held, "{size:?} {seed}");
        }
        assert_eq!(gpu.trim(), 0, "the planes just drawn stay");
        gpu.render(&DrawList::new(BACKGROUND), screen);
        assert_eq!(gpu.trim(), 1, "planes nothing draws go");
    }
}

/// A background of `color` with one patterned blit.
fn still(texture: &Texture, color: Color) -> DrawList<'_> {
    let mut list = DrawList::new(color);
    let drawn = list.texture_by_content(texture);
    list.blit(drawn, Rect::new(0, 0, 16, 16), (3, 5), Paint::PLAIN);
    list
}

#[test]
fn an_unchanged_frame_is_not_drawn_again_and_keeps_its_pixels() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 3);
    assert!(
        gpu.render_if_changed(&still(&texture, BACKGROUND), SIZE),
        "the first frame"
    );
    let (drawn, revision) = (gpu.read_back().expect("a frame"), gpu.output_revision());
    assert_eq!(gpu.stats().uploads, 1);
    for _ in 0..3 {
        assert!(!gpu.render_if_changed(&still(&texture, BACKGROUND), SIZE));
    }
    assert_eq!(gpu.output_revision(), revision);
    assert_eq!((gpu.stats().uploads, gpu.stats().upload_bytes), (0, 0));
    assert_eq!(gpu.stats().instances, 1, "the figures of the frame held");
    assert_eq!(gpu.read_back().expect("a frame"), drawn);

    // Another list, size or texture is drawn, and only once.
    let other = patterned(16, 16, 4);
    for (texture, color, size) in [
        (&texture, Color::BLACK, SIZE),
        (&texture, Color::BLACK, (SIZE.0, SIZE.1 + 1)),
        (&other, Color::BLACK, (SIZE.0, SIZE.1 + 1)),
    ] {
        let before = gpu.output_revision();
        assert!(gpu.render_if_changed(&still(texture, color), size));
        assert_ne!(gpu.output_revision(), before);
        assert!(!gpu.render_if_changed(&still(texture, color), size));
    }
}

type RendererChange = fn(&mut GpuRenderer, &FrameBuffer);

#[test]
fn whatever_may_have_changed_the_output_has_the_next_frame_drawn() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 3);
    let held = cleared(SIZE, Color::WHITE);
    let changes: [(&str, RendererChange); 5] = [
        ("trim", |gpu, _| {
            gpu.trim();
        }),
        ("a capture loaded", |gpu, frame| {
            gpu.load_capture(CaptureSlot(0), frame);
        }),
        ("a capture dropped", |gpu, _| {
            gpu.drop_capture(CaptureSlot(0))
        }),
        ("the caller's word", |gpu, _| gpu.invalidate_frame()),
        ("a plain render", |gpu, _| {
            gpu.render(&DrawList::new(Color::BLACK), SIZE);
        }),
    ];
    assert!(gpu.render_if_changed(&still(&texture, BACKGROUND), SIZE));
    let first = gpu.read_back().expect("a frame");
    for (what, change) in changes {
        let before = gpu.output_revision();
        change(&mut gpu, &held);
        assert_ne!(gpu.output_revision(), before, "{what}");
        assert!(
            gpu.render_if_changed(&still(&texture, BACKGROUND), SIZE),
            "{what}"
        );
        assert_eq!(gpu.read_back().expect("a frame"), first, "{what}");
        assert!(
            !gpu.render_if_changed(&still(&texture, BACKGROUND), SIZE),
            "{what}"
        );
    }
}

#[test]
fn a_frame_that_writes_a_capture_is_drawn_every_time() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 3);
    let list = || {
        let mut list = still(&texture, BACKGROUND);
        list.effect(Effect::Capture(CaptureSlot(0)));
        list
    };
    for _ in 0..3 {
        assert!(gpu.render_if_changed(&list(), SIZE));
    }
    // And the frame after it is drawn too: it may show what the capture now holds.
    let mut pasted = DrawList::new(Color::BLACK);
    pasted.effect(Effect::Paste {
        slot: CaptureSlot(0),
        at: (0, 0),
    });
    assert!(gpu.render_if_changed(&pasted, SIZE));
    assert!(!gpu.render_if_changed(&pasted, SIZE));
    assert!(gpu.render_if_changed(&list(), SIZE));
    assert!(gpu.render_if_changed(&pasted, SIZE));
}

#[test]
fn a_frame_with_a_quad_left_out_is_tried_again() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned(16, 16, 3);
    let list = || {
        let mut list = still(&texture, BACKGROUND);
        list.push(Quad {
            texture: crate::gpu::draw_list::TexRef(99),
            cell: Rect::new(0, 0, 1, 1),
            shape: Shape::Axis {
                at: (0, 0),
                size: (1, 1),
                flip: (false, false),
            },
            filter: Filter::Nearest,
            paint: Paint::PLAIN,
            mask_color: [0; 3],
            band: None,
        });
        list
    };
    for _ in 0..2 {
        assert!(gpu.render_if_changed(&list(), SIZE));
    }
}
