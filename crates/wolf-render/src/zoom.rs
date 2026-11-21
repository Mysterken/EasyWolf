//! The map's zoom (command 290, target 2, `wolf_core::screen::MapZoom`)
//! applied to the map layer: Game.exe draws a screen point `p` of the map
//! and its characters at `p + (p - center) × (zoom - 100) / 100`,
//! so the map grows or shrinks around `center` while the
//! pictures and windows keep their size. The host applies this after the
//! scene and before them.
//!
//! Provisional: Game.exe draws each tile and sprite at the zoomed size; this
//! scales the finished map layer instead, sampling the nearest source
//! pixel (or bilinearly, [`zoom_layer_filtered`]). Zooming out shows black where the unzoomed screen ends (Game.exe
//! would draw more of the map).

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::mix_bilinear;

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
    zoom_layer_filtered(dest, center, percent, outside, false);
}

/// [`zoom_layer`] sampling bilinearly (alpha-weighted, clamped to the layer) when `bilinear` is
/// set, as a game with the bilinear draw mode (`SystemInfo::picture_bilinear`) is drawn; the
/// nearest-pixel path is untouched when it is not.
pub fn zoom_layer_filtered(
    dest: &mut FrameBuffer,
    center: (i32, i32),
    percent: i32,
    outside: Color,
    bilinear: bool,
) {
    let percent = i64::from(percent.max(1));
    if percent == ACTUAL_SIZE {
        return;
    }
    if bilinear {
        zoom_layer_bilinear(dest, center, percent, outside);
        return;
    }
    let (width, height) = (dest.width as usize, dest.height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let (cx, cy) = (i64::from(center.0), i64::from(center.1));
    // The source pixel shown at `d`: the inverse of `s + (s - c)(z - 100)
    // / 100`, i.e. `c + (d - c) × 100 / z`, floored; `None` off the layer.
    let unzoom = |d: usize, c: i64, len: usize| -> Option<usize> {
        let d = i64::try_from(d).ok()?;
        let s = c + ((d - c) * ACTUAL_SIZE).div_euclid(percent);
        usize::try_from(s).ok().filter(|&s| s < len)
    };
    // The source column of every destination column, worked out once: the same for every row.
    let columns: Vec<Option<usize>> = (0..width).map(|x| unzoom(x, cx, width)).collect();
    // A layer of one color (the cleared screen before the map is drawn) looks the same zoomed,
    // unless the zoom shows past its edge.
    let one_color = dest
        .pixels
        .first()
        .is_some_and(|&first| dest.pixels.iter().all(|&pixel| pixel == first));
    if one_color
        && columns.iter().all(Option::is_some)
        && (0..height).all(|y| unzoom(y, cy, height).is_some())
    {
        return;
    }
    let source = dest.clone();
    // Rows that show the same source row are copied from the one before, not worked out again.
    let mut previous: Option<Option<usize>> = None;
    for y in 0..height {
        let source_y = unzoom(y, cy, height);
        let row = y * width..(y + 1) * width;
        if y > 0 && previous == Some(source_y) {
            dest.pixels
                .copy_within((y - 1) * width..row.start, row.start);
            continue;
        }
        previous = Some(source_y);
        let source_row = source_y.and_then(|sy| source.pixels.get(sy * width..(sy + 1) * width));
        let Some(dest_row) = dest.pixels.get_mut(row) else {
            continue;
        };
        for (pixel, column) in dest_row.iter_mut().zip(&columns) {
            *pixel = source_row
                .zip(*column)
                .and_then(|(source_row, sx)| source_row.get(sx).copied())
                .unwrap_or(outside);
        }
    }
}

/// The two source indices and the weight (`0..=256`) of the second that destination pixel `d`
/// blends under a zoom of `percent` around `c`, or `None` where the zoom shows past the layer's
/// `len` pixels. The pixel's center maps to `c + (d + 0.5 - c) * 100 / percent` in source space.
fn zoom_taps(d: usize, c: i64, len: usize, percent: i64) -> Option<(usize, usize, u32)> {
    let d = i64::try_from(d).ok()?;
    let len = i64::try_from(len).ok()?;
    // The source position `p`, as `centered / (2 * percent)`.
    let centered = 2 * c * percent + (2 * d + 1 - 2 * c) * ACTUAL_SIZE;
    let denominator = 2 * percent;
    if centered < 0 || centered >= len * denominator {
        return None;
    }
    // Sample positions sit on pixel centers: the taps straddle `p - 0.5`.
    let shifted = centered - percent;
    let floor = shifted.div_euclid(denominator);
    let weight = u32::try_from(shifted.rem_euclid(denominator) * 256 / denominator).ok()?;
    let clamp = |value: i64| usize::try_from(value.clamp(0, len - 1)).ok();
    Some((clamp(floor)?, clamp(floor + 1)?, weight))
}

/// [`zoom_layer`] with bilinear sampling.
fn zoom_layer_bilinear(dest: &mut FrameBuffer, center: (i32, i32), percent: i64, outside: Color) {
    let (width, height) = (dest.width as usize, dest.height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let (cx, cy) = (i64::from(center.0), i64::from(center.1));
    let columns: Vec<_> = (0..width)
        .map(|x| zoom_taps(x, cx, width, percent))
        .collect();
    let rows: Vec<_> = (0..height)
        .map(|y| zoom_taps(y, cy, height, percent))
        .collect();
    // A layer of one color mixes to itself wherever the zoom stays on the layer, so it is only
    // filled (no copy of the layer is made), and left alone when the zoom shows nothing past it
    // or `outside` is that color too.
    if let Some(&first) = dest.pixels.first()
        && dest.pixels.iter().all(|&pixel| pixel == first)
    {
        let on_layer = columns.iter().all(Option::is_some) && rows.iter().all(Option::is_some);
        if first == outside || on_layer {
            return;
        }
        for (dest_row, row) in dest.pixels.chunks_exact_mut(width).zip(&rows) {
            for (pixel, column) in dest_row.iter_mut().zip(&columns) {
                *pixel = if row.is_some() && column.is_some() {
                    first
                } else {
                    outside
                };
            }
        }
        return;
    }
    let source = dest.clone();
    for (dest_row, row) in dest.pixels.chunks_exact_mut(width).zip(&rows) {
        let Some((y0, y1, wy)) = *row else {
            dest_row.fill(outside);
            continue;
        };
        let (row0, row1) = (
            &source.pixels[y0 * width..(y0 + 1) * width],
            &source.pixels[y1 * width..(y1 + 1) * width],
        );
        for (pixel, column) in dest_row.iter_mut().zip(&columns) {
            *pixel = match *column {
                Some((x0, x1, wx)) => {
                    let (t00, t10, t01, t11) = (row0[x0], row0[x1], row1[x0], row1[x1]);
                    let packed = t00.to_u32_rgba();
                    // The cases `mix_bilinear` opens with, answered without building its
                    // tap array: four equal taps (most of a flat layer) and four transparent
                    // ones (whatever color they carry) that mix to `TRANSPARENT`.
                    if packed == t10.to_u32_rgba()
                        && packed == t01.to_u32_rgba()
                        && packed == t11.to_u32_rgba()
                    {
                        t00
                    } else if (t00.a | t10.a | t01.a | t11.a) == 0 {
                        Color::TRANSPARENT
                    } else {
                        mix_bilinear([t00, t10, t01, t11], (wx, wy))
                    }
                }
                None => outside,
            };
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

    #[test]
    fn a_one_color_layer_zoomed_in_stays_one_color_and_zoomed_out_shows_the_edge() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.clear(Color::rgb(9, 9, 9));
        apply_map_zoom(&mut fb, (2, 2), 300);
        assert!(fb.pixels.iter().all(|&pixel| pixel == Color::rgb(9, 9, 9)));
        apply_map_zoom(&mut fb, (0, 0), 50);
        assert_eq!(fb.get_pixel(1, 1), Some(Color::rgb(9, 9, 9)));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK));
    }

    #[test]
    fn rows_that_show_one_source_row_are_equal() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), 400);
        // At 400 % around the corner, every 4 rows show one source row.
        for y in 0..4 {
            let row: Vec<_> = (0..4).map(|x| at(&fb, x, y)).collect();
            assert_eq!(row, [(0, 0); 4]);
        }
    }

    #[test]
    fn bilinear_zoom_blends_where_nearest_repeats() {
        let source = grid();
        let mut nearest = source.clone();
        zoom_layer_filtered(&mut nearest, (0, 0), 200, Color::BLACK, false);
        let mut smooth = source.clone();
        zoom_layer_filtered(&mut smooth, (0, 0), 200, Color::BLACK, true);
        // Nearest doubles every pixel; bilinear steps by halves between the centers.
        assert_eq!(at(&nearest, 1, 0), (0, 0));
        assert_eq!(at(&nearest, 2, 0), (1, 0));
        assert_eq!(at(&smooth, 0, 0), (0, 0));
        assert_eq!(at(&smooth, 1, 0), (0, 0));
        assert_eq!(at(&smooth, 2, 0), (1, 0));
        assert_eq!(at(&smooth, 3, 0), (1, 0));
        let mut nearest_zoom = source.clone();
        zoom_layer(&mut nearest_zoom, (0, 0), 200, Color::BLACK);
        assert_eq!(nearest, nearest_zoom, "false is the unchanged nearest path");
        // The center between two source pixels of a 3x zoom is their mean.
        let mut third = source;
        zoom_layer_filtered(&mut third, (0, 0), 300, Color::BLACK, true);
        assert_eq!(at(&third, 3, 0), (1, 0));
    }

    #[test]
    fn bilinear_zoom_shows_the_outside_color_past_the_layer() {
        let mut fb = grid();
        zoom_layer_filtered(&mut fb, (0, 0), 50, Color::BLACK, true);
        assert_eq!(fb.get_pixel(3, 3), Some(Color::BLACK));
    }

    /// The bilinear zoom as the plain per-pixel definition: every pixel mixes its four taps.
    fn bilinear_reference(
        source: &FrameBuffer,
        center: (i32, i32),
        percent: i64,
        outside: Color,
    ) -> FrameBuffer {
        let (width, height) = (source.width as usize, source.height as usize);
        let mut out = source.clone();
        for y in 0..height {
            for x in 0..width {
                let taps = zoom_taps(y, i64::from(center.1), height, percent).zip(zoom_taps(
                    x,
                    i64::from(center.0),
                    width,
                    percent,
                ));
                out.pixels[y * width + x] = match taps {
                    Some(((y0, y1, wy), (x0, x1, wx))) => {
                        let at = |sx: usize, sy: usize| source.pixels[sy * width + sx];
                        mix_bilinear([at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)], (wx, wy))
                    }
                    None => outside,
                };
            }
        }
        out
    }

    #[test]
    fn a_bilinear_zoom_of_one_color_equals_the_per_pixel_definition() {
        let paint = Color::rgba(200, 40, 90, 255);
        for color in [paint, Color::TRANSPARENT, Color::BLACK] {
            for (center, percent) in [((3, 2), 50), ((0, 0), 150), ((9, 9), 200), ((-4, 20), 70)] {
                for outside in [Color::BLACK, Color::TRANSPARENT, paint] {
                    let mut layer = FrameBuffer::new(8, 6);
                    layer.pixels.fill(color);
                    let want = bilinear_reference(&layer, center, percent, outside);
                    zoom_layer_filtered(
                        &mut layer,
                        center,
                        i32::try_from(percent).unwrap(),
                        outside,
                        true,
                    );
                    assert!(
                        layer.pixels == want.pixels,
                        "{color:?} {center:?} {percent} {outside:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_bilinear_zoom_of_a_varied_layer_equals_the_per_pixel_definition() {
        for (center, percent) in [((3, 2), 50), ((0, 0), 150), ((7, 5), 300), ((-4, 20), 70)] {
            let mut layer = grid();
            layer.pixels[5] = Color::rgba(9, 9, 9, 0);
            layer.pixels[6] = Color::rgba(90, 20, 200, 77);
            let want = bilinear_reference(&layer, center, percent, Color::TRANSPARENT);
            zoom_layer_filtered(
                &mut layer,
                center,
                i32::try_from(percent).unwrap(),
                Color::TRANSPARENT,
                true,
            );
            assert!(layer.pixels == want.pixels, "{center:?} {percent}");
        }
    }
}
