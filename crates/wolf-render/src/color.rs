//! RGBA color and Porter-Duff source-over compositing.

/// An 8-bit-per-channel RGBA color with straight (non-premultiplied) alpha.
///
/// `repr(C)` with four bytes, so a slice of colors is a slice of RGBA texels (`bytemuck::cast_slice`)
/// a presenter uploads as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Color {
    /// Red channel, `0..=255`.
    pub r: u8,
    /// Green channel, `0..=255`.
    pub g: u8,
    /// Blue channel, `0..=255`.
    pub b: u8,
    /// Alpha channel, `0` transparent to `255` opaque.
    pub a: u8,
}

impl Color {
    /// Fully transparent black.
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    /// Opaque black.
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Opaque white.
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    /// Opaque pure red.
    pub const RED: Self = Self::rgb(255, 0, 0);
    /// Opaque pure green.
    pub const GREEN: Self = Self::rgb(0, 255, 0);
    /// Opaque pure blue.
    pub const BLUE: Self = Self::rgb(0, 0, 255);

    /// Creates a color from its four channels.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Creates an opaque color (alpha `255`) from its three color channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    /// Packed `0xAARRGGBB`, the layout of most desktop framebuffers.
    pub const fn to_u32_argb(self) -> u32 {
        u32::from_be_bytes([self.a, self.r, self.g, self.b])
    }

    /// Packed `0xRRGGBBAA`.
    pub const fn to_u32_rgba(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }

    /// Composites `self` over `bg` (source-over), in rounded integer arithmetic:
    /// `a_out = a_src + a_bg * (255 - a_src) / 255` and
    /// `c_out = (c_src * a_src + c_bg * a_bg * (255 - a_src) / 255) / a_out`.
    #[inline(always)]
    pub fn blend_over(self, bg: Self) -> Self {
        match self.a {
            255 => return self,
            0 => return bg,
            _ => {}
        }
        // Over nothing the source stays as it is: what text drawn into its own image does for
        // nearly every pixel.
        if bg.a == 0 {
            return self;
        }
        let src_a = u32::from(self.a);
        let inv_a = 255 - src_a;
        if bg.a == 255 {
            // An opaque background weighs exactly `255 - a_src` and `a_out` is 255, so the
            // division by `a_out` below becomes one by the constant 255, done as the exact
            // shift-multiply `(t + (t >> 8)) >> 8` with `t = num + 128` (equal to
            // `(num + 127) / 255` for every `num` up to `255 * 255`, see the exhaustive test).
            let channel = |src: u8, dst: u8| {
                let num = u32::from(src) * src_a + u32::from(dst) * inv_a;
                let t = num + 128;
                to_u8((t + (t >> 8)) >> 8)
            };
            return Self {
                r: channel(self.r, bg.r),
                g: channel(self.g, bg.g),
                b: channel(self.b, bg.b),
                a: 255,
            };
        }
        // Background alpha that shows through the source, scaled to 0..=255.
        let bg_weight = (u32::from(bg.a) * inv_a + 127) / 255;
        let out_a = src_a + bg_weight;

        let channel = |src: u8, dst: u8| {
            let num = u32::from(src) * src_a + u32::from(dst) * bg_weight;
            to_u8((num + out_a / 2) / out_a)
        };

        Self {
            r: channel(self.r, bg.r),
            g: channel(self.g, bg.g),
            b: channel(self.b, bg.b),
            a: to_u8(out_a),
        }
    }

    /// `self` over the opaque `bg`, branch-free: exactly [`Self::blend_over`] when `bg.a == 255`,
    /// for every source alpha (`0` leaves `bg`, `255` gives `self`, as the shift-multiply of
    /// [`Self::blend_over`]'s opaque-background channel rounds `255 * c + 127` back to `c`).
    /// `bg` must be opaque: the result is wrong over a translucent one.
    #[inline(always)]
    pub(crate) fn blend_over_opaque(self, bg: Self) -> Self {
        let src_a = u32::from(self.a);
        let inv_a = 255 - src_a;
        let channel = |src: u8, dst: u8| {
            let t = u32::from(src) * src_a + u32::from(dst) * inv_a + 128;
            to_u8((t + (t >> 8)) >> 8)
        };
        Self {
            r: channel(self.r, bg.r),
            g: channel(self.g, bg.g),
            b: channel(self.b, bg.b),
            a: 255,
        }
    }

    /// Composites `self` over every pixel of `row`, exactly as [`Self::blend_over`] does for
    /// each: a screenful of one translucent color (a fade's square, a shadow) blends in
    /// this one pass instead of a call per pixel.
    ///
    /// Over opaque pixels, which is nearly always, the blend needs no division by the output
    /// alpha and the source's weighted channels are the same for every pixel, so those run as
    /// a branch-free loop over `OPAQUE_RUN` pixels at a time that the compiler vectorizes. A run
    /// with any translucent pixel takes [`Self::blend_over`] for each.
    pub fn blend_over_row(self, row: &mut [Self]) {
        match self.a {
            255 => return row.fill(self),
            0 => return,
            _ => {}
        }
        let src_a = u32::from(self.a);
        let inv_a = 255 - src_a;
        let weighted = [
            u32::from(self.r) * src_a,
            u32::from(self.g) * src_a,
            u32::from(self.b) * src_a,
        ];
        // `blend_over`'s opaque-background channel: `(num + 127) / 255` as a shift-multiply.
        let over_opaque = |weighted: u32, dst: u8| {
            let t = weighted + u32::from(dst) * inv_a + 128;
            to_u8((t + (t >> 8)) >> 8)
        };
        let (runs, tail) = row.as_chunks_mut::<OPAQUE_RUN>();
        for run in runs {
            if run.iter().all(|pixel| pixel.a == 255) {
                for pixel in run {
                    *pixel = Self {
                        r: over_opaque(weighted[0], pixel.r),
                        g: over_opaque(weighted[1], pixel.g),
                        b: over_opaque(weighted[2], pixel.b),
                        a: 255,
                    };
                }
            } else {
                for pixel in run {
                    *pixel = self.blend_over(*pixel);
                }
            }
        }
        for pixel in tail {
            *pixel = self.blend_over(*pixel);
        }
    }

    /// This color with each channel multiplied by its alpha (rounded): the form a GPU blends with
    /// `One, OneMinusSrcAlpha`, and a renderer that draws coverage produces. A color with no alpha
    /// has no channels left.
    pub fn premultiplied(self) -> Self {
        let scale = |channel: u8| to_u8((u32::from(channel) * u32::from(self.a) + 127) / 255);
        Self {
            r: scale(self.r),
            g: scale(self.g),
            b: scale(self.b),
            a: self.a,
        }
    }

    /// The straight-alpha color of this premultiplied one; transparent when it has no alpha. The
    /// division is the cost [`Self::blend_premultiplied_over`] and the GPU's premultiplied blend
    /// avoid: do it on a few pixels (a picture handed to a consumer that wants straight alpha), not
    /// on a screenful per frame.
    pub fn unpremultiplied(self) -> Self {
        let alpha = u32::from(self.a);
        if alpha == 0 {
            return Self::TRANSPARENT;
        }
        let undo = |channel: u8| to_u8((u32::from(channel) * 255 + alpha / 2) / alpha);
        Self {
            r: undo(self.r),
            g: undo(self.g),
            b: undo(self.b),
            a: self.a,
        }
    }

    /// Composites `self`, a premultiplied color, over `bg`, which is premultiplied too (an opaque
    /// color is both): `c_out = c_src + c_bg * (255 - a_src) / 255`, the same for alpha. No
    /// division by the alpha, which is what the straight [`Self::blend_over`] pays per pixel.
    pub fn blend_premultiplied_over(self, bg: Self) -> Self {
        match self.a {
            255 => return self,
            0 => return bg,
            _ => {}
        }
        let inv = 255 - u32::from(self.a);
        let through = |src: u8, dst: u8| to_u8(u32::from(src) + (u32::from(dst) * inv + 127) / 255);
        Self {
            r: through(self.r, bg.r),
            g: through(self.g, bg.g),
            b: through(self.b, bg.b),
            a: through(self.a, bg.a),
        }
    }
}

/// How many pixels [`Color::blend_over_row`] checks for opacity at once: a few vector registers'
/// worth, so the check costs little against the blend it lets run unbranched.
pub(crate) const OPAQUE_RUN: usize = 16;

fn to_u8(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The general formula, with the division by the output alpha, as the opaque fast path must match.
    fn blend_over_general(src: Color, bg: Color) -> Color {
        let src_a = u32::from(src.a);
        let bg_weight = (u32::from(bg.a) * (255 - src_a) + 127) / 255;
        let out_a = src_a + bg_weight;
        let channel = |s: u8, d: u8| {
            to_u8((u32::from(s) * src_a + u32::from(d) * bg_weight + out_a / 2) / out_a)
        };
        Color::rgba(
            channel(src.r, bg.r),
            channel(src.g, bg.g),
            channel(src.b, bg.b),
            to_u8(out_a),
        )
    }

    #[test]
    fn a_transparent_background_leaves_the_source_as_the_division_does() {
        for src_a in 1..=254_u8 {
            for channel in 0..=255_u8 {
                let src = Color::rgba(channel, 255 - channel, channel, src_a);
                let under = Color::rgba(12, 34, 56, 0);
                assert_eq!(src.blend_over(under), blend_over_general(src, under));
            }
        }
    }

    #[test]
    fn opaque_background_shift_multiply_equals_the_division_for_every_input() {
        for src_a in 1..=254_u8 {
            for src in 0..=255_u8 {
                for dst in 0..=255_u8 {
                    let top = Color::rgba(src, src, src, src_a);
                    let got = top.blend_over(Color::rgb(dst, dst, dst));
                    let num = u32::from(src) * u32::from(src_a)
                        + u32::from(dst) * (255 - u32::from(src_a));
                    let want = to_u8((num + 127) / 255);
                    assert_eq!(
                        (got.r, got.g, got.b, got.a),
                        (want, want, want, 255),
                        "src {src} dst {dst} alpha {src_a}"
                    );
                }
            }
        }
    }

    #[test]
    fn opaque_background_blend_matches_the_general_formula() {
        for src_a in 1..=254 {
            for src in (0..=255).step_by(5) {
                for dst in (0..=255).step_by(3) {
                    let top = Color::rgba(src, 255 - src, src / 2, src_a);
                    let bg = Color::rgb(dst, 255 - dst, dst / 2);
                    assert_eq!(top.blend_over(bg), blend_over_general(top, bg));
                }
            }
        }
    }

    #[test]
    fn blend_over_row_equals_blend_over_for_every_opaque_pair() {
        // Every source alpha, channel value and opaque background value, a row of the 256 backgrounds
        // each (the channels of the pixel differ, so a mixed-up channel shows).
        let backgrounds: Vec<Color> = (0..=255_u8)
            .map(|d| Color::rgb(d, d ^ 0x55, 255 - d))
            .collect();
        for src_a in 0..=255_u8 {
            for v in 0..=255_u8 {
                let top = Color::rgba(v, 255 - v, v / 2, src_a);
                let mut row = backgrounds.clone();
                top.blend_over_row(&mut row);
                for (got, bg) in row.iter().zip(&backgrounds) {
                    assert_eq!(*got, top.blend_over(*bg), "{top:?} over {bg:?}");
                }
            }
        }
    }

    #[test]
    fn blend_over_row_equals_blend_over_with_translucent_pixels_and_odd_lengths() {
        let backgrounds: Vec<Color> = (0..=255_u32)
            .map(|i| {
                let k = u8::try_from(i).unwrap_or(0);
                Color::rgba(k, k.wrapping_mul(7), 255 - k, k.wrapping_mul(13))
            })
            .collect();
        for len in [0, 1, 15, 16, 17, 31, 255, 256] {
            for src_a in [0, 1, 64, 127, 128, 200, 254, 255] {
                let top = Color::rgba(200, 100, 50, src_a);
                let mut row = backgrounds[..len].to_vec();
                top.blend_over_row(&mut row);
                for (got, bg) in row.iter().zip(&backgrounds) {
                    assert_eq!(*got, top.blend_over(*bg), "{top:?} over {bg:?}, len {len}");
                }
            }
        }
    }

    #[test]
    fn packs_integers() {
        let c = Color::rgba(0x12, 0x34, 0x56, 0x78);
        assert_eq!(c.to_u32_argb(), 0x7812_3456);
        assert_eq!(c.to_u32_rgba(), 0x1234_5678);
        assert_eq!(Color::WHITE.to_u32_argb(), 0xFFFF_FFFF);
        assert_eq!(Color::BLACK.to_u32_argb(), 0xFF00_0000);
        assert_eq!(Color::RED.to_u32_argb(), 0xFFFF_0000);
        assert_eq!(Color::GREEN.to_u32_rgba(), 0x00FF_00FF);
        assert_eq!(Color::BLUE.to_u32_rgba(), 0x0000_FFFF);
        assert_eq!(Color::TRANSPARENT.to_u32_argb(), 0);
        assert_eq!(Color::default(), Color::TRANSPARENT);
    }

    #[test]
    fn opaque_source_replaces() {
        assert_eq!(Color::RED.blend_over(Color::BLUE), Color::RED);
        assert_eq!(Color::RED.blend_over(Color::TRANSPARENT), Color::RED);
    }

    #[test]
    fn transparent_source_is_a_no_op() {
        let bg = Color::rgba(10, 20, 30, 40);
        assert_eq!(Color::TRANSPARENT.blend_over(bg), bg);
        assert_eq!(Color::rgba(255, 255, 255, 0).blend_over(bg), bg);
    }

    #[test]
    fn semi_transparent_over_opaque_background() {
        // 50% white over black: mid grey, opaque.
        let half_white = Color::rgba(255, 255, 255, 128);
        assert_eq!(
            half_white.blend_over(Color::BLACK),
            Color::rgb(128, 128, 128)
        );
        // 25% red over opaque blue.
        let quarter_red = Color::rgba(255, 0, 0, 64);
        assert_eq!(quarter_red.blend_over(Color::BLUE), Color::rgb(64, 0, 191));
    }

    #[test]
    fn semi_transparent_over_transparent_keeps_color() {
        // Nothing underneath: the source color survives with its own alpha.
        let src = Color::rgba(200, 100, 50, 128);
        assert_eq!(src.blend_over(Color::TRANSPARENT), src);
    }

    #[test]
    fn semi_transparent_over_semi_transparent() {
        let out = Color::rgba(255, 0, 0, 128).blend_over(Color::rgba(0, 0, 255, 128));
        // a_out = 128 + 128 * 127 / 255 = 192.
        assert_eq!(out, Color::rgba(170, 0, 85, 192));
    }

    #[test]
    fn premultiplying_scales_the_channels_by_the_alpha_and_back() {
        let straight = Color::rgba(100, 199, 0, 128);
        let premultiplied = straight.premultiplied();
        assert_eq!(premultiplied, Color::rgba(50, 100, 0, 128));
        assert_eq!(premultiplied.unpremultiplied(), straight);
        // Opaque and transparent are the fixed points.
        assert_eq!(Color::RED.premultiplied(), Color::RED);
        assert_eq!(Color::RED.unpremultiplied(), Color::RED);
        assert_eq!(
            Color::rgba(9, 9, 9, 0).premultiplied(),
            Color::TRANSPARENT,
            "no alpha, no color"
        );
        assert_eq!(Color::TRANSPARENT.unpremultiplied(), Color::TRANSPARENT);
    }

    #[test]
    fn a_premultiplied_channel_never_exceeds_its_alpha() {
        for alpha in 0..=255u8 {
            let lit = Color::rgba(255, 255, 255, alpha).premultiplied();
            assert!(
                lit.r <= alpha && lit.g <= alpha && lit.b <= alpha,
                "{alpha}"
            );
        }
    }

    #[test]
    fn a_premultiplied_source_over_an_opaque_background_is_the_straight_blend() {
        for source in [
            Color::rgba(255, 255, 255, 128),
            Color::rgba(255, 0, 0, 64),
            Color::rgba(10, 200, 90, 3),
            Color::rgba(0, 0, 0, 200),
        ] {
            let background = Color::rgb(40, 90, 250);
            let straight = source.blend_over(background);
            let premultiplied = source.premultiplied().blend_premultiplied_over(background);
            assert_eq!(premultiplied.a, 255);
            for (a, b) in [
                (straight.r, premultiplied.r),
                (straight.g, premultiplied.g),
                (straight.b, premultiplied.b),
            ] {
                assert!(
                    a.abs_diff(b) <= 1,
                    "{source:?}: {straight:?} vs {premultiplied:?}"
                );
            }
        }
    }

    #[test]
    fn a_premultiplied_source_keeps_the_edge_cases_of_source_over() {
        let background = Color::rgb(1, 2, 3);
        assert_eq!(
            Color::TRANSPARENT.blend_premultiplied_over(background),
            background
        );
        assert_eq!(Color::RED.blend_premultiplied_over(background), Color::RED);
        // Nothing underneath: the premultiplied color stays as it is.
        let source = Color::rgba(100, 50, 0, 128);
        assert_eq!(source.blend_premultiplied_over(Color::TRANSPARENT), source);
    }
}
