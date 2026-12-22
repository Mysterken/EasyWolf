//! A picture's [`Paint`] (brightness, tint, opacity, blend) and the row blends that apply it.

use super::*;
use crate::color::OPAQUE_RUN;
use crate::texture::{BilinearTap, mix_bilinear, with_opacity};

/// Whether a picture's texture is held premultiplied by its alpha (`pma = src.rgb * src.a / 255`),
/// as the runtime holds a file or window picture from Ver 3.631 on
/// ([`wolf_core::compat::CompatProfile::pma_picture_textures`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pma {
    /// Not premultiplied: the alpha is applied once.
    Off,
    /// Premultiplied: a `Multiply` first pass and the second pass (the part of the brightness
    /// above 255, added) apply the alpha a second time; the other first passes use the
    /// premultiplied blend factors and apply it once.
    On,
    /// A first pass that applies the alpha a second time whatever its blend: the capped layer of a
    /// premultiplied `Multiply` picture and the excess layer, drawn to be composited later.
    FirstPass,
}

/// How a picture's pixels reach the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Paint {
    pub(super) opacity: u8,
    /// The picture's red, green and blue percentages ([`FULL_PERCENT`]
    /// unchanged): its base brightness.
    pub(super) color: [i32; 3],
    /// Added to the base brightness (effect tint, `0..=255` scale).
    pub(super) tint: [i32; 3],
    pub(super) blend: BlendMode,
    pub(super) pma: Pma,
    /// Nearest-pixel stretches read the texel under each destination pixel's centre (a Ver 3
    /// runtime); false reads the texel at its corner.
    pub(super) centre: bool,
}

impl Paint {
    /// Plain source-over drawing, without tint.
    pub(super) fn is_plain(&self) -> bool {
        self.color == [FULL_PERCENT; 3] && self.tint == [0; 3] && self.blend == BlendMode::Normal
    }

    /// `color` with each channel scaled in one step by the brightness
    /// `color% * 255 / 100 + tint`, clamped to `0..=510`: a picture of color 0 % is black until a
    /// blink raises it, and brightness above 255 lifts the color toward white.
    ///
    /// Only an opaque color drawn with normal blending is exactly what [`PreparedPaint`] draws
    /// (the glyph faces of a text picture); everything else takes its two passes.
    pub(super) fn tinted(&self, color: Color) -> Color {
        let channel = |value: u8, percent: i32, tint: i32| {
            let base = percent.saturating_mul(255) / 100;
            let bright = u32::try_from(base.saturating_add(tint).clamp(0, 510)).unwrap_or(0);
            u8::try_from((u32::from(value) * bright / 255).min(255)).unwrap_or(u8::MAX)
        };
        Color {
            r: channel(color.r, self.color[0], self.tint[0]),
            g: channel(color.g, self.color[1], self.tint[1]),
            b: channel(color.b, self.color[2], self.tint[2]),
            a: color.a,
        }
    }

    /// Draws source pixel `color` at `(x, y)`: tinted, its alpha scaled by the opacity, then
    /// blended. The reference the tests hold the prepared, batched draws to.
    #[cfg(test)]
    pub(super) fn put(&self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
        PreparedPaint::from_paint(*self).put(dest, x, y, color);
    }
}

impl Paint {
    /// The two passes of an over-bright paint as paints of their own, each at most 255 in every
    /// channel: the capped brightness, then the part above 255 (which the second pass adds).
    /// `None` when no channel is brighter than 255.
    pub(super) fn split_passes(self) -> Option<(Self, Self)> {
        let prepared = PreparedPaint::from_paint(self);
        let at = |bright: [u32; 3]| Self {
            color: [0; 3],
            tint: bright.map(|channel| i32::try_from(channel).unwrap_or(i32::MAX)),
            ..self
        };
        prepared
            .has_excess
            .then(|| (at(prepared.bright), at(prepared.excess)))
    }
}

/// [`Paint`] with its channel brightness factors computed once per draw call.
///
/// A channel brighter than 255 is drawn in two passes: the first with the brightness capped at
/// 255 and the paint's blend, the second with the part above 255 and an additive blend.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedPaint {
    opacity: u8,
    /// First-pass brightness per channel, `0..=255`.
    bright: [u32; 3],
    /// Second-pass brightness per channel: how far the full brightness exceeds 255.
    excess: [u32; 3],
    /// Whether any channel has a second pass.
    has_excess: bool,
    /// Whether the first pass leaves the texture as it is.
    first_plain: bool,
    /// Whether the paint changes no color at all (no brightness change, no second pass).
    untinted: bool,
    /// Whether the first pass premultiplies the source color by its alpha.
    premul_first: bool,
    /// Whether the second pass does.
    premul_excess: bool,
    pub(super) blend: BlendMode,
    /// [`Paint::centre`].
    pub(super) centre: bool,
}

impl PreparedPaint {
    pub(super) fn from_paint(paint: Paint) -> Self {
        let one = |percent: i32, tint: i32| {
            let base = percent.saturating_mul(255) / 100;
            u32::try_from(base.saturating_add(tint).clamp(0, 510)).unwrap_or(0)
        };
        let full = [
            one(paint.color[0], paint.tint[0]),
            one(paint.color[1], paint.tint[1]),
            one(paint.color[2], paint.tint[2]),
        ];
        let bright = full.map(|channel| channel.min(255));
        let excess = full.map(|channel| channel.saturating_sub(255));
        let has_excess = excess != [0; 3];
        let first_plain = bright == [255; 3];
        Self {
            opacity: paint.opacity,
            bright,
            excess,
            has_excess,
            first_plain,
            untinted: first_plain && !has_excess,
            premul_first: match paint.pma {
                Pma::Off => false,
                Pma::On => paint.blend == BlendMode::Multiply,
                Pma::FirstPass => true,
            },
            premul_excess: paint.pma != Pma::Off,
            blend: paint.blend,
            centre: paint.centre,
        }
    }

    /// [`Paint::put`] with the brightness factors already worked out, for the callers that draw
    /// many pixels with one paint.
    #[inline]
    pub(super) fn put(self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
        if self.opacity == 0 || color.a == 0 {
            return;
        }
        let (Ok(ux), Ok(uy)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if ux >= dest.width as usize || uy >= dest.height as usize {
            return;
        }
        let dp = &mut dest.pixels[uy * dest.width as usize + ux];
        self.blend_pixel(color, dp);
    }

    /// `color` with each channel scaled by `factors / 255`, clamped.
    #[inline(always)]
    fn scaled(color: Color, factors: [u32; 3]) -> Color {
        let scale = |value: u8, b: u32| {
            u8::try_from((u32::from(value) * b / 255).min(255)).unwrap_or(u8::MAX)
        };
        Color {
            r: scale(color.r, factors[0]),
            g: scale(color.g, factors[1]),
            b: scale(color.b, factors[2]),
            a: color.a,
        }
    }

    #[inline(always)]
    fn apply_tint(self, color: Color) -> Color {
        if self.first_plain {
            return color;
        }
        Self::scaled(color, self.bright)
    }

    /// The first pass's color: `src` at the capped brightness, its alpha scaled by the opacity.
    #[inline(always)]
    pub(super) fn prepare_color(self, src: Color) -> Color {
        let src = if self.premul_first {
            premultiplied(src)
        } else {
            src
        };
        let tinted = self.apply_tint(src);
        if self.opacity == u8::MAX {
            tinted
        } else {
            with_opacity(tinted, self.opacity)
        }
    }

    /// The second pass's color (drawn additively): `src` at the brightness above 255, its alpha
    /// scaled by the opacity.
    #[inline(always)]
    fn prepare_excess(self, src: Color) -> Color {
        let src = if self.premul_excess {
            premultiplied(src)
        } else {
            src
        };
        let lifted = Self::scaled(src, self.excess);
        if self.opacity == u8::MAX {
            lifted
        } else {
            with_opacity(lifted, self.opacity)
        }
    }

    /// Draws `src` over `dst`: the first pass with the paint's blend, then, when a channel is
    /// brighter than 255, the second pass added on top.
    #[inline]
    pub(super) fn blend_pixel(self, src: Color, dst: &mut Color) {
        if src.a == 0 {
            return;
        }
        let color = self.prepare_color(src);
        if color.a == 0 {
            return;
        }
        if self.blend == BlendMode::Normal {
            *dst = color.blend_over(*dst);
        } else {
            blend_non_normal(color, dst, self.blend);
        }
        if self.has_excess {
            blend_non_normal(self.prepare_excess(src), dst, BlendMode::Add);
        }
    }

    /// Blends an unscaled 1:1 row slice (`src.len() == dst.len()`).
    pub(super) fn blend_unscaled_row(self, src: &[Color], dst: &mut [Color]) {
        if self.has_excess || self.premul_first {
            for (&sp, dp) in src.iter().zip(dst.iter_mut()) {
                self.blend_pixel(sp, dp);
            }
            return;
        }
        if self.untinted && self.opacity == u8::MAX {
            match self.blend {
                BlendMode::Add => {
                    blend_opaque_saturating_row::<true>(src, dst);
                    return;
                }
                BlendMode::Subtract => {
                    blend_opaque_saturating_row::<false>(src, dst);
                    return;
                }
                BlendMode::Multiply | BlendMode::Normal => {}
            }
        }
        // Dispatch the blend mode outside the pixel loop so each mode gets a tight loop.
        match self.blend {
            BlendMode::Normal => self.blend_normal_row(src, dst),
            BlendMode::Add => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Add);
            }),
            BlendMode::Subtract => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Subtract);
            }),
            BlendMode::Multiply => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Multiply);
            }),
        }
    }

    /// [`Self::blend_pixel`] over a `Normal` 1:1 row. Over runs of `OPAQUE_RUN` opaque
    /// destination pixels (a scene's frame, nearly always) each pixel is prepared and composited
    /// by [`Color::blend_over_opaque`] without a branch, which the compiler vectorizes; a run
    /// whose source is fully transparent is skipped, and any other run is blended pixel by pixel.
    #[inline]
    fn blend_normal_row(self, src: &[Color], dst: &mut [Color]) {
        let (src_runs, src_tail) = src.as_chunks::<OPAQUE_RUN>();
        let (dst_runs, dst_tail) = dst.as_chunks_mut::<OPAQUE_RUN>();
        for (s, d) in src_runs.iter().zip(dst_runs) {
            self.blend_normal_run(s, d);
        }
        for (&sp, dp) in src_tail.iter().zip(dst_tail) {
            self.blend_pixel(sp, dp);
        }
    }

    /// One run of [`Self::blend_normal_row`].
    #[inline(always)]
    fn blend_normal_run(self, src: &[Color; OPAQUE_RUN], dst: &mut [Color; OPAQUE_RUN]) {
        if src.iter().all(|pixel| pixel.a == 0) {
            return;
        }
        if !self.has_excess && dst.iter().all(|pixel| pixel.a == u8::MAX) {
            for (&sp, dp) in src.iter().zip(dst.iter_mut()) {
                *dp = self.prepare_color(sp).blend_over_opaque(*dp);
            }
        } else {
            for (&sp, dp) in src.iter().zip(dst.iter_mut()) {
                self.blend_pixel(sp, dp);
            }
        }
    }

    /// [`Self::blend_normal_row`] for source pixels that come one at a time (a stretched row): they
    /// are gathered a run at a time, so the stretch costs no more than a copy per pixel on top.
    #[inline]
    fn blend_normal_gathered(self, mut source: impl Iterator<Item = Color>, dst: &mut [Color]) {
        let (dst_runs, dst_tail) = dst.as_chunks_mut::<OPAQUE_RUN>();
        for d in dst_runs {
            let mut s = [Color::TRANSPARENT; OPAQUE_RUN];
            for (slot, color) in s.iter_mut().zip(&mut source) {
                *slot = color;
            }
            self.blend_normal_run(&s, d);
        }
        for (dp, sp) in dst_tail.iter_mut().zip(source) {
            self.blend_pixel(sp, dp);
        }
    }

    /// Row loop of [`Self::blend_unscaled_row`]: skips 4-pixel chunks that are fully transparent,
    /// and hands `blend` each visible pixel's prepared (tinted, opacity-scaled) color.
    #[inline]
    fn blend_chunked(self, src: &[Color], dst: &mut [Color], blend: impl Fn(Color, &mut Color)) {
        let one = |sp: Color, dp: &mut Color| {
            if sp.a == 0 {
                return;
            }
            let color = self.prepare_color(sp);
            if color.a != 0 {
                blend(color, dp);
            }
        };
        let (src_chunks, src_rest) = src.as_chunks::<4>();
        let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
        for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let alphas = u32::from(s[0].a)
                | (u32::from(s[1].a) << 8)
                | (u32::from(s[2].a) << 16)
                | (u32::from(s[3].a) << 24);
            if alphas == 0 {
                continue;
            }
            for (&sp, dp) in s.iter().zip(d.iter_mut()) {
                one(sp, dp);
            }
        }
        for (&sp, dp) in src_rest.iter().zip(dst_rest.iter_mut()) {
            one(sp, dp);
        }
    }

    /// Blends the one source color `src` over every pixel of `dst`, as [`Self::blend_pixel`]
    /// would for each: the tint and opacity are applied once, then the pixels are filled
    /// (opaque `Normal`) or blended in a loop of the paint's single mode.
    pub(super) fn fill_row(self, src: Color, dst: &mut [Color]) {
        if src.a == 0 {
            return;
        }
        if self.has_excess {
            for dp in dst {
                self.blend_pixel(src, dp);
            }
            return;
        }
        let color = self.prepare_color(src);
        if color.a == 0 {
            return;
        }
        match self.blend {
            BlendMode::Normal if color.a == u8::MAX => dst.fill(color),
            BlendMode::Normal => color.blend_over_row(dst),
            BlendMode::Add => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Add);
                }
            }
            BlendMode::Subtract => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Subtract);
                }
            }
            BlendMode::Multiply => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Multiply);
                }
            }
        }
    }

    /// Blends a 2x-horizontally-scaled row slice (`source_row` at `src_x + (first_col + i) / 2`).
    pub(super) fn blend_doubled_row(
        self,
        source_row: &[Color],
        src_x: usize,
        first_col: usize,
        dst: &mut [Color],
    ) {
        if self.blend == BlendMode::Normal {
            let colors = (0..dst.len()).map(|i| source_row[src_x + (first_col + i) / 2]);
            self.blend_normal_gathered(colors, dst);
            return;
        }
        self.apply_indexed(
            dst.iter_mut()
                .enumerate()
                .map(|(i, dp)| (dp, source_row[src_x + (first_col + i) / 2])),
        );
    }

    /// Blends an arbitrary-scale row slice using precomputed source column indices.
    pub(super) fn blend_indexed_row(
        self,
        source_row: &[Color],
        columns: impl Iterator<Item = usize>,
        dst: &mut [Color],
    ) {
        if self.blend == BlendMode::Normal {
            self.blend_normal_gathered(columns.map(|sx| source_row[sx]), dst);
            return;
        }
        self.apply_indexed(
            dst.iter_mut()
                .zip(columns)
                .map(|(dp, sx)| (dp, source_row[sx])),
        );
    }

    /// Blends one row of a bilinear stretch: each of `columns` mixes its two taps of `row0` with
    /// those of `row1` at the vertical weight `wy`, over the matching pixel of `dst`. Pixels whose
    /// taps are all transparent are skipped without mixing.
    pub(super) fn blend_bilinear_row(
        self,
        row0: &[Color],
        row1: &[Color],
        wy: u32,
        columns: &[BilinearTap],
        dst: &mut [Color],
    ) {
        #[inline]
        fn each(
            (row0, row1, wy): (&[Color], &[Color], u32),
            columns: &[BilinearTap],
            dst: &mut [Color],
            mut put: impl FnMut(Color, &mut Color),
        ) {
            for (column, dp) in columns.iter().zip(dst.iter_mut()) {
                let (a, b) = (column.first as usize, column.second as usize);
                let (t00, t10, t01, t11) = (row0[a], row0[b], row1[a], row1[b]);
                if (t00.a | t10.a | t01.a | t11.a) == 0 {
                    continue;
                }
                let mixed = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                if mixed.a != 0 {
                    put(mixed, dp);
                }
            }
        }
        if self.has_excess {
            each((row0, row1, wy), columns, dst, |sp, dp| {
                self.blend_pixel(sp, dp)
            });
            return;
        }
        if self.blend == BlendMode::Normal && self.untinted && self.opacity == u8::MAX {
            // Opaque taps mix to an opaque color, so those pixels skip the alpha tests.
            for (column, dp) in columns.iter().zip(dst.iter_mut()) {
                let (a, b) = (column.first as usize, column.second as usize);
                let (t00, t10, t01, t11) = (row0[a], row0[b], row1[a], row1[b]);
                if (t00.a & t10.a & t01.a & t11.a) == u8::MAX {
                    *dp = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                    continue;
                }
                if (t00.a | t10.a | t01.a | t11.a) == 0 {
                    continue;
                }
                let mixed = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                match mixed.a {
                    0 => {}
                    u8::MAX => *dp = mixed,
                    _ => *dp = mixed.blend_over(*dp),
                }
            }
            return;
        }
        let rows = (row0, row1, wy);
        // The blend mode is dispatched outside the pixel loop, as in `apply_indexed`.
        match self.blend {
            BlendMode::Normal => each(rows, columns, dst, |sp, dp| {
                let color = self.prepare_color(sp);
                if color.a != 0 {
                    *dp = color.blend_over(*dp);
                }
            }),
            mode @ (BlendMode::Add | BlendMode::Subtract | BlendMode::Multiply) => {
                each(rows, columns, dst, |sp, dp| {
                    let color = self.prepare_color(sp);
                    if color.a != 0 {
                        blend_non_normal(color, dp, mode);
                    }
                });
            }
        }
    }

    #[inline]
    fn apply_indexed<'a>(self, pixels: impl Iterator<Item = (&'a mut Color, Color)>) {
        if self.has_excess {
            for (dp, sp) in pixels {
                self.blend_pixel(sp, dp);
            }
            return;
        }
        // Dispatch blend mode outside the pixel loop so LLVM generates a tight single-mode loop.
        match self.blend {
            BlendMode::Normal if self.untinted && self.opacity == u8::MAX => {
                // Nothing to prepare: transparent pixels are skipped, opaque ones copied.
                for (dp, sp) in pixels {
                    match sp.a {
                        0 => {}
                        u8::MAX => *dp = sp,
                        _ => *dp = sp.blend_over(*dp),
                    }
                }
            }
            BlendMode::Normal => self.each_prepared(pixels, |color, dp| {
                *dp = color.blend_over(*dp);
            }),
            BlendMode::Add if self.untinted && self.opacity == u8::MAX => {
                for (dp, sp) in pixels {
                    blend_saturating::<true>(sp, dp);
                }
            }
            BlendMode::Subtract if self.untinted && self.opacity == u8::MAX => {
                for (dp, sp) in pixels {
                    blend_saturating::<false>(sp, dp);
                }
            }
            BlendMode::Add => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Add);
            }),
            BlendMode::Subtract => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Subtract);
            }),
            BlendMode::Multiply => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Multiply);
            }),
        }
    }

    /// Runs `blend` on every visible pixel of `pixels` once its color is prepared (opacity,
    /// tint), skipping the transparent ones. Each call site gets its own monomorphic loop.
    #[inline]
    fn each_prepared<'a>(
        self,
        pixels: impl Iterator<Item = (&'a mut Color, Color)>,
        blend: impl Fn(Color, &mut Color),
    ) {
        for (dp, sp) in pixels {
            if sp.a == 0 {
                continue;
            }
            let color = self.prepare_color(sp);
            if color.a != 0 {
                blend(color, dp);
            }
        }
    }
}

/// One untinted source pixel at full opacity added (`ADD = true`) to or subtracted from `dst`:
/// a transparent one is skipped and an opaque one saturates each channel with no alpha weighting,
/// so only a translucent one pays for the multiplies.
#[inline(always)]
fn blend_saturating<const ADD: bool>(src: Color, dst: &mut Color) {
    match src.a {
        0 => {}
        u8::MAX => saturate::<ADD>(src, dst),
        _ => {
            let blend = if ADD {
                BlendMode::Add
            } else {
                BlendMode::Subtract
            };
            blend_non_normal(src, dst, blend);
        }
    }
}

/// An opaque source pixel's saturating add or subtract (the destination keeps its alpha).
#[inline(always)]
fn saturate<const ADD: bool>(src: Color, dst: &mut Color) {
    if ADD {
        dst.r = dst.r.saturating_add(src.r);
        dst.g = dst.g.saturating_add(src.g);
        dst.b = dst.b.saturating_add(src.b);
    } else {
        dst.r = dst.r.saturating_sub(src.r);
        dst.g = dst.g.saturating_sub(src.g);
        dst.b = dst.b.saturating_sub(src.b);
    }
}

/// Fast row blitter for untinted `Add` (`ADD = true`) or `Subtract` (`ADD = false`) at full
/// opacity: skips 4-pixel transparent chunks (`alphas == 0`) and vectorizes 4-pixel opaque chunks
/// (`alphas == u32::MAX`) using branchless saturating byte arithmetic.
fn blend_opaque_saturating_row<const ADD: bool>(src: &[Color], dst: &mut [Color]) {
    let (src_chunks, src_rest) = src.as_chunks::<4>();
    let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let alphas = u32::from(s[0].a)
            | (u32::from(s[1].a) << 8)
            | (u32::from(s[2].a) << 16)
            | (u32::from(s[3].a) << 24);
        if alphas == 0 {
            continue;
        }
        if alphas == u32::MAX {
            for (&sp, dp) in s.iter().zip(d.iter_mut()) {
                saturate::<ADD>(sp, dp);
            }
            continue;
        }
        for (&sp, dp) in s.iter().zip(d.iter_mut()) {
            blend_saturating::<ADD>(sp, dp);
        }
    }
    for (&sp, dp) in src_rest.iter().zip(dst_rest.iter_mut()) {
        blend_saturating::<ADD>(sp, dp);
    }
}

/// `src` with its color channels multiplied by its alpha (the texture the runtime loads from Ver
/// 3.631 on), alpha unchanged.
#[inline(always)]
fn premultiplied(src: Color) -> Color {
    let weigh =
        |value: u8| u8::try_from(div_255(u32::from(value) * u32::from(src.a))).unwrap_or(u8::MAX);
    Color {
        r: weigh(src.r),
        g: weigh(src.g),
        b: weigh(src.b),
        a: src.a,
    }
}

/// `x / 255` for `x <= 65535` (every product of two bytes), as the exact shift-multiply
/// `(x + 1 + (x >> 8)) >> 8` (exhaustively tested against the division).
#[inline(always)]
pub(super) fn div_255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

#[inline(always)]
pub(crate) fn blend_non_normal(color: Color, dst: &mut Color, blend: BlendMode) {
    if color.a == u8::MAX {
        match blend {
            BlendMode::Add => {
                dst.r = dst.r.saturating_add(color.r);
                dst.g = dst.g.saturating_add(color.g);
                dst.b = dst.b.saturating_add(color.b);
            }
            BlendMode::Subtract => {
                dst.r = dst.r.saturating_sub(color.r);
                dst.g = dst.g.saturating_sub(color.g);
                dst.b = dst.b.saturating_sub(color.b);
            }
            BlendMode::Multiply => {
                let mul = |d: u8, s: u8| {
                    u8::try_from(div_255(u32::from(d) * u32::from(s))).unwrap_or(u8::MAX)
                };
                dst.r = mul(dst.r, color.r);
                dst.g = mul(dst.g, color.g);
                dst.b = mul(dst.b, color.b);
            }
            BlendMode::Normal => {}
        }
        return;
    }
    let alpha = u32::from(color.a);
    let weighted = |src: u8| div_255(u32::from(src) * alpha);
    let mix = |under: u8, src: u8| {
        let under = u32::from(under);
        let value = match blend {
            BlendMode::Add => under + weighted(src),
            BlendMode::Subtract => under.saturating_sub(weighted(src)),
            // Toward `dst * src / 255` by the pixel's alpha.
            BlendMode::Multiply => div_255(under * (255 - alpha + weighted(src))),
            BlendMode::Normal => under,
        };
        u8::try_from(value.min(255)).unwrap_or(u8::MAX)
    };
    dst.r = mix(dst.r, color.r);
    dst.g = mix(dst.g, color.g);
    dst.b = mix(dst.b, color.b);
}
