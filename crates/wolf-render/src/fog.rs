//! The fog pass: an image tiled over the whole screen, blended onto
//! everything the map scene drew.

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::panorama::for_each_tile;
use crate::texture::Texture;
use wolf_core::FogBlend;

/// The fog a frame is finished with.
#[derive(Debug, Clone, Copy)]
pub struct Fog<'a> {
    /// The fog image, tiled across the frame.
    pub texture: &'a Texture,
    /// The image's offset in whole pixels (the scroll output divided by 8).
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
            shift: (
                self.shift.0.saturating_add(inset.0),
                self.shift.1.saturating_add(inset.1),
            ),
            ..*self
        }
    }
}

/// Tiles the fog's image over `dest`, shifted by `fog.shift`, wrapping at
/// the image's size, each pixel blended with `fog.blend` and `fog.alpha`.
pub fn render_fog(dest: &mut FrameBuffer, fog: &Fog<'_>) {
    fog_tiles((dest.width, dest.height), fog, |x, y| {
        blend_tile(dest, fog.texture, (x, y), fog.blend, fog.alpha);
    });
}

/// The top-left corner of every copy of the fog's image [`render_fog`] blends over a `view`:
/// shared by the CPU rasterizer and the GPU batcher.
pub(crate) fn fog_tiles(view: (u32, u32), fog: &Fog<'_>, draw: impl FnMut(i32, i32)) {
    let texture = fog.texture;
    if texture.width == 0 || texture.height == 0 || fog.alpha == 0 {
        return;
    }
    let wrap = |shift: i32, size: u32| {
        let size = i32::try_from(size).unwrap_or(i32::MAX);
        shift.rem_euclid(size) - size
    };
    for_each_tile(
        view,
        (texture.width, texture.height),
        (
            wrap(fog.shift.0, texture.width),
            wrap(fog.shift.1, texture.height),
        ),
        draw,
    );
}

/// One copy of `texture` with its top-left at `origin`, clipped to `dest`.
fn blend_tile(
    dest: &mut FrameBuffer,
    texture: &Texture,
    origin: (i32, i32),
    mode: FogBlend,
    alpha: u8,
) {
    // The part of the image that falls inside `dest`: (first image index, first dest index,
    // length) on each axis.
    let clip = |origin: i32, size: u32, limit: u32| {
        let start = i64::from(origin).max(0);
        let end = (i64::from(origin) + i64::from(size)).min(i64::from(limit));
        let len = usize::try_from(end - start).ok().filter(|&len| len > 0)?;
        Some((
            usize::try_from(start - i64::from(origin)).ok()?,
            usize::try_from(start).ok()?,
            len,
        ))
    };
    let (Some((tx0, dx0, copy_w)), Some((ty0, dy0, copy_h))) = (
        clip(origin.0, texture.width, dest.width),
        clip(origin.1, texture.height, dest.height),
    ) else {
        return;
    };
    let (tex_stride, dst_stride) = (texture.width as usize, dest.width as usize);
    for row in 0..copy_h {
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
                shift,
                blend: FogBlend::Add,
                alpha: 255,
            },
        );
        dest
    }

    #[test]
    fn the_image_tiles_over_the_whole_screen() {
        let dest = draw((0, 0));
        assert_eq!(dest.get_pixel(0, 0), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(2, 1), Some(Color::rgb(20, 10, 0)));
        // Past the image's width and height it wraps.
        assert_eq!(dest.get_pixel(3, 0), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(6, 4), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(5, 3), Some(Color::rgb(20, 10, 0)));
    }

    #[test]
    fn the_shift_moves_the_image_right_and_down() {
        // The image's corner is at (1, 1): screen (1, 1) shows texel (0, 0).
        let dest = draw((1, 1));
        assert_eq!(dest.get_pixel(1, 1), Some(Color::rgb(0, 0, 0)));
        assert_eq!(dest.get_pixel(2, 1), Some(Color::rgb(10, 0, 0)));
        // Screen (0, 0) shows the last texel (2, 1).
        assert_eq!(dest.get_pixel(0, 0), Some(Color::rgb(20, 10, 0)));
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
    fn an_image_smaller_than_the_frame_tiles_across_all_of_it() {
        let texture = Texture::from_rgba(2, 2, vec![Color::rgb(10, 20, 30); 4]).unwrap();
        let mut dest = FrameBuffer::new(9, 7);
        render_fog(
            &mut dest,
            &Fog {
                texture: &texture,
                shift: (1, 1),
                blend: FogBlend::Add,
                alpha: 255,
            },
        );
        assert!(dest.pixels.iter().all(|&p| p == Color::rgb(10, 20, 30)));
    }

    #[test]
    fn an_empty_image_draws_nothing() {
        let empty = Texture::from_rgba(0, 0, Vec::new()).unwrap();
        let mut dest = FrameBuffer::new(4, 4);
        render_fog(
            &mut dest,
            &Fog {
                texture: &empty,
                shift: (0, 0),
                blend: FogBlend::Normal,
                alpha: 255,
            },
        );
        assert!(dest.pixels.iter().all(|&p| p == Color::BLACK));
    }
}
