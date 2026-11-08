// crates/wolf-render/src/overlay.rs
//! The window-resolution overlay layer: drawing primitives over a plain RGBA pixel slice and
//! the diagnostic HUD built on them.
//!
//! The overlay is drawn *after* the game frame has been scaled onto the window surface, so its
//! typography is sized by the window ([`ui_scale`]) and not by the game's 320x240 / 640x480
//! framebuffer.

use std::f64::consts::PI;

use crate::color::Color;
use crate::font::{self, GLYPH_SIZE};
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
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

/// The measurements the HUD prints.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudStats {
    /// Frames per second, averaged by the host.
    pub fps: f32,
    /// Duration of the last frame, in milliseconds.
    pub frame_time_ms: f32,
    /// Event VM simulation time of the last frame, in microseconds.
    pub tick_time_us: u64,
    /// Rasterization and presentation time of the last frame, in microseconds.
    pub draw_time_us: u64,
    /// Heap in use, where the platform can report it.
    pub heap_bytes: Option<usize>,
    /// Audio output latency in milliseconds, where the platform's stream reports it.
    pub audio_latency_ms: Option<f32>,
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
}

/// A drawable RGBA surface the size of the window. Every write is clipped to it.
#[derive(Debug)]
pub struct OverlayCanvas<'a> {
    pub width: u32,
    pub height: u32,
    /// Row-major, `width * height` pixels. A shorter slice only clips the bottom rows.
    pub pixels: &'a mut [Color],
    /// The TrueType face [`Self::draw_text`] draws with; `None` draws the built-in 8x8 font only.
    pub font: Option<&'a fontdue::Font>,
}

impl<'a> OverlayCanvas<'a> {
    pub fn from_slice(width: u32, height: u32, pixels: &'a mut [Color]) -> Self {
        Self {
            width,
            height,
            pixels,
            font: None,
        }
    }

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
    pub fn with_font(mut self, font: Option<&'a fontdue::Font>) -> Self {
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
                };
                let coverage = (0.5 - dist).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let a = to_u8((f64::from(color.a) * coverage).round());
                    if a > 0 {
                        self.blend_pixel(px, py, Color { a, ..color });
                    }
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
fn has_glyph(font: &fontdue::Font, c: char) -> bool {
    font.lookup_glyph_index(c) != 0
}

/// One mark of text laid out in a face by [`face_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacePaint {
    /// The pixel `(x, y)` is covered `alpha` / 255 by a glyph of the face.
    Coverage { x: i32, y: i32, alpha: u8 },
    /// The face has no glyph for `c`: the built-in 8x8 font draws it, its cell starting at `x`
    /// (and at the line's `y`).
    Fallback { c: char, x: i32 },
}

/// How far `c` moves the pen at UI scale `scale` in `font`: the face's advance, or the built-in
/// font's 8-pixel cell for a character the face lacks.
pub fn face_advance(font: &fontdue::Font, c: char, scale: u32) -> f32 {
    if has_glyph(font, c) {
        font.metrics(c, face_px(scale)).advance_width
    } else {
        cell_px(scale)
    }
}

/// The width of `text` laid out by [`face_text`] at UI scale `scale`, in pixels.
pub fn face_text_width(font: &fontdue::Font, text: &str, scale: u32) -> f32 {
    text.chars().map(|c| face_advance(font, c, scale)).sum()
}

/// Lays `text` out in `font` on one line whose `scale`-cell (8 x `scale` pixels, [`ui_scale`]'s
/// unit) has its top-left at `(x, y)`, handing each mark to `paint`. The face is rasterized at
/// 12 pixels per unit of scale, so a capital is as tall as the built-in font's, and its ascent
/// and descent are centered on the cell. Returns the pen's total advance.
pub fn face_text(
    font: &fontdue::Font,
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
        let (metrics, coverage) = font.rasterize(c, px);
        if metrics.width > 0 {
            let glyph_left = left.saturating_add(metrics.xmin);
            // `ymin` is the bitmap's bottom edge above the baseline.
            let bottom = to_i32(baseline).saturating_sub(metrics.ymin);
            let height = i32::try_from(metrics.height).unwrap_or(i32::MAX);
            let glyph_top = y.saturating_add(bottom.saturating_sub(height));
            for (row, line) in coverage.chunks(metrics.width).enumerate() {
                let row_y = glyph_top.saturating_add(i32::try_from(row).unwrap_or(i32::MAX));
                for (col, &alpha) in line.iter().enumerate() {
                    if alpha != 0 {
                        let col_x =
                            glyph_left.saturating_add(i32::try_from(col).unwrap_or(i32::MAX));
                        paint(FacePaint::Coverage {
                            x: col_x,
                            y: row_y,
                            alpha,
                        });
                    }
                }
            }
        }
        pen += metrics.advance_width;
    }
    pen - x as f32
}

/// Distance from the top of a `cell`-tall line to the baseline that centers the face's ascent
/// and descent in it; the cell's bottom for a face without line metrics.
fn baseline_in_cell(font: &fontdue::Font, px: f32, cell: f32) -> f32 {
    match font.horizontal_line_metrics(px) {
        // `descent` is negative.
        Some(line) => cell / 2.0 + (line.ascent + line.descent) / 2.0,
        None => cell,
    }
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

/// The text color for a frame rate: green from 58, yellow from 45, red below.
pub fn fps_color(fps: f32) -> Color {
    if fps >= 58.0 {
        FPS_GOOD
    } else if fps >= 45.0 {
        FPS_OK
    } else {
        FPS_BAD
    }
}

/// Where the HUD sits on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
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
                format!(
                    "Tick: {}us | Draw: {}us",
                    stats.tick_time_us, stats.draw_time_us
                ),
            ];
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
        HudMode::Detailed => "Tick: 99999us | Draw: 99999us",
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

    let headline = fps_color(finite_or_zero(stats.fps));
    let text_x = bounds.x.saturating_add_unsigned(HUD_PADDING.0 * scale);
    let mut text_y = bounds.y.saturating_add_unsigned(HUD_PADDING.1 * scale);
    for (index, line) in lines.iter().enumerate() {
        let color = if index == 0 { headline } else { DETAIL_TEXT };
        canvas.draw_text(line, text_x, text_y, scale, color);
        text_y = text_y.saturating_add_unsigned((GLYPH_SIZE + HUD_LINE_GAP) * scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const GREY: Color = Color::rgb(100, 100, 100);

    fn buffer(width: u32, height: u32, fill: Color) -> Vec<Color> {
        vec![fill; width as usize * height as usize]
    }

    fn stats() -> HudStats {
        HudStats {
            fps: 59.9,
            frame_time_ms: 16.6,
            tick_time_us: 120,
            draw_time_us: 350,
            heap_bytes: Some(50_541_363),
            audio_latency_ms: None,
        }
    }

    const MODES: [HudMode; 3] = [HudMode::Minimal, HudMode::Standard, HudMode::Detailed];
    const CORNERS: [HudCorner; 4] = [
        HudCorner::TopLeft,
        HudCorner::TopRight,
        HudCorner::BottomLeft,
        HudCorner::BottomRight,
    ];

    #[test]
    fn ui_scale_follows_the_short_side() {
        assert_eq!(ui_scale(640, 480), 1);
        assert_eq!(ui_scale(1280, 720), 1);
        assert_eq!(ui_scale(1920, 1080), 2);
        assert_eq!(ui_scale(3840, 2160), 4);
        // The short side decides, in either orientation.
        assert_eq!(ui_scale(1080, 1920), 2);
        assert_eq!(ui_scale(2344, 2156), 4);
        assert_eq!(ui_scale(0, 0), 1);
    }

    #[test]
    fn defaults_match_the_settings_file_defaults() {
        assert_eq!(HudMode::default(), HudMode::Off);
        assert_eq!(HudCorner::default(), HudCorner::TopRight);
    }

    #[test]
    fn blend_pixel_composites_and_clips() {
        let mut pixels = buffer(4, 4, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(4, 4, &mut pixels);
        canvas.blend_pixel(1, 2, Color::rgba(255, 255, 255, 128));
        canvas.blend_pixel(-1, 0, Color::WHITE);
        canvas.blend_pixel(0, -1, Color::WHITE);
        canvas.blend_pixel(4, 0, Color::WHITE);
        canvas.blend_pixel(0, 4, Color::WHITE);
        canvas.blend_pixel(i32::MIN, i32::MAX, Color::WHITE);
        assert_eq!(pixels[2 * 4 + 1], Color::rgb(128, 128, 128));
        assert_eq!(pixels.iter().filter(|&&p| p != Color::BLACK).count(), 1);
    }

    #[test]
    fn alpha_blending_over_a_known_background() {
        let mut pixels = buffer(2, 1, GREY);
        let mut canvas = OverlayCanvas::from_slice(2, 1, &mut pixels);
        let source = Color::rgba(200, 0, 50, 128);
        canvas.blend_pixel(0, 0, source);
        // (c_src * 128 + c_bg * 127 + 127) / 255, per channel, opaque result.
        assert_eq!(pixels[0], Color::rgb(150, 50, 75));
        assert_eq!(pixels[0], source.blend_over(GREY));
        assert_eq!(pixels[1], GREY);
    }

    #[test]
    fn short_pixel_slice_clips_instead_of_panicking() {
        let mut pixels = buffer(4, 2, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(4, 4, &mut pixels);
        canvas.fill_rect(0, 0, 4, 4, Color::WHITE);
        assert!(pixels.iter().all(|&p| p == Color::WHITE));
    }

    #[test]
    fn from_framebuffer_draws_into_the_framebuffer() {
        let mut fb = FrameBuffer::new(3, 2);
        OverlayCanvas::from_framebuffer(&mut fb).fill_rect(1, 0, 1, 2, Color::RED);
        assert_eq!(fb.get_pixel(1, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::RED));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        assert_eq!(fb.get_pixel(2, 1), Some(Color::BLACK));
    }

    #[test]
    fn fill_rect_blends_inside_and_clips_at_the_edges() {
        let mut pixels = buffer(6, 6, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(6, 6, &mut pixels);
        // Hangs off the top-left corner: only (0..2, 0..2) is on the canvas.
        canvas.fill_rect(-3, -3, 5, 5, Color::rgba(255, 255, 255, 128));
        let grey = Color::rgb(128, 128, 128);
        for y in 0..6usize {
            for x in 0..6usize {
                let expected = if x < 2 && y < 2 { grey } else { Color::BLACK };
                assert_eq!(pixels[y * 6 + x], expected, "({x}, {y})");
            }
        }
        // Wholly outside, or empty: no change.
        let before = pixels.clone();
        let mut canvas = OverlayCanvas::from_slice(6, 6, &mut pixels);
        canvas.fill_rect(6, 0, 3, 3, Color::WHITE);
        canvas.fill_rect(0, 6, 3, 3, Color::WHITE);
        canvas.fill_rect(2, 2, 0, 3, Color::WHITE);
        canvas.fill_rect(i32::MAX, i32::MAX, u32::MAX, u32::MAX, Color::WHITE);
        canvas.fill_rect(i32::MIN, i32::MIN, 10, 10, Color::WHITE);
        assert_eq!(pixels, before);
    }

    #[test]
    fn rounded_rect_cuts_the_corners_and_keeps_the_body() {
        let mut pixels = buffer(20, 12, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(20, 12, &mut pixels);
        canvas.fill_rounded_rect(2, 2, 16, 8, 4, Color::WHITE);
        let at = |x: usize, y: usize| pixels[y * 20 + x];
        // Corner pixels stay background; the body and straight edges are solid.
        for (x, y) in [(2, 2), (17, 2), (2, 9), (17, 9)] {
            assert_eq!(at(x, y), Color::BLACK, "corner ({x}, {y})");
        }
        for (x, y) in [(10, 6), (6, 2), (6, 9), (2, 6), (17, 6), (5, 5)] {
            assert_eq!(at(x, y), Color::WHITE, "body ({x}, {y})");
        }
        // The pixel diagonal to a corner is partly covered: neither background nor solid.
        let edge = at(3, 3);
        assert!(edge != Color::BLACK && edge != Color::WHITE, "{edge:?}");
        // Outside the rectangle is untouched.
        assert_eq!(at(1, 6), Color::BLACK);
        assert_eq!(at(18, 6), Color::BLACK);
    }

    #[test]
    fn rounded_rect_is_symmetric() {
        let mut pixels = buffer(16, 16, Color::BLACK);
        OverlayCanvas::from_slice(16, 16, &mut pixels).fill_rounded_rect(
            0,
            0,
            16,
            16,
            6,
            Color::WHITE,
        );
        for y in 0..16usize {
            for x in 0..16usize {
                assert_eq!(
                    pixels[y * 16 + x],
                    pixels[y * 16 + (15 - x)],
                    "x ({x}, {y})"
                );
                assert_eq!(
                    pixels[y * 16 + x],
                    pixels[(15 - y) * 16 + x],
                    "y ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn rounded_rect_radius_is_limited_to_half_the_short_side() {
        let mut pill = buffer(10, 4, Color::BLACK);
        OverlayCanvas::from_slice(10, 4, &mut pill).fill_rounded_rect(
            0,
            0,
            10,
            4,
            100,
            Color::WHITE,
        );
        let mut capped = buffer(10, 4, Color::BLACK);
        OverlayCanvas::from_slice(10, 4, &mut capped).fill_rounded_rect(
            0,
            0,
            10,
            4,
            2,
            Color::WHITE,
        );
        assert_eq!(pill, capped);
    }

    #[test]
    fn stroked_rounded_rect_draws_only_the_ring() {
        let mut pixels = buffer(20, 12, Color::BLACK);
        OverlayCanvas::from_slice(20, 12, &mut pixels).stroke_rounded_rect(
            2,
            2,
            16,
            8,
            3,
            Color::WHITE,
        );
        let at = |x: usize, y: usize| pixels[y * 20 + x];
        // The straight edges are solid, the inside and the outside untouched.
        for (x, y) in [(8, 2), (8, 9), (2, 6), (17, 6)] {
            assert_eq!(at(x, y), Color::WHITE, "edge ({x}, {y})");
        }
        for (x, y) in [(10, 6), (8, 3), (3, 6), (1, 6), (8, 1), (18, 6), (2, 2)] {
            assert_eq!(at(x, y), Color::BLACK, "off the ring ({x}, {y})");
        }
        // The corner arc is anti-aliased.
        let arc = at(3, 3);
        assert!(arc != Color::BLACK, "{arc:?}");
    }

    #[test]
    fn stroked_rounded_rect_is_symmetric_and_tolerates_degenerate_sizes() {
        let mut pixels = buffer(16, 16, Color::BLACK);
        OverlayCanvas::from_slice(16, 16, &mut pixels).stroke_rounded_rect(
            0,
            0,
            16,
            16,
            6,
            Color::WHITE,
        );
        for y in 0..16usize {
            for x in 0..16usize {
                assert_eq!(pixels[y * 16 + x], pixels[y * 16 + (15 - x)], "({x}, {y})");
                assert_eq!(pixels[y * 16 + x], pixels[(15 - y) * 16 + x], "({x}, {y})");
            }
        }
        let mut small = buffer(8, 8, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(8, 8, &mut small);
        canvas.stroke_rounded_rect(1, 1, 2, 2, 4, Color::WHITE);
        canvas.stroke_rounded_rect(0, 0, 0, 0, 3, Color::WHITE);
        canvas.stroke_rounded_rect(-20, -20, 10, 10, 3, Color::WHITE);
        canvas.stroke_rounded_rect(-4, -4, 100, 100, 6, Color::WHITE);
        canvas.stroke_rounded_rect(i32::MAX, i32::MAX, u32::MAX, u32::MAX, 3, Color::WHITE);
    }

    #[test]
    fn the_modal_symbols_have_glyphs_of_their_own() {
        for c in ['\u{2715}', '\u{2699}'] {
            assert_ne!(font::glyph(c), font::glyph('?'), "{c:?}");
        }
    }

    #[test]
    fn rounded_rect_with_zero_radius_or_clipped_is_safe() {
        let mut square = buffer(8, 8, Color::BLACK);
        OverlayCanvas::from_slice(8, 8, &mut square).fill_rounded_rect(1, 1, 4, 4, 0, Color::WHITE);
        let mut plain = buffer(8, 8, Color::BLACK);
        OverlayCanvas::from_slice(8, 8, &mut plain).fill_rect(1, 1, 4, 4, Color::WHITE);
        assert_eq!(square, plain);

        let mut pixels = buffer(8, 8, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(8, 8, &mut pixels);
        canvas.fill_rounded_rect(-20, -20, 10, 10, 3, Color::WHITE);
        canvas.fill_rounded_rect(20, 20, 10, 10, 3, Color::WHITE);
        canvas.fill_rounded_rect(-4, -4, 100, 100, 6, Color::WHITE);
        canvas.fill_rounded_rect(0, 0, 0, 0, 3, Color::WHITE);
        // The big one covers the middle of the canvas.
        assert_eq!(pixels[4 * 8 + 4], Color::WHITE);
    }

    #[test]
    fn draw_text_paints_exactly_the_glyph_pixels() {
        for (c, scale) in [('A', 1u32), ('A', 3), ('g', 2), ('あ', 2)] {
            let (w, h) = (8 * scale, 8 * scale);
            let mut pixels = buffer(w, h, Color::BLACK);
            OverlayCanvas::from_slice(w, h, &mut pixels).draw_text(
                &c.to_string(),
                0,
                0,
                scale,
                Color::WHITE,
            );
            let mut set = 0;
            for y in 0..h {
                for x in 0..w {
                    let bit = font::glyph(c)[(y / scale) as usize] & (1 << (x / scale)) != 0;
                    let drawn = pixels[(y * w + x) as usize] == Color::WHITE;
                    assert_eq!(drawn, bit, "{c:?} at scale {scale}, ({x}, {y})");
                    set += u32::from(drawn);
                }
            }
            assert!(set > 0, "{c:?} drew nothing");
        }
        // A Japanese character has its own glyph, not the replacement.
        assert_ne!(font::glyph('あ'), font::glyph('?'));
    }

    #[test]
    fn draw_text_advances_eight_pixels_per_character() {
        assert_eq!(text_width("", 3), 0);
        assert_eq!(text_width("abc", 1), 24);
        assert_eq!(text_width("あa", 2), 32);
        assert_eq!(text_width("a", 0), 8);

        let mut pixels = buffer(32, 8, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(32, 8, &mut pixels);
        canvas.draw_text("II", 0, 0, 1, Color::WHITE);
        let mut second = buffer(32, 8, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(32, 8, &mut second);
        canvas.draw_text("I", 0, 0, 1, Color::WHITE);
        canvas.draw_text("I", 8, 0, 1, Color::WHITE);
        assert_eq!(pixels, second);
    }

    #[test]
    fn draw_text_clips_at_every_edge() {
        let mut pixels = buffer(8, 8, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(8, 8, &mut pixels);
        canvas.draw_text("MMMM", -12, -3, 2, Color::WHITE);
        canvas.draw_text("MMMM", 4, 5, 3, Color::WHITE);
        canvas.draw_text("M", i32::MAX, i32::MAX, 1, Color::WHITE);
        canvas.draw_text("M", i32::MIN, i32::MIN, 1, Color::WHITE);
    }

    #[test]
    fn fps_color_thresholds() {
        assert_eq!(fps_color(60.0), FPS_GOOD);
        assert_eq!(fps_color(58.0), FPS_GOOD);
        assert_eq!(fps_color(57.9), FPS_OK);
        assert_eq!(fps_color(45.0), FPS_OK);
        assert_eq!(fps_color(44.9), FPS_BAD);
        assert_eq!(fps_color(0.0), FPS_BAD);
        assert_eq!(FPS_GOOD, Color::rgb(0x4A, 0xDE, 0x80));
        assert_eq!(FPS_OK, Color::rgb(0xFA, 0xCC, 0x15));
        assert_eq!(FPS_BAD, Color::rgb(0xF8, 0x71, 0x71));
    }

    #[test]
    fn hud_text_per_mode() {
        let s = stats();
        assert_eq!(hud_lines(HudMode::Off, &s), Vec::<String>::new());
        assert_eq!(hud_lines(HudMode::Minimal, &s), ["[59.9 FPS]"]);
        assert_eq!(hud_lines(HudMode::Standard, &s), ["[59.9 FPS | 16.6ms]"]);
        assert_eq!(
            hud_lines(HudMode::Detailed, &s),
            [
                "FPS: 59.9 (16.6ms)",
                "Tick: 120us | Draw: 350us",
                "RAM: 48.2 MiB"
            ]
        );
        let no_heap = HudStats {
            heap_bytes: None,
            ..s
        };
        assert_eq!(hud_lines(HudMode::Detailed, &no_heap).len(), 2);
    }

    #[test]
    fn audio_telemetry_renders_in_the_detailed_hud() {
        let with_audio = HudStats {
            audio_latency_ms: Some(12.34),
            ..stats()
        };
        assert_eq!(
            hud_lines(HudMode::Detailed, &with_audio),
            [
                "FPS: 59.9 (16.6ms)",
                "Tick: 120us | Draw: 350us",
                "Audio: 12.3ms",
                "RAM: 48.2 MiB"
            ]
        );
        // The shorter modes do not carry it; neither does a stream that reports nothing.
        for mode in [HudMode::Minimal, HudMode::Standard] {
            assert_eq!(hud_lines(mode, &with_audio), hud_lines(mode, &stats()));
        }
        assert_eq!(hud_lines(HudMode::Detailed, &stats()).len(), 3);
        let broken = HudStats {
            audio_latency_ms: Some(f32::NAN),
            ..stats()
        };
        assert_eq!(hud_lines(HudMode::Detailed, &broken)[2], "Audio: 0.0ms");
    }

    #[test]
    fn hud_text_survives_non_finite_stats() {
        let s = HudStats {
            fps: f32::NAN,
            frame_time_ms: f32::INFINITY,
            ..HudStats::default()
        };
        assert_eq!(hud_lines(HudMode::Standard, &s), ["[0.0 FPS | 0.0ms]"]);
        assert_eq!(mebibytes(0), "0.0 MiB");
        assert_eq!(mebibytes(1 << 20), "1.0 MiB");
        assert_eq!(mebibytes(usize::MAX).chars().last(), Some('B'));
    }

    #[test]
    fn off_makes_no_pixel_writes() {
        for (w, h) in [(640, 480), (1920, 1080)] {
            for corner in CORNERS {
                let mut pixels = buffer(w, h, GREY);
                let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
                render_hud(&mut canvas, HudMode::Off, corner, &stats());
                assert!(pixels.iter().all(|&p| p == GREY));
                assert_eq!(hud_bounds(w, h, HudMode::Off, corner, &stats()), None);
            }
        }
    }

    #[test]
    fn badges_sit_at_the_documented_offsets() {
        let s = stats();
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080), (3840, 2160)] {
            let scale = ui_scale(w, h);
            let pad = i32::try_from(12 * scale).unwrap();
            for mode in MODES {
                let at = |corner| hud_bounds(w, h, mode, corner, &s).unwrap();
                let (bw, bh) = (at(HudCorner::TopLeft).width, at(HudCorner::TopLeft).height);
                let (bw_i, bh_i) = (i32::try_from(bw).unwrap(), i32::try_from(bh).unwrap());
                let (cw, ch) = (i32::try_from(w).unwrap(), i32::try_from(h).unwrap());
                let right = cw - bw_i - pad;
                let bottom = ch - bh_i - pad;
                assert_eq!(
                    (at(HudCorner::TopLeft).x, at(HudCorner::TopLeft).y),
                    (pad, pad)
                );
                assert_eq!(
                    (at(HudCorner::TopRight).x, at(HudCorner::TopRight).y),
                    (right, pad)
                );
                assert_eq!(
                    (at(HudCorner::BottomLeft).x, at(HudCorner::BottomLeft).y),
                    (pad, bottom)
                );
                assert_eq!(
                    (at(HudCorner::BottomRight).x, at(HudCorner::BottomRight).y),
                    (right, bottom)
                );
            }
        }
    }

    #[test]
    fn badges_fit_the_canvas_at_every_corner_and_size() {
        let s = stats();
        for (w, h) in [
            (640, 480),
            (480, 640),
            (1280, 720),
            (1920, 1080),
            (2344, 2156),
            (3840, 2160),
        ] {
            for mode in MODES {
                for corner in CORNERS {
                    let b = hud_bounds(w, h, mode, corner, &s).unwrap();
                    assert!(b.x >= 0 && b.y >= 0, "{mode:?} {corner:?} {w}x{h}: {b:?}");
                    let right = i64::from(b.x) + i64::from(b.width);
                    let bottom = i64::from(b.y) + i64::from(b.height);
                    assert!(right <= i64::from(w), "{mode:?} {corner:?} {w}x{h}: {b:?}");
                    assert!(bottom <= i64::from(h), "{mode:?} {corner:?} {w}x{h}: {b:?}");
                }
            }
        }
    }

    #[test]
    fn badges_on_a_tiny_canvas_never_go_negative() {
        let s = stats();
        for corner in CORNERS {
            let b = hud_bounds(40, 30, HudMode::Detailed, corner, &s).unwrap();
            assert!(b.x >= 0 && b.y >= 0, "{corner:?}: {b:?}");
        }
        // And drawing into a zero-sized canvas is harmless.
        let mut none: Vec<Color> = Vec::new();
        let mut canvas = OverlayCanvas::from_slice(0, 0, &mut none);
        render_hud(&mut canvas, HudMode::Detailed, HudCorner::BottomRight, &s);
    }

    #[test]
    fn detailed_card_is_taller_and_wider_than_the_pill() {
        let s = stats();
        let pill = hud_bounds(1920, 1080, HudMode::Minimal, HudCorner::TopLeft, &s).unwrap();
        let standard = hud_bounds(1920, 1080, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
        let card = hud_bounds(1920, 1080, HudMode::Detailed, HudCorner::TopLeft, &s).unwrap();
        assert!(standard.width > pill.width);
        assert_eq!(standard.height, pill.height);
        assert!(card.height > 2 * pill.height - 8 * 2);
        let no_heap = HudStats {
            heap_bytes: None,
            ..s
        };
        let two = hud_bounds(1920, 1080, HudMode::Detailed, HudCorner::TopLeft, &no_heap).unwrap();
        assert!(two.height < card.height);
    }

    #[test]
    fn render_only_touches_pixels_inside_the_bounds() {
        let s = stats();
        let (w, h) = (1280u32, 720u32);
        for mode in MODES {
            for corner in CORNERS {
                let mut pixels = buffer(w, h, GREY);
                let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
                render_hud(&mut canvas, mode, corner, &s);
                let b = hud_bounds(w, h, mode, corner, &s).unwrap();
                let mut changed = 0;
                for y in 0..h {
                    for x in 0..w {
                        if pixels[(y * w + x) as usize] == GREY {
                            continue;
                        }
                        changed += 1;
                        let inside = i64::from(x) >= i64::from(b.x)
                            && i64::from(x) < i64::from(b.x) + i64::from(b.width)
                            && i64::from(y) >= i64::from(b.y)
                            && i64::from(y) < i64::from(b.y) + i64::from(b.height);
                        assert!(inside, "{mode:?} {corner:?} wrote ({x}, {y}) outside {b:?}");
                    }
                }
                assert!(changed > 0, "{mode:?} {corner:?} drew nothing");
            }
        }
    }

    #[test]
    fn the_badge_keeps_its_width_and_place_as_the_numbers_change() {
        let narrow = HudStats {
            fps: 5.0,
            frame_time_ms: 9.5,
            tick_time_us: 5,
            draw_time_us: 7,
            heap_bytes: Some(1 << 20),
            audio_latency_ms: Some(4.5),
        };
        let wide = HudStats {
            fps: 144.4,
            frame_time_ms: 99.9,
            tick_time_us: 99_999,
            draw_time_us: 12_345,
            heap_bytes: Some(1 << 30),
            audio_latency_ms: Some(123.4),
        };
        for (w, h) in [(640, 480), (1920, 1080), (2400, 1080)] {
            for mode in MODES {
                for corner in CORNERS {
                    let a = hud_bounds(w, h, mode, corner, &narrow).unwrap();
                    let b = hud_bounds(w, h, mode, corner, &wide).unwrap();
                    assert_eq!(a, b, "{mode:?} {corner:?} at {w}x{h}");
                    assert_eq!(
                        a,
                        hud_bounds(w, h, mode, corner, &HudStats::default())
                            .map(|zero| HudBounds {
                                height: a.height,
                                y: a.y,
                                ..zero
                            })
                            .unwrap(),
                        "an idle HUD is as wide: {mode:?} {corner:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_badge_pads_its_lines_apart_and_draws_a_hairline() {
        let (w, h) = (640u32, 480u32);
        let scale = ui_scale(w, h);
        let s = stats();
        let b = hud_bounds(w, h, HudMode::Detailed, HudCorner::TopLeft, &s).unwrap();
        // Three lines of the 8-pixel glyph, two gaps of 5, and 6 above and below.
        assert_eq!(b.height, (3 * GLYPH_SIZE + 2 * 5 + 2 * 6) * scale);
        assert_eq!(
            b.width,
            text_width("Tick: 99999us | Draw: 99999us", scale) + 2 * 8 * scale
        );
        let mut pixels = buffer(w, h, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        render_hud(&mut canvas, HudMode::Detailed, HudCorner::TopLeft, &s);
        let at = |x: i32, y: i32| pixels[(y as u32 * w + x as u32) as usize];
        // Mid-height on the left edge: the hairline is lighter than the backing inside it.
        let y = b.y + i32::try_from(b.height / 2).unwrap();
        let backing = BADGE_BACKGROUND.blend_over(Color::BLACK);
        assert_eq!(at(b.x + 1, y), backing);
        assert_ne!(at(b.x, y), backing, "the edge is the hairline");
        assert!(at(b.x, y).r > backing.r);
    }

    #[test]
    fn pill_background_is_the_translucent_backing() {
        let s = stats();
        let (w, h) = (640u32, 480u32);
        let mut pixels = buffer(w, h, Color::BLACK);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        render_hud(&mut canvas, HudMode::Minimal, HudCorner::TopLeft, &s);
        let b = hud_bounds(w, h, HudMode::Minimal, HudCorner::TopLeft, &s).unwrap();
        // Mid-height at the pill's left padding column: backing, no text, no rounding.
        let (x, y) = (b.x as u32 + 1, b.y as u32 + b.height / 2);
        assert_eq!(
            pixels[(y * w + x) as usize],
            BADGE_BACKGROUND.blend_over(Color::BLACK)
        );
    }

    #[test]
    fn hud_text_takes_the_fps_color() {
        let (w, h) = (640u32, 480u32);
        for (fps, expected) in [(59.9, FPS_GOOD), (50.0, FPS_OK), (20.0, FPS_BAD)] {
            let s = HudStats {
                fps,
                ..HudStats::default()
            };
            for mode in [HudMode::Minimal, HudMode::Standard, HudMode::Detailed] {
                let mut pixels = buffer(w, h, Color::BLACK);
                let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
                render_hud(&mut canvas, mode, HudCorner::TopRight, &s);
                assert!(pixels.contains(&expected), "{mode:?} at {fps} fps");
                for other in [FPS_GOOD, FPS_OK, FPS_BAD] {
                    if other != expected {
                        assert!(
                            !pixels.contains(&other),
                            "{mode:?} at {fps} fps has {other:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hud_scales_with_the_window() {
        let s = stats();
        let small = hud_bounds(640, 480, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
        let large = hud_bounds(1920, 1080, HudMode::Standard, HudCorner::TopLeft, &s).unwrap();
        assert_eq!(large.width, small.width * 2);
        assert_eq!(large.height, small.height * 2);
        assert_eq!(large.x, small.x * 2);
    }

    fn test_face() -> fontdue::Font {
        fontdue::Font::from_bytes(
            crate::test_font::synthetic_font("Test Sans"),
            fontdue::FontSettings::default(),
        )
        .unwrap()
    }

    fn painted(pixels: &[Color], w: u32) -> Vec<(u32, u32)> {
        let w = w as usize;
        pixels
            .iter()
            .enumerate()
            .filter(|(_, p)| **p != Color::TRANSPARENT)
            .map(|(i, _)| (u32::try_from(i % w).unwrap(), u32::try_from(i / w).unwrap()))
            .collect()
    }

    #[test]
    fn a_face_sets_the_advance_of_each_character() {
        let face = test_face();
        let mut none: Vec<Color> = Vec::new();
        let canvas = OverlayCanvas::from_slice(0, 0, &mut none).with_font(Some(&face));
        // Advances of 1000 units to the em at 12 pixels per scale: i 3.6, m 9.6.
        assert_eq!(canvas.text_width("", 1), 0);
        assert_eq!(canvas.text_width("il", 1), 8);
        assert_eq!(canvas.text_width("m", 1), 10);
        assert_eq!(canvas.text_width("mi", 1), 14);
        assert_eq!(canvas.text_width("m", 2), 20);
        // A character the face lacks takes the built-in font's 8-pixel cell.
        assert_eq!(canvas.text_width("Z", 1), 8);
        assert_eq!(canvas.text_width("Z", 3), 24);
    }

    #[test]
    fn without_a_face_the_canvas_measures_like_the_free_function() {
        let mut none: Vec<Color> = Vec::new();
        let canvas = OverlayCanvas::from_slice(0, 0, &mut none);
        assert_eq!(canvas.text_width("abc", 2), text_width("abc", 2));
        let canvas = canvas.with_font(None);
        assert_eq!(canvas.text_width("あa", 2), 32);
    }

    #[test]
    fn a_face_draws_smooth_glyphs_inside_its_advance() {
        let face = test_face();
        let (w, h) = (40, 24);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut pixels)
            .with_font(Some(&face))
            .draw_text("m", 4, 4, 1, Color::WHITE);
        let ink = painted(&pixels, w);
        assert!(!ink.is_empty());
        let (min_x, max_x) = (
            ink.iter().map(|p| p.0).min().unwrap(),
            ink.iter().map(|p| p.0).max().unwrap(),
        );
        // The box leaves 100 units (1.2 px) at each side of the 9.6 px advance.
        assert!(min_x >= 4 && max_x < 4 + 10, "{min_x}..={max_x}");
        // The box's edges fall between pixels: some pixels are partly covered.
        assert!(
            pixels.iter().any(|p| p.a != 0 && p.a != 255),
            "edges are anti-aliased"
        );
        // The face's ascent 9.6 and descent 2.4 px are centered in the 8 px cell at y = 4:
        // the baseline is at 4 + 4 + 3.6, rounded to 12; the box is 8.4 px tall above it.
        let (min_y, max_y) = (
            ink.iter().map(|p| p.1).min().unwrap(),
            ink.iter().map(|p| p.1).max().unwrap(),
        );
        assert_eq!((min_y, max_y), (3, 11));
    }

    #[test]
    fn the_second_character_starts_after_the_advance_of_the_first() {
        let face = test_face();
        let (w, h) = (48, 24);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut pixels)
            .with_font(Some(&face))
            .draw_text("mm", 0, 0, 1, Color::WHITE);
        let columns: std::collections::BTreeSet<u32> =
            painted(&pixels, w).into_iter().map(|p| p.0).collect();
        // Two boxes with the 2.4 px of margin between their ink: a gap column in the middle.
        assert!((0..20).any(|x| !columns.contains(&x) && x > 1 && x < 18));
        assert!(columns.iter().any(|&x| x >= 12));
    }

    #[test]
    fn a_character_the_face_lacks_is_drawn_by_the_builtin_font() {
        let face = test_face();
        let (w, h) = (24, 12);
        let mut with_face = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut with_face)
            .with_font(Some(&face))
            .draw_text("Z", 2, 1, 1, Color::WHITE);
        let mut builtin = buffer(w, h, Color::TRANSPARENT);
        OverlayCanvas::from_slice(w, h, &mut builtin).draw_text("Z", 2, 1, 1, Color::WHITE);
        assert!(!painted(&builtin, w).is_empty());
        assert_eq!(with_face, builtin);
    }

    #[test]
    fn a_face_clips_at_every_edge() {
        let face = test_face();
        let (w, h) = (16, 16);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels).with_font(Some(&face));
        canvas.draw_text("mWg", -12, -3, 2, Color::WHITE);
        canvas.draw_text("mWg", 4, 5, 3, Color::WHITE);
        canvas.draw_text("m", i32::MAX, i32::MAX, 1, Color::WHITE);
        canvas.draw_text("m", i32::MIN, i32::MIN, 1, Color::WHITE);
        canvas.draw_text("Zm", i32::MAX - 3, 0, 1, Color::WHITE);
    }

    const ICONS: [VectorIcon; 7] = [
        VectorIcon::Close,
        VectorIcon::Gear,
        VectorIcon::LauncherHome,
        VectorIcon::Reset,
        VectorIcon::ChevronLeft,
        VectorIcon::ChevronRight,
        VectorIcon::Volume,
    ];

    fn alpha_at(pixels: &[Color], width: u32, x: u32, y: u32) -> u8 {
        pixels[y as usize * width as usize + x as usize].a
    }

    fn opaque_pixels(pixels: &[Color]) -> usize {
        pixels.iter().filter(|pixel| pixel.a > 0).count()
    }

    #[test]
    fn a_shadow_is_full_inside_fades_outward_and_stops_at_the_blur() {
        let (w, h) = (80, 80);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.draw_shadow_rounded_rect(20, 20, 40, 30, 6, 4, 10, Color::rgba(0, 0, 0, 200));
        // The shape moved down by 4: its middle is at full strength.
        assert_eq!(alpha_at(&pixels, w, 40, 39), 200);
        // Below the shape the shadow fades with distance, and is gone at the blur radius.
        let below: Vec<u8> = (55..70).map(|y| alpha_at(&pixels, w, 40, y)).collect();
        assert!(below.windows(2).all(|pair| pair[0] >= pair[1]), "{below:?}");
        assert!(below[0] > 0 && below[0] < 200, "{below:?}");
        assert_eq!(alpha_at(&pixels, w, 40, 64), 0);
        assert_eq!(
            alpha_at(&pixels, w, 40, 54),
            200,
            "the shape's own edge row"
        );
        // The offset puts more shadow under the shape than above it.
        assert!(alpha_at(&pixels, w, 40, 52) > alpha_at(&pixels, w, 40, 18));
    }

    #[test]
    fn a_shadow_follows_the_rounded_corner() {
        let (w, h) = (80, 80);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.draw_shadow_rounded_rect(20, 20, 40, 40, 12, 0, 8, Color::rgba(0, 0, 0, 255));
        // The corner pixel of the square is outside the rounded shape; its edge midpoint is not.
        assert!(alpha_at(&pixels, w, 20, 20) < alpha_at(&pixels, w, 20, 40));
    }

    #[test]
    fn a_shadow_with_nothing_to_draw_draws_nothing() {
        let (w, h) = (40, 40);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.draw_shadow_rounded_rect(5, 5, 20, 20, 4, 2, 0, Color::rgba(0, 0, 0, 255));
        canvas.draw_shadow_rounded_rect(5, 5, 20, 20, 4, 2, 6, Color::rgba(0, 0, 0, 0));
        canvas.draw_shadow_rounded_rect(5, 5, 0, 20, 4, 2, 6, Color::rgba(0, 0, 0, 255));
        canvas.draw_shadow_rounded_rect(5, 5, 20, 0, 4, 2, 6, Color::rgba(0, 0, 0, 255));
        canvas.draw_shadow_rounded_rect(500, 500, 20, 20, 4, 2, 6, Color::rgba(0, 0, 0, 255));
        assert_eq!(opaque_pixels(&pixels), 0);
    }

    #[test]
    fn a_shadow_clips_to_the_canvas_at_any_position() {
        let (w, h) = (30, 30);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        let color = Color::rgba(0, 0, 0, 255);
        canvas.draw_shadow_rounded_rect(-50, -50, 70, 70, 100, 9, 12, color);
        canvas.draw_shadow_rounded_rect(
            i32::MAX - 5,
            i32::MIN + 5,
            u32::MAX,
            u32::MAX,
            3,
            i32::MAX,
            4,
            color,
        );
        canvas.draw_shadow_rounded_rect(i32::MIN, i32::MAX, 5, 5, 3, i32::MIN, u32::MAX, color);
        assert!(opaque_pixels(&pixels) > 0);
    }

    #[test]
    fn a_gradient_runs_from_the_top_color_to_the_bottom_color() {
        let (w, h) = (20, 22);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        let (top, bottom) = (Color::rgb(200, 100, 0), Color::rgb(0, 100, 200));
        canvas.fill_rounded_gradient_v(0, 0, w, h, 0, top, bottom);
        assert_eq!(pixels[10], top);
        assert_eq!(pixels[(h as usize - 1) * w as usize + 10], bottom);
        let middle = pixels[(h as usize / 2) * w as usize + 10];
        assert!((90..=110).contains(&middle.r) && (90..=110).contains(&middle.b));
        // Monotonic down a column.
        let reds: Vec<u8> = (0..h)
            .map(|y| pixels[y as usize * w as usize + 10].r)
            .collect();
        assert!(reds.windows(2).all(|pair| pair[0] >= pair[1]), "{reds:?}");
    }

    #[test]
    fn a_gradient_interpolates_alpha_and_rounds_its_corners() {
        let (w, h) = (30, 30);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.fill_rounded_gradient_v(
            0,
            0,
            w,
            h,
            10,
            Color::rgba(255, 255, 255, 40),
            Color::rgba(255, 255, 255, 200),
        );
        assert_eq!(alpha_at(&pixels, w, 15, 0), 40);
        assert_eq!(alpha_at(&pixels, w, 15, h - 1), 200);
        assert_eq!(alpha_at(&pixels, w, 0, 0), 0, "the corner is cut away");
        assert!(alpha_at(&pixels, w, 0, 15) > 0);
    }

    #[test]
    fn a_gradient_with_a_single_row_or_nothing_to_fill_is_safe() {
        let (w, h) = (10, 10);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let (a, b) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        {
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            canvas.fill_rounded_gradient_v(0, 0, 0, 5, 3, a, b);
            canvas.fill_rounded_gradient_v(0, 0, 5, 0, 3, a, b);
            canvas.fill_rounded_gradient_v(100, 100, 5, 5, 3, a, b);
        }
        assert_eq!(opaque_pixels(&pixels), 0);
        {
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            canvas.fill_rounded_gradient_v(0, 0, 5, 1, 9, a, b);
        }
        assert_eq!(pixels[2], a);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.fill_rounded_gradient_v(-4, -4, 9, 9, 4, a, b);
        canvas.fill_rounded_gradient_v(i32::MAX, i32::MAX, u32::MAX, u32::MAX, 3, a, b);
        canvas.fill_rounded_gradient_v(i32::MIN, i32::MIN, 5, 5, 3, a, b);
    }

    #[test]
    fn every_icon_draws_inside_its_square_and_is_anti_aliased() {
        let size = 24;
        let (w, h) = (60, 60);
        for icon in ICONS {
            let mut pixels = buffer(w, h, Color::TRANSPARENT);
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            canvas.draw_vector_icon(icon, 30, 30, size, Color::WHITE);
            let mut partial = 0;
            for y in 0..h {
                for x in 0..w {
                    let a = alpha_at(&pixels, w, x, y);
                    if a == 0 {
                        continue;
                    }
                    let (dx, dy) = (x.abs_diff(30), y.abs_diff(30));
                    assert!(
                        dx <= size / 2 + 1 && dy <= size / 2 + 1,
                        "{icon:?} at ({x}, {y})"
                    );
                    if a < 255 {
                        partial += 1;
                    }
                }
            }
            assert!(opaque_pixels(&pixels) > 20, "{icon:?} drew almost nothing");
            assert!(partial > 4, "{icon:?} has hard edges");
        }
    }

    #[test]
    fn the_icons_are_distinct_and_scale_with_their_size() {
        let (w, h) = (80, 80);
        let render = |icon: VectorIcon, size: u32| {
            let mut pixels = buffer(w, h, Color::TRANSPARENT);
            OverlayCanvas::from_slice(w, h, &mut pixels).draw_vector_icon(
                icon,
                40,
                40,
                size,
                Color::WHITE,
            );
            pixels
        };
        for (i, a) in ICONS.iter().enumerate() {
            for b in &ICONS[i + 1..] {
                assert_ne!(render(*a, 32), render(*b, 32), "{a:?} == {b:?}");
            }
            assert!(
                opaque_pixels(&render(*a, 48)) > opaque_pixels(&render(*a, 16)),
                "{a:?}"
            );
        }
    }

    #[test]
    fn the_chevrons_mirror_each_other_and_the_gear_has_a_hole() {
        let (w, h) = (40, 40);
        let render = |icon: VectorIcon| {
            let mut pixels = buffer(w, h, Color::TRANSPARENT);
            OverlayCanvas::from_slice(w, h, &mut pixels).draw_vector_icon(
                icon,
                20,
                20,
                24,
                Color::WHITE,
            );
            pixels
        };
        let (left, right) = (
            render(VectorIcon::ChevronLeft),
            render(VectorIcon::ChevronRight),
        );
        for y in 0..h {
            for x in 0..w {
                let mirror = |px: u32| 39 - px;
                assert_eq!(alpha_at(&left, w, x, y), alpha_at(&right, w, mirror(x), y));
            }
        }
        let gear = render(VectorIcon::Gear);
        assert_eq!(alpha_at(&gear, w, 20, 20), 0, "the center is cut out");
        assert_eq!(alpha_at(&gear, w, 20, 14), 255, "the body is solid");
        let close = render(VectorIcon::Close);
        assert!(alpha_at(&close, w, 20, 20) > 0);
        assert_eq!(
            alpha_at(&close, w, 20, 11),
            0,
            "a cross has no vertical arm"
        );
    }

    #[test]
    fn an_icon_takes_the_color_and_scales_its_alpha() {
        let (w, h) = (30, 30);
        let mut pixels = buffer(w, h, Color::TRANSPARENT);
        let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
        canvas.draw_vector_icon(VectorIcon::Close, 15, 15, 20, Color::rgba(10, 200, 30, 100));
        let drawn: Vec<&Color> = pixels.iter().filter(|pixel| pixel.a > 0).collect();
        assert!(!drawn.is_empty());
        assert!(drawn.iter().all(|pixel| pixel.a <= 100));
        assert!(
            drawn
                .iter()
                .all(|pixel| (pixel.r, pixel.g, pixel.b) == (10, 200, 30))
        );
    }

    #[test]
    fn icons_clip_at_every_edge_and_tolerate_degenerate_input() {
        let (w, h) = (24, 24);
        for icon in ICONS {
            let mut pixels = buffer(w, h, Color::TRANSPARENT);
            let mut canvas = OverlayCanvas::from_slice(w, h, &mut pixels);
            for (cx, cy) in [(0, 0), (23, 23), (-8, 12), (12, -8), (40, 40)] {
                canvas.draw_vector_icon(icon, cx, cy, 20, Color::WHITE);
            }
            canvas.draw_vector_icon(icon, 12, 12, 0, Color::WHITE);
            canvas.draw_vector_icon(icon, 12, 12, 1, Color::WHITE);
            canvas.draw_vector_icon(icon, 12, 12, 20, Color::TRANSPARENT);
            canvas.draw_vector_icon(icon, i32::MAX, i32::MIN, 10, Color::WHITE);
            canvas.draw_vector_icon(icon, i32::MIN, i32::MAX, 10, Color::WHITE);
        }
    }

    #[test]
    fn the_detailed_hud_reports_ram() {
        let lines = hud_lines(HudMode::Detailed, &stats());
        assert_eq!(lines.last().map(String::as_str), Some("RAM: 48.2 MiB"));
    }
}
