//! Aspect-preserving whole-number scaling with letterbox / pillarbox margins (and a centered crop
//! when the window is smaller than the frame).

use wolf_render::FrameBuffer;

use super::{MARGIN_PIXEL, to_surface_pixel};
use crate::ViewRect;

/// How [`blit_framebuffer_integer`] places a `src` image in a `dst` window, both in
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IntegerLayout {
    /// Whole-number factor, at least 1.
    scale: usize,
    /// Margins when the image is smaller than the window...
    offset: (usize, usize),
    /// ...or the cropped border when it is larger (only possible at 1x).
    crop: (usize, usize),
    /// The scaled image's size, before cropping.
    view: (usize, usize),
}

impl IntegerLayout {
    /// `None` if either size has a zero side.
    fn new(src: (usize, usize), dst: (usize, usize)) -> Option<Self> {
        let ((sw, sh), (dw, dh)) = (src, dst);
        if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
            return None;
        }
        let scale = (dw / sw).min(dh / sh).max(1);
        let view = (sw * scale, sh * scale);
        Some(Self {
            scale,
            offset: (dw.saturating_sub(view.0) / 2, dh.saturating_sub(view.1) / 2),
            crop: (view.0.saturating_sub(dw) / 2, view.1.saturating_sub(dh) / 2),
            view,
        })
    }
}

/// Where [`blit_framebuffer_integer`] draws a `frame` (width, height) image in a
/// `window` of this many pixels: the rectangle that maps a window pixel to
/// the frame's pixels, which starts before the window's edge when the image
/// is cropped. Empty for an empty frame or window.
pub fn integer_view_rect(frame: (u32, u32), window: (u32, u32)) -> ViewRect {
    let size = |(w, h): (u32, u32)| (w as usize, h as usize);
    let Some(layout) = IntegerLayout::new(size(frame), size(window)) else {
        return ViewRect::from_pixels(0, 0, 0, 0);
    };
    let origin = |offset: usize, crop: usize| {
        i64::try_from(offset).unwrap_or(0) - i64::try_from(crop).unwrap_or(0)
    };
    ViewRect::from_pixels(
        origin(layout.offset.0, layout.crop.0),
        origin(layout.offset.1, layout.crop.1),
        u32::try_from(layout.view.0).unwrap_or(u32::MAX),
        u32::try_from(layout.view.1).unwrap_or(u32::MAX),
    )
}

/// Nearest-neighbor upscales `src` by the largest integer factor that fits
/// `dst_width` x `dst_height`, centered, and clears the remaining margins to black.
///
/// The factor is at least 1: a destination smaller than `src` shows the center
/// of the image at 1x. Nothing is written if `dst` holds fewer than
/// `dst_width * dst_height` pixels.
pub fn blit_framebuffer_integer(
    src: &FrameBuffer,
    dst: &mut [u32],
    dst_width: u32,
    dst_height: u32,
) {
    let (dw, dh) = (dst_width as usize, dst_height as usize);
    let Some(dst) = dw.checked_mul(dh).and_then(|len| dst.get_mut(..len)) else {
        return;
    };
    let (sw, sh) = (src.width as usize, src.height as usize);
    let layout = IntegerLayout::new((sw, sh), (dw, dh)).filter(|_| src.pixels.len() >= sw * sh);
    let Some(layout) = layout else {
        dst.fill(MARGIN_PIXEL);
        return;
    };
    let visible = (layout.view.0.min(dw), layout.view.1.min(dh));
    clear_margins(dst, dw, layout.offset, visible);
    if layout.scale == 1 {
        // The rows of the window the image covers.
        let rows = dst[layout.offset.1 * dw..]
            .chunks_exact_mut(dw)
            .take(visible.1)
            .map(|row| &mut row[layout.offset.0..layout.offset.0 + visible.0]);
        copy_rows(src, rows, layout.crop);
    } else {
        // A scaled image always fits: only 1x is ever cropped.
        scale_rows(src, dst, dw, layout);
    }
}

/// Clears what lies around the `visible` image placed at `offset` in `dst`, rows of `width`.
fn clear_margins(
    dst: &mut [u32],
    width: usize,
    (left, top): (usize, usize),
    (visible_w, visible_h): (usize, usize),
) {
    let (above, rest) = dst.split_at_mut(top * width);
    above.fill(MARGIN_PIXEL);
    let (rows, below) = rest.split_at_mut(visible_h * width);
    below.fill(MARGIN_PIXEL);
    if visible_w < width {
        for row in rows.chunks_exact_mut(width) {
            row[..left].fill(MARGIN_PIXEL);
            row[left + visible_w..].fill(MARGIN_PIXEL);
        }
    }
}

/// The 1x blit: each row of `rows` is a run of `src`'s pixels, past the `crop`.
fn copy_rows<'a>(
    src: &FrameBuffer,
    rows: impl Iterator<Item = &'a mut [u32]>,
    (crop_x, crop_y): (usize, usize),
) {
    let source = src.pixels.chunks_exact(src.width as usize).skip(crop_y);
    for (out, pixels) in rows.zip(source) {
        for (out, &pixel) in out.iter_mut().zip(&pixels[crop_x..]) {
            *out = to_surface_pixel(pixel);
        }
    }
}

/// The blit above 1x, where the whole scaled image is inside the window.
fn scale_rows(src: &FrameBuffer, dst: &mut [u32], width: usize, layout: IntegerLayout) {
    let IntegerLayout {
        scale,
        offset: (left, top),
        view: (view_w, view_h),
        ..
    } = layout;
    let source = src.pixels.chunks_exact(src.width as usize);
    for (index, pixels) in (0..view_h / scale).zip(source) {
        let start = (top + index * scale) * width + left;
        for (run, &pixel) in dst[start..start + view_w]
            .chunks_exact_mut(scale)
            .zip(pixels)
        {
            run.fill(to_surface_pixel(pixel));
        }
        // The rows that repeat this source row are copied, not recomputed.
        for repeat in 1..scale {
            dst.copy_within(start..start + view_w, start + repeat * width);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_render::Color;

    const GARBAGE: u32 = 0xDEAD_BEEF;

    /// A 2 x 2 source: red, green / blue, white.
    fn quad() -> FrameBuffer {
        let mut fb = FrameBuffer::new(2, 2);
        fb.pixels = vec![Color::RED, Color::GREEN, Color::BLUE, Color::WHITE];
        fb
    }

    fn scaled(src: &FrameBuffer, w: u32, h: u32) -> Vec<u32> {
        let mut dst = vec![GARBAGE; (w * h) as usize];
        blit_framebuffer_integer(src, &mut dst, w, h);
        dst
    }

    const R: u32 = to_surface_pixel(Color::RED);
    const G: u32 = to_surface_pixel(Color::GREEN);
    const B: u32 = to_surface_pixel(Color::BLUE);
    const W: u32 = to_surface_pixel(Color::WHITE);
    const M: u32 = MARGIN_PIXEL;

    #[test]
    fn surface_pixels_have_a_zero_top_byte() {
        assert_eq!(R, 0x00FF_0000);
        assert_eq!(W, 0x00FF_FFFF);
        assert_eq!(to_surface_pixel(Color::rgba(1, 2, 3, 0x80)), 0x0001_0203);
    }

    #[test]
    fn integer_2x_scale_copies_pixels() {
        #[rustfmt::skip]
        let expected = vec![
            R, R, G, G,
            R, R, G, G,
            B, B, W, W,
            B, B, W, W,
        ];
        assert_eq!(scaled(&quad(), 4, 4), expected);
    }

    #[test]
    fn integer_3x_scale_copies_pixels() {
        let dst = scaled(&quad(), 6, 6);
        assert_eq!(&dst[..6], &[R, R, R, G, G, G]);
        assert_eq!(&dst[2 * 6..3 * 6], &[R, R, R, G, G, G]);
        assert_eq!(&dst[3 * 6..4 * 6], &[B, B, B, W, W, W]);
        assert_eq!(&dst[5 * 6..], &[B, B, B, W, W, W]);
    }

    #[test]
    fn centers_with_pillarboxing() {
        // 6 x 4: scale 2, a 4 x 4 image with one black column each side.
        #[rustfmt::skip]
        let expected = vec![
            M, R, R, G, G, M,
            M, R, R, G, G, M,
            M, B, B, W, W, M,
            M, B, B, W, W, M,
        ];
        assert_eq!(scaled(&quad(), 6, 4), expected);
    }

    #[test]
    fn centers_with_letterboxing() {
        // 4 x 6: scale 2, a 4 x 4 image with one black row above and below.
        #[rustfmt::skip]
        let expected = vec![
            M, M, M, M,
            R, R, G, G,
            R, R, G, G,
            B, B, W, W,
            B, B, W, W,
            M, M, M, M,
        ];
        assert_eq!(scaled(&quad(), 4, 6), expected);
    }

    #[test]
    fn uses_the_largest_factor_that_fits_both_axes() {
        // 7 x 5: horizontal fits 3x but vertical only 2x; margins round down.
        let dst = scaled(&quad(), 7, 5);
        assert_eq!(&dst[..7], &[M, R, R, G, G, M, M]);
        assert_eq!(&dst[4 * 7..], &[M, M, M, M, M, M, M]);
    }

    #[test]
    fn crops_the_center_when_the_destination_is_smaller() {
        let mut src = FrameBuffer::new(4, 4);
        for (i, p) in src.pixels.iter_mut().enumerate() {
            *p = Color::rgb(u8::try_from(i).unwrap(), 0, 0);
        }
        // 2 x 2 window: the source's central 2 x 2 at 1x.
        let pixel = |i: u8| to_surface_pixel(Color::rgb(i, 0, 0));
        assert_eq!(
            scaled(&src, 2, 2),
            vec![pixel(5), pixel(6), pixel(9), pixel(10)]
        );
        // Wider than the source but shorter: no crash, centered horizontally.
        let dst = scaled(&src, 6, 2);
        assert_eq!(&dst[..6], &[M, pixel(4), pixel(5), pixel(6), pixel(7), M]);
    }

    #[test]
    fn zero_dimensions_are_safe() {
        blit_framebuffer_integer(&quad(), &mut [], 0, 0);
        blit_framebuffer_integer(&quad(), &mut [], 0, 10);
        blit_framebuffer_integer(&quad(), &mut [], 10, 0);
        // An empty source only clears the destination.
        let empty = FrameBuffer::new(0, 0);
        assert_eq!(scaled(&empty, 3, 2), vec![M; 6]);
    }

    #[test]
    fn short_destination_is_left_untouched() {
        let mut dst = vec![GARBAGE; 15];
        blit_framebuffer_integer(&quad(), &mut dst, 4, 4);
        assert!(dst.iter().all(|&p| p == GARBAGE));
        // A longer slice is only written up to width * height.
        let mut dst = vec![GARBAGE; 17];
        blit_framebuffer_integer(&quad(), &mut dst, 4, 4);
        assert_eq!(dst[16], GARBAGE);
        assert_eq!(dst[15], W);
    }

    #[test]
    fn inconsistent_source_only_clears() {
        let mut src = quad();
        src.pixels.pop();
        assert_eq!(scaled(&src, 4, 4), vec![M; 16]);
    }

    /// A frame whose pixel (x, y) is the colour `x + 256 * y`... small enough
    /// for a test: each pixel names its own coordinates.
    fn coordinates(w: u32, h: u32) -> FrameBuffer {
        let mut fb = FrameBuffer::new(w, h);
        for y in 0..h {
            for x in 0..w {
                fb.pixels[(y * w + x) as usize] =
                    Color::rgb(u8::try_from(x).unwrap(), u8::try_from(y).unwrap(), 1);
            }
        }
        fb
    }

    #[test]
    fn the_view_rect_is_where_the_frame_is_drawn() {
        // For every window pixel: the margin has no frame pixel, the rest
        // shows the frame pixel the view rect maps it to. Windows that
        // pillarbox, letterbox, fit exactly, take the 3x factor and crop.
        let frame = coordinates(4, 3);
        for (w, h) in [
            (4, 3),
            (8, 6),
            (13, 7),
            (10, 20),
            (9, 9),
            (3, 2),
            (2, 5),
            (1, 1),
        ] {
            let drawn = scaled(&frame, w, h);
            let view = integer_view_rect((4, 3), (w, h));
            for y in 0..h {
                for x in 0..w {
                    let at = view.logical((f64::from(x), f64::from(y)), (4, 3));
                    let pixel = drawn[(y * w + x) as usize];
                    match at {
                        Some((lx, ly)) if (0..4).contains(&lx) && (0..3).contains(&ly) => {
                            let color =
                                Color::rgb(u8::try_from(lx).unwrap(), u8::try_from(ly).unwrap(), 1);
                            assert_eq!(pixel, to_surface_pixel(color), "{w}x{h} at {x},{y}");
                        }
                        _ => assert_eq!(pixel, M, "{w}x{h} margin at {x},{y}"),
                    }
                }
            }
        }
    }

    /// Every window around the frame: the margins are only cleared where the frame is not drawn,
    /// so each pixel is checked to hold the frame's or the margin's, never what was there before.
    #[test]
    fn every_pixel_is_written_at_every_window_size() {
        let frame = coordinates(4, 3);
        for w in 1..=14u32 {
            for h in 1..=11u32 {
                let scale = (w / 4).min(h / 3).max(1);
                // Where the frame starts: positive in a margin, negative when cropped.
                let origin = |window: u32, side: u32| {
                    let (window, view) = (i64::from(window), i64::from(side * scale));
                    if window >= view {
                        (window - view) / 2
                    } else {
                        -((view - window) / 2)
                    }
                };
                let source = |at: u32, origin: i64, side: u32| {
                    let inside = i64::from(at) - origin;
                    (0..i64::from(side * scale))
                        .contains(&inside)
                        .then(|| u8::try_from(inside / i64::from(scale)).unwrap())
                };
                let expected: Vec<u32> = (0..h)
                    .flat_map(|y| (0..w).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        let sx = source(x, origin(w, 4), 4);
                        let sy = source(y, origin(h, 3), 3);
                        sx.zip(sy)
                            .map_or(M, |(sx, sy)| to_surface_pixel(Color::rgb(sx, sy, 1)))
                    })
                    .collect();
                assert_eq!(scaled(&frame, w, h), expected, "{w}x{h}");
            }
        }
    }

    #[test]
    fn the_view_rect_of_nothing_is_empty() {
        for (frame, window) in [((0, 3), (4, 4)), ((4, 3), (0, 4)), ((4, 0), (4, 0))] {
            assert_eq!(
                integer_view_rect(frame, window).logical((1.0, 1.0), (4, 3)),
                None
            );
        }
    }
}
