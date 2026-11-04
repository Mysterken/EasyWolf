// crates/wolf-render/src/debug_overlay.rs
//! The developer overlays drawn over a map scene: a tint on a blocked tile and an event's ID.
//!
//! Both are drawn straight into a [`FrameBuffer`] with the built-in 8 x 8 glyphs, so they need no
//! font engine and take no allocation.

use crate::color::Color;
use crate::font::{self, GLYPH_SIZE};
use crate::framebuffer::FrameBuffer;

/// The fill of a blocked tile.
pub const BLOCKED_FILL: Color = Color::rgba(220, 40, 40, 110);
/// The 1 pixel border of a blocked tile.
pub const BLOCKED_BORDER: Color = Color::rgba(255, 80, 80, 180);
/// The pill behind an event's ID.
pub const LABEL_PILL: Color = Color::rgba(0, 0, 0, 190);
/// The ID's digits.
pub const LABEL_TEXT: Color = Color::rgba(255, 235, 80, 255);

/// Blends `fill` over the `size` x `size` tile with its top-left at `(x, y)` and `border` over
/// its outermost pixels. What falls outside `dest` is clipped.
pub fn tint_tile(dest: &mut FrameBuffer, x: i32, y: i32, size: u32, fill: Color, border: Color) {
    let last = i32::try_from(size).unwrap_or(i32::MAX) - 1;
    for dy in 0..=last {
        for dx in 0..=last {
            let edge = dx == 0 || dy == 0 || dx == last || dy == last;
            dest.blend_pixel(
                x.saturating_add(dx),
                y.saturating_add(dy),
                if edge { border } else { fill },
            );
        }
    }
}

/// Draws `text` with the built-in glyphs, one pixel a glyph pixel, on a pill of `pill` with its
/// top-left at `(x, y)`.
pub fn label(dest: &mut FrameBuffer, text: &str, x: i32, y: i32, color: Color, pill: Color) {
    let glyph = i32::try_from(GLYPH_SIZE).unwrap_or(8);
    let width = i32::try_from(text.chars().count())
        .unwrap_or(0)
        .saturating_mul(glyph);
    for dy in 0..glyph {
        for dx in 0..width {
            dest.blend_pixel(x.saturating_add(dx), y.saturating_add(dy), pill);
        }
    }
    for (index, c) in (0i32..).zip(text.chars()) {
        let left = x.saturating_add(index.saturating_mul(glyph));
        for (row, bits) in (0i32..).zip(font::glyph(c)) {
            for col in 0..glyph {
                if bits & (1 << col) != 0 {
                    dest.blend_pixel(left.saturating_add(col), y.saturating_add(row), color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(frame: &FrameBuffer, color: Color) -> usize {
        frame.pixels.iter().filter(|&&pixel| pixel == color).count()
    }

    #[test]
    fn a_tile_gets_a_fill_inside_a_border() {
        let mut frame = FrameBuffer::new(8, 8);
        frame.clear(Color::BLACK);
        tint_tile(
            &mut frame,
            2,
            2,
            4,
            Color::rgba(255, 255, 255, 255),
            Color::rgba(255, 0, 0, 255),
        );
        assert_eq!(count(&frame, Color::rgba(255, 0, 0, 255)), 12);
        assert_eq!(count(&frame, Color::rgba(255, 255, 255, 255)), 4);
        assert_eq!(frame.get_pixel(1, 1), Some(Color::BLACK));
    }

    #[test]
    fn a_tile_off_the_frame_is_clipped() {
        let mut frame = FrameBuffer::new(4, 4);
        frame.clear(Color::BLACK);
        tint_tile(&mut frame, -2, 3, 8, BLOCKED_FILL, BLOCKED_BORDER);
        tint_tile(&mut frame, 100, 100, 8, BLOCKED_FILL, BLOCKED_BORDER);
        assert_ne!(frame.get_pixel(0, 3), Some(Color::BLACK));
        assert_eq!(frame.get_pixel(0, 0), Some(Color::BLACK));
    }

    #[test]
    fn a_label_draws_its_glyph_pixels_on_a_pill() {
        let mut frame = FrameBuffer::new(32, 8);
        frame.clear(Color::rgba(0, 0, 0, 255));
        let text = Color::rgba(255, 235, 80, 255);
        label(&mut frame, "#1", 0, 0, text, Color::rgba(0, 0, 0, 255));
        let lit: u32 = ['#', '1']
            .iter()
            .flat_map(|&c| font::glyph(c).iter().map(|row| row.count_ones()))
            .sum();
        assert_eq!(count(&frame, text), lit as usize);
        assert_eq!(frame.get_pixel(20, 0), Some(Color::rgba(0, 0, 0, 255)));
    }
}
