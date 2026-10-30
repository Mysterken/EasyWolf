//! The map's zoom (command 290, target 2, `wolf_core::screen::MapZoom`)
//! applied to the map layer: Game.exe draws a screen point `p` of the map
//! and its characters at `p + (p - center) × (zoom - 100) / 100`,
//! so the map grows or shrinks around `center` while the
//! pictures and windows keep their size. The host applies this after the
//! scene and before them.
//!
//! Provisional: Game.exe draws each tile and sprite at the zoomed size; this
//! scales the finished map layer instead, sampling the nearest source
//! pixel. Zooming out shows black where the unzoomed screen ends (Game.exe
//! would draw more of the map).

use crate::color::Color;
use crate::framebuffer::FrameBuffer;

/// Zoom percentage at which the map is drawn as it is.
const ACTUAL_SIZE: i64 = 100;

/// Scales `dest` by `percent / 100` around `center` (screen pixels); a
/// no-op at 100 %. Percentages below 1 are taken as 1.
pub fn apply_map_zoom(dest: &mut FrameBuffer, center: (i32, i32), percent: i32) {
    zoom_layer(dest, center, percent, Color::BLACK);
}

/// [`apply_map_zoom`] showing `outside` where the unzoomed layer ends: a
/// layer drawn on a transparent buffer and composited over others keeps
/// them showing there.
pub fn zoom_layer(dest: &mut FrameBuffer, center: (i32, i32), percent: i32, outside: Color) {
    let percent = i64::from(percent.max(1));
    if percent == ACTUAL_SIZE {
        return;
    }
    let source = dest.clone();
    let (cx, cy) = (i64::from(center.0), i64::from(center.1));
    // The source pixel shown at `d`: the inverse of `s + (s - c)(z - 100)
    // / 100`, i.e. `c + (d - c) × 100 / z`, floored.
    let unzoom = |d: u32, c: i64| -> Option<u32> {
        let s = c + ((i64::from(d) - c) * ACTUAL_SIZE).div_euclid(percent);
        u32::try_from(s).ok()
    };
    for y in 0..dest.height {
        let sy = unzoom(y, cy);
        for x in 0..dest.width {
            let color = sy
                .zip(unzoom(x, cx))
                .and_then(|(sy, sx)| source.get_pixel(sx, sy))
                .unwrap_or(outside);
            dest.set_pixel(
                i32::try_from(x).unwrap_or(i32::MAX),
                i32::try_from(y).unwrap_or(i32::MAX),
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A 4 x 4 buffer whose pixel `(x, y)` has red `x` and green `y`.
    fn grid() -> FrameBuffer {
        let mut fb = FrameBuffer::new(4, 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                fb.set_pixel(i32::from(x), i32::from(y), Color::rgb(x, y, 0));
            }
        }
        fb
    }

    fn at(fb: &FrameBuffer, x: u32, y: u32) -> (u8, u8) {
        let c = fb.get_pixel(x, y).unwrap();
        (c.r, c.g)
    }

    #[test]
    fn actual_size_leaves_the_map_alone() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (2, 2), 100);
        assert_eq!(fb, grid());
    }

    #[test]
    fn zooming_in_doubles_around_the_center() {
        // TitleMap event 0: 200 % around the screen center.
        let mut fb = grid();
        apply_map_zoom(&mut fb, (2, 2), 200);
        let row: Vec<_> = (0..4).map(|x| at(&fb, x, 2)).collect();
        assert_eq!(row, [(1, 2), (1, 2), (2, 2), (2, 2)]);
        assert_eq!(at(&fb, 0, 0), (1, 1));
        assert_eq!(at(&fb, 3, 3), (2, 2));
    }

    #[test]
    fn zooming_out_leaves_black_beyond_the_screen() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), 50);
        assert_eq!(at(&fb, 1, 1), (2, 2));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK));
        // Below 1 % is 1 %: everything but the center pixel is off-screen.
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), -7);
        assert_eq!(at(&fb, 0, 0), (0, 0));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::BLACK));
    }
}
