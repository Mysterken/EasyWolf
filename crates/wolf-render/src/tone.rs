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
//! windows. Provisional: `DxLib`'s blend rounding,
//! here `(src × a + dst × (255 − a)) / 255`, truncated.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::parallel::{Split, row_strips};

/// Applies `offsets` (red, green, blue, `0` unchanged) to every pixel of
/// `dest`, in parallel strips on a large frame.
pub fn apply_screen_tone(dest: &mut FrameBuffer, offsets: [i32; 3]) {
    tone_in(Split::for_pixels(dest.pixels.len()), dest, offsets);
}

/// [`apply_screen_tone`] split as `split` says.
fn tone_in(split: Split, dest: &mut FrameBuffer, offsets: [i32; 3]) {
    if offsets == [0; 3] {
        return;
    }
    let [r_lut, g_lut, b_lut] = tone_lut(offsets);
    row_strips(split, &mut dest.pixels, 1, |_, pixels| {
        for pixel in pixels {
            pixel.r = r_lut[usize::from(pixel.r)];
            pixel.g = g_lut[usize::from(pixel.g)];
            pixel.b = b_lut[usize::from(pixel.b)];
        }
    });
}

/// The output byte of each input byte `0..=255` for the red, green and blue channels under tone
/// `offsets`: each channel `v` becomes `v × (255 + offset) / 255`, clamped to `0..=255` (alpha is
/// not toned). Game.exe draws the character flash (command 290) the same way.
pub(crate) fn tone_lut(offsets: [i32; 3]) -> [[u8; 256]; 3] {
    let mut lut = [[0; 256]; 3];
    for (table, offset) in lut.iter_mut().zip(offsets) {
        let factor = i64::from(offset).saturating_add(255).max(0);
        for (value, out) in (0..=u8::MAX).zip(table.iter_mut()) {
            *out = u8::try_from((i64::from(value) * factor / 255).min(255)).unwrap_or(u8::MAX);
        }
    }
    lut
}

/// Blends `color` over every pixel of `dest` at `alpha` (255 opaque), in parallel strips on a
/// large frame.
pub fn apply_screen_flash(dest: &mut FrameBuffer, color: [u8; 3], alpha: u8) {
    flash_in(Split::for_pixels(dest.pixels.len()), dest, color, alpha);
}

/// [`apply_screen_flash`] split as `split` says.
fn flash_in(split: Split, dest: &mut FrameBuffer, color: [u8; 3], alpha: u8) {
    if alpha == 0 {
        return;
    }
    let a = u32::from(alpha);
    let mix = |dst: u8, src: u8| {
        let value = (u32::from(src) * a + u32::from(dst) * (255 - a)) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    let [r, g, b] = color;
    row_strips(split, &mut dest.pixels, 1, |_, pixels| {
        for pixel in pixels {
            *pixel = Color {
                r: mix(pixel.r, r),
                g: mix(pixel.g, g),
                b: mix(pixel.b, b),
                a: pixel.a,
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_table_holds_the_scaled_clamped_channel() {
        let lut = tone_lut([-178, 0, 255]);
        assert_eq!(lut[0][255], 77);
        assert_eq!(lut[0][0], 0);
        assert_eq!(lut[1], std::array::from_fn(|v| u8::try_from(v).unwrap()));
        assert_eq!(lut[2][200], 255, "clamped");
        // An offset past -255 is black.
        assert_eq!(tone_lut([-400; 3])[0][255], 0);
    }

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

    #[test]
    fn the_parallel_tone_and_flash_match_the_sequential_ones_byte_for_byte() {
        use crate::parallel::{LARGE, noise_frame};
        let frame = noise_frame(LARGE.0, LARGE.1, 7);
        let (mut sequential, mut parallel) = (frame.clone(), frame.clone());
        tone_in(Split::Sequential, &mut sequential, [-178, 40, 255]);
        tone_in(Split::Parallel, &mut parallel, [-178, 40, 255]);
        assert!(sequential == parallel, "tone");
        assert!(sequential != frame, "the tone changed the frame");
        flash_in(Split::Sequential, &mut sequential, [10, 200, 90], 131);
        flash_in(Split::Parallel, &mut parallel, [10, 200, 90], 131);
        assert!(sequential == parallel, "flash");
        // The public calls take the parallel path on a frame this large.
        let mut public = frame;
        apply_screen_tone(&mut public, [-178, 40, 255]);
        apply_screen_flash(&mut public, [10, 200, 90], 131);
        assert!(public == parallel, "public");
    }
}
