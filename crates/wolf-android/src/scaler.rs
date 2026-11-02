// crates/wolf-android/src/scaler.rs
//! Letterboxing / pillarboxing of the presentation surface into the screen,
//! and the blit into softbuffer's `0x00RRGGBB` pixels.
//!
//! The scale is the largest whole number that fits both axes, as long as
//! that is at least 2x and covers [`MIN_INTEGER_COVERAGE`] of the screen.
//! Otherwise (an ultra-tall cover screen, a near-square tablet, a screen
//! smaller than the surface) the surface is scaled by the fractional factor
//! that just fits, keeping the aspect ratio. Everything outside the viewport
//! is black.

use wolf_host::{PortraitPosition, ScaleMode, ViewRect};
use wolf_render::{Color, FrameBuffer};

/// Black, for the margins around the viewport.
pub const MARGIN_PIXEL: u32 = 0;

/// The share of the screen a whole-number scale has to cover to be kept over
/// the fractional fit, as a percentage.
pub const MIN_INTEGER_COVERAGE: u64 = 65;

/// The share of a portrait screen's height left above the game when it is pinned to the top, so
/// the camera cut-out and the status area do not cover it.
pub const TOP_MARGIN_SHARE: f64 = 0.02;

/// Converts a color to softbuffer's pixel format, `0x00RRGGBB`: the top byte
/// must be zero, so alpha is dropped (the frame is composited over an opaque
/// clear).
pub const fn to_surface_pixel(color: Color) -> u32 {
    color.to_u32_argb() & 0x00FF_FFFF
}

/// The color of a softbuffer pixel, `0x00RRGGBB`, fully opaque.
pub const fn from_surface_pixel(pixel: u32) -> Color {
    let [_, r, g, b] = pixel.to_be_bytes();
    Color::rgb(r, g, b)
}

/// Where the surface lands on the screen, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    /// The viewport of a `src_width` x `src_height` surface on a
    /// `screen_width` x `screen_height` screen, centered. Empty if either
    /// size has a zero side.
    pub fn fit(src_width: u32, src_height: u32, screen_width: u32, screen_height: u32) -> Self {
        Self::fit_at(
            PortraitPosition::Center,
            src_width,
            src_height,
            screen_width,
            screen_height,
        )
    }

    /// [`Self::fit`] with the portrait placement of the player: on a screen taller than wide,
    /// [`PortraitPosition::Top`] pins the viewport under the top margin (see [`Self::place`]).
    pub fn fit_at(
        portrait: PortraitPosition,
        src_width: u32,
        src_height: u32,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        let empty = Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        if src_width == 0 || src_height == 0 || screen_width == 0 || screen_height == 0 {
            return empty;
        }
        let whole = (screen_width / src_width).min(screen_height / src_height);
        let integer = (whole >= 2).then(|| (src_width * whole, src_height * whole));
        let (width, height) = integer
            .filter(|&(w, h)| {
                u64::from(w) * u64::from(h) * 100
                    >= MIN_INTEGER_COVERAGE * u64::from(screen_width) * u64::from(screen_height)
            })
            .unwrap_or_else(|| {
                let ratio = (f64::from(screen_width) / f64::from(src_width))
                    .min(f64::from(screen_height) / f64::from(src_height));
                (
                    scaled_side(src_width, ratio, screen_width),
                    scaled_side(src_height, ratio, screen_height),
                )
            });
        Self::place(portrait, width, height, screen_width, screen_height)
    }

    /// A `width` x `height` viewport on the screen: centered on the horizontal axis, and on the
    /// vertical one unless the screen is taller than wide and `portrait` is
    /// [`PortraitPosition::Top`], which sets it [`TOP_MARGIN_SHARE`] of the screen's height below
    /// the top edge (never so low that it leaves the screen). Both sizes must fit the screen.
    fn place(
        portrait: PortraitPosition,
        width: u32,
        height: u32,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        let slack = screen_height - height;
        let y = if screen_height > screen_width && portrait == PortraitPosition::Top {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let margin = (f64::from(screen_height) * TOP_MARGIN_SHARE).round() as u32;
            margin.min(slack)
        } else {
            slack / 2
        };
        Self {
            x: (screen_width - width) / 2,
            y,
            width,
            height,
        }
    }
}

impl Viewport {
    /// The viewport the player's `mode` gives a `src_width` x `src_height` surface on a
    /// `screen_width` x `screen_height` screen. Empty if either size has a zero side.
    ///
    /// * [`ScaleMode::AspectFit`] is [`Self::fit`].
    /// * [`ScaleMode::IntegerScale`] is the largest whole multiplier (1x, 2x, ...) that fits both
    ///   axes, centered in black borders; a screen smaller than the surface has no whole
    ///   multiplier and gets the fractional fit.
    /// * [`ScaleMode::Stretch`] is the whole screen, whatever the aspect ratio.
    ///
    /// On a screen taller than wide the first two sit where `portrait` says (top or centered).
    pub fn for_mode(
        mode: ScaleMode,
        portrait: PortraitPosition,
        src_width: u32,
        src_height: u32,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        let fit = Self::fit_at(portrait, src_width, src_height, screen_width, screen_height);
        if fit.width == 0 {
            return fit;
        }
        match mode {
            ScaleMode::AspectFit => fit,
            ScaleMode::Stretch => Self {
                x: 0,
                y: 0,
                width: screen_width,
                height: screen_height,
            },
            ScaleMode::IntegerScale => {
                let whole = (screen_width / src_width).min(screen_height / src_height);
                if whole == 0 {
                    return fit;
                }
                let (width, height) = (src_width * whole, src_height * whole);
                Self::place(portrait, width, height, screen_width, screen_height)
            }
        }
    }

    /// The viewport as the rectangle the pointer is mapped through.
    pub fn rect(&self) -> ViewRect {
        ViewRect::from_pixels(
            i64::from(self.x),
            i64::from(self.y),
            self.width,
            self.height,
        )
    }
}

/// `side` scaled by `ratio`, rounded, at least 1 and at most `limit`.
fn scaled_side(side: u32, ratio: f64, limit: u32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scaled = (f64::from(side) * ratio).round() as u32;
    scaled.clamp(1, limit)
}

/// Nearest-neighbor scales `src` into the [`Viewport::fit`] of the
/// `dst_width` x `dst_height` screen held in `dst` and clears the margins to
/// black. Returns the viewport. Nothing is written if `dst` holds fewer than
/// `dst_width * dst_height` pixels; an empty or inconsistent `src` only
/// clears.
pub fn blit_framebuffer(
    src: &FrameBuffer,
    dst: &mut [u32],
    dst_width: u32,
    dst_height: u32,
) -> Viewport {
    blit_framebuffer_mode(
        ScaleMode::AspectFit,
        PortraitPosition::Center,
        src,
        dst,
        dst_width,
        dst_height,
    )
}

/// [`blit_framebuffer`] placing the frame as the player's scale `mode` says
/// ([`Viewport::for_mode`]).
pub fn blit_framebuffer_mode(
    mode: ScaleMode,
    portrait: PortraitPosition,
    src: &FrameBuffer,
    dst: &mut [u32],
    dst_width: u32,
    dst_height: u32,
) -> Viewport {
    let (dw, dh) = (dst_width as usize, dst_height as usize);
    let empty = Viewport::fit(0, 0, 0, 0);
    let Some(dst) = dw.checked_mul(dh).and_then(|len| dst.get_mut(..len)) else {
        return empty;
    };
    dst.fill(MARGIN_PIXEL);

    let (sw, sh) = (src.width as usize, src.height as usize);
    if src.pixels.len() < sw * sh {
        return empty;
    }
    let viewport = Viewport::for_mode(mode, portrait, src.width, src.height, dst_width, dst_height);
    if viewport.width == 0 {
        return viewport;
    }
    let (vw, vh) = (viewport.width as usize, viewport.height as usize);

    // The source column under each viewport column, computed once.
    let columns: Vec<usize> = (0..vw).map(|x| x * sw / vw).collect();
    let mut previous_row: Option<(usize, usize)> = None;
    for y in 0..vh {
        let start = (viewport.y as usize + y) * dw + viewport.x as usize;
        let sy = y * sh / vh;
        // Rows that repeat the previous source row are copied, not recomputed.
        if let Some((prev_start, prev_sy)) = previous_row
            && prev_sy == sy
        {
            dst.copy_within(prev_start..prev_start + vw, start);
            continue;
        }
        let src_row = &src.pixels[sy * sw..(sy + 1) * sw];
        for (out, &sx) in dst[start..start + vw].iter_mut().zip(&columns) {
            *out = to_surface_pixel(src_row[sx]);
        }
        previous_row = Some((start, sy));
    }
    viewport
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const GARBAGE: u32 = 0xDEAD_BEEF;

    /// A 2 x 2 source: red, green / blue, white.
    fn quad() -> FrameBuffer {
        let mut fb = FrameBuffer::new(2, 2);
        fb.pixels = vec![Color::RED, Color::GREEN, Color::BLUE, Color::WHITE];
        fb
    }

    fn blitted(src: &FrameBuffer, w: u32, h: u32) -> Vec<u32> {
        let mut dst = vec![GARBAGE; (w * h) as usize];
        blit_framebuffer(src, &mut dst, w, h);
        dst
    }

    const R: u32 = to_surface_pixel(Color::RED);
    const G: u32 = to_surface_pixel(Color::GREEN);
    const B: u32 = to_surface_pixel(Color::BLUE);
    const W: u32 = to_surface_pixel(Color::WHITE);
    const M: u32 = MARGIN_PIXEL;

    fn vp(x: u32, y: u32, width: u32, height: u32) -> Viewport {
        Viewport {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_viewport_rect_maps_every_screen_pixel_to_the_pixel_drawn_there() {
        // Whole scales, fractional fits and a screen smaller than the
        // surface: where a screen pixel falls in the surface is the pixel the
        // blit drew there, or it is a margin.
        let mut frame = FrameBuffer::new(4, 3);
        for y in 0..3u8 {
            for x in 0..4u8 {
                frame.pixels[usize::from(y) * 4 + usize::from(x)] = Color::rgb(x, y, 1);
            }
        }
        for (w, h) in [
            (4, 3),
            (8, 6),
            (13, 7),
            (10, 20),
            (9, 9),
            (3, 2),
            (60, 20),
            (2, 5),
        ] {
            let drawn = blitted(&frame, w, h);
            let rect = Viewport::fit(4, 3, w, h).rect();
            for y in 0..h {
                for x in 0..w {
                    // The blit samples a pixel's own origin, so the check does;
                    // a touch lands anywhere inside it, within one frame pixel.
                    let at = rect.logical((f64::from(x), f64::from(y)), (4, 3));
                    let pixel = drawn[(y * w + x) as usize];
                    match at {
                        Some((lx, ly)) if (0..4).contains(&lx) && (0..3).contains(&ly) => {
                            let color =
                                Color::rgb(lx.try_into().unwrap(), ly.try_into().unwrap(), 1);
                            assert_eq!(pixel, to_surface_pixel(color), "{w}x{h} at {x},{y}");
                        }
                        _ => assert_eq!(pixel, M, "{w}x{h} margin at {x},{y}"),
                    }
                }
            }
        }
    }

    #[test]
    fn an_empty_viewport_maps_nowhere() {
        assert_eq!(
            Viewport::fit(0, 3, 10, 10)
                .rect()
                .logical((1.0, 1.0), (4, 3)),
            None
        );
    }

    #[test]
    fn surface_pixels_have_a_zero_top_byte() {
        assert_eq!(R, 0x00FF_0000);
        assert_eq!(W, 0x00FF_FFFF);
        assert_eq!(to_surface_pixel(Color::rgba(1, 2, 3, 0x80)), 0x0001_0203);
    }

    #[test]
    fn the_exact_size_fills_the_screen() {
        assert_eq!(Viewport::fit(640, 480, 640, 480), vp(0, 0, 640, 480));
        assert_eq!(Viewport::fit(640, 480, 1280, 960), vp(0, 0, 1280, 960));
    }

    #[test]
    fn pillarboxes_a_wide_screen() {
        // 2400 x 1080: 2x would cover 47%, so the height-limited 2.25x wins.
        assert_eq!(Viewport::fit(640, 480, 2400, 1080), vp(480, 0, 1440, 1080));
        // 1920 x 1080 (16:9): 2x covers 59%, so 2.25x again.
        assert_eq!(Viewport::fit(640, 480, 1920, 1080), vp(240, 0, 1440, 1080));
    }

    #[test]
    fn letterboxes_a_tall_screen() {
        // 1080 x 2400: the width limits it to 1.6875x.
        assert_eq!(Viewport::fit(640, 480, 1080, 2400), vp(0, 795, 1080, 810));
        // 1440 x 3200: 2x would cover 26%, so 2.25x.
        assert_eq!(Viewport::fit(640, 480, 1440, 3200), vp(0, 1060, 1440, 1080));
    }

    #[test]
    fn foldable_screens_are_filled() {
        // Honor Magic V2 cover display: ultra-tall.
        assert_eq!(Viewport::fit(640, 480, 1060, 2376), vp(0, 790, 1060, 795));
        // Honor Magic V2 main display: near-square.
        assert_eq!(Viewport::fit(640, 480, 2156, 2344), vp(0, 363, 2156, 1617));
    }

    #[test]
    fn a_whole_scale_is_kept_when_it_covers_enough_of_the_screen() {
        // Exactly 2x and 3x, and 2x on a screen just under 4:3 (80%).
        assert_eq!(Viewport::fit(640, 480, 1280, 960), vp(0, 0, 1280, 960));
        assert_eq!(Viewport::fit(640, 480, 1920, 1440), vp(0, 0, 1920, 1440));
        assert_eq!(Viewport::fit(640, 480, 1400, 1000), vp(60, 20, 1280, 960));
        // 2560 x 1440: 3x covers 75%.
        assert_eq!(Viewport::fit(640, 480, 2560, 1440), vp(320, 0, 1920, 1440));
    }

    #[test]
    fn the_fit_keeps_the_aspect_ratio_and_stays_on_screen() {
        for (sw, sh) in [
            (800, 600),
            (1366, 768),
            (1060, 2376),
            (2156, 2344),
            (3840, 2160),
        ] {
            let v = Viewport::fit(640, 480, sw, sh);
            assert!(v.x + v.width <= sw && v.y + v.height <= sh, "{sw}x{sh}");
            assert_eq!((v.x, v.y), ((sw - v.width) / 2, (sh - v.height) / 2));
            // One screen axis is filled, and 4:3 holds to rounding.
            assert!(v.width == sw || v.height == sh, "{sw}x{sh}");
            assert!((v.width * 3).abs_diff(v.height * 4) <= 4, "{sw}x{sh}");
        }
    }

    #[test]
    fn a_small_screen_scales_down_to_fit() {
        // 320 x 240: exactly half.
        assert_eq!(Viewport::fit(640, 480, 320, 240), vp(0, 0, 320, 240));
        // 400 x 300 is 4:3, 0.625x.
        assert_eq!(Viewport::fit(640, 480, 400, 300), vp(0, 0, 400, 300));
        // 600 x 200: the height limits it to 0.4166..x, centered across.
        let v = Viewport::fit(640, 480, 600, 200);
        assert_eq!((v.width, v.height), (267, 200));
        assert_eq!((v.x, v.y), (166, 0));
        // Narrow and tall: the width limits it.
        let v = Viewport::fit(640, 480, 300, 1000);
        assert_eq!((v.width, v.height), (300, 225));
        assert_eq!((v.x, v.y), (0, 387));
    }

    #[test]
    fn a_scaled_down_viewport_never_leaves_the_screen() {
        for sw in 1..70 {
            for sh in 1..70 {
                let v = Viewport::fit(640, 480, sw, sh);
                assert!(v.width >= 1 && v.height >= 1, "{sw}x{sh}");
                assert!(v.x + v.width <= sw && v.y + v.height <= sh, "{sw}x{sh}");
            }
        }
    }

    #[test]
    fn aspect_fit_is_the_standard_viewport() {
        for (sw, sh) in [(2400, 1080), (1080, 2400), (2344, 2156), (1920, 1440)] {
            assert_eq!(
                Viewport::for_mode(
                    ScaleMode::AspectFit,
                    PortraitPosition::Center,
                    640,
                    480,
                    sw,
                    sh
                ),
                Viewport::fit(640, 480, sw, sh)
            );
        }
    }

    #[test]
    fn integer_scale_is_the_largest_whole_multiple_centered() {
        let at = |x, y, width, height| Viewport {
            x,
            y,
            width,
            height,
        };
        let mode = |sw, sh| {
            Viewport::for_mode(
                ScaleMode::IntegerScale,
                PortraitPosition::Center,
                640,
                480,
                sw,
                sh,
            )
        };
        // 2400 x 1080 holds 3x horizontally and 2x vertically: 2x, in black borders.
        assert_eq!(mode(2400, 1080), at(560, 60, 1280, 960));
        // A phone the standard fit would scale by 3.66 gets 3x, though it covers less.
        assert_eq!(mode(2344, 2156), at(212, 358, 1920, 1440));
        // Exactly one multiple.
        assert_eq!(mode(640, 480), at(0, 0, 640, 480));
        // Other sizes land on whole pixels of the source.
        for (sw, sh) in [(1000, 700), (1920, 1080), (3000, 2000)] {
            let v = mode(sw, sh);
            assert_eq!((v.width % 640, v.height % 480), (0, 0), "{sw}x{sh}");
            assert_eq!(v.width / 640, v.height / 480);
            assert_eq!(
                (v.x, v.y),
                ((sw - v.width) / 2, (sh - v.height) / 2),
                "{sw}x{sh}"
            );
        }
        // A screen smaller than the surface has no whole multiple: the fractional fit.
        assert_eq!(mode(500, 300), Viewport::fit(640, 480, 500, 300));
    }

    #[test]
    fn a_portrait_screen_pins_the_game_to_the_top_when_asked_and_centers_it_otherwise() {
        let top = |mode, sw, sh| Viewport::for_mode(mode, PortraitPosition::Top, 640, 480, sw, sh);
        let center =
            |mode, sw, sh| Viewport::for_mode(mode, PortraitPosition::Center, 640, 480, sw, sh);
        // The cover display, 1060 x 2376: 795 px high, 2 % of 2376 (48 px) under the top edge.
        assert_eq!(top(ScaleMode::AspectFit, 1060, 2376), vp(0, 48, 1060, 795));
        assert_eq!(
            center(ScaleMode::AspectFit, 1060, 2376),
            vp(0, 790, 1060, 795)
        );
        // Whole multiples keep x centered: 1080 x 2400 holds 1x (640 x 480).
        assert_eq!(
            top(ScaleMode::IntegerScale, 1080, 2400),
            vp(220, 48, 640, 480)
        );
        // Every mode is centered on a landscape or square screen, and Stretch fills regardless.
        for mode in [
            ScaleMode::AspectFit,
            ScaleMode::IntegerScale,
            ScaleMode::Stretch,
        ] {
            for (sw, sh) in [(2400, 1080), (2344, 2156), (1000, 1000)] {
                assert_eq!(
                    top(mode, sw, sh),
                    center(mode, sw, sh),
                    "{mode:?} {sw}x{sh}"
                );
            }
        }
        assert_eq!(top(ScaleMode::Stretch, 1080, 2400), vp(0, 0, 1080, 2400));
        // A game that nearly fills the height is never pushed off the screen by the margin.
        let tall = Viewport::for_mode(
            ScaleMode::AspectFit,
            PortraitPosition::Top,
            100,
            200,
            100,
            201,
        );
        assert_eq!(tall, vp(0, 1, 100, 200));
        assert!(tall.y + tall.height <= 201);
    }

    #[test]
    fn the_top_aligned_blit_is_drawn_where_the_viewport_says() {
        let mut dst = vec![GARBAGE; 20 * 100];
        let v = blit_framebuffer_mode(
            ScaleMode::AspectFit,
            PortraitPosition::Top,
            &quad(),
            &mut dst,
            20,
            100,
        );
        // 2 % of 100 rows rounds to 2; the 2 x 2 frame is 20 x 20.
        assert_eq!(v, vp(0, 2, 20, 20));
        assert!(dst[..2 * 20].iter().all(|&p| p == M), "the margin above");
        assert_eq!(dst[2 * 20], R);
        assert_eq!(dst[(2 + 19) * 20 + 19], W);
        assert!(dst[22 * 20..].iter().all(|&p| p == M), "the deck below");
    }

    #[test]
    fn stretch_fills_the_screen() {
        for (sw, sh) in [(2400, 1080), (1080, 2400), (7, 3)] {
            assert_eq!(
                Viewport::for_mode(ScaleMode::Stretch, PortraitPosition::Top, 640, 480, sw, sh),
                Viewport {
                    x: 0,
                    y: 0,
                    width: sw,
                    height: sh
                }
            );
        }
    }

    #[test]
    fn every_mode_gives_an_empty_viewport_for_an_empty_size() {
        for mode in [
            ScaleMode::AspectFit,
            ScaleMode::IntegerScale,
            ScaleMode::Stretch,
        ] {
            for (src, screen) in [((0, 3), (10, 10)), ((4, 3), (0, 10)), ((4, 3), (10, 0))] {
                let v = Viewport::for_mode(
                    mode,
                    PortraitPosition::Top,
                    src.0,
                    src.1,
                    screen.0,
                    screen.1,
                );
                assert_eq!((v.width, v.height), (0, 0), "{mode:?}");
            }
        }
    }

    #[test]
    fn a_stretched_blit_leaves_no_margin() {
        let mut dst = vec![GARBAGE; 6 * 3];
        let v = blit_framebuffer_mode(
            ScaleMode::Stretch,
            PortraitPosition::Top,
            &quad(),
            &mut dst,
            6,
            3,
        );
        assert_eq!((v.x, v.y, v.width, v.height), (0, 0, 6, 3));
        assert!(!dst.contains(&GARBAGE) && !dst.contains(&MARGIN_PIXEL));
        // The aspect-fit blit of the same frame has margins at the sides.
        let mut fitted = vec![GARBAGE; 6 * 3];
        blit_framebuffer_mode(
            ScaleMode::AspectFit,
            PortraitPosition::Center,
            &quad(),
            &mut fitted,
            6,
            3,
        );
        assert!(fitted.contains(&MARGIN_PIXEL));
    }

    #[test]
    fn empty_sizes_give_an_empty_viewport() {
        let none = vp(0, 0, 0, 0);
        assert_eq!(Viewport::fit(0, 480, 100, 100), none);
        assert_eq!(Viewport::fit(640, 0, 100, 100), none);
        assert_eq!(Viewport::fit(640, 480, 0, 100), none);
        assert_eq!(Viewport::fit(640, 480, 100, 0), none);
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
        assert_eq!(blitted(&quad(), 4, 4), expected);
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
        assert_eq!(blitted(&quad(), 6, 4), expected);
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
        assert_eq!(blitted(&quad(), 4, 6), expected);
    }

    #[test]
    fn returns_the_viewport_it_drew() {
        let mut dst = vec![GARBAGE; 24];
        assert_eq!(blit_framebuffer(&quad(), &mut dst, 6, 4), vp(1, 0, 4, 4));
    }

    #[test]
    fn scales_down_by_sampling() {
        // A 4 x 4 source in a 2 x 2 screen: the top-left pixel of each quadrant.
        let mut src = FrameBuffer::new(4, 4);
        for (i, p) in src.pixels.iter_mut().enumerate() {
            *p = Color::rgb(u8::try_from(i).unwrap(), 0, 0);
        }
        let pixel = |i: u8| to_surface_pixel(Color::rgb(i, 0, 0));
        assert_eq!(
            blitted(&src, 2, 2),
            vec![pixel(0), pixel(2), pixel(8), pixel(10)]
        );
    }

    #[test]
    fn zero_dimensions_are_safe() {
        blit_framebuffer(&quad(), &mut [], 0, 0);
        blit_framebuffer(&quad(), &mut [], 0, 10);
        blit_framebuffer(&quad(), &mut [], 10, 0);
        // An empty source only clears the destination.
        let empty = FrameBuffer::new(0, 0);
        assert_eq!(blitted(&empty, 3, 2), vec![M; 6]);
    }

    #[test]
    fn short_destination_is_left_untouched() {
        let mut dst = vec![GARBAGE; 15];
        blit_framebuffer(&quad(), &mut dst, 4, 4);
        assert!(dst.iter().all(|&p| p == GARBAGE));
        // A longer slice is only written up to width * height.
        let mut dst = vec![GARBAGE; 17];
        blit_framebuffer(&quad(), &mut dst, 4, 4);
        assert_eq!(dst[16], GARBAGE);
        assert_eq!(dst[15], W);
    }

    #[test]
    fn inconsistent_source_only_clears() {
        let mut src = quad();
        src.pixels.pop();
        assert_eq!(blitted(&src, 4, 4), vec![M; 16]);
    }

    #[test]
    fn a_phone_sized_blit_fills_exactly_the_viewport() {
        let mut src = FrameBuffer::new(640, 480);
        src.pixels.fill(Color::WHITE);
        let (w, h) = (2400, 1080);
        let mut dst = vec![GARBAGE; (w * h) as usize];
        let v = blit_framebuffer(&src, &mut dst, w, h);
        assert_eq!(v, vp(480, 0, 1440, 1080));
        for y in 0..h {
            for x in 0..w {
                let inside =
                    (v.x..v.x + v.width).contains(&x) && (v.y..v.y + v.height).contains(&y);
                let expected = if inside { W } else { M };
                assert_eq!(dst[(y * w + x) as usize], expected, "({x}, {y})");
            }
        }
    }
}
