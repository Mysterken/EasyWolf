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

/// A glyph rasterized: its metrics and 8-bit coverage, `width` x `height`,
/// top row first.
struct Raster {
    metrics: Metrics,
    coverage: Vec<u8>,
}

/// Which font drew a glyph, which character, and how large.
type GlyphKey = (usize, char, i32);

/// The four fonts of a game and the text drawn with them.
pub struct FontEngine {
    /// The slots, then the fallback font.
    fonts: [Option<Font>; FONT_SLOTS + 1],
    base_size: i32,
    /// System variable 21 "Text Shadow?".
    shadow: bool,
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
            fonts: [None, None, None, None, None],
            base_size: to_i32(DEFAULT_BASE_FONT_SIZE),
            shadow: false,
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

    /// Whether text is drawn with a drop shadow.
    pub fn text_shadow(&self) -> bool {
        self.shadow
    }

    /// Turns the text drop shadow on or off (system variable 21).
    pub fn set_text_shadow(&mut self, on: bool) {
        self.shadow = on;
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

    /// The font that draws `c` for `slot`: that slot's if it has the glyph,
    /// else the first loaded font that does.
    fn face(&self, slot: usize, c: char) -> Option<(usize, &Font)> {
        std::iter::once(slot)
            .chain(0..=FALLBACK)
            .filter_map(|s| Some((s, self.fonts.get(s)?.as_ref()?)))
            .find(|(_, font)| font.lookup_glyph_index(c) != 0)
    }

    /// How far drawing `c` at `size` moves the pen, in pixels: the vector
    /// font's advance rounded (`GetDrawStringWidthToHandle`),
    /// else the bitmap glyph's scaled width.
    pub fn advance(&self, slot: usize, c: char, size: i32) -> i32 {
        match self.face(slot, c) {
            Some((_, font)) => round_px(font.metrics(c, px(size)).advance_width),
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
    /// `at`, as `color` (its alpha scales the glyph's coverage). With the
    /// text shadow on, the glyph is first drawn in black one pixel down and
    /// right.
    pub fn draw_glyph(
        &self,
        dest: &mut FrameBuffer,
        at: (i32, i32),
        slot: usize,
        c: char,
        size: i32,
        color: Color,
    ) {
        if self.shadow {
            let shadow = Color {
                r: 0,
                g: 0,
                b: 0,
                a: color.a,
            };
            self.draw_pass(
                dest,
                (at.0.saturating_add(1), at.1.saturating_add(1)),
                slot,
                c,
                size,
                shadow,
            );
        }
        self.draw_pass(dest, at, slot, c, size, color);
    }

    fn draw_pass(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        slot: usize,
        c: char,
        size: i32,
        color: Color,
    ) {
        let Some((used, font)) = self.face(slot, c) else {
            draw_char_scaled(dest, x, y, c, glyph_scale(size), color);
            return;
        };
        let raster = self.raster(used, font, c, size);
        let metrics = raster.metrics;
        let width = metrics.width.max(1);
        let left = x.saturating_add(metrics.xmin);
        let top = y
            .saturating_add(ascent(font, size))
            .saturating_sub(metrics.ymin)
            .saturating_sub(to_i32_usize(metrics.height));
        for (index, &coverage) in raster.coverage.iter().enumerate() {
            if coverage == 0 {
                continue;
            }
            let (col, row) = (index % width, index / width);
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

    /// `c` rasterized at `size` by font `used`, kept for the next frame.
    fn raster(&self, used: usize, font: &Font, c: char, size: i32) -> Rc<Raster> {
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        Rc::clone(cache.entry((used, c, size)).or_insert_with(|| {
            let (metrics, coverage) = font.rasterize(c, px(size));
            Rc::new(Raster { metrics, coverage })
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
        assert_eq!(fonts.advance(0, 'm', 32), 26);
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
        fonts.set_text_shadow(true);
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
