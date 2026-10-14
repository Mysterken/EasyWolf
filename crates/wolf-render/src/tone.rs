//! The screen color tone (command 151, `wolf_core::screen`) applied to the
//! map layer: each channel `v` becomes `v × (255 + offset) / 255`, clamped
//! to 255. Game.exe draws the map with `DxLib`'s draw brightness at
//! `255 + offset` (at most 255) and, for positive offsets, a second
//! additive pass; its pictures (positive IDs) and windows are drawn
//! without the tone, so the host applies this after the scene and before
//! them.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;

/// Applies `offsets` (red, green, blue, `0` unchanged) to every pixel of
/// `dest`.
pub fn apply_screen_tone(dest: &mut FrameBuffer, offsets: [i32; 3]) {
    if offsets == [0; 3] {
        return;
    }
    let [r, g, b] = offsets.map(|offset| i64::from(offset).saturating_add(255).max(0));
    let scale = |value: u8, factor: i64| {
        u8::try_from((i64::from(value) * factor / 255).min(255)).unwrap_or(u8::MAX)
    };
    for pixel in &mut dest.pixels {
        *pixel = Color {
            r: scale(pixel.r, r),
            g: scale(pixel.g, g),
            b: scale(pixel.b, b),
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
}
