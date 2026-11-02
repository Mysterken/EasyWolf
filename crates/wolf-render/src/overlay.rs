// crates/wolf-render/src/overlay.rs
//! The window-resolution overlay layer: drawing primitives over a plain RGBA pixel slice and
//! the diagnostic HUD built on them.
//!
//! The overlay is drawn *after* the game frame has been scaled onto the window surface, so its
//! typography is sized by the window ([`ui_scale`]) and not by the game's 320x240 / 640x480
//! framebuffer.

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
}

/// The UI scale for a window: whole multiples of the 480-pixel short side, at least 1. One
/// glyph pixel of the 8x8 font is `ui_scale` window pixels.
pub fn ui_scale(window_width: u32, window_height: u32) -> u32 {
    (window_width.min(window_height) / 480).max(1)
}

/// Dark translucent backing of every HUD badge.
const BADGE_BACKGROUND: Color = Color::rgba(16, 24, 36, 180);
/// Text color of the detail lines of the `Detailed` card.
const DETAIL_TEXT: Color = Color::rgb(0xE2, 0xE8, 0xF0);
const FPS_GOOD: Color = Color::rgb(0x4A, 0xDE, 0x80);
const FPS_OK: Color = Color::rgb(0xFA, 0xCC, 0x15);
const FPS_BAD: Color = Color::rgb(0xF8, 0x71, 0x71);

/// Sub-samples per axis used to anti-alias the corners of a rounded rectangle.
const SAMPLES: i64 = 4;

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
    bounds_of(canvas_width, canvas_height, corner, &lines)
}

fn bounds_of(
    canvas_width: u32,
    canvas_height: u32,
    corner: HudCorner,
    lines: &[String],
) -> Option<HudBounds> {
    if lines.is_empty() {
        return None;
    }
    let scale = ui_scale(canvas_width, canvas_height);
    let text_w = lines.iter().map(|l| text_width(l, scale)).max()?;
    let line_count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    let text_h = line_count
        .saturating_mul(GLYPH_SIZE * scale)
        .saturating_add((line_count - 1).saturating_mul(2 * scale));
    let width = text_w.saturating_add(2 * 5 * scale);
    let height = text_h.saturating_add(2 * 4 * scale);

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
    let Some(bounds) = bounds_of(canvas.width, canvas.height, corner, &lines) else {
        return;
    };
    let scale = ui_scale(canvas.width, canvas.height);
    canvas.fill_rounded_rect(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        3 * scale,
        BADGE_BACKGROUND,
    );

    let headline = fps_color(finite_or_zero(stats.fps));
    let text_x = bounds.x.saturating_add_unsigned(5 * scale);
    let mut text_y = bounds.y.saturating_add_unsigned(4 * scale);
    for (index, line) in lines.iter().enumerate() {
        let color = if index == 0 { headline } else { DETAIL_TEXT };
        canvas.draw_text(line, text_x, text_y, scale, color);
        text_y = text_y.saturating_add_unsigned((GLYPH_SIZE + 2) * scale);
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

    #[test]
    fn the_detailed_hud_reports_ram() {
        let lines = hud_lines(HudMode::Detailed, &stats());
        assert_eq!(lines.last().map(String::as_str), Some("RAM: 48.2 MiB"));
    }
}
