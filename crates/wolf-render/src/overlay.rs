//! The window-resolution overlay layer: drawing primitives over a plain RGBA pixel slice and
//! the diagnostic HUD built on them.
//!
//! The overlay is drawn *after* the game frame has been scaled onto the window surface, so its
//! typography is sized by the window ([`ui_scale`]) and not by the game's 320x240 / 640x480
//! framebuffer.

use std::f64::consts::PI;

use crate::color::Color;
use crate::font::{self, GLYPH_SIZE};
use crate::font_face::FontFace;
use crate::framebuffer::FrameBuffer;

/// How much the diagnostic HUD shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudMode {
    /// Nothing is drawn.
    #[default]
    Off,
    /// A small frames-per-second badge.
    Minimal,
    /// Frames per second and frame time.
    Standard,
    /// The tick / draw split and the memory in use besides.
    Detailed,
}

/// The corner of the window the diagnostic HUD sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudCorner {
    /// The top-left corner.
    TopLeft,
    /// The top-right corner.
    #[default]
    TopRight,
    /// The bottom-left corner.
    BottomLeft,
    /// The bottom-right corner.
    BottomRight,
}

/// The measurements the HUD prints.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudStats {
    /// Frames per second, averaged by the host.
    pub fps: f32,
    /// Duration of the last frame, in milliseconds.
    pub frame_time_ms: f32,
    /// Event VM simulation time of a tick, in microseconds: the host's mean over its frame-rate
    /// window.
    pub tick_time_us: u64,
    /// Rasterization and presentation time of a frame, in microseconds: the host's mean over its
    /// frame-rate window.
    pub draw_time_us: u64,
    /// Heap in use, where the platform can report it.
    pub heap_bytes: Option<usize>,
    /// Audio output latency in milliseconds, where the platform's stream reports it.
    pub audio_latency_ms: Option<f32>,
    /// The frame rate that 99% of the recent presents reached or beat ("1% low"), where the front
    /// end measures presents; `None` before it has samples.
    pub low_1_pct_fps: Option<f32>,
    /// The frame rate the game is configured to run at; the HUD tints `fps` against it. 0 (unset)
    /// means 60.
    pub target_fps: f32,
}

impl HudStats {
    /// The 1% low frame rate of presents whose 99th-percentile interval was `present_p99_us`
    /// microseconds; `None` for 0 (no samples yet).
    pub fn low_1_pct_from_p99_us(present_p99_us: u64) -> Option<f32> {
        // Intervals are far below f32's exact integer range.
        #[allow(clippy::cast_precision_loss)]
        (present_p99_us > 0).then_some(1_000_000.0 / present_p99_us as f32)
    }
}

/// The UI scale for a window: whole multiples of the 480-pixel short side, at least 1. One
/// glyph pixel of the 8x8 font is `ui_scale` window pixels.
pub fn ui_scale(window_width: u32, window_height: u32) -> u32 {
    (window_width.min(window_height) / 480).max(1)
}

/// Dark translucent backing of every HUD badge.
const BADGE_BACKGROUND: Color = Color::rgba(16, 24, 36, 180);
/// The hairline around the HUD badge.
const BADGE_BORDER: Color = Color::rgba(255, 255, 255, 32);
/// Text color of the detail lines of the `Detailed` card.
const DETAIL_TEXT: Color = Color::rgb(0xE2, 0xE8, 0xF0);
const FPS_GOOD: Color = Color::rgb(0x4A, 0xDE, 0x80);
const FPS_OK: Color = Color::rgb(0xFA, 0xCC, 0x15);
const FPS_BAD: Color = Color::rgb(0xF8, 0x71, 0x71);

/// Sub-samples per axis used to anti-alias the corners of a rounded rectangle.
const SAMPLES: i64 = 4;

/// A micro-icon [`OverlayCanvas::draw_vector_icon`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorIcon {
    /// A 45 degree cross.
    Close,
    /// An eight-toothed cog with a round hole.
    Gear,
    /// A house with a pitched roof and a doorway.
    LauncherHome,
    /// A counter-clockwise circular arrow.
    Reset,
    /// A left-pointing angle stroke.
    ChevronLeft,
    /// A right-pointing angle stroke.
    ChevronRight,
    /// A speaker cone with sound arcs.
    Volume,
    /// A bookmark's outline.
    Bookmark,
    /// A speech bubble with two lines.
    Messages,
    /// Two right-pointing triangles.
    FastForward,
    /// A right-pointing triangle against a bar.
    Skip,
}

/// A drawable RGBA surface the size of the window. Every write is clipped to it.
#[derive(Debug)]
pub struct OverlayCanvas<'a> {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major, `width * height` pixels. A shorter slice only clips the bottom rows.
    pub pixels: &'a mut [Color],
    /// The TrueType face [`Self::draw_text`] draws with; `None` draws the built-in 8x8 font only.
    pub font: Option<&'a FontFace>,
}

impl<'a> OverlayCanvas<'a> {
    /// Wraps `pixels` as a `width` x `height` canvas.
    pub fn from_slice(width: u32, height: u32, pixels: &'a mut [Color]) -> Self {
        Self {
            width,
            height,
            pixels,
            font: None,
        }
    }

    /// Wraps the pixels of `fb` as a canvas.
    pub fn from_framebuffer(fb: &'a mut FrameBuffer) -> Self {
        Self {
            width: fb.width,
            height: fb.height,
            pixels: fb.pixels.as_mut_slice(),
            font: None,
        }
    }

    /// The canvas drawing its text with `font` (smooth glyphs at the window's resolution); a
    /// character the face has no glyph for, or `None`, is drawn by the built-in 8x8 font.
    #[must_use]
    pub fn with_font(mut self, font: Option<&'a FontFace>) -> Self {
        self.font = font;
        self
    }

    /// Composites `color` over the pixel at `(x, y)`; a no-op outside the canvas.
    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Color) {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
            return;
        };
        if x >= self.width || y >= self.height {
            return;
        }
        let index = y as usize * self.width as usize + x as usize;
        if let Some(pixel) = self.pixels.get_mut(index) {
            *pixel = color.blend_over(*pixel);
        }
    }

    /// Composites `color` over the `width` x `height` rectangle whose top-left is `(left, top)`.
    pub fn fill_rect(&mut self, left: i32, top: i32, width: u32, height: u32, color: Color) {
        let Some((x0, x1)) = clip_span(left, width, self.width) else {
            return;
        };
        let Some((y0, y1)) = clip_span(top, height, self.height) else {
            return;
        };
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend_pixel(x, y, color);
            }
        }
    }

    /// Like [`fill_rect`](Self::fill_rect) with the corners rounded to `radius` (at most half the
    /// shorter side). The corner edge is anti-aliased through the color's alpha.
    pub fn fill_rounded_rect(
        &mut self,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        radius: u32,
        color: Color,
    ) {
        let radius = radius.min(width / 2).min(height / 2);
        if radius == 0 {
            self.fill_rect(left, top, width, height, color);
            return;
        }
        // The rows between the corner bands are plain rectangle.
        let middle_top = top.saturating_add_unsigned(radius);
        self.fill_rect(left, middle_top, width, height - 2 * radius, color);

        let Some((x0, x1)) = clip_span(left, width, self.width) else {
            return;
        };
        let bottom_band = height - radius;
        for row in (0..radius).chain(bottom_band..height) {
            let y = top.saturating_add_unsigned(row);
            for x in x0..x1 {
                // `x` is inside the clipped span, so it is not below `left`.
                let col = x.abs_diff(left);
                let coverage = corner_coverage(col, row, width, height, radius);
                if coverage == 0 {
                    continue;
                }
                let alpha = (u32::from(color.a) * coverage + SAMPLES_SQUARED / 2) / SAMPLES_SQUARED;
                let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
                self.blend_pixel(x, y, Color { a: alpha, ..color });
            }
        }
    }

    /// Strokes the outline of the rectangle [`fill_rounded_rect`](Self::fill_rounded_rect) fills:
    /// a one pixel ring along its edge, the corner anti-aliased through the color's alpha.
    pub fn stroke_rounded_rect(
        &mut self,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        radius: u32,
        color: Color,
    ) {
        if width < 3 || height < 3 {
            self.fill_rounded_rect(left, top, width, height, radius, color);
            return;
        }
        let radius = radius.min(width / 2).min(height / 2);
        let Some((x0, x1)) = clip_span(left, width, self.width) else {
            return;
        };
        for row in 0..height {
            let y = top.saturating_add_unsigned(row);
            let on_edge_row = row < radius.max(1) || row >= height - radius.max(1);
            for x in x0..x1 {
                // `x` is inside the clipped span, so it is not below `left`.
                let col = x.abs_diff(left);
                if !on_edge_row && col != 0 && col != width - 1 {
                    continue;
                }
                let outer = corner_coverage(col, row, width, height, radius);
                let inner = match (col.checked_sub(1), row.checked_sub(1)) {
                    (Some(c), Some(r)) if c < width - 2 && r < height - 2 => {
                        corner_coverage(c, r, width - 2, height - 2, radius.saturating_sub(1))
                    }
                    _ => 0,
                };
                let coverage = outer.saturating_sub(inner);
                if coverage == 0 {
                    continue;
                }
                let alpha = (u32::from(color.a) * coverage + SAMPLES_SQUARED / 2) / SAMPLES_SQUARED;
                let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
                self.blend_pixel(x, y, Color { a: alpha, ..color });
            }
        }
    }

    /// Draws a soft drop shadow behind the rounded rectangle `left, top, width, height`.
    ///
    /// The shadow is the rectangle moved down by `offset_y` (a light source above it) and blurred
    /// over `blur_radius` pixels: full strength inside the shape, fading to nothing at the signed
    /// distance `blur_radius` from its perimeter along a smoothstep curve. Draw the shape itself
    /// over it. Nothing is drawn for a zero blur or a transparent color.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_shadow_rounded_rect(
        &mut self,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        corner_radius: u32,
        offset_y: i32,
        blur_radius: u32,
        shadow_color: Color,
    ) {
        if blur_radius == 0 || shadow_color.a == 0 || width == 0 || height == 0 {
            return;
        }
        let radius = corner_radius.min(width / 2).min(height / 2);
        let shadow_top = top.saturating_add(offset_y);
        let blur = i64::from(blur_radius);
        let to_i64 = |v: u32| i64::from(v);
        let (left64, top64) = (i64::from(left), i64::from(shadow_top));
        let x0 = (left64 - blur).max(0);
        let x1 = (left64 + to_i64(width) + blur).min(i64::from(self.width));
        let y0 = (top64 - blur).max(0);
        let y1 = (top64 + to_i64(height) + blur).min(i64::from(self.height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // The rectangle the corner centers span: the shape's signed distance is the distance to
        // it less the corner radius.
        let cx0 = left64 + to_i64(radius);
        let cx1 = left64 + to_i64(width) - to_i64(radius);
        let cy0 = top64 + to_i64(radius);
        let cy1 = top64 + to_i64(height) - to_i64(radius);
        let (r, blur_f) = (f64::from(radius), f64::from(blur_radius));
        let alpha_at = |dist: f64| -> u8 {
            if dist >= blur_f {
                return 0;
            }
            let factor = if dist <= 0.0 {
                1.0
            } else {
                smoothstep(1.0 - dist / blur_f)
            };
            to_u8((f64::from(shadow_color.a) * factor).round())
        };

        for y in y0..y1 {
            let qy = (cy0 - y).max(y - cy1).max(0);
            for x in x0..x1 {
                let qx = (cx0 - x).max(x - cx1).max(0);
                let dist = if qx == 0 || qy == 0 {
                    // Straight edge: the distance is the larger offset alone.
                    f64::from(i32::try_from(qx.max(qy)).unwrap_or(i32::MAX)) - r
                } else {
                    let (dx, dy) = (
                        f64::from(i32::try_from(qx).unwrap_or(i32::MAX)),
                        f64::from(i32::try_from(qy).unwrap_or(i32::MAX)),
                    );
                    dx.hypot(dy) - r
                };
                let alpha = alpha_at(dist);
                if alpha > 0 {
                    let (px, py) = (to_pixel(x), to_pixel(y));
                    self.blend_pixel(
                        px,
                        py,
                        Color {
                            a: alpha,
                            ..shadow_color
                        },
                    );
                }
            }
        }
    }

    /// Like [`fill_rounded_rect`](Self::fill_rounded_rect), the color running from `top_color` on
    /// the first row to `bottom_color` on the last (every channel, alpha included, interpolated
    /// linearly). The corner edge is anti-aliased through the row color's alpha.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_gradient_v(
        &mut self,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        radius: u32,
        top_color: Color,
        bottom_color: Color,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let radius = radius.min(width / 2).min(height / 2);
        let Some((x0, x1)) = clip_span(left, width, self.width) else {
            return;
        };
        let last = f32::from(u16::try_from(height.max(2) - 1).unwrap_or(u16::MAX));
        for row in 0..height {
            let y = top.saturating_add_unsigned(row);
            if y < 0 || y >= to_pixel(i64::from(self.height)) {
                continue;
            }
            let t = f32::from(u16::try_from(row).unwrap_or(u16::MAX)) / last;
            let lerp =
                |a: u8, b: u8| to_u8_f32((f32::from(a) * (1.0 - t) + f32::from(b) * t).round());
            let row_color = Color {
                r: lerp(top_color.r, bottom_color.r),
                g: lerp(top_color.g, bottom_color.g),
                b: lerp(top_color.b, bottom_color.b),
                a: lerp(top_color.a, bottom_color.a),
            };
            let in_corner_band = row < radius || row >= height - radius;
            for x in x0..x1 {
                let coverage = if in_corner_band {
                    // `x` is inside the clipped span, so it is not below `left`.
                    corner_coverage(x.abs_diff(left), row, width, height, radius)
                } else {
                    SAMPLES_SQUARED
                };
                if coverage == 0 {
                    continue;
                }
                let alpha =
                    (u32::from(row_color.a) * coverage + SAMPLES_SQUARED / 2) / SAMPLES_SQUARED;
                let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
                self.blend_pixel(
                    x,
                    y,
                    Color {
                        a: alpha,
                        ..row_color
                    },
                );
            }
        }
    }

    /// Draws `icon` anti-aliased, centered on `(cx, cy)` in a square of `size` pixels, in `color`
    /// (its alpha scaling the coverage). Every shape is an analytic signed-distance function, so
    /// the edges stay smooth at any size and density.
    pub fn draw_vector_icon(
        &mut self,
        icon: VectorIcon,
        cx: i32,
        cy: i32,
        size: u32,
        color: Color,
    ) {
        if size == 0 || color.a == 0 {
            return;
        }
        let half = f64::from(size) / 2.0;
        let stroke = (f64::from(size) * 0.15).max(1.5);
        let reach = i32::try_from(size / 2 + 2).unwrap_or(i32::MAX / 2);
        for py in cy.saturating_sub(reach)..=cy.saturating_add(reach) {
            for px in cx.saturating_sub(reach)..=cx.saturating_add(reach) {
                if px < 0 || py < 0 {
                    continue;
                }
                let lx = f64::from(px) + 0.5 - f64::from(cx);
                let ly = f64::from(py) + 0.5 - f64::from(cy);
                let dist = match icon {
                    VectorIcon::Close => sd_close(lx, ly, half * 0.7, stroke),
                    VectorIcon::Gear => sd_gear(lx, ly, half * 0.9),
                    VectorIcon::LauncherHome => sd_home(lx, ly, half * 0.85),
                    VectorIcon::Reset => sd_reset(lx, ly, half * 0.7, stroke),
                    VectorIcon::ChevronLeft => sd_chevron(lx, ly, half * 0.65, stroke, true),
                    VectorIcon::ChevronRight => sd_chevron(lx, ly, half * 0.65, stroke, false),
                    VectorIcon::Volume => sd_volume(lx, ly, half * 0.85, stroke),
                    VectorIcon::Bookmark => sd_lines(lx, ly, half, stroke, &BOOKMARK),
                    VectorIcon::Messages => sd_lines(lx, ly, half, stroke, &MESSAGES),
                    VectorIcon::FastForward => sd_lines(lx, ly, half, stroke, &FAST_FORWARD),
                    VectorIcon::Skip => sd_lines(lx, ly, half, stroke, &SKIP),
                };
                // No coverage is no alpha.
                let coverage = (0.5 - dist).clamp(0.0, 1.0);
                let a = to_u8((f64::from(color.a) * coverage).round());
                if a > 0 {
                    self.blend_pixel(px, py, Color { a, ..color });
                }
            }
        }
    }

    /// Draws `text` on one line with its top-left at `(x, y)`.
    ///
    /// Without a [`font`](Self::font), each pixel of the 8x8 glyphs is a `scale` x `scale` square
    /// (at least 1); ASCII and the Japanese characters of the built-in font are drawn, anything
    /// else shows the font's replacement glyph, and every character is [`text_width`]'s 8
    /// pixels wide. With one, the face is rasterized at `12 * scale` pixels, so a capital is as
    /// tall as the built-in glyph, and the characters advance by the face's own metrics
    /// ([`Self::text_width`]); the characters it has no glyph for are drawn by the built-in font in
    /// its 8 x `scale`-pixel cell.
    pub fn draw_text(&mut self, text: &str, x: i32, y: i32, scale: u32, color: Color) {
        let scale = scale.max(1);
        let Some(font) = self.font else {
            let advance = i64::from(GLYPH_SIZE * scale);
            let mut pen = i64::from(x);
            for c in text.chars() {
                if let Ok(left) = i32::try_from(pen) {
                    self.draw_glyph(c, left, y, scale, color);
                }
                pen += advance;
            }
            return;
        };
        face_text(font, text, x, y, scale, |paint| match paint {
            FacePaint::Coverage { x, y, alpha } => {
                let alpha = (u32::from(color.a) * u32::from(alpha) + 127) / 255;
                let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
                self.blend_pixel(x, y, Color { a: alpha, ..color });
            }
            FacePaint::Fallback { c, x } => self.draw_glyph(c, x, y, scale, color),
        });
    }

    /// The width in pixels of `text` as [`Self::draw_text`] draws it at `scale`: the face's
    /// advances when a [`font`](Self::font) is set, else the free [`text_width`].
    pub fn text_width(&self, text: &str, scale: u32) -> u32 {
        let Some(font) = self.font else {
            return text_width(text, scale);
        };
        to_u32(face_text_width(font, text, scale).ceil())
    }

    /// Draws `c` from `face` rasterized at `px` pixels per em (any size, not only the whole
    /// multiples [`Self::draw_text`] draws at), its pen at column `x` on the baseline row
    /// `baseline`, its coverage scaling `color`'s alpha. Returns how far it moves the pen. A
    /// character the face lacks is drawn as its glyph 0.
    pub fn draw_face_glyph(
        &mut self,
        face: &FontFace,
        c: char,
        (x, baseline): (f32, f32),
        px: f32,
        color: Color,
    ) -> f32 {
        let glyph = face.rasterize(c, px);
        let left = to_i32(x).saturating_add(glyph.xmin);
        // `ymin` is the bitmap's bottom edge above the baseline.
        let top = to_i32(baseline)
            .saturating_sub(glyph.ymin)
            .saturating_sub(i32::try_from(glyph.height).unwrap_or(i32::MAX));
        if glyph.width > 0 {
            paint_coverage(&glyph, (left, top), &mut |paint| {
                if let FacePaint::Coverage { x, y, alpha } = paint {
                    let alpha = (u32::from(color.a) * u32::from(alpha) + 127) / 255;
                    let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
                    self.blend_pixel(x, y, Color { a: alpha, ..color });
                }
            });
        }
        glyph.advance_width
    }

    fn draw_glyph(&mut self, c: char, x: i32, y: i32, scale: u32, color: Color) {
        for (row, bits) in (0u32..).zip(font::glyph(c)) {
            for col in 0u32..GLYPH_SIZE {
                if bits & (1 << col) != 0 {
                    let left = x.saturating_add_unsigned(col * scale);
                    let top = y.saturating_add_unsigned(row * scale);
                    self.fill_rect(left, top, scale, scale, color);
                }
            }
        }
    }
}

/// Pixel size of a TrueType face per unit of [`ui_scale`]: a capital of an ordinary UI face at
/// 12 pixels is about 8.5 pixels tall, the height of the built-in font's.
const FACE_PX_PER_SCALE: u32 = 12;

/// The pixel size a face is rasterized at for UI scale `scale`.
#[allow(clippy::cast_precision_loss)]
fn face_px(scale: u32) -> f32 {
    FACE_PX_PER_SCALE.saturating_mul(scale.max(1)) as f32
}

/// The side of the built-in font's cell at UI scale `scale`, in pixels.
#[allow(clippy::cast_precision_loss)]
fn cell_px(scale: u32) -> f32 {
    GLYPH_SIZE.saturating_mul(scale.max(1)) as f32
}

/// Whether `font` has its own glyph for `c`.
fn has_glyph(font: &FontFace, c: char) -> bool {
    font.has_glyph(c)
}

/// One mark of text laid out in a face by [`face_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacePaint {
    /// The pixel `(x, y)` is covered `alpha` / 255 by a glyph of the face.
    Coverage {
        /// Pixel column.
        x: i32,
        /// Pixel row.
        y: i32,
        /// Coverage, `0..=255`.
        alpha: u8,
    },
    /// The face has no glyph for `c`: the built-in 8x8 font draws it, its cell starting at `x`
    /// (and at the line's `y`).
    Fallback {
        /// The character to draw.
        c: char,
        /// Left edge of its cell.
        x: i32,
    },
}

/// How far `c` moves the pen at UI scale `scale` in `font`: the face's advance, or the built-in
/// font's 8-pixel cell for a character the face lacks.
pub fn face_advance(font: &FontFace, c: char, scale: u32) -> f32 {
    if has_glyph(font, c) {
        font.advance_width(c, face_px(scale))
    } else {
        cell_px(scale)
    }
}

/// The width of `text` laid out by [`face_text`] at UI scale `scale`, in pixels.
pub fn face_text_width(font: &FontFace, text: &str, scale: u32) -> f32 {
    text.chars().map(|c| face_advance(font, c, scale)).sum()
}

/// Lays `text` out in `font` on one line whose `scale`-cell (8 x `scale` pixels, [`ui_scale`]'s
/// unit) has its top-left at `(x, y)`, handing each mark to `paint`. The face is rasterized at
/// 12 pixels per unit of scale, so a capital is as tall as the built-in font's, and its ascent
/// and descent are centered on the cell. Returns the pen's total advance.
pub fn face_text(
    font: &FontFace,
    text: &str,
    x: i32,
    y: i32,
    scale: u32,
    mut paint: impl FnMut(FacePaint),
) -> f32 {
    let (px, cell) = (face_px(scale), cell_px(scale));
    let baseline = baseline_in_cell(font, px, cell);
    let mut pen = x as f32;
    for c in text.chars() {
        let left = to_i32(pen);
        if !has_glyph(font, c) {
            paint(FacePaint::Fallback { c, x: left });
            pen += cell;
            continue;
        }
        let metrics = font.rasterize(c, px);
        if metrics.width > 0 {
            let glyph_left = left.saturating_add(metrics.xmin);
            // `ymin` is the bitmap's bottom edge above the baseline.
            let bottom = to_i32(baseline).saturating_sub(metrics.ymin);
            let height = i32::try_from(metrics.height).unwrap_or(i32::MAX);
            let glyph_top = y.saturating_add(bottom.saturating_sub(height));
            paint_coverage(&metrics, (glyph_left, glyph_top), &mut paint);
        }
        pen += metrics.advance_width;
    }
    pen - x as f32
}

/// Hands `paint` every covered pixel of `glyph`, its bitmap's top-left at `(left, top)`.
fn paint_coverage(
    glyph: &crate::font_face::GlyphBitmap,
    (left, top): (i32, i32),
    paint: &mut impl FnMut(FacePaint),
) {
    for (row, line) in glyph.coverage.chunks(glyph.width).enumerate() {
        let row_y = top.saturating_add(i32::try_from(row).unwrap_or(i32::MAX));
        for (col, &alpha) in line.iter().enumerate() {
            if alpha != 0 {
                let col_x = left.saturating_add(i32::try_from(col).unwrap_or(i32::MAX));
                paint(FacePaint::Coverage {
                    x: col_x,
                    y: row_y,
                    alpha,
                });
            }
        }
    }
}

/// Distance from the top of a `cell`-tall line to the baseline that centers the face's ascent
/// and descent in it.
fn baseline_in_cell(font: &FontFace, px: f32, cell: f32) -> f32 {
    // `descent` is negative.
    let (ascent, descent) = font.line_ascent_descent(px);
    cell / 2.0 + (ascent + descent) / 2.0
}

/// `value` rounded to the nearest `i32`, saturating.
#[allow(clippy::cast_possible_truncation)]
fn to_i32(value: f32) -> i32 {
    // A float-to-int `as` saturates and maps NaN to 0.
    value.round() as i32
}

/// `value` as a `u32`, saturating at both ends.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u32(value: f32) -> u32 {
    value as u32
}

/// Number of sub-samples per pixel of a rounded corner.
const SAMPLES_SQUARED: u32 = 16;

/// The part of `start..start + len` that lies inside `0..limit`, as a half-open range, if any.
fn clip_span(start: i32, len: u32, limit: u32) -> Option<(i32, i32)> {
    let begin = i64::from(start).max(0);
    let end = (i64::from(start) + i64::from(len)).min(i64::from(limit));
    if begin >= end {
        return None;
    }
    Some((i32::try_from(begin).ok()?, i32::try_from(end).ok()?))
}

/// Of the 16 sub-samples of pixel `(col, row)` in a `width` x `height` rectangle with corner
/// `radius`, how many lie inside the rounded shape.
fn corner_coverage(col: u32, row: u32, width: u32, height: u32, radius: u32) -> u32 {
    let center = |pos: u32, len: u32| {
        if pos < radius {
            Some(radius)
        } else if pos >= len - radius {
            Some(len - radius)
        } else {
            None
        }
    };
    let (Some(cx), Some(cy)) = (center(col, width), center(row, height)) else {
        return SAMPLES_SQUARED;
    };
    // Work in 1/(2 * SAMPLES) pixel units so every sub-sample sits on an integer.
    let unit = 2 * SAMPLES;
    let (cx, cy, radius) = (
        i64::from(cx) * unit,
        i64::from(cy) * unit,
        i64::from(radius) * unit,
    );
    let mut inside = 0;
    for sy in 0..SAMPLES {
        for sx in 0..SAMPLES {
            let px = i64::from(col) * unit + 2 * sx + 1;
            let py = i64::from(row) * unit + 2 * sy + 1;
            let (dx, dy) = (px - cx, py - cy);
            if dx * dx + dy * dy <= radius * radius {
                inside += 1;
            }
        }
    }
    inside
}

/// `value` as a `u8`, saturating at both ends.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u8(value: f64) -> u8 {
    value as u8
}

/// `value` as a `u8`, saturating at both ends.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u8_f32(value: f32) -> u8 {
    value as u8
}

/// `value` as an `i32`, saturating at both ends.
fn to_pixel(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

/// The Hermite smoothstep of `t` clamped to `0..=1`.
fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Distance from `(px, py)` to the segment `a`-`b`.
fn sd_segment(px: f64, py: f64, (ax, ay): (f64, f64), (bx, by): (f64, f64)) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let length_sq = dx * dx + dy * dy;
    let t = if length_sq <= f64::EPSILON {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / length_sq).clamp(0.0, 1.0)
    };
    (px - (ax + t * dx)).hypot(py - (ay + t * dy))
}

/// Signed distance from `(px, py)` to the box centered `(cx, cy)` with half-sizes `(hx, hy)`.
fn sd_box(px: f64, py: f64, (cx, cy): (f64, f64), (hx, hy): (f64, f64)) -> f64 {
    let (qx, qy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)
}

/// Signed distance from `(px, py)` to the triangle `a`, `b`, `c` (negative inside).
fn sd_triangle(px: f64, py: f64, a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    let edge = sd_segment(px, py, a, b)
        .min(sd_segment(px, py, b, c))
        .min(sd_segment(px, py, c, a));
    let side = |p: (f64, f64), q: (f64, f64)| (q.0 - p.0) * (py - p.1) - (q.1 - p.1) * (px - p.0);
    let (s0, s1, s2) = (side(a, b), side(b, c), side(c, a));
    let inside = (s0 >= 0.0 && s1 >= 0.0 && s2 >= 0.0) || (s0 <= 0.0 && s1 <= 0.0 && s2 <= 0.0);
    if inside { -edge } else { edge }
}

/// `angle` wrapped into `(-PI, PI]`.
fn wrap_angle(angle: f64) -> f64 {
    let wrapped = (angle + PI).rem_euclid(2.0 * PI) - PI;
    if wrapped <= -PI { PI } else { wrapped }
}

/// Distance from `(px, py)` to the arc of radius `radius` around the origin that spans
/// `half_angle` either side of `center_angle`, ends included.
fn sd_arc(px: f64, py: f64, radius: f64, center_angle: f64, half_angle: f64) -> f64 {
    let delta = wrap_angle(py.atan2(px) - center_angle);
    if delta.abs() <= half_angle {
        return (px.hypot(py) - radius).abs();
    }
    let end = |angle: f64| (radius * angle.cos(), radius * angle.sin());
    let (a, b) = (
        end(center_angle - half_angle),
        end(center_angle + half_angle),
    );
    (px - a.0).hypot(py - a.1).min((px - b.0).hypot(py - b.1))
}

/// The cross: two 45 degree strokes reaching `reach` from the center.
fn sd_close(px: f64, py: f64, reach: f64, stroke: f64) -> f64 {
    sd_segment(px, py, (-reach, -reach), (reach, reach)).min(sd_segment(
        px,
        py,
        (-reach, reach),
        (reach, -reach),
    )) - stroke / 2.0
}

/// A chevron `reach` tall pointing left (`pointing_left`) or right.
fn sd_chevron(px: f64, py: f64, reach: f64, stroke: f64, pointing_left: bool) -> f64 {
    let px = if pointing_left { px } else { -px };
    let (tip, back) = ((-reach * 0.5, 0.0), (reach * 0.5, reach));
    sd_segment(px, py, tip, back).min(sd_segment(px, py, tip, (back.0, -back.1))) - stroke / 2.0
}

/// An eight-toothed cog of outer radius `outer` with a round hole at the middle.
fn sd_gear(px: f64, py: f64, outer: f64) -> f64 {
    const TEETH: f64 = 8.0;
    /// Half the width of a tooth, as a fraction of the angle between two teeth.
    const TOOTH_HALF: f64 = 0.17;
    let r = px.hypot(py);
    let turn = (py.atan2(px) / (2.0 * PI) * TEETH).rem_euclid(1.0);
    let off_center = turn.min(1.0 - turn);
    let lateral = (off_center - TOOTH_HALF) * (2.0 * PI * r / TEETH);
    let tooth = (r - outer).max(lateral);
    let body = r - outer * 0.78;
    body.min(tooth).max(outer * 0.3 - r)
}

/// A house of half-width `h`: a pitched roof over a body with a doorway cut out.
fn sd_home(px: f64, py: f64, h: f64) -> f64 {
    let roof = sd_triangle(px, py, (-h, -0.05 * h), (h, -0.05 * h), (0.0, -h));
    let body = sd_box(px, py, (0.0, 0.45 * h), (0.65 * h, 0.5 * h));
    let door = sd_box(px, py, (0.0, 0.62 * h), (0.18 * h, 0.33 * h));
    roof.min(body).max(-door)
}

/// A counter-clockwise circular arrow of radius `radius`: an open ring with its gap at the upper
/// right and an arrowhead at the end of the stroke.
fn sd_reset(px: f64, py: f64, radius: f64, stroke: f64) -> f64 {
    let gap_center = -PI / 4.0;
    let gap_half = 40.0_f64.to_radians();
    let ring = sd_arc(px, py, radius, gap_center + PI, PI - gap_half) - stroke / 2.0;
    // The stroke ends at `gap_center + gap_half`, travelling toward decreasing angles (up).
    let end = gap_center + gap_half;
    let (cos, sin) = (end.cos(), end.sin());
    let at = (radius * cos, radius * sin);
    let (along, across) = ((sin, -cos), (cos, sin));
    let (length, width) = (stroke * 1.6, stroke * 1.25);
    let tip = (at.0 + along.0 * length, at.1 + along.1 * length);
    let left = (at.0 + across.0 * width, at.1 + across.1 * width);
    let right = (at.0 - across.0 * width, at.1 - across.1 * width);
    ring.min(sd_triangle(px, py, tip, left, right))
}

/// A line of an icon drawn with strokes, from and to, in units of half its square.
type Stroke = ((f64, f64), (f64, f64));

const BOOKMARK: [Stroke; 5] = [
    ((-0.55, -0.8), (0.55, -0.8)),
    ((0.55, -0.8), (0.55, 0.8)),
    ((0.55, 0.8), (0.0, 0.4)),
    ((0.0, 0.4), (-0.55, 0.8)),
    ((-0.55, 0.8), (-0.55, -0.8)),
];

const MESSAGES: [Stroke; 7] = [
    ((-0.8, -0.7), (0.8, -0.7)),
    ((0.8, -0.7), (0.8, 0.45)),
    ((0.8, 0.45), (-0.45, 0.45)),
    ((-0.45, 0.45), (-0.8, 0.8)),
    ((-0.8, 0.8), (-0.8, -0.7)),
    ((-0.4, -0.3), (0.4, -0.3)),
    ((-0.4, 0.08), (0.15, 0.08)),
];

const FAST_FORWARD: [Stroke; 6] = [
    ((-0.8, -0.55), (-0.05, 0.0)),
    ((-0.05, 0.0), (-0.8, 0.55)),
    ((-0.8, 0.55), (-0.8, -0.55)),
    ((0.1, -0.55), (0.85, 0.0)),
    ((0.85, 0.0), (0.1, 0.55)),
    ((0.1, 0.55), (0.1, -0.55)),
];

const SKIP: [Stroke; 4] = [
    ((-0.6, -0.6), (0.3, 0.0)),
    ((0.3, 0.0), (-0.6, 0.6)),
    ((-0.6, 0.6), (-0.6, -0.6)),
    ((0.65, -0.6), (0.65, 0.6)),
];

/// The distance to the nearest of `lines`, drawn `stroke` wide in a square of half side `half`.
fn sd_lines(x: f64, y: f64, half: f64, stroke: f64, lines: &[Stroke]) -> f64 {
    let nearest = lines.iter().fold(f64::MAX, |nearest, &(from, to)| {
        let (ax, ay, bx, by) = (from.0 * half, from.1 * half, to.0 * half, to.1 * half);
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx * dx + dy * dy;
        let along = if length > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        nearest.min((x - ax - along * dx).hypot(y - ay - along * dy))
    });
    nearest - stroke / 2.0
}

/// A speaker of half-height about `h` with two sound arcs.
fn sd_volume(px: f64, py: f64, h: f64, stroke: f64) -> f64 {
    let magnet = sd_box(px, py, (-0.62 * h, 0.0), (0.22 * h, 0.28 * h));
    let cone_top = sd_triangle(
        px,
        py,
        (-0.4 * h, -0.28 * h),
        (0.1 * h, -0.7 * h),
        (0.1 * h, 0.7 * h),
    );
    let cone_bottom = sd_triangle(
        px,
        py,
        (-0.4 * h, -0.28 * h),
        (0.1 * h, 0.7 * h),
        (-0.4 * h, 0.28 * h),
    );
    let (ax, ay) = (px - 0.1 * h, py);
    let half = 42.0_f64.to_radians();
    let near = sd_arc(ax, ay, 0.45 * h, 0.0, half) - stroke / 2.0;
    let far = sd_arc(ax, ay, 0.85 * h, 0.0, half) - stroke / 2.0;
    magnet.min(cone_top).min(cone_bottom).min(near).min(far)
}

/// The width in pixels of `text` drawn by [`OverlayCanvas::draw_text`] at `scale`.
pub fn text_width(text: &str, scale: u32) -> u32 {
    let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    chars.saturating_mul(GLYPH_SIZE.saturating_mul(scale.max(1)))
}

/// The frame rate the HUD judges against when the host gave none.
pub const DEFAULT_TARGET_FPS: f32 = 60.0;
/// The share of the target frame rate from which the HUD paints it green.
pub const FPS_GOOD_SHARE: f32 = 0.96;
/// The share of the target frame rate from which the HUD paints it yellow, not red.
pub const FPS_OK_SHARE: f32 = 0.5;

/// `target_fps` as the HUD judges by it: [`DEFAULT_TARGET_FPS`] when it is not a positive number.
pub fn effective_target_fps(target_fps: f32) -> f32 {
    if target_fps.is_finite() && target_fps > 0.0 {
        target_fps
    } else {
        DEFAULT_TARGET_FPS
    }
}

/// The text color for a frame rate against the game's `target_fps`: green from 96% of it,
/// yellow from half of it, red below. A target of 0 (unset) means 60.
pub fn fps_color(fps: f32, target_fps: f32) -> Color {
    let target = effective_target_fps(target_fps);
    if fps >= target * FPS_GOOD_SHARE {
        FPS_GOOD
    } else if fps >= target * FPS_OK_SHARE {
        FPS_OK
    } else {
        FPS_BAD
    }
}

/// Where the HUD sits on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudBounds {
    /// Left edge, in pixels.
    pub x: i32,
    /// Top edge, in pixels.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// The lines the HUD prints in `mode`; empty (and allocation-free) for [`HudMode::Off`].
fn hud_lines(mode: HudMode, stats: &HudStats) -> Vec<String> {
    let fps = finite_or_zero(stats.fps);
    let frame_ms = finite_or_zero(stats.frame_time_ms);
    match mode {
        HudMode::Off => Vec::new(),
        HudMode::Minimal => vec![format!("[{fps:.1} FPS]")],
        HudMode::Standard => vec![format!("[{fps:.1} FPS | {frame_ms:.1}ms]")],
        HudMode::Detailed => {
            let mut lines = vec![
                format!("FPS: {fps:.1} ({frame_ms:.1}ms)"),
                // Padded to fixed columns: the built-in font is monospaced, so `Draw` stays put.
                format!(
                    "Tick: {:>7} | Draw: {:>7}",
                    micros_as_ms(stats.tick_time_us),
                    micros_as_ms(stats.draw_time_us)
                ),
            ];
            if let Some(low) = stats.low_1_pct_fps {
                lines.push(format!("1% low: {:.1}", finite_or_zero(low)));
            }
            if let Some(ms) = stats.audio_latency_ms {
                lines.push(format!("Audio: {:.1}ms", finite_or_zero(ms)));
            }
            if let Some(bytes) = stats.heap_bytes {
                lines.push(format!("RAM: {}", mebibytes(bytes)));
            }
            lines
        }
    }
}

/// `us` microseconds as milliseconds rounded to a tenth (`0.1ms`, `12.3ms`): the tick and draw
/// times of the HUDs, read against the 16.7 ms a frame has at 60 fps.
pub fn micros_as_ms(us: u64) -> String {
    let tenths = us.saturating_add(50) / 100;
    format!("{}.{}ms", tenths / 10, tenths % 10)
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// `bytes` as `48.2 MiB`, rounded to a tenth.
fn mebibytes(bytes: usize) -> String {
    const MIB: u128 = 1 << 20;
    let bytes = u128::try_from(bytes).unwrap_or(u128::MAX);
    let tenths = (bytes * 10 + MIB / 2) / MIB;
    format!("{}.{} MiB", tenths / 10, tenths % 10)
}

/// Where the HUD of `mode` sits in a `canvas_width` x `canvas_height` canvas, or `None` when it
/// draws nothing. The badge keeps `12 * scale` pixels from the corner's edges and never leaves
/// the canvas on its top and left sides.
pub fn hud_bounds(
    canvas_width: u32,
    canvas_height: u32,
    mode: HudMode,
    corner: HudCorner,
    stats: &HudStats,
) -> Option<HudBounds> {
    let lines = hud_lines(mode, stats);
    bounds_of(canvas_width, canvas_height, corner, mode, &lines)
}

/// The widest line the HUD of `mode` prints with every number at its most digits: its badge is
/// never narrower than this, so that it does not change width (and, in a right corner, move)
/// from one frame to the next as the numbers gain and lose a digit.
const fn hud_template(mode: HudMode) -> &'static str {
    match mode {
        HudMode::Off => "",
        HudMode::Minimal => "[999.9 FPS]",
        HudMode::Standard => "[999.9 FPS | 99.9ms]",
        HudMode::Detailed => "Tick: 999.9ms | Draw: 999.9ms",
    }
}

/// The room the badge keeps around its text, in units of the scale: across, and up and down.
const HUD_PADDING: (u32, u32) = (8, 6);
/// The space between two lines of the badge, in units of the scale.
const HUD_LINE_GAP: u32 = 5;

fn bounds_of(
    canvas_width: u32,
    canvas_height: u32,
    corner: HudCorner,
    mode: HudMode,
    lines: &[String],
) -> Option<HudBounds> {
    if lines.is_empty() {
        return None;
    }
    let scale = ui_scale(canvas_width, canvas_height);
    let text_w = lines
        .iter()
        .map(|l| text_width(l, scale))
        .max()?
        .max(text_width(hud_template(mode), scale));
    let line_count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    let text_h = line_count
        .saturating_mul(GLYPH_SIZE * scale)
        .saturating_add((line_count - 1).saturating_mul(HUD_LINE_GAP * scale));
    let width = text_w.saturating_add(2 * HUD_PADDING.0 * scale);
    let height = text_h.saturating_add(2 * HUD_PADDING.1 * scale);

    let pad = i64::from(12 * scale);
    let (canvas_w, canvas_h) = (i64::from(canvas_width), i64::from(canvas_height));
    let x = match corner {
        HudCorner::TopLeft | HudCorner::BottomLeft => pad,
        HudCorner::TopRight | HudCorner::BottomRight => canvas_w - i64::from(width) - pad,
    };
    let y = match corner {
        HudCorner::TopLeft | HudCorner::TopRight => pad,
        HudCorner::BottomLeft | HudCorner::BottomRight => canvas_h - i64::from(height) - pad,
    };
    Some(HudBounds {
        x: i32::try_from(x.max(0)).unwrap_or(i32::MAX),
        y: i32::try_from(y.max(0)).unwrap_or(i32::MAX),
        width,
        height,
    })
}

/// Draws the diagnostic HUD of `mode` into `corner` of `canvas`, sized by [`ui_scale`].
/// [`HudMode::Off`] returns before touching a pixel or allocating.
pub fn render_hud(
    canvas: &mut OverlayCanvas<'_>,
    mode: HudMode,
    corner: HudCorner,
    stats: &HudStats,
) {
    if mode == HudMode::Off {
        return;
    }
    let lines = hud_lines(mode, stats);
    let Some(bounds) = bounds_of(canvas.width, canvas.height, corner, mode, &lines) else {
        return;
    };
    let scale = ui_scale(canvas.width, canvas.height);
    let radius = 4 * scale;
    canvas.fill_rounded_rect(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        radius,
        BADGE_BACKGROUND,
    );
    // A hairline `scale` pixels thick around the badge.
    for ring in 0..scale {
        canvas.stroke_rounded_rect(
            bounds.x.saturating_add_unsigned(ring),
            bounds.y.saturating_add_unsigned(ring),
            bounds.width.saturating_sub(2 * ring),
            bounds.height.saturating_sub(2 * ring),
            radius.saturating_sub(ring),
            BADGE_BORDER,
        );
    }

    let headline = fps_color(finite_or_zero(stats.fps), stats.target_fps);
    let text_x = bounds.x.saturating_add_unsigned(HUD_PADDING.0 * scale);
    let mut text_y = bounds.y.saturating_add_unsigned(HUD_PADDING.1 * scale);
    for (index, line) in lines.iter().enumerate() {
        let color = if index == 0 { headline } else { DETAIL_TEXT };
        canvas.draw_text(line, text_x, text_y, scale, color);
        text_y = text_y.saturating_add_unsigned((GLYPH_SIZE + HUD_LINE_GAP) * scale);
    }
}

mod strokes;
pub use strokes::Segment;

#[cfg(test)]
mod tests;
