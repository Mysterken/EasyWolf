//! Font slots, glyph metrics and text drawing: TrueType / OpenType fonts
//! rasterized by `fontdue` into 8-bit coverage masks, with the built-in
//! bitmap font ([`crate::font`]) for what no loaded font covers.
//!
//! `Game.dat` names four fonts: the primary one and three sub-fonts that
//! `\font[n]` selects. The engine holds them as slots `0..=3`.
//! A character is drawn from the slot asked for if that font has it, else
//! from the first loaded font that does, else from the bitmap font scaled to
//! the size (what Game.exe falls back to is not confirmed).
//!
//! A glyph sits in a cell as tall as its font size (Game.exe bottom-aligns
//! it by `line height - font size`). The baseline is placed so
//! the font's ascent and descent together fill the cell, whatever the
//! font's own line gap: provisional, as `DxLib`'s cell metrics are not
//! confirmed.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use fontdue::{Font, FontSettings, Metrics};

use crate::color::Color;
use crate::error::RenderError;
use crate::font::{draw_char_scaled, glyph_scale};
use crate::framebuffer::FrameBuffer;
use crate::text_layout::GlyphStyle;

/// Fonts `Game.dat` names: the primary font and three sub-fonts.
pub const FONT_SLOTS: usize = 4;
/// The base font size `Game.dat` starts with (settings byte 0).
pub const DEFAULT_BASE_FONT_SIZE: u32 = 16;
/// Font sizes Game.exe accepts (version 2.20 and later, screen
/// multiplier 1).
pub const FONT_SIZES: std::ops::RangeInclusive<i32> = 4..=128;
/// The smallest size the bitmap font draws: one glyph.
const BITMAP_SIZE: i32 = 8;
/// Rasterized glyphs kept; the cache starts over when it fills.
const CACHE_LIMIT: usize = 4096;

/// The fallback font's place in [`FontEngine::fonts`], after the slots.
const FALLBACK: usize = FONT_SLOTS;
/// The symbol fallback font's place, after the fallback font: it draws
/// what neither the slots nor the fallback have, such as `✔` (U+2714).
const SYMBOL_FALLBACK: usize = FONT_SLOTS + 1;
/// The slots, the fallback and the symbol fallback.
const TOTAL_SLOTS: usize = FONT_SLOTS + 2;

/// The widest border `\wE` draws.
pub const MAX_BORDER_WIDTH: u8 = 9;

/// A glyph rasterized: its offset from the pen, size and 8-bit coverage,
/// `width` x `height`, top row first.
struct Raster {
    xmin: i32,
    ymin: i32,
    width: usize,
    height: usize,
    coverage: Vec<u8>,
}

impl Raster {
    fn new(metrics: Metrics, coverage: Vec<u8>) -> Self {
        Self {
            xmin: metrics.xmin,
            ymin: metrics.ymin,
            width: metrics.width,
            height: metrics.height,
            coverage,
        }
    }

    /// The glyph grown by `radius` pixels all around: each pixel takes the
    /// strongest coverage within `radius` of it (a disc), which is the
    /// outline `\E` draws under the face.
    fn dilated(&self, radius: u8) -> Self {
        let r = i32::from(radius);
        let grow = usize::from(radius);
        let (width, height) = (self.width + 2 * grow, self.height + 2 * grow);
        let mut coverage = vec![0u8; width * height];
        let disc: Vec<(i32, i32)> = (-r..=r)
            .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| dx * dx + dy * dy <= r * r)
            .collect();
        for (index, &ink) in self.coverage.iter().enumerate() {
            if ink == 0 {
                continue;
            }
            let (col, row) = (index % self.width, index / self.width);
            for &(dx, dy) in &disc {
                // The disc is within `radius`, so the offset cell is inside
                // the grown bitmap.
                let x = col + grow.saturating_add_signed(isize::try_from(dx).unwrap_or(0));
                let y = row + grow.saturating_add_signed(isize::try_from(dy).unwrap_or(0));
                let slot = &mut coverage[y * width + x];
                *slot = (*slot).max(ink);
            }
        }
        Self {
            xmin: self.xmin - r,
            ymin: self.ymin - r,
            width,
            height,
            coverage,
        }
    }
}

/// Which font drew a glyph, which character, how large, and the radius it
/// is grown by (0: the glyph itself).
type GlyphKey = (usize, char, i32, u8);

/// How a glyph is painted: its face, the border under it
/// (`\E`, `\wE`, `\cE`), the drop shadow under that (`\sh+`, `\cS`), and
/// whether the edges are smoothed (`\A+` / `\A-`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphPaint {
    /// The face's color; its alpha scales every pass.
    pub color: Color,
    /// The border's width in pixels (at most [`MAX_BORDER_WIDTH`]) and
    /// color; width 0 draws none.
    pub border: Option<(u8, Color)>,
    /// The shadow's color, drawn [`FontEngine::shadow_distance`] pixels
    /// down and right of the face.
    pub shadow: Option<Color>,
    /// Smooth (anti-aliased) edges, else every pixel is covered or not.
    pub smooth: bool,
}

impl GlyphPaint {
    /// A smoothed face in `color` with no border or shadow.
    pub const fn new(color: Color) -> Self {
        Self {
            color,
            border: None,
            shadow: None,
            smooth: true,
        }
    }
}

/// The four fonts of a game and the text drawn with them.
pub struct FontEngine {
    /// The slots, then the fallback font and the symbol fallback font.
    fonts: [Option<Font>; TOTAL_SLOTS],
    base_size: i32,
    /// System variable 21 "Text Shadow?".
    shadow: i32,
    /// `SysDataBase` type 12 "Text Colors", by row: what `\cE` and `\cS`
    /// name.
    palette: Vec<Color>,
    cache: RefCell<HashMap<GlyphKey, Rc<Raster>>>,
}

impl fmt::Debug for FontEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontEngine")
            .field("loaded", &self.loaded_slots())
            .field("base_size", &self.base_size)
            .field("shadow", &self.shadow)
            .finish_non_exhaustive()
    }
}

impl Default for FontEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl FontEngine {
    /// An engine with no fonts, drawing the bitmap font at
    /// [`DEFAULT_BASE_FONT_SIZE`].
    pub fn new() -> Self {
        Self {
            fonts: [None, None, None, None, None, None],
            base_size: to_i32(DEFAULT_BASE_FONT_SIZE),
            shadow: 0,
            palette: Vec::new(),
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// The engine with base font size `size` pixels.
    #[must_use]
    pub fn with_base_size(mut self, size: u32) -> Self {
        self.set_base_size(size);
        self
    }

    /// The size text has before any `\f`: `Game.dat`'s base font size.
    pub fn base_size(&self) -> i32 {
        self.base_size
    }

    /// Sets the base font size, kept within Game.exe's sizes.
    pub fn set_base_size(&mut self, size: u32) {
        self.base_size = to_i32(size).clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
    }

    /// Loads the font in `bytes` (TrueType or OpenType) into `slot`,
    /// replacing the font there.
    pub fn load_font_bytes(&mut self, slot: usize, bytes: &[u8]) -> Result<(), RenderError> {
        self.load_font_face(slot, bytes, 0)
    }

    /// Loads face `index` of the font collection (`.ttc`) in `bytes`.
    pub fn load_font_face(
        &mut self,
        slot: usize,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        if slot >= FONT_SLOTS {
            return Err(RenderError::FontSlot(slot));
        }
        self.load_into(slot, bytes, index)
    }

    /// Loads face `index` of `bytes` as the fallback font: it draws what no
    /// slot's font has, such as kana when the game's fonts are Latin. No
    /// `\font[n]` selects it.
    pub fn load_fallback_bytes(&mut self, bytes: &[u8], index: u32) -> Result<(), RenderError> {
        self.load_into(FALLBACK, bytes, index)
    }

    /// Loads face `index` of `bytes` as the symbol fallback font, searched
    /// after the fallback font: it draws the symbols (`✔`, `■`) the other
    /// fonts lack, as Windows font linking finds them in Segoe UI Symbol.
    pub fn load_symbol_fallback_bytes(
        &mut self,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_into(SYMBOL_FALLBACK, bytes, index)
    }

    fn load_into(&mut self, place: usize, bytes: &[u8], index: u32) -> Result<(), RenderError> {
        let settings = FontSettings {
            collection_index: index,
            ..FontSettings::default()
        };
        let font = Font::from_bytes(bytes, settings).map_err(|e| RenderError::Font(e.into()))?;
        self.fonts[place] = Some(font);
        self.cache.borrow_mut().clear();
        Ok(())
    }

    /// Whether `slot` holds a font.
    pub fn has_font(&self, slot: usize) -> bool {
        slot < FONT_SLOTS && self.fonts[slot].is_some()
    }

    /// Whether a loaded font, the fallback included, has a glyph for `c`.
    pub fn covers(&self, c: char) -> bool {
        self.face(0, c).is_some()
    }

    /// The distinct printable characters of `text` no loaded font has a
    /// glyph for, in the order first met: the ones drawn by the bitmap font
    /// or as `?`.
    pub fn uncovered_chars(&self, text: &str) -> Vec<char> {
        let mut uncovered = Vec::new();
        for c in text.chars() {
            if !c.is_control() && !self.covers(c) && !uncovered.contains(&c) {
                uncovered.push(c);
            }
        }
        uncovered
    }

    /// The slots holding fonts, in order.
    pub fn loaded_slots(&self) -> Vec<usize> {
        (0..FONT_SLOTS)
            .filter(|&slot| self.has_font(slot))
            .collect()
    }

    /// The name the font in `slot` gives itself.
    pub fn font_name(&self, slot: usize) -> Option<&str> {
        if slot >= FONT_SLOTS {
            return None;
        }
        self.fonts[slot].as_ref()?.name()
    }

    /// The name the fallback font gives itself.
    pub fn fallback_name(&self) -> Option<&str> {
        self.fonts[FALLBACK].as_ref()?.name()
    }

    /// Whether text casts a shadow unless a `\sh-` says otherwise: system
    /// variable 21 is above 0.
    pub fn text_shadow(&self) -> bool {
        self.shadow > 0
    }

    /// Sets system variable 21 "Text Shadow?".
    pub fn set_shadow_variable(&mut self, value: i32) {
        self.shadow = value;
    }

    /// Sets the colors `\cE` and `\cS` choose from (type 12 "Text Colors").
    pub fn set_palette(&mut self, colors: Vec<Color>) {
        self.palette = colors;
    }

    /// The color of border or shadow color index `row`: black for -1, the
    /// default, and for a row the palette lacks.
    pub fn edge_color(&self, row: i32) -> Color {
        usize::try_from(row)
            .ok()
            .and_then(|row| self.palette.get(row))
            .copied()
            .unwrap_or(Color::BLACK)
    }

    /// How `glyph`'s face of `color` is painted: with its border and
    /// shadow in their palette colors.
    pub fn paint_for(&self, style: &GlyphStyle, color: Color) -> GlyphPaint {
        GlyphPaint {
            color,
            border: (style.border_width > 0)
                .then(|| (style.border_width, self.edge_color(style.border_color))),
            shadow: style.shadow.then(|| self.edge_color(style.shadow_color)),
            smooth: style.smooth,
        }
    }

    /// How far a shadow is offset down and right, whichever way it was
    /// asked for: system variable 21, at least 1 (`\sh+`).
    pub fn shadow_distance(&self) -> i32 {
        self.shadow.max(1)
    }

    /// The smallest font size text is laid out at: the vector fonts go down
    /// to Game.exe's 4, the bitmap font only as small as one glyph.
    pub fn min_size(&self) -> i32 {
        if self.fonts.iter().any(Option::is_some) {
            *FONT_SIZES.start()
        } else {
            BITMAP_SIZE
        }
    }

    /// `size` as laid out: within Game.exe's sizes and [`Self::min_size`].
    pub fn layout_size(&self, size: i32) -> i32 {
        size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
            .max(self.min_size())
    }

    /// `size` as laid out in a window drawn `scale` times larger than the
    /// logical screen: the logical size within Game.exe's sizes, times
    /// `scale`. The UI is drawn at presentation size, so a 16-pixel font is
    /// 32 pixels there.
    pub fn scaled_layout_size(&self, size: i32, scale: i32) -> i32 {
        self.layout_size(size).saturating_mul(scale.max(1))
    }

    /// The font that draws `c` for `slot`: that slot's if it has the glyph,
    /// else the first loaded font that does, the fallbacks last.
    fn face(&self, slot: usize, c: char) -> Option<(usize, &Font)> {
        std::iter::once(slot)
            .chain(0..TOTAL_SLOTS)
            .filter_map(|s| Some((s, self.fonts.get(s)?.as_ref()?)))
            .find(|(_, font)| font.lookup_glyph_index(c) != 0)
    }

    /// How far drawing `c` at `size` moves the pen, in pixels: the vector
    /// font's advance as `DxLib` measures it, else the bitmap glyph's scaled
    /// width. `DxLib` asks GDI for the glyph at four times the size and
    /// divides the integer cell advance: `(round(4 * advance) + 1) / 4`, so a fraction from .50 up to .625 rounds
    /// down.
    pub fn advance(&self, slot: usize, c: char, size: i32) -> i32 {
        match self.face(slot, c) {
            Some((_, font)) => (round_px(font.metrics(c, px(size) * 4.0).advance_width) + 1) / 4,
            None => bitmap_advance(size),
        }
    }

    /// The height of the cell `c` is drawn in at `size`, which the glyph
    /// sits at the bottom of in its line: the font size for a vector glyph,
    /// the scaled 8 x 8 bitmap glyph's for a bitmap one (smaller than a
    /// size that is no multiple of 8).
    pub fn cell_height(&self, slot: usize, c: char, size: i32) -> i32 {
        match self.face(slot, c) {
            Some(_) => size,
            None => bitmap_advance(size),
        }
    }

    /// The width of `text` at `size`, its characters' advances added.
    pub fn text_width(&self, slot: usize, text: &str, size: i32) -> i32 {
        text.chars().fold(0i32, |sum, c| {
            sum.saturating_add(self.advance(slot, c, size))
        })
    }

    /// Draws `c` from `slot` in the cell of size `size` whose top-left is
    /// `at`, as `color` (its alpha scales the glyph's coverage). With
    /// system variable 21 above 0 the glyph is first drawn in black that
    /// many pixels down and right.
    pub fn draw_glyph(
        &self,
        dest: &mut FrameBuffer,
        at: (i32, i32),
        slot: usize,
        c: char,
        size: i32,
        color: Color,
    ) {
        let paint = GlyphPaint {
            shadow: self.text_shadow().then_some(Color::BLACK),
            ..GlyphPaint::new(color)
        };
        self.draw_glyph_painted(dest, at, slot, c, size, &paint);
    }

    /// [`Self::draw_glyph`] as `paint` says: the shadow first, then the
    /// border, then the face (the shadow of the face
    /// alone, whether it also follows the border is not confirmed).
    pub fn draw_glyph_painted(
        &self,
        dest: &mut FrameBuffer,
        at: (i32, i32),
        slot: usize,
        c: char,
        size: i32,
        paint: &GlyphPaint,
    ) {
        let alpha = |color: Color| Color {
            a: u8::try_from((u32::from(color.a) * u32::from(paint.color.a) + 127) / 255)
                .unwrap_or(u8::MAX),
            ..color
        };
        if let Some(color) = paint.shadow {
            let distance = self.shadow_distance();
            let at = (at.0.saturating_add(distance), at.1.saturating_add(distance));
            self.draw_pass(dest, at, (slot, c, size), (0, paint.smooth), alpha(color));
        }
        if let Some((width, color)) = paint.border
            && width > 0
        {
            let width = width.min(MAX_BORDER_WIDTH);
            self.draw_pass(
                dest,
                at,
                (slot, c, size),
                (width, paint.smooth),
                alpha(color),
            );
        }
        self.draw_pass(dest, at, (slot, c, size), (0, paint.smooth), paint.color);
    }

    /// One pass of a glyph: `(slot, c, size)` at `(x, y)` grown by `grow`
    /// pixels, as `color`.
    fn draw_pass(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        (slot, c, size): (usize, char, i32),
        (grow, smooth): (u8, bool),
        color: Color,
    ) {
        let Some((used, font)) = self.face(slot, c) else {
            if grow == 0 {
                draw_char_scaled(dest, x, y, c, glyph_scale(size), color);
            } else {
                self.draw_bitmap_border(dest, (x, y), c, size, grow, color);
            }
            return;
        };
        let raster = self.raster(used, font, c, size, grow);
        let left = x.saturating_add(raster.xmin);
        // The baseline is the requested font's, so a fallback's glyphs sit on
        // the line of the text around them.
        let baseline_font = self
            .fonts
            .get(slot)
            .and_then(Option::as_ref)
            .or_else(|| self.fonts[0].as_ref())
            .unwrap_or(font);
        let top = y
            .saturating_add(ascent(baseline_font, size))
            .saturating_sub(raster.ymin)
            .saturating_sub(to_i32_usize(raster.height));
        for (index, &coverage) in raster.coverage.iter().enumerate() {
            let coverage = match (coverage, smooth, grow > 0) {
                (0, _, _) => continue,
                (_, true, _) => coverage,
                (_, false, true) => u8::MAX,
                (c, false, false) if c >= 64 => u8::MAX,
                (_, false, false) => continue,
            };
            let (col, row) = (index % raster.width, index / raster.width);
            let alpha = (u32::from(coverage) * u32::from(color.a) + 127) / 255;
            dest.blend_pixel(
                left.saturating_add(to_i32_usize(col)),
                top.saturating_add(to_i32_usize(row)),
                Color {
                    a: u8::try_from(alpha).unwrap_or(u8::MAX),
                    ..color
                },
            );
        }
    }

    /// The border of a bitmap glyph: the glyph drawn at every offset within
    /// `grow` pixels.
    fn draw_bitmap_border(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        c: char,
        size: i32,
        grow: u8,
        color: Color,
    ) {
        let r = i32::from(grow);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    draw_char_scaled(
                        dest,
                        x.saturating_add(dx),
                        y.saturating_add(dy),
                        c,
                        glyph_scale(size),
                        color,
                    );
                }
            }
        }
    }

    /// `c` rasterized at `size` by font `used` and grown by `grow` pixels,
    /// kept for the next frame.
    fn raster(&self, used: usize, font: &Font, c: char, size: i32, grow: u8) -> Rc<Raster> {
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        Rc::clone(cache.entry((used, c, size, grow)).or_insert_with(|| {
            let (metrics, coverage) = font.rasterize(c, px(size));
            let plain = Raster::new(metrics, coverage);
            Rc::new(if grow == 0 {
                plain
            } else {
                plain.dilated(grow)
            })
        }))
    }

    /// Draws `text` on one line in the primary font at `size`, its top-left
    /// at `at`, each character moving the pen by its advance.
    pub fn draw_text(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        text: &str,
        size: i32,
        color: Color,
    ) {
        let mut pen = x;
        for c in text.chars() {
            self.draw_glyph(dest, (pen, y), 0, c, size, color);
            pen = pen.saturating_add(self.advance(0, c, size));
        }
    }
}

/// The baseline's distance below the top of a cell of `size`: the font's
/// ascent, scaled so ascent and descent together span the cell.
fn ascent(font: &Font, size: i32) -> i32 {
    let size_px = px(size);
    match font.horizontal_line_metrics(size_px) {
        Some(line) if line.ascent > line.descent => {
            round_px(line.ascent * size_px / (line.ascent - line.descent))
        }
        _ => round_px(size_px * 0.8),
    }
}

/// The width of a bitmap glyph drawn at `size`.
fn bitmap_advance(size: i32) -> i32 {
    to_i32(crate::font::GLYPH_SIZE.saturating_mul(glyph_scale(size)))
}

#[allow(clippy::cast_precision_loss)]
fn px(size: i32) -> f32 {
    size as f32
}

#[allow(clippy::cast_possible_truncation)]
fn round_px(value: f32) -> i32 {
    value.round() as i32
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn to_i32_usize(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_font::{TestGlyph, synthetic_font_with};
    use crate::test_support::synthetic_font;
    use pretty_assertions::assert_eq;

    /// An engine whose primary font is the synthetic one.
    fn engine() -> FontEngine {
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font("Test Sans"))
            .unwrap();
        fonts
    }

    #[test]
    fn base_size_defaults_to_the_game_dat_default() {
        assert_eq!(FontEngine::new().base_size(), 16);
        assert_eq!(FontEngine::new().with_base_size(24).base_size(), 24);
        // Game.exe's font sizes.
        assert_eq!(FontEngine::new().with_base_size(1).base_size(), 4);
        assert_eq!(FontEngine::new().with_base_size(500).base_size(), 128);
    }

    #[test]
    fn rejects_bad_slots_and_bytes() {
        let mut fonts = FontEngine::new();
        assert!(
            fonts
                .load_font_bytes(FONT_SLOTS, &synthetic_font("A"))
                .is_err()
        );
        assert!(fonts.load_font_bytes(0, b"not a font").is_err());
        assert!(!fonts.has_font(0));
        fonts.load_font_bytes(3, &synthetic_font("A")).unwrap();
        assert!(fonts.has_font(3));
        assert_eq!(fonts.loaded_slots(), [3]);
    }

    #[test]
    fn bitmap_advance_is_the_scaled_glyph_width() {
        let fonts = FontEngine::new();
        assert_eq!(fonts.advance(0, 'i', 8), 8);
        assert_eq!(fonts.advance(0, 'm', 16), 16);
        assert_eq!(fonts.advance(0, 'あ', 24), 24);
    }

    #[test]
    fn vector_advance_is_proportional() {
        let fonts = engine();
        // 300, 800 and 900 units of 1000 at 16 px: 4.8, 12.8 and 14.4.
        assert_eq!(fonts.advance(0, 'i', 16), 5);
        assert_eq!(fonts.advance(0, 'm', 16), 13);
        assert_eq!(fonts.advance(0, 'W', 16), 14);
        assert!(fonts.advance(0, 'i', 16) < fonts.advance(0, 'm', 16));
        // 25.6 at 32 px: the 4x cell is 102, and (102 + 1) / 4 is 25.
        assert_eq!(fonts.advance(0, 'm', 32), 25);
        assert_eq!(fonts.text_width(0, "mim", 16), 13 + 5 + 13);
    }

    #[test]
    fn glyphs_missing_from_every_font_use_the_bitmap_advance() {
        let fonts = engine();
        // `z` is in no loaded font: the bitmap font's, scaled by 16 / 8.
        assert_eq!(fonts.advance(0, 'z', 16), 16);
        assert_eq!(fonts.advance(0, 'あ', 16), 16);
    }

    #[test]
    fn uncovered_chars_lists_each_missing_glyph_once_in_order() {
        let fonts = engine();
        assert!(fonts.uncovered_chars("mim Wi\n").is_empty());
        assert!(fonts.uncovered_chars("").is_empty());
        // Control characters need no glyph.
        assert_eq!(fonts.uncovered_chars("m\tz✔z q✔\ni"), ['z', '✔', 'q']);
    }

    #[test]
    fn a_slot_without_a_font_uses_another_that_has_the_glyph() {
        let fonts = engine();
        assert_eq!(fonts.advance(1, 'm', 16), fonts.advance(0, 'm', 16));
        assert_eq!(fonts.advance(9, 'm', 16), fonts.advance(0, 'm', 16));
    }

    #[test]
    fn a_fallback_font_draws_what_no_slot_has() {
        let mut fonts = FontEngine::new();
        assert!(!fonts.covers('m'));
        fonts
            .load_fallback_bytes(&synthetic_font("Backup"), 0)
            .unwrap();
        assert!(fonts.covers('m'));
        assert!(!fonts.covers('z'));
        assert_eq!(fonts.advance(0, 'm', 16), 13);
        assert_eq!(fonts.advance(2, 'm', 16), 13);
        assert_eq!(fonts.fallback_name(), Some("Backup"));
        // It is no slot: `\font[n]` cannot select it.
        assert!(fonts.loaded_slots().is_empty());
        assert!(!fonts.has_font(FONT_SLOTS));
        assert!(fonts.load_fallback_bytes(b"junk", 0).is_err());
    }

    #[test]
    fn a_symbol_fallback_draws_what_no_slot_or_fallback_has() {
        let glyph = |c, advance| TestGlyph {
            c,
            advance,
            bottom: 0,
        };
        let mut fonts = FontEngine::new();
        assert!(!fonts.covers('✔'));
        fonts
            .load_symbol_fallback_bytes(
                &synthetic_font_with("Symbols", &[glyph('✔', 1000), glyph('m', 500)], 800),
                0,
            )
            .unwrap();
        assert!(fonts.covers('✔'));
        assert!(!fonts.covers('z'));
        assert_eq!(fonts.advance(0, '✔', 16), 16);
        assert_eq!(fonts.advance(3, '✔', 16), 16);
        // It is no slot and not the Japanese fallback.
        assert!(fonts.loaded_slots().is_empty());
        assert_eq!(fonts.fallback_name(), None);
        assert!(!fonts.has_font(SYMBOL_FALLBACK));
        assert!(fonts.load_symbol_fallback_bytes(b"junk", 0).is_err());
        // The Japanese fallback is searched first, then the symbol font.
        fonts
            .load_fallback_bytes(&synthetic_font("Backup"), 0)
            .unwrap();
        assert_eq!(fonts.advance(0, 'm', 16), 13);
        assert_eq!(fonts.advance(0, '✔', 16), 16);
        // A slot's own font wins over both.
        fonts.load_font_bytes(0, &synthetic_font("Own")).unwrap();
        assert_eq!(fonts.advance(0, 'm', 16), 13);
    }

    #[test]
    fn the_advance_is_dxlibs_four_times_supersampled_integer() {
        // 274 units of 1000 at 24 px is 6.576: the 4x cell is 26.3, so
        // 26, and (26 + 1) / 4 = 6, where plain rounding gives 7.
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(
                0,
                &synthetic_font_with(
                    "Frac",
                    &[
                        TestGlyph {
                            c: 'e',
                            advance: 274,
                            bottom: 0,
                        },
                        TestGlyph {
                            c: 'n',
                            advance: 560,
                            bottom: 0,
                        },
                    ],
                    800,
                ),
            )
            .unwrap();
        assert_eq!(fonts.advance(0, 'e', 24), 6);
        // 13.44 -> 4x 53.76 -> 54; 55 / 4 = 13.
        assert_eq!(fonts.advance(0, 'n', 24), 13);
        // 0.625 and above still rounds up: 560 units at 25 px is 14.0.
        assert_eq!(fonts.advance(0, 'n', 25), 14);
    }

    #[test]
    fn slots_report_the_family_they_hold() {
        let mut fonts = engine();
        fonts.load_font_bytes(2, &synthetic_font("Other")).unwrap();
        assert_eq!(fonts.font_name(2), Some("Other"));
        assert_eq!(fonts.font_name(0), Some("Test Sans"));
        assert_eq!(fonts.font_name(1), None);
        assert_eq!(fonts.loaded_slots(), [0, 2]);
    }

    /// The columns and rows of `fb` lit at all, as `(x, y)` ranges.
    fn ink(fb: &FrameBuffer) -> Option<(u32, u32, u32, u32)> {
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in 0..fb.height {
            for x in 0..fb.width {
                if fb.get_pixel(x, y).is_some_and(|c| c.a > 0) {
                    let (x0, y0, x1, y1) = bounds.unwrap_or((x, y, x, y));
                    bounds = Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)));
                }
            }
        }
        bounds
    }

    fn canvas() -> FrameBuffer {
        let mut fb = FrameBuffer::new(48, 48);
        fb.clear(Color::TRANSPARENT);
        fb
    }

    #[test]
    fn vector_glyphs_sit_on_the_baseline_of_their_cell() {
        let fonts = engine();
        // Ascent 800 of 1000 at 16 px: the baseline is 12.8 -> 13 px down;
        // the ink of `i` rises 700 units (11.2 px) above it, from x = 1.6.
        let mut fb = canvas();
        fonts.draw_glyph(&mut fb, (10, 10), 0, 'i', 16, Color::WHITE);
        let (x0, y0, x1, y1) = ink(&fb).unwrap();
        // 11.2 px of ink: 12 rows, the top one partly covered.
        assert_eq!(
            (y0, y1),
            (10 + 13 - 12, 10 + 13 - 1),
            "bottom edge on the baseline"
        );
        assert!(x0 >= 10 && x1 < 10 + 5, "inside its advance: {x0}..{x1}");
    }

    #[test]
    fn a_fallback_glyph_shares_the_primary_fonts_baseline() {
        // `tmAscent` is the requested font's: `m` from a fallback with a taller ascent sits on the same
        // baseline as `i` from the primary font, not 1 px lower.
        use crate::test_font::{TEST_GLYPHS, synthetic_font_with};
        let mut fonts = FontEngine::new();
        let only_i = TEST_GLYPHS.iter().copied().filter(|g| g.c == 'i');
        fonts
            .load_font_bytes(
                0,
                &synthetic_font_with("Primary", &only_i.collect::<Vec<_>>(), 800),
            )
            .unwrap();
        fonts
            .load_fallback_bytes(&synthetic_font_with("Backup", &TEST_GLYPHS, 900), 0)
            .unwrap();
        let bottom = |c| {
            let mut fb = canvas();
            fonts.draw_glyph(&mut fb, (10, 10), 0, c, 16, Color::WHITE);
            ink(&fb).unwrap().3
        };
        assert_eq!(bottom('i'), 10 + 13 - 1, "ascent 800: baseline 13");
        assert_eq!(bottom('m'), bottom('i'), "the fallback's ascent is 900");
        // With no font in the slot, slot 0's baseline applies.
        let mut fb = canvas();
        fonts.draw_glyph(&mut fb, (10, 10), 2, 'm', 16, Color::WHITE);
        assert_eq!(ink(&fb).unwrap().3, bottom('i'));
    }

    #[test]
    fn descenders_drop_below_the_baseline() {
        let fonts = engine();
        let mut a = canvas();
        let mut g = canvas();
        fonts.draw_glyph(&mut a, (10, 10), 0, 'a', 16, Color::WHITE);
        fonts.draw_glyph(&mut g, (10, 10), 0, 'g', 16, Color::WHITE);
        let (a, g) = (ink(&a).unwrap(), ink(&g).unwrap());
        assert_eq!(a.1, g.1, "same top");
        assert!(g.3 > a.3 + 2, "`g` reaches {} below `a`'s {}", g.3, a.3);
    }

    #[test]
    fn coverage_is_alpha_blended_over_the_destination() {
        let fonts = engine();
        let mut fb = FrameBuffer::new(48, 48);
        fb.clear(Color::rgb(0, 0, 100));
        fonts.draw_glyph(&mut fb, (10, 10), 0, 'm', 32, Color::rgb(200, 0, 0));
        // `m` at 32 px: a box, fully covered in its middle.
        assert_eq!(fb.get_pixel(20, 25), Some(Color::rgb(200, 0, 0)));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(0, 0, 100)));
        // Partial coverage mixes: the left edge (x = 3.2) is 80 % covered.
        let edge = fb.get_pixel(13, 25).unwrap();
        assert!(
            edge.r > 100 && edge.r < 200 && edge.b > 0 && edge.b < 100,
            "{edge:?}"
        );
        // The color's own alpha scales the coverage.
        let mut faint = FrameBuffer::new(48, 48);
        faint.clear(Color::BLACK);
        fonts.draw_glyph(
            &mut faint,
            (10, 10),
            0,
            'm',
            32,
            Color::rgba(255, 255, 255, 128),
        );
        assert_eq!(faint.get_pixel(20, 25), Some(Color::rgb(128, 128, 128)));
    }

    #[test]
    fn bitmap_glyphs_draw_when_no_font_covers_the_character() {
        let fonts = FontEngine::new();
        let mut fb = canvas();
        fonts.draw_glyph(&mut fb, (0, 0), 0, '|', 16, Color::WHITE);
        // `|` lights columns 3 and 4 of the 8 x 8 glyph: x 6..10 at 16 px,
        // rows 0..3 and 4..7: y 0..6 and 8..14.
        assert_eq!(fb.get_pixel(6, 0), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(9, 13), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(5, 0), Some(Color::TRANSPARENT));
        assert_eq!(fb.get_pixel(9, 15), Some(Color::TRANSPARENT));
    }

    #[test]
    fn the_shadow_is_drawn_one_pixel_down_and_right_first() {
        let mut fonts = engine();
        fonts.set_shadow_variable(1);
        let mut fb = canvas();
        fonts.draw_glyph(&mut fb, (10, 10), 0, 'm', 32, Color::WHITE);
        let mut plain = canvas();
        engine().draw_glyph(&mut plain, (10, 10), 0, 'm', 32, Color::WHITE);
        let (x0, y0, x1, y1) = ink(&plain).unwrap();
        assert_eq!(ink(&fb).unwrap(), (x0, y0, x1 + 1, y1 + 1));
        // Under the glyph's own ink the white wins; the shadow shows past it.
        assert_eq!(
            fb.get_pixel(x0 + 4, y0 + 4),
            plain.get_pixel(x0 + 4, y0 + 4)
        );
        let corner = fb.get_pixel(x1 + 1, y1 + 1).unwrap();
        assert_eq!((corner.r, corner.a > 0), (0, true), "a black shadow");
    }

    #[test]
    fn the_shadow_is_offset_by_the_system_variable_at_least_one() {
        let mut plain = canvas();
        engine().draw_glyph(&mut plain, (10, 10), 0, 'm', 32, Color::WHITE);
        let (x0, y0, x1, y1) = ink(&plain).unwrap();
        for (variable, distance) in [(1, 1), (3, 3), (-4, 0), (0, 0)] {
            let mut fonts = engine();
            fonts.set_shadow_variable(variable);
            let mut fb = canvas();
            fonts.draw_glyph(&mut fb, (10, 10), 0, 'm', 32, Color::WHITE);
            assert_eq!(
                ink(&fb).unwrap(),
                (x0, y0, x1 + distance, y1 + distance),
                "variable {variable}"
            );
        }
        // `\sh+` with the variable at 0 still casts one pixel.
        let mut fonts = engine();
        fonts.set_shadow_variable(0);
        assert_eq!((fonts.text_shadow(), fonts.shadow_distance()), (false, 1));
        let paint = GlyphPaint {
            shadow: Some(Color::RED),
            ..GlyphPaint::new(Color::WHITE)
        };
        let mut fb = canvas();
        fonts.draw_glyph_painted(&mut fb, (10, 10), 0, 'm', 32, &paint);
        assert_eq!(ink(&fb).unwrap(), (x0, y0, x1 + 1, y1 + 1));
        let corner = fb.get_pixel(x1 + 1, y1 + 1).unwrap();
        assert_eq!((corner.r, corner.g, corner.b), (255, 0, 0), "its color");
        assert!(corner.a > 0);
    }

    #[test]
    fn a_border_surrounds_the_glyph_by_its_width_in_its_color() {
        let fonts = engine();
        let wide = || {
            let mut fb = FrameBuffer::new(80, 80);
            fb.clear(Color::TRANSPARENT);
            fb
        };
        let mut plain = wide();
        fonts.draw_glyph(&mut plain, (20, 20), 0, 'm', 32, Color::WHITE);
        let (x0, y0, x1, y1) = ink(&plain).unwrap();
        for width in [1u8, 2, 5] {
            let paint = GlyphPaint {
                border: Some((width, Color::BLUE)),
                ..GlyphPaint::new(Color::WHITE)
            };
            let mut fb = wide();
            fonts.draw_glyph_painted(&mut fb, (20, 20), 0, 'm', 32, &paint);
            let w = u32::from(width);
            assert_eq!(
                ink(&fb).unwrap(),
                (x0 - w, y0 - w, x1 + w, y1 + w),
                "width {width}"
            );
            // Straight out of the box's edge, the border's color; the
            // face keeps its own over the middle.
            let edge = fb.get_pixel(x0 - w, y0 + 8).unwrap();
            assert_eq!((edge.r, edge.g, edge.b), (0, 0, 255));
            assert!(edge.a > 0);
            assert_eq!(
                fb.get_pixel(x0 + 6, y0 + 8),
                plain.get_pixel(x0 + 6, y0 + 8)
            );
        }
        // No wider than 9, whatever is asked.
        let paint = GlyphPaint {
            border: Some((200, Color::BLUE)),
            ..GlyphPaint::new(Color::WHITE)
        };
        let mut fb = FrameBuffer::new(64, 64);
        fb.clear(Color::TRANSPARENT);
        fonts.draw_glyph_painted(&mut fb, (20, 20), 0, 'm', 32, &paint);
        let mut single = FrameBuffer::new(64, 64);
        single.clear(Color::TRANSPARENT);
        fonts.draw_glyph(&mut single, (20, 20), 0, 'm', 32, Color::WHITE);
        let (sx0, ..) = ink(&single).unwrap();
        assert_eq!(ink(&fb).unwrap().0, sx0 - 9);
    }

    #[test]
    fn a_border_is_not_drawn_with_width_zero_and_sits_over_the_shadow() {
        let fonts = engine();
        let paint = GlyphPaint {
            border: Some((0, Color::BLUE)),
            ..GlyphPaint::new(Color::WHITE)
        };
        let (mut a, mut b) = (canvas(), canvas());
        fonts.draw_glyph_painted(&mut a, (10, 10), 0, 'm', 32, &paint);
        fonts.draw_glyph(&mut b, (10, 10), 0, 'm', 32, Color::WHITE);
        assert_eq!(a, b);
        // The shadow goes first: the border covers it where they meet.
        let both = GlyphPaint {
            border: Some((2, Color::BLUE)),
            shadow: Some(Color::RED),
            ..GlyphPaint::new(Color::WHITE)
        };
        let mut fb = canvas();
        engine().draw_glyph_painted(&mut fb, (10, 10), 0, 'm', 32, &both);
        let (x0, y0, x1, _) = ink(&b).unwrap();
        // Two pixels of border reach one past the face's right edge fully,
        // where the red shadow would otherwise show.
        assert_eq!(fb.get_pixel(x1 + 1, y0 + 8), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(x0 - 1, y0 + 8), Some(Color::BLUE));
    }

    #[test]
    fn without_smoothing_coverage_is_all_or_nothing() {
        let fonts = engine();
        let smooth = GlyphPaint::new(Color::WHITE);
        let sharp = GlyphPaint {
            smooth: false,
            ..smooth
        };
        let (mut a, mut b) = (canvas(), canvas());
        // `m` at 31 px: its edges fall between pixels.
        fonts.draw_glyph_painted(&mut a, (10, 10), 0, 'm', 31, &smooth);
        fonts.draw_glyph_painted(&mut b, (10, 10), 0, 'm', 31, &sharp);
        let partial = |fb: &FrameBuffer| fb.pixels.iter().filter(|c| c.a > 0 && c.a < 255).count();
        assert!(partial(&a) > 0, "smoothing blends the edges");
        assert_eq!(partial(&b), 0, "thresholded");
        assert!(b.pixels.iter().any(|c| c.a == 255));
    }

    #[test]
    fn draw_text_advances_by_each_glyphs_width() {
        let fonts = engine();
        let mut fb = canvas();
        fonts.draw_text(&mut fb, (0, 0), "ii", 16, Color::WHITE);
        let (x0, _, x1, _) = ink(&fb).unwrap();
        // Two glyphs of 3 px ink, 5 px apart.
        assert!(x0 <= 3 && x1 > 5, "{x0}..{x1}");
        let mut far = canvas();
        fonts.draw_text(
            &mut far,
            (i32::MAX - 4, i32::MAX - 4),
            "far",
            16,
            Color::RED,
        );
        assert_eq!(ink(&far), None);
    }
}
