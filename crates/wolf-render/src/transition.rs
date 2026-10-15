//! Screen transitions of commands 161 / 162: the frame frozen by
//! "Prepare Transition", laid over the live scene while "Execute
//! Transition" fades it out, evenly ([`apply_transition`]) or through the
//! rule image command 160 chose ([`apply_rule_transition`]).

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::Texture;

/// Lays `frozen` over `dest` at `alpha` (Game.exe draws the frozen screen
/// with `SetDrawBlendMode(DX_BLENDMODE_ALPHA, alpha)`). Buffers
/// of different sizes blend over their common area.
pub fn apply_transition(dest: &mut FrameBuffer, frozen: &FrameBuffer, alpha: u8) {
    if alpha == 0 {
        return;
    }
    let a = u32::from(alpha);
    let mix = |dst: u8, src: u8| {
        let value = (u32::from(src) * a + u32::from(dst) * (255 - a)) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    let width = dest.width.min(frozen.width) as usize;
    let height = dest.height.min(frozen.height) as usize;
    for y in 0..height {
        let row = y * dest.width as usize;
        let src_row = y * frozen.width as usize;
        for x in 0..width {
            let (Some(pixel), Some(&src)) =
                (dest.pixels.get_mut(row + x), frozen.pixels.get(src_row + x))
            else {
                continue;
            };
            *pixel = Color {
                r: mix(pixel.r, src.r),
                g: mix(pixel.g, src.g),
                b: mix(pixel.b, src.b),
                a: pixel.a,
            };
        }
    }
}

/// Lays `frozen` over `dest` through the rule image `rule`, the frozen
/// frame's coverage at `alpha` (`drawn · 255 / total`, as for
/// [`apply_transition`]).
///
/// Game.exe draws the frozen graph with blend mode
/// alpha 255 through `DxLib`'s blend graph: the original sets the rule image
/// with border `255 − alpha` and border range **64** ((image,
/// border, 0x40)`), draws, and restores the blend graph. Each pixel of the
/// frozen frame then covers [`rule_coverage`] of the scene, from the rule
/// image's value there: dark parts of the rule image let the new scene
/// through first, over a soft edge 64 values wide.
///
/// The rule image is stretched over the frame (the blend texture shares the
/// drawn graph's texture coordinates) and read nearest-pixel; its value is
/// the mean of red, green and blue (provisional: the channel `DxLib`'s blend
/// graphs keep is not confirmed; WOLF's transition images are grayscale).
pub fn apply_rule_transition(
    dest: &mut FrameBuffer,
    frozen: &FrameBuffer,
    rule: &Texture,
    alpha: u8,
) {
    let border = 255 - alpha;
    let width = dest.width.min(frozen.width);
    let height = dest.height.min(frozen.height);
    if rule.width == 0 || rule.height == 0 {
        return;
    }
    for y in 0..height {
        let rule_y = scaled(y, height, rule.height);
        for x in 0..width {
            let rule_x = scaled(x, width, rule.width);
            let value = rule_value(rule.get_pixel(rule_x, rule_y));
            let coverage = u32::from(rule_coverage(border, value));
            if coverage == 0 {
                continue;
            }
            let (Some(pixel), Some(&src)) = (
                dest.pixels.get_mut((y * dest.width + x) as usize),
                frozen.pixels.get((y * frozen.width + x) as usize),
            ) else {
                continue;
            };
            let mix = |dst: u8, src: u8| {
                let value = (u32::from(src) * coverage + u32::from(dst) * (255 - coverage)) / 255;
                u8::try_from(value).unwrap_or(u8::MAX)
            };
            *pixel = Color {
                r: mix(pixel.r, src.r),
                g: mix(pixel.g, src.g),
                b: mix(pixel.b, src.b),
                a: pixel.a,
            };
        }
    }
}

/// How much of the frozen frame (0..=255) covers a pixel whose rule image
/// value is `value`, at blend graph border `border` with `DxLib`'s border
/// range 64, as its Direct3D 9 setup computes it:
///
/// - `c = 1280 − 1280·border / 255` (truncated);
/// - below 1024: a texture-factor alpha of `255 − c·255 / 1024`
///   *subtracted* from the rule value; else `(c − 1024)·64 / 256` *added*;
/// - then times 4 (`D3DTOP_MODULATE4X`), clamped to 0..=255.
///
/// So border 0 covers everything, 255 nothing, and between them the value
/// band `[t, t + 64)` fades, `t` rising with the border.
pub fn rule_coverage(border: u8, value: u8) -> u8 {
    let c = 1280 - i32::from(border) * 1280 / 255;
    let offset = if c < 1024 {
        -(255 - c * 255 / 1024)
    } else {
        (c - 1024) * 64 / 256
    };
    let coverage = (i32::from(value) + offset).saturating_mul(4).clamp(0, 255);
    u8::try_from(coverage).unwrap_or(u8::MAX)
}

/// `at` of `0..len` mapped onto `0..to`.
fn scaled(at: u32, len: u32, to: u32) -> u32 {
    let value = u64::from(at) * u64::from(to) / u64::from(len.max(1));
    u32::try_from(value)
        .unwrap_or(u32::MAX)
        .min(to.saturating_sub(1))
}

/// A rule image pixel's value: the mean of its color channels.
fn rule_value(pixel: Color) -> u8 {
    let sum = u32::from(pixel.r) + u32::from(pixel.g) + u32::from(pixel.b);
    u8::try_from(sum / 3).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn blends_the_frozen_frame_over_the_scene() {
        let mut scene = FrameBuffer::new(2, 1);
        scene.clear(Color::rgb(0, 0, 200));
        let mut frozen = FrameBuffer::new(3, 1);
        frozen.clear(Color::rgb(255, 0, 0));
        apply_transition(&mut scene, &frozen, 51);
        assert_eq!(scene.pixels[0], Color::rgb(51, 0, 160));
        let before = scene.clone();
        apply_transition(&mut scene, &frozen, 0);
        assert_eq!(scene, before, "alpha 0 changes nothing");
        apply_transition(&mut scene, &frozen, 255);
        assert_eq!(scene.pixels[1], Color::rgb(255, 0, 0));
    }

    #[test]
    fn rule_coverage_follows_dxlib_border_range_64() {
        // Border 0 (the transition's start) covers every pixel; 255 none.
        assert!((0..=255).all(|v| rule_coverage(0, v) == 255));
        assert!((0..=255).all(|v| rule_coverage(255, v) == 0));
        // Border 128: c = 1280 − 642 = 638, factor 255 − 158 = 97
        // subtracted, so values up to 97 show the new scene, from 161 on the
        // frozen frame, with a 64-value soft edge between.
        assert_eq!(rule_coverage(128, 97), 0);
        assert_eq!(rule_coverage(128, 98), 4);
        assert_eq!(rule_coverage(128, 129), 128);
        assert_eq!(rule_coverage(128, 160), 252);
        assert_eq!(rule_coverage(128, 161), 255);
        // Border 40: c = 1280 − 200 = 1080 ≥ 1024, (56 · 64) / 256 = 14
        // added: only the darkest values have begun to clear.
        assert_eq!(rule_coverage(40, 0), 56);
        assert_eq!(rule_coverage(40, 49), 252);
        assert_eq!(rule_coverage(40, 50), 255);
        // Coverage never drops as the rule value rises, nor rises with the
        // border.
        for border in 0..=255u8 {
            for value in 1..=255u8 {
                assert!(rule_coverage(border, value) >= rule_coverage(border, value - 1));
            }
            if border > 0 {
                for value in 0..=255u8 {
                    assert!(rule_coverage(border, value) <= rule_coverage(border - 1, value));
                }
            }
        }
    }

    #[test]
    fn rule_transitions_clear_dark_parts_of_the_rule_first() {
        let mut scene = FrameBuffer::new(4, 1);
        scene.clear(Color::rgb(0, 0, 200));
        let mut frozen = FrameBuffer::new(4, 1);
        frozen.clear(Color::rgb(255, 0, 0));
        // A 2 x 1 rule stretched over the 4-pixel row: black left half,
        // light gray right half.
        let rule =
            Texture::from_rgba(2, 1, vec![Color::rgb(0, 0, 0), Color::rgb(200, 200, 200)]).unwrap();
        // alpha 127 → border 128: value 0 clears, value 200 stays covered.
        apply_rule_transition(&mut scene, &frozen, &rule, 127);
        assert_eq!(scene.pixels[0], Color::rgb(0, 0, 200));
        assert_eq!(scene.pixels[1], Color::rgb(0, 0, 200));
        assert_eq!(scene.pixels[2], Color::rgb(255, 0, 0));
        assert_eq!(scene.pixels[3], Color::rgb(255, 0, 0));
    }

    #[test]
    fn rule_transitions_feather_the_border() {
        let mut scene = FrameBuffer::new(1, 1);
        scene.clear(Color::rgb(0, 0, 0));
        let mut frozen = FrameBuffer::new(1, 1);
        frozen.clear(Color::rgb(255, 255, 255));
        let rule = Texture::from_rgba(1, 1, vec![Color::rgb(129, 129, 129)]).unwrap();
        apply_rule_transition(&mut scene, &frozen, &rule, 127);
        // Coverage 128 of 255: a half blend, not a hard cut.
        assert_eq!(scene.pixels[0], Color::rgb(128, 128, 128));
        let before = scene.clone();
        apply_rule_transition(&mut scene, &frozen, &rule, 0);
        assert_eq!(scene, before, "alpha 0 (border 255) changes nothing");
    }
}
