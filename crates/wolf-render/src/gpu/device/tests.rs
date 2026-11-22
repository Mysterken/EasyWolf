//! Offscreen parity of the GPU renderer's primitives and effects against the CPU rasterizer.
//! Every test skips (passing, with a note) on a machine with no `wgpu` adapter at all; llvmpipe or
//! lavapipe count as one.

use super::*;
use crate::gpu::draw_list::{Filter, Paint, Shape, rule_mask};
use crate::gpu::key::TextureKey;
use crate::texture::{Rect, Texture};
use crate::tone::{apply_screen_flash, apply_screen_tone};
use crate::transition::{apply_rule_transition, apply_transition};
use crate::zoom::zoom_layer_filtered;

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
fn map_zoom_matches_the_cpu_both_filters() {
    let Some(mut gpu) = renderer() else { return };
    let texture = patterned_binary(32, 20, 6);
    for (percent, bilinear) in [
        (200, false),
        (150, true),
        (75, false),
        (60, true),
        (100, true),
    ] {
        let mut list = DrawList::new(BACKGROUND);
        let mut cpu = base_scene(&texture, &mut list);
        let outside = Color::rgba(5, 6, 7, 255);
        zoom_layer_filtered(&mut cpu, (41, 27), percent, outside, bilinear);
        list.effect(Effect::Zoom {
            center: (41, 27),
            percent,
            outside,
            bilinear,
        });
        assert_close(&rendered(&mut gpu, &list, SIZE), &cpu, 0);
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
