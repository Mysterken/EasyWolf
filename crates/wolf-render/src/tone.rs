//! The screen color tone (command 151, `wolf_core::screen`) applied to the
//! map layer: each channel `v` becomes `v × (255 + offset) / 255`, clamped
//! to 255. Game.exe draws the map with `DxLib`'s draw brightness at
//! `255 + offset` (at most 255) and, for positive offsets, a second
//! additive pass; its pictures (positive IDs) and windows are drawn
//! without the tone, so the host applies this after the scene and before
//! them.
//!
//! The flash (command 151 with bit 24) is a box over the whole screen in
//! the flash's color, alpha-blended (`DxLib` blend mode 1) at
//! the flash's alpha, drawn after the pictures and before the message
//! windows (Game.exe). Provisional: `DxLib`'s blend rounding,
//! here `(src × a + dst × (255 − a)) / 255`, truncated.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;

/// Applies `offsets` (red, green, blue, `0` unchanged) to every pixel of
/// `dest`.
pub fn apply_screen_tone(dest: &mut FrameBuffer, offsets: [i32; 3]) {
    if offsets == [0; 3] {
        return;
    }
    for pixel in &mut dest.pixels {
        *pixel = toned(*pixel, offsets);
    }
}

/// `color` drawn with tone `offsets` (red, green, blue): each channel `v`
/// becomes `v × (255 + offset) / 255`, clamped to `0..=255`; alpha is kept.
/// Game.exe draws the character flash (command 290) the same way.
pub(crate) fn toned(color: Color, offsets: [i32; 3]) -> Color {
    let scale = |value: u8, offset: i32| {
        let factor = i64::from(offset).saturating_add(255).max(0);
        u8::try_from((i64::from(value) * factor / 255).min(255)).unwrap_or(u8::MAX)
    };
    Color {
        r: scale(color.r, offsets[0]),
        g: scale(color.g, offsets[1]),
        b: scale(color.b, offsets[2]),
        a: color.a,
    }
}

/// Blends `color` over every pixel of `dest` at `alpha` (255 opaque).
pub fn apply_screen_flash(dest: &mut FrameBuffer, color: [u8; 3], alpha: u8) {
    if alpha == 0 {
        return;
    }
    let a = u32::from(alpha);
    let mix = |dst: u8, src: u8| {
        let value = (u32::from(src) * a + u32::from(dst) * (255 - a)) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    let [r, g, b] = color;
    for pixel in &mut dest.pixels {
        *pixel = Color {
            r: mix(pixel.r, r),
            g: mix(pixel.g, g),
            b: mix(pixel.b, b),
            a: pixel.a,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn tones_scale_each_channel() {
        let mut fb = FrameBuffer::new(2, 1);
        fb.set_pixel(0, 0, Color::rgb(200, 100, 50));
        fb.set_pixel(1, 0, Color::WHITE);
        let before = fb.clone();
        apply_screen_tone(&mut fb, [0; 3]);
        assert_eq!(fb, before);
        // Dungeon: 30 %, 30 %, 40 % = -178, -178, -153.
        apply_screen_tone(&mut fb, [-178, -178, -153]);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(60, 30, 20)));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::rgb(77, 77, 102)));
        // Brightening saturates; -255 and below is black.
        let mut fb = FrameBuffer::new(1, 1);
        fb.set_pixel(0, 0, Color::rgb(200, 100, 50));
        apply_screen_tone(&mut fb, [127, -300, 255]);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(255, 0, 100)));
    }

    #[test]
    fn flashes_blend_over_the_screen() {
        let mut fb = FrameBuffer::new(2, 1);
        fb.set_pixel(0, 0, Color::rgb(200, 100, 0));
        fb.set_pixel(1, 0, Color::BLACK);
        let before = fb.clone();
        apply_screen_flash(&mut fb, [255; 3], 0);
        assert_eq!(fb, before, "alpha 0 draws nothing");
        // The healing flash's first frame: white at 242 of 255.
        apply_screen_flash(&mut fb, [255; 3], 242);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(252, 247, 242)));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::rgb(242, 242, 242)));
        apply_screen_flash(&mut fb, [10, 20, 30], 255);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(10, 20, 30)));
    }
}
