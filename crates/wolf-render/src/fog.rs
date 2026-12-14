//! The fog pass: an image drawn in a box of its own size (scrolled with a wrap inside it),
//! blended onto everything the map scene drew.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};
use wolf_core::FogBlend;

/// The fog a frame is finished with.
#[derive(Debug, Clone, Copy)]
pub struct Fog<'a> {
    /// The fog image. It covers one box of its own size, wrapped by `shift`; it is never
    /// repeated beyond that box.
    pub texture: &'a Texture,
    /// Where the image's box starts in the frame, in whole pixels; `(0, 0)` for the nominal frame.
    pub origin: (i32, i32),
    /// How far the image is scrolled inside its box, in whole pixels (the scroll output divided
    /// by 8); the part pushed past the box's right or bottom edge wraps to the left or top.
    pub shift: (i32, i32),
    /// How the fog is combined with the frame.
    pub blend: FogBlend,
    /// The fog's alpha ([`wolf_core::fog_alpha`]); 0 draws nothing.
    pub alpha: u8,
}

impl Fog<'_> {
    /// This fog for a frame whose pixel `(inset.0, inset.1)` is the top-left of the frame the fog
    /// is anchored to, so the wider frame's middle shows the same fog as the nominal one.
    pub fn inset_by(&self, inset: (i32, i32)) -> Self {
        Self {
            origin: (
                self.origin.0.saturating_add(inset.0),
                self.origin.1.saturating_add(inset.1),
            ),
            ..*self
        }
    }
}

/// Draws the fog's image over `dest`: its box, scrolled by `fog.shift` with a wrap, each pixel
/// blended with `fog.blend` and `fog.alpha`. Pixels outside the box are left alone.
pub fn render_fog(dest: &mut FrameBuffer, fog: &Fog<'_>) {
    fog_quads((dest.width, dest.height), fog, |src, at| {
        blend_region(dest, fog.texture, src, at, fog.blend, fog.alpha);
    });
}

/// One axis of the wrap: the `(first image index, first frame index, length)` of each of the at
/// most two runs that make up a box of `size` pixels scrolled by `shift`, clipped to
/// `0..limit` of the frame.
fn wrap_runs(shift: i32, origin: i32, size: u32, limit: u32) -> [Option<(u32, i32, u32)>; 2] {
    let size = i64::from(size);
    let scroll = i64::from(shift).rem_euclid(size);
    // Within the box, the image's tail comes first and its head follows.
    let runs = [(size - scroll, 0, scroll), (0, scroll, size - scroll)];
    runs.map(|(src, rel, len)| {
        let start = i64::from(origin) + rel;
        let (first, last) = (start.max(0), (start + len).min(i64::from(limit)));
        if last <= first {
            return None;
        }
        Some((
            u32::try_from(src + (first - start)).ok()?,
            i32::try_from(first).ok()?,
            u32::try_from(last - first).ok()?,
        ))
    })
}

/// The pieces of the fog's image [`render_fog`] blends over a `view`, as the image region and
/// the frame position of its top-left: the four wrap quadrants of the image's box, clipped to
/// the box and the view. Shared by the CPU rasterizer and the GPU batcher.
pub(crate) fn fog_quads(view: (u32, u32), fog: &Fog<'_>, mut draw: impl FnMut(Rect, (i32, i32))) {
    let texture = fog.texture;
    if texture.width == 0 || texture.height == 0 || fog.alpha == 0 {
        return;
    }
    let columns = wrap_runs(fog.shift.0, fog.origin.0, texture.width, view.0);
    let rows = wrap_runs(fog.shift.1, fog.origin.1, texture.height, view.1);
    for &(sy, dy, h) in rows.iter().flatten() {
        for &(sx, dx, w) in columns.iter().flatten() {
            draw(Rect::new(sx, sy, w, h), (dx, dy));
        }
    }
}

/// One run of an axis of [`fog_quads_f32`]: the first image pixel, the pixels read, and where
/// they start and end on the frame.
type Run = (u32, u32, f32, f32);

/// [`wrap_runs`] with the image scrolled `drift` (`0..1`) of a pixel further. Runs read whole
/// image pixels, so with a drift the outer two may reach less than a pixel past the box.
fn drifted_runs((shift, drift): (i32, f32), origin: i32, size: u32, limit: u32) -> Vec<Run> {
    let size = i64::from(size);
    let origin = i64::from(origin);
    let (low, high) = (origin.max(0), (origin + size).min(i64::from(limit)));
    if high <= low || size <= 0 {
        return Vec::new();
    }
    // Frame position of image pixel 0, before the drift.
    let zero = origin + i64::from(shift).rem_euclid(size);
    let mut at = low - zero - i64::from(drift > 0.0);
    let end = high - zero;
    let mut runs = Vec::with_capacity(3);
    #[allow(clippy::cast_precision_loss)]
    let place = |pixel: i64| (zero + pixel) as f32 + drift;
    while at < end {
        let source = at.rem_euclid(size);
        let length = (size - source).min(end - at);
        let (Ok(source), Ok(count)) = (u32::try_from(source), u32::try_from(length)) else {
            break;
        };
        runs.push((source, count, place(at), place(at + length)));
        at += length;
    }
    runs
}

/// [`fog_quads`] for a scroll with a fraction of a pixel (`drift`, each in `0..1`, added to
/// `fog.shift`): `draw` gets the image region and the top-left and bottom-right corners of the
/// box it covers, in frame pixels.
pub(crate) fn fog_quads_f32(
    view: (u32, u32),
    fog: &Fog<'_>,
    drift: (f32, f32),
    mut draw: impl FnMut(Rect, (f32, f32), (f32, f32)),
) {
    let texture = fog.texture;
    if texture.width == 0 || texture.height == 0 || fog.alpha == 0 {
        return;
    }
    let columns = drifted_runs((fog.shift.0, drift.0), fog.origin.0, texture.width, view.0);
    let rows = drifted_runs((fog.shift.1, drift.1), fog.origin.1, texture.height, view.1);
    for &(sy, h, top, bottom) in &rows {
        for &(sx, w, left, right) in &columns {
            draw(Rect::new(sx, sy, w, h), (left, top), (right, bottom));
        }
    }
}

/// The `src` region of `texture` blended onto `dest` with its top-left at `at`; the region is
/// already clipped to `dest`.
fn blend_region(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    at: (i32, i32),
    mode: FogBlend,
    alpha: u8,
) {
    let (Ok(dx0), Ok(dy0)) = (usize::try_from(at.0), usize::try_from(at.1)) else {
        return;
    };
    let (tx0, ty0) = (src.x as usize, src.y as usize);
    let copy_w = src.width as usize;
    let (tex_stride, dst_stride) = (texture.width as usize, dest.width as usize);
    for row in 0..src.height as usize {
        let (s0, d0) = (
            (ty0 + row) * tex_stride + tx0,
            (dy0 + row) * dst_stride + dx0,
        );
        let (Some(src_row), Some(dst_row)) = (
            texture.pixels.get(s0..s0 + copy_w),
            dest.pixels.get_mut(d0..d0 + copy_w),
        ) else {
            continue;
        };
        for (&src, dst) in src_row.iter().zip(dst_row.iter_mut()) {
            if src.a != 0 {
                *dst = blend(*dst, src, mode, alpha);
            }
        }
    }
}

/// `src` drawn onto the opaque `dst` with `alpha` (scaled by the source's
/// own alpha), by `blend`:
/// * normal: source over;
/// * add: `dst + src * a`, to 255;
/// * subtract: `dst - src * a`, from 0;
/// * multiply: `dst * src / 255` mixed in by `a`.
///
/// Rounded to nearest. `DxLib`'s exact rounding is not verified.
pub(crate) fn blend(dst: Color, src: Color, mode: FogBlend, alpha: u8) -> Color {
    // The effective alpha: the fog's, scaled by the pixel's own.
    let a = (u32::from(src.a) * u32::from(alpha) + 127) / 255;
    if a == 0 {
        return dst;
    }
    if mode == FogBlend::Normal {
        let a = u8::try_from(a).unwrap_or(u8::MAX);
        return Color::rgba(src.r, src.g, src.b, a).blend_over(dst);
    }
    let channel = |d: u8, s: u8| -> u8 {
        let (d, s) = (u32::from(d), u32::from(s));
        let value = match mode {
            FogBlend::Normal => d,
            FogBlend::Add => d + (s * a + 127) / 255,
            FogBlend::Subtract => d.saturating_sub((s * a + 127) / 255),
            FogBlend::Multiply => (d * ((255 - a) * 255 + s * a) + 255 * 255 / 2) / (255 * 255),
        };
        u8::try_from(value.min(255)).unwrap_or(u8::MAX)
    };
    Color {
        r: channel(dst.r, src.r),
        g: channel(dst.g, src.g),
        b: channel(dst.b, src.b),
        a: dst.a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const DST: Color = Color::rgb(200, 150, 250);
    const SRC: Color = Color::rgb(200, 100, 50);

    #[test]
    fn normal_alpha_mixes_the_source_over_the_destination() {
        // r: (200 * 128 + 200 * 127) / 255 = 200.5 -> 200 (as `blend_over`).
        assert_eq!(
            blend(DST, SRC, FogBlend::Normal, 128),
            Color::rgb(200, 125, 150)
        );
        assert_eq!(blend(DST, SRC, FogBlend::Normal, 255), SRC);
    }

    #[test]
    fn add_adds_the_scaled_source_and_clamps_at_255() {
        // 200 + 100, 150 + 50, 250 + 25 (200 * 128 / 255 = 100.4,
        // 100 * 128 / 255 = 50.2, 50 * 128 / 255 = 25.1).
        assert_eq!(
            blend(DST, SRC, FogBlend::Add, 128),
            Color::rgb(255, 200, 255)
        );
        assert_eq!(
            blend(Color::rgb(10, 20, 30), SRC, FogBlend::Add, 255),
            Color::rgb(210, 120, 80)
        );
    }

    #[test]
    fn subtract_removes_the_scaled_source_and_clamps_at_0() {
        assert_eq!(
            blend(DST, SRC, FogBlend::Subtract, 128),
            Color::rgb(100, 100, 225)
        );
        assert_eq!(
            blend(Color::rgb(10, 20, 30), SRC, FogBlend::Subtract, 255),
            Color::rgb(0, 0, 0)
        );
    }

    #[test]
    fn multiply_mixes_the_product_in_by_the_alpha() {
        // dst * ((255 - a) * 255 + src * a) / 255^2, a = 128:
        // 200 * 57985 / 65025 = 178.3, 150 * 45185 / 65025 = 104.2,
        // 250 * 38785 / 65025 = 149.1.
        assert_eq!(
            blend(DST, SRC, FogBlend::Multiply, 128),
            Color::rgb(178, 104, 149)
        );
        // Full alpha: dst * src / 255 = 156.9, 58.8, 49.
        assert_eq!(
            blend(DST, SRC, FogBlend::Multiply, 255),
            Color::rgb(157, 59, 49)
        );
        // White changes nothing.
        assert_eq!(blend(DST, Color::WHITE, FogBlend::Multiply, 200), DST);
    }

    #[test]
    fn a_transparent_source_pixel_changes_nothing_in_any_mode() {
        let clear = Color::rgba(255, 255, 255, 0);
        for mode in [
            FogBlend::Normal,
            FogBlend::Add,
            FogBlend::Subtract,
            FogBlend::Multiply,
        ] {
            assert_eq!(blend(DST, clear, mode, 255), DST, "{mode:?}");
        }
    }

    #[test]
    fn the_source_alpha_scales_the_fog_alpha() {
        // 128 * 255 / 255 = 128, and half of it: 128 * 128 / 255 = 64.
        let half = Color::rgba(200, 100, 50, 128);
        assert_eq!(
            blend(DST, half, FogBlend::Add, 255),
            blend(DST, SRC, FogBlend::Add, 128)
        );
        assert_eq!(
            blend(DST, half, FogBlend::Add, 128),
            Color::rgb(250, 175, 255)
        );
    }

    #[test]
    fn an_alpha_of_zero_draws_nothing() {
        let texture = Texture::from_rgba(2, 2, vec![SRC; 4]).unwrap();
        let mut dest = FrameBuffer::new(4, 4);
        dest.clear(DST);
        render_fog(
            &mut dest,
            &Fog {
                texture: &texture,
                origin: (0, 0),
                shift: (1, 1),
                blend: FogBlend::Add,
                alpha: 0,
            },
        );
        assert!(dest.pixels.iter().all(|&p| p == DST));
    }

    /// A 3 x 2 texture whose pixel `(x, y)` is `Color::rgb(10 * x, 10 * y, 0)`.
    fn gradient() -> Texture {
        let pixels = (0..2_u8)
            .flat_map(|y| (0..3_u8).map(move |x| Color::rgb(10 * x, 10 * y, 0)))
            .collect();
        Texture::from_rgba(3, 2, pixels).unwrap()
    }

    fn draw(shift: (i32, i32)) -> FrameBuffer {
        let texture = gradient();
        let mut dest = FrameBuffer::new(7, 5);
        render_fog(
            &mut dest,
            &Fog {
                texture: &texture,
                origin: (0, 0),
                shift,
                blend: FogBlend::Add,
                alpha: 255,
            },
        );
        dest
    }

    /// The pixels of `dest` the fog left untouched (still black).
    fn untouched(dest: &FrameBuffer, x: u32, y: u32) -> bool {
        dest.get_pixel(x, y) == Some(Color::BLACK)
    }

    #[test]
    fn the_image_is_drawn_once_in_its_own_box() {
        let dest = draw((0, 0));
        assert_eq!(dest.get_pixel(0, 0), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(2, 1), Some(Color::rgb(20, 10, 0)));
        // The 3 x 2 box ends there: nothing is repeated past its width or height.
        for (x, y) in [(3, 0), (6, 4), (5, 3), (0, 2), (2, 2)] {
            assert!(untouched(&dest, x, y), "({x}, {y})");
        }
    }

    #[test]
    fn the_shift_moves_the_image_right_and_down() {
        // Scrolled by (1, 1): box pixel (1, 1) shows texel (0, 0).
        let dest = draw((1, 1));
        assert_eq!(dest.get_pixel(1, 1), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(2, 1), Some(Color::rgb(10, 0, 0)));
        // Box pixel (0, 0) wraps round to the last texel (2, 1).
        assert_eq!(dest.get_pixel(0, 0), Some(Color::rgb(20, 10, 0)));
        // The four wrap quadrants stay in the 3 x 2 box.
        assert!(untouched(&dest, 3, 0));
        assert!(untouched(&dest, 0, 2));
    }

    #[test]
    fn a_negative_shift_wraps_at_the_image_size() {
        assert_eq!(draw((-1, -1)), draw((2, 1)));
        assert_eq!(draw((-3, -2)), draw((0, 0)));
        assert_eq!(draw((3, 2)), draw((0, 0)));
        // The extremes wrap too, without a panic.
        let _ = draw((i32::MIN, i32::MAX));
    }

    #[test]
    fn an_inset_fog_matches_the_nominal_frame_in_the_wider_ones_middle() {
        let texture = gradient();
        let fog = Fog {
            texture: &texture,
            origin: (0, 0),
            shift: (2, -1),
            blend: FogBlend::Add,
            alpha: 255,
        };
        let nominal = draw(fog.shift);
        let mut wide = FrameBuffer::new(11, 9);
        render_fog(&mut wide, &fog.inset_by((2, 2)));
        let mut middle = FrameBuffer::new(7, 5);
        middle.copy_region_from(&wide, 2, 2);
        assert_eq!(middle, nominal);
    }

    #[test]
    fn a_wrapped_image_smaller_than_the_frame_leaves_the_rest_untouched() {
        let texture = Texture::from_rgba(2, 2, vec![Color::rgb(10, 20, 30); 4]).unwrap();
        let mut dest = FrameBuffer::new(9, 7);
        render_fog(
            &mut dest,
            &Fog {
                texture: &texture,
                origin: (0, 0),
                shift: (1, 1),
                blend: FogBlend::Add,
                alpha: 255,
            },
        );
        for y in 0..7 {
            for x in 0..9 {
                let inside = x < 2 && y < 2;
                assert_eq!(untouched(&dest, x, y), !inside, "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_box_follows_the_origin_and_is_clipped_to_the_frame() {
        let texture = gradient();
        let mut dest = FrameBuffer::new(7, 5);
        let fog = Fog {
            texture: &texture,
            origin: (5, 4),
            shift: (0, 0),
            blend: FogBlend::Add,
            alpha: 255,
        };
        render_fog(&mut dest, &fog);
        assert_eq!(dest.get_pixel(5, 4), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(6, 4), Some(Color::rgb(10, 0, 0)));
        assert!(untouched(&dest, 4, 4) && untouched(&dest, 5, 3));
        // A box starting left of the frame shows only its right part.
        let mut dest = FrameBuffer::new(7, 5);
        render_fog(
            &mut dest,
            &Fog {
                origin: (-2, 0),
                ..fog
            },
        );
        assert_eq!(dest.get_pixel(0, 0), Some(Color::rgb(20, 0, 0)));
        assert!(untouched(&dest, 1, 0));
    }

    #[test]
    fn an_empty_image_draws_nothing() {
        let empty = Texture::from_rgba(0, 0, Vec::new()).unwrap();
        let mut dest = FrameBuffer::new(4, 4);
        render_fog(
            &mut dest,
            &Fog {
                texture: &empty,
                origin: (0, 0),
                shift: (0, 0),
                blend: FogBlend::Normal,
                alpha: 255,
            },
        );
        assert!(dest.pixels.iter().all(|&p| p == Color::BLACK));
    }
}
