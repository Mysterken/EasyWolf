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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use fontdue::{Font, Metrics};
use wolf_core::system_info::{DEFAULT_LINE_SPACING_UNITS, FontMode, LineSpacing};

use crate::bitmap_strike::BitmapStrikes;
use crate::color::Color;
use crate::error::RenderError;
use crate::font::{draw_char_scaled, glyph_scale};
use crate::framebuffer::FrameBuffer;
use crate::lazy_face::LazyFace;
use crate::text_layout::GlyphStyle;
use crate::typography_constants::STEM_DILATION_LOOKUP;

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

/// How much larger Windows draws a font linked to the primary one than the
/// size asked for. GDI font linking scales a linked face (Meiryo UI under
/// Segoe UI) so its cell height matches the primary font's; measured with
/// `GetCharWidth32`, the kana advances of the 16 px line grow by about 4.3%
/// (a 62 px run measures 66 px). Applied to the fallback font that draws the
/// kana, not to the symbol fallback, which no measurement covers.
const GDI_LINK_SCALE: f32 = 1.043;

/// System variable 125's value in a new game (`Thick` 5, `lfWeight` 500).
const DEFAULT_FONT_THICKNESS: i32 = 5;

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

    /// The glyph with its stems thickened by `delta` pixels per side (clamped to
    /// 0..=1), the sub-pixel growth of GDI's synthetic weight: each pixel gains
    /// `delta` of the coverage it lacks in proportion to its strongest 4-neighbour,
    /// so a stem's half-maximum width grows by `2 * delta` and solid interiors and
    /// empty space stay as they are. The bitmap grows by a pixel on every side for
    /// the ink that spills over its edge.
    fn thickened(&self, delta: f32) -> Self {
        let weight = dilation_weight(delta);
        let (width, height) = (self.width + 2, self.height + 2);
        let at = |col: usize, row: usize| -> u32 {
            // Pixels of the source bitmap sit one cell in; outside it is empty.
            match (col.checked_sub(1), row.checked_sub(1)) {
                (Some(c), Some(r)) if c < self.width && r < self.height => {
                    u32::from(self.coverage[r * self.width + c])
                }
                _ => 0,
            }
        };
        let mut coverage = vec![0u8; width * height];
        for row in 0..height {
            for col in 0..width {
                let own = at(col, row);
                let near = [
                    at(col + 1, row),
                    at(col, row + 1),
                    if col > 0 { at(col - 1, row) } else { 0 },
                    if row > 0 { at(col, row - 1) } else { 0 },
                ]
                .into_iter()
                .max()
                .unwrap_or(0);
                // `weight` is in 1/256ths, coverage and `near` in 1/255ths.
                let gain = (weight * (255 - own) * near + 128 * 255) / (256 * 255);
                coverage[row * width + col] =
                    u8::try_from((own + gain).min(255)).unwrap_or(u8::MAX);
            }
        }
        Self {
            xmin: self.xmin - 1,
            ymin: self.ymin - 1,
            width,
            height,
            coverage,
        }
    }
}

/// `delta` pixels (clamped to 0..=1) in 256ths.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn dilation_weight(delta: f32) -> u32 {
    // In 0.0..=256.0 after the clamp, so the cast cannot truncate or wrap.
    (delta.clamp(0.0, 1.0) * 256.0).round() as u32
}

/// `thickness` (clamped to 1..=10) looked up in `table`.
fn dilation_in(table: &[f32; 10], thickness: i32) -> f32 {
    let index = usize::try_from(thickness.clamp(1, 10) - 1).unwrap_or(0);
    table[index]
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

/// A glyph [`FontEngine::defer_glyphs`] kept: where its cell is on the
/// logical layer, and what to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeferredGlyph {
    at: (i32, i32),
    slot: usize,
    c: char,
    size: i32,
    paint: GlyphPaint,
}

/// How a glyph pass lands on its surface: every logical pixel `block`
/// pixels square, the whole pass `shift` pixels down and right of that.
#[derive(Debug, Clone, Copy)]
struct Place {
    block: i32,
    shift: i32,
}

impl Place {
    const PLAIN: Self = Self { block: 1, shift: 0 };
}

/// Which bytes and which face of them a font was parsed from: the file's length, a hash of
/// all of its bytes and the collection index. Two loads with the same source are the same font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontSource {
    len: usize,
    hash: u64,
    index: u32,
}

impl FontSource {
    fn of(bytes: &[u8], index: u32) -> Self {
        // FxHash over 8-byte words: not cryptographic, but a file of 30 MiB hashes in a few
        // milliseconds, which parsing it again would not.
        const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let mut hash = 0u64;
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            hash = (hash.rotate_left(5) ^ u64::from_le_bytes(*word)).wrapping_mul(SEED);
        }
        for &byte in rest {
            hash = (hash.rotate_left(5) ^ u64::from(byte)).wrapping_mul(SEED);
        }
        Self {
            len: bytes.len(),
            hash,
            index,
        }
    }
}

/// The four fonts of a game and the text drawn with them.
pub struct FontEngine {
    /// The slots, then the fallback font and the symbol fallback font.
    fonts: [Option<Rc<LazyFace>>; TOTAL_SLOTS],
    /// What each loaded slot's font was parsed from, so that a face that serves several slots is
    /// parsed once and a slot assigned the same face again keeps what it has.
    sources: [Option<FontSource>; TOTAL_SLOTS],
    base_size: i32,
    /// System variable 21 "Text Shadow?".
    shadow: i32,
    /// System variable 125 "Font Thickness" (1-10): the stems' dilation.
    thickness: i32,
    /// The stem dilation in pixels per side by font thickness: the calibrated
    /// [`STEM_DILATION_LOOKUP`].
    stem_dilation: [f32; 10],
    /// `SysDataBase` type 12 "Text Colors", by row: what `\cE` and `\cS`
    /// name.
    palette: Vec<Color>,
    cache: RefCell<HashMap<GlyphKey, Rc<Raster>>>,
    /// The embedded bitmap strikes of each font, where it has any.
    strikes: [Option<Rc<BitmapStrikes>>; TOTAL_SLOTS],
    /// How text on the logical layer (picture text) is rasterised.
    picture_text: Cell<PictureText>,
    /// Whether text is being laid out and drawn on the logical layer.
    on_logical_layer: Cell<bool>,
    /// The glyphs drawn while [`Self::defer_glyphs`] runs, kept for
    /// [`Self::draw_enlarged`] instead of being painted.
    deferred: RefCell<Option<Vec<DeferredGlyph>>>,
    /// `Game.dat` settings byte 14: the default smoothing of text and, in
    /// retro mode, the logical layer of picture text.
    font_mode: FontMode,
    /// Where the gap between text lines comes from (`Game.dat` settings
    /// byte 0 and the target).
    line_spacing: LineSpacing,
    /// System variable 158 "Line Spacing", what message text adds at a line
    /// break under [`LineSpacing::GameDat`]; kept by
    /// [`Self::set_message_spacing`].
    message_spacing: i32,
    strike_cache: RefCell<HashMap<GlyphKey, Option<Rc<StrikeRaster>>>>,
}

/// How picture text, drawn on the logical layer one bit per pixel, picks its
/// glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureText {
    /// The font's outlines at the font size, a pixel inked when its coverage
    /// reaches `threshold`.
    Vector { threshold: u8 },
    /// The font's embedded bitmap strike of the font size's pixels (the
    /// next size's for a glyph the strike lacks), moving the pen by the
    /// advance of the glyph in the strike of `advance_from` pixels at least,
    /// plus `extra`; outlines (at `threshold`) for a glyph without strikes.
    Strike {
        extra: i32,
        advance_from: u8,
        threshold: u8,
    },
}

impl PictureText {
    /// The coverage a vector glyph pixel needs to be inked.
    fn threshold(self) -> u8 {
        match self {
            Self::Vector { threshold } | Self::Strike { threshold, .. } => threshold,
        }
    }
}

impl Default for PictureText {
    /// The font's bitmap strike where it has one, advancing as the strike of
    /// 10 pixels does (the native pitch of MS Gothic's 9-pixel text is 10,
    /// `golden_findings_round3b.md` §14), else the outlines.
    fn default() -> Self {
        Self::Strike {
            extra: 0,
            advance_from: DEFAULT_ADVANCE_FROM,
            threshold: DEFAULT_THRESHOLD,
        }
    }
}

/// The smallest strike whose advances picture text uses.
pub const DEFAULT_ADVANCE_FROM: u8 = 10;

/// The coverage from which a pixel is inked without smoothing.
pub const DEFAULT_THRESHOLD: u8 = 64;

/// A strike glyph ready to draw: its raster, and the line it sits on.
struct StrikeRaster {
    raster: Raster,
    /// The baseline's distance below the cell's top: the strike's ascender
    /// and descender add up to the cell, and the native text sits one pixel
    /// above its bottom (empirical, `golden_findings_round3b.md` §14).
    ascent: i32,
    advance: i32,
}

/// What a [`FontEngine`] keeps beyond the parsed fonts (the memory report; the fonts' own size is
/// not introspectable and is measured by allocator deltas instead).
#[cfg(feature = "mem-stats")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FontMemory {
    /// Fonts loaded in slots (the four slots, the fallback and the symbol fallback).
    pub fonts: usize,
    /// Rasterised glyphs cached, and their coverage bytes.
    pub glyphs: usize,
    pub glyph_bytes: usize,
    /// Bitmap-strike glyphs cached, and their coverage bytes.
    pub strike_glyphs: usize,
    pub strike_glyph_bytes: usize,
    /// The `EBLC`/`EBDT` table bytes the fonts keep.
    pub strike_table_bytes: usize,
    /// The builds of the fonts' faces: how many, all together and the longest one.
    pub face_builds: u32,
    /// The font files and character maps the faces keep.
    pub face_bytes: usize,
    pub face_build_total: std::time::Duration,
    pub face_build_worst: std::time::Duration,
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
            sources: [None; TOTAL_SLOTS],
            base_size: to_i32(DEFAULT_BASE_FONT_SIZE),
            shadow: 0,
            thickness: DEFAULT_FONT_THICKNESS,
            stem_dilation: STEM_DILATION_LOOKUP,
            palette: Vec::new(),
            cache: RefCell::new(HashMap::new()),
            strikes: [None, None, None, None, None, None],
            picture_text: Cell::new(PictureText::default()),
            on_logical_layer: Cell::new(false),
            deferred: RefCell::new(None),
            font_mode: FontMode::default(),
            line_spacing: LineSpacing::default(),
            message_spacing: DEFAULT_LINE_SPACING_UNITS,
            strike_cache: RefCell::new(HashMap::new()),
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
        let source = FontSource::of(bytes, index);
        if self.sources[place] == Some(source) {
            // The slot already holds this face, opened from these bytes: the face, the strikes
            // and the glyphs drawn from them stay as they are.
            return Ok(());
        }
        let shared = (0..TOTAL_SLOTS)
            .find(|&other| other != place && self.sources[other] == Some(source))
            .and_then(|other| Some((self.fonts[other].clone()?, self.strikes[other].clone())));
        let (face, strikes) = match shared {
            Some(shared) => shared,
            None => (
                Rc::new(LazyFace::open(bytes, index).map_err(|e| RenderError::Font(e.0))?),
                BitmapStrikes::parse(bytes, index).map(Rc::new),
            ),
        };
        self.fonts[place] = Some(face);
        self.strikes[place] = strikes;
        self.sources[place] = Some(source);
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        Ok(())
    }

    /// Drops the rasterised glyphs and the bitmap-strike glyphs kept, for a front end asked to give
    /// memory back. They are only a cache: the next glyph drawn is rasterised again, and what is
    /// drawn does not change.
    pub fn trim_glyph_caches(&self) {
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
    }

    /// How many glyphs the caches hold: the rasterised ones and the bitmap-strike ones that
    /// exist, for the diagnostic overlay.
    pub fn glyph_cache_count(&self) -> usize {
        let strikes = self.strike_cache.borrow();
        self.cache.borrow().len() + strikes.values().flatten().count()
    }

    /// The glyph caches and strike tables, in entries and bytes.
    #[cfg(feature = "mem-stats")]
    pub fn memory(&self) -> FontMemory {
        let cache = self.cache.borrow();
        let strikes = self.strike_cache.borrow();
        let mut stats = crate::lazy_face::BuildStats::default();
        let mut seen_faces: Vec<*const LazyFace> = Vec::new();
        for face in self.fonts.iter().flatten() {
            if !seen_faces.contains(&Rc::as_ptr(face)) {
                seen_faces.push(Rc::as_ptr(face));
                let one = face.build_stats();
                stats.builds += one.builds;
                stats.total += one.total;
                stats.worst = stats.worst.max(one.worst);
            }
        }
        FontMemory {
            face_builds: stats.builds,
            face_bytes: seen_faces
                .iter()
                .filter_map(|&at| {
                    self.fonts
                        .iter()
                        .flatten()
                        .find(|face| Rc::as_ptr(face) == at)
                })
                .map(|face| face.held_bytes())
                .sum(),
            face_build_total: stats.total,
            face_build_worst: stats.worst,
            fonts: {
                let mut seen: Vec<*const LazyFace> = Vec::new();
                self.fonts
                    .iter()
                    .flatten()
                    .filter(|font| {
                        let at = Rc::as_ptr(font);
                        let fresh = !seen.contains(&at);
                        seen.push(at);
                        fresh
                    })
                    .count()
            },
            glyphs: cache.len(),
            glyph_bytes: cache.values().map(|r| r.coverage.capacity()).sum(),
            strike_glyphs: strikes.values().flatten().count(),
            strike_glyph_bytes: strikes
                .values()
                .flatten()
                .map(|s| s.raster.coverage.capacity())
                .sum(),
            strike_table_bytes: {
                // A face that serves several slots is held once.
                let mut seen: Vec<*const BitmapStrikes> = Vec::new();
                self.strikes
                    .iter()
                    .flatten()
                    .filter(|strikes| {
                        let at = Rc::as_ptr(strikes);
                        let fresh = !seen.contains(&at);
                        seen.push(at);
                        fresh
                    })
                    .map(|strikes| strikes.table_bytes())
                    .sum()
            },
        }
    }

    /// The game's font mode (`Game.dat` settings byte 14).
    pub fn font_mode(&self) -> FontMode {
        self.font_mode
    }

    /// Sets the game's font mode: text is smoothed by default only in
    /// [`FontMode::Smooth`], and [`FontMode::Retro`] draws picture text on the
    /// logical layer.
    pub fn set_font_mode(&mut self, mode: FontMode) {
        self.font_mode = mode;
    }

    /// Sets where the gap between text lines comes from
    /// ([`SystemInfo::line_spacing`](wolf_core::system_info::SystemInfo)).
    pub fn set_line_spacing(&mut self, rule: LineSpacing) {
        self.line_spacing = rule;
    }

    /// Sets the spacing of message text from system variable 158 "Line
    /// Spacing", which the layout reads as it breaks a line.
    pub fn set_message_spacing(&mut self, units: i32) {
        self.message_spacing = units;
    }

    /// The default spacing of message text in units, for
    /// [`Self::line_spacing_px`]: system variable 158, or `fixed` where the
    /// game's executable is not confirmed.
    pub fn message_line_spacing(&self, fixed: i32) -> i32 {
        self.line_spacing.message_units(fixed, self.message_spacing)
    }

    /// The pixels a line break adds for a spacing of `units` (the message
    /// default or the choice separation) in a window drawn `scale` times
    /// larger than the frame the text is laid out on ([`LineSpacing::pixels`]).
    pub fn line_spacing_px(&self, units: i32, scale: i32) -> i32 {
        self.line_spacing.pixels(units, scale)
    }

    /// [`Self::line_spacing_px`] for a `\space` override
    /// ([`LineSpacing::override_pixels`]).
    pub fn line_spacing_override_px(&self, units: i32, scale: i32) -> i32 {
        self.line_spacing.override_pixels(units, scale)
    }

    /// Sets how picture text is rasterised on the logical layer.
    pub fn set_picture_text(&self, mode: PictureText) {
        self.picture_text.set(mode);
        self.strike_cache.borrow_mut().clear();
    }

    /// How picture text is rasterised on the logical layer.
    pub fn picture_text(&self) -> PictureText {
        self.picture_text.get()
    }

    /// Runs `draw`, which lays out and draws picture text on the logical
    /// layer: its glyphs follow [`PictureText`].
    pub fn on_logical_layer<R>(&self, draw: impl FnOnce() -> R) -> R {
        let before = self.on_logical_layer.replace(true);
        let result = draw();
        self.on_logical_layer.set(before);
        result
    }

    /// Runs `draw`, which lays out and draws text on the logical layer, and
    /// returns its glyphs unpainted, for [`Self::draw_enlarged`].
    pub fn defer_glyphs(&self, draw: impl FnOnce()) -> Vec<DeferredGlyph> {
        let before = self.deferred.replace(Some(Vec::new()));
        self.on_logical_layer(draw);
        self.deferred.replace(before).unwrap_or_default()
    }

    /// Paints the glyphs [`Self::defer_glyphs`] kept on `dest`, which is
    /// `scale` times the logical layer: every glyph pixel a `scale` square,
    /// all the shadows first and then the faces. A shadow is the face's
    /// pixels moved [`Self::shadow_distance`] pixels of `dest` down and right,
    /// not logical ones (the native the UTF-8 3.x game message text, `03`).
    pub fn draw_enlarged(&self, dest: &mut FrameBuffer, glyphs: &[DeferredGlyph], scale: u32) {
        let block = i32::try_from(scale.max(1)).unwrap_or(1);
        let distance = self.shadow_distance();
        let alpha = |color: Color, paint: &GlyphPaint| Color {
            a: u8::try_from((u32::from(color.a) * u32::from(paint.color.a) + 127) / 255)
                .unwrap_or(u8::MAX),
            ..color
        };
        self.on_logical_layer(|| {
            for pass in 0..3 {
                for glyph in glyphs {
                    let (slot, c, size) = (glyph.slot, glyph.c, glyph.size);
                    let paint = &glyph.paint;
                    let (width, color, shift) = match (pass, paint.shadow, paint.border) {
                        (0, Some(color), _) => (0, alpha(color, paint), distance),
                        (1, _, Some((width, color))) if width > 0 => {
                            (width.min(MAX_BORDER_WIDTH), alpha(color, paint), 0)
                        }
                        (2, ..) => (0, paint.color, 0),
                        _ => continue,
                    };
                    let place = Place { block, shift };
                    self.draw_pass(
                        dest,
                        glyph.at,
                        (slot, c, size),
                        (width, paint.smooth, place),
                        color,
                    );
                }
            }
        });
    }

    /// The strike glyph for `c` at `size` when the logical layer asks for
    /// strikes and the font has one.
    fn strike_raster(
        &self,
        used: usize,
        face: &LazyFace,
        c: char,
        size: i32,
    ) -> Option<Rc<StrikeRaster>> {
        if !self.on_logical_layer.get()
            || !matches!(self.picture_text.get(), PictureText::Strike { .. })
        {
            return None;
        }
        let key = (used, c, size, 0);
        if let Some(found) = self.strike_cache.borrow().get(&key) {
            return found.clone();
        }
        let built = (|| {
            let strikes = self.strikes.get(used)?.as_ref()?;
            let ppem = u8::try_from(size).ok()?;
            let PictureText::Strike { advance_from, .. } = self.picture_text.get() else {
                return None;
            };
            let id = face.glyph_index(c);
            let glyph = strikes.glyph(ppem, id)?;
            let (ascender, descender) = strikes.line_metrics(ppem)?;
            let advance = strikes
                .glyph(ppem.max(advance_from), id)
                .map_or(glyph.advance, |glyph| glyph.advance);
            Some(Rc::new(StrikeRaster {
                raster: Raster {
                    xmin: i32::from(glyph.bearing_x),
                    ymin: i32::from(glyph.bearing_y) - i32::from(glyph.height),
                    width: usize::from(glyph.width),
                    height: usize::from(glyph.height),
                    coverage: glyph.coverage,
                },
                ascent: i32::from(ascender) - i32::from(descender) - 1,
                advance: i32::from(advance),
            }))
        })();
        self.strike_cache.borrow_mut().insert(key, built.clone());
        built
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

    /// The place and name of the font that draws `c` for `slot` (a slot's
    /// own font, else the first that has the glyph; the fallbacks follow the
    /// slots, `FONT_SLOTS` and above).
    pub fn drawing_font(&self, slot: usize, c: char) -> Option<(usize, &str)> {
        let (used, face) = self.face(slot, c)?;
        Some((used, face.name().unwrap_or("")))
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

    /// Sets system variable 125 "Font Thickness": the rasterized glyphs are thickened by
    /// [`Self::thickness_dilation`] of it, so the glyphs kept for the old value are dropped.
    pub fn set_thickness_variable(&mut self, value: i32) {
        let value = value.clamp(1, 10);
        if self.thickness != value {
            self.thickness = value;
            self.cache.borrow_mut().clear();
        }
    }

    /// The stem dilation, in pixels per side, of the current font thickness.
    pub fn thickness_dilation(&self) -> f32 {
        dilation_in(&self.stem_dilation, self.thickness)
    }

    /// Sets the colors `\cE` and `\cS` choose from (type 12 "Text Colors").
    pub fn set_palette(&mut self, colors: Vec<Color>) {
        self.palette = colors;
    }

    /// The color of row `row` of the game's "Text Colors", `None` for a row it lacks.
    pub fn palette_color(&self, row: i32) -> Option<Color> {
        usize::try_from(row)
            .ok()
            .and_then(|row| self.palette.get(row))
            .copied()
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
    fn face(&self, slot: usize, c: char) -> Option<(usize, &LazyFace)> {
        std::iter::once(slot)
            .chain(0..TOTAL_SLOTS)
            .filter_map(|s| Some((s, self.fonts.get(s)?.as_deref()?)))
            .find(|(_, face)| face.glyph_index(c) != 0)
    }

    /// [`Self::face`] with its glyph of `c` built, to measure or draw it.
    fn face_with_font(&self, slot: usize, c: char) -> Option<(usize, &LazyFace, Rc<Font>)> {
        let (used, face) = self.face(slot, c)?;
        Some((used, face, face.font_for(c)?))
    }

    /// The supersample factor `N` of the default font type: 8 for the 8x8 antialiased types `0x22` / `0x23` of smooth
    /// mode, 1 for the 1-bit types `0` / `1` of the other modes. (The 4x4
    /// types `0x12` / `0x13`, `N` = 4, are no default of any mode.)
    pub fn supersample(&self) -> i32 {
        match self.font_mode {
            FontMode::Smooth => 8,
            FontMode::OneBit | FontMode::Retro => 1,
        }
    }

    /// How far drawing `c` at `size` moves the pen, in pixels: the vector
    /// font's advance as `DxLib` measures it, else the bitmap glyph's scaled
    /// width. `DxLib` asks GDI for the glyph at `N` times the size and
    /// divides the integer cell advance: `(round(N * advance) + N / 4) / N`,
    /// so a fraction from .50 up to `.625` (`N` =
    /// 4) or `.6875` (`N` = 8) rounds down. `N` is the
    /// factor of the default font type, [`FontEngine::supersample`].
    pub fn advance(&self, slot: usize, c: char, size: i32) -> i32 {
        match self.face_with_font(slot, c) {
            Some((used, face, font)) => {
                if let (Some(strike), PictureText::Strike { extra, .. }) = (
                    self.strike_raster(used, face, c, size),
                    self.picture_text.get(),
                ) {
                    return strike.advance.saturating_add(extra);
                }
                let n = self.supersample();
                // The linked face is scaled before its advance is measured.
                let em = px(size) * px(n) * Self::link_scale(used);
                (round_px(font.metrics(c, em).advance_width) + n / 4) / n
            }
            None => bitmap_advance(size),
        }
    }

    /// The factor GDI font linking scales the face `used` by: [`GDI_LINK_SCALE`]
    /// for the fallback font, 1 for the slots' fonts and the symbol fallback.
    fn link_scale(used: usize) -> f32 {
        if used == FALLBACK {
            GDI_LINK_SCALE
        } else {
            1.0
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
        if let Some(kept) = self.deferred.borrow_mut().as_mut() {
            kept.push(DeferredGlyph {
                at,
                slot,
                c,
                size,
                paint: *paint,
            });
            return;
        }
        let alpha = |color: Color| Color {
            a: u8::try_from((u32::from(color.a) * u32::from(paint.color.a) + 127) / 255)
                .unwrap_or(u8::MAX),
            ..color
        };
        if let Some(color) = paint.shadow {
            let distance = self.shadow_distance();
            let at = (at.0.saturating_add(distance), at.1.saturating_add(distance));
            self.draw_pass(
                dest,
                at,
                (slot, c, size),
                (0, paint.smooth, Place::PLAIN),
                alpha(color),
            );
        }
        if let Some((width, color)) = paint.border
            && width > 0
        {
            let width = width.min(MAX_BORDER_WIDTH);
            self.draw_pass(
                dest,
                at,
                (slot, c, size),
                (width, paint.smooth, Place::PLAIN),
                alpha(color),
            );
        }
        self.draw_pass(
            dest,
            at,
            (slot, c, size),
            (0, paint.smooth, Place::PLAIN),
            paint.color,
        );
    }

    /// One pass of a glyph: `(slot, c, size)` at `(x, y)` grown by `grow`
    /// pixels, as `color`.
    fn draw_pass(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        (slot, c, size): (usize, char, i32),
        (grow, smooth, place): (u8, bool, Place),
        color: Color,
    ) {
        let Some((used, face, font)) = self.face_with_font(slot, c) else {
            let (x, y) = (
                x.saturating_mul(place.block).saturating_add(place.shift),
                y.saturating_mul(place.block).saturating_add(place.shift),
            );
            if grow == 0 {
                draw_char_scaled(
                    dest,
                    x,
                    y,
                    c,
                    glyph_scale(size).saturating_mul(place.block.unsigned_abs()),
                    color,
                );
            } else {
                self.draw_bitmap_border(dest, (x, y), c, size * place.block, grow, color);
            }
            return;
        };
        if let Some(strike) = self.strike_raster(used, face, c, size) {
            let raster = if grow == 0 {
                None
            } else {
                Some(strike.raster.dilated(grow))
            };
            let raster = raster.as_ref().unwrap_or(&strike.raster);
            let left = x.saturating_add(raster.xmin);
            let top = y
                .saturating_add(strike.ascent)
                .saturating_sub(raster.ymin)
                .saturating_sub(to_i32_usize(raster.height));
            paint_raster(dest, raster, (left, top), (grow, color, 1), place);
            return;
        }
        let raster = self.raster(used, &font, c, size, grow);
        let left = x.saturating_add(raster.xmin);
        // The baseline is the requested font's, so a fallback's glyphs sit on
        // the line of the text around them.
        let baseline_face = self
            .fonts
            .get(slot)
            .and_then(Option::as_deref)
            .or_else(|| self.fonts[0].as_deref())
            .unwrap_or(face);
        let top = y
            .saturating_add(ascent(baseline_face, size))
            .saturating_sub(raster.ymin)
            .saturating_sub(to_i32_usize(raster.height));
        let threshold = if self.on_logical_layer.get() {
            self.picture_text.get().threshold()
        } else {
            DEFAULT_THRESHOLD
        };
        if smooth {
            paint_smooth(dest, &raster, (left, top), color, place);
        } else {
            paint_raster(dest, &raster, (left, top), (grow, color, threshold), place);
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
            // A linked face is drawn as large as it is measured ([`GDI_LINK_SCALE`]).
            let (metrics, coverage) = font.rasterize(c, px(size) * Self::link_scale(used));
            let mut plain = Raster::new(metrics, coverage);
            let dilation = self.thickness_dilation();
            if dilation > 0.0 && plain.width > 0 && plain.height > 0 {
                plain = plain.thickened(dilation);
            }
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

/// Paints `color` over the `place.block` pixels square that logical pixel
/// `(x, y)` is, `place.shift` pixels down and right.
fn paint_block(dest: &mut FrameBuffer, (x, y): (i32, i32), place: Place, color: Color) {
    let (left, top) = (
        x.saturating_mul(place.block).saturating_add(place.shift),
        y.saturating_mul(place.block).saturating_add(place.shift),
    );
    for dy in 0..place.block {
        for dx in 0..place.block {
            dest.blend_pixel(left.saturating_add(dx), top.saturating_add(dy), color);
        }
    }
}

/// `raster` painted with its top-left at `at`, every pixel inked from
/// `threshold` coverage (or the whole border, at `grow` above 0) opaque.
fn paint_raster(
    dest: &mut FrameBuffer,
    raster: &Raster,
    (left, top): (i32, i32),
    (grow, color, threshold): (u8, Color, u8),
    place: Place,
) {
    for (index, &coverage) in raster.coverage.iter().enumerate() {
        if coverage == 0 || (grow == 0 && coverage < threshold) {
            continue;
        }
        let (col, row) = (index % raster.width, index / raster.width);
        paint_block(
            dest,
            (
                left.saturating_add(to_i32_usize(col)),
                top.saturating_add(to_i32_usize(row)),
            ),
            place,
            color,
        );
    }
}

/// `raster` painted with its coverage scaling `color`'s alpha.
fn paint_smooth(
    dest: &mut FrameBuffer,
    raster: &Raster,
    (left, top): (i32, i32),
    color: Color,
    place: Place,
) {
    for (index, &coverage) in raster.coverage.iter().enumerate() {
        if coverage == 0 {
            continue;
        }
        let (col, row) = (index % raster.width, index / raster.width);
        let alpha = (u32::from(coverage) * u32::from(color.a) + 127) / 255;
        paint_block(
            dest,
            (
                left.saturating_add(to_i32_usize(col)),
                top.saturating_add(to_i32_usize(row)),
            ),
            place,
            Color {
                a: u8::try_from(alpha).unwrap_or(u8::MAX),
                ..color
            },
        );
    }
}

/// The baseline's distance below the top of a cell of `size`: the font's
/// ascent, scaled so ascent and descent together span the cell.
fn ascent(face: &LazyFace, size: i32) -> i32 {
    let size_px = px(size);
    match face.line_ascent_descent(size_px) {
        Some((ascent, descent)) if ascent > descent => {
            round_px(ascent * size_px / (ascent - descent))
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
    use crate::test_font::{TEST_GLYPHS, TestGlyph, synthetic_font_with};
    use crate::test_support::synthetic_font;
    use pretty_assertions::assert_eq;

    /// A stem two pixels wide and three tall, solid.
    fn stem() -> Raster {
        Raster {
            xmin: 4,
            ymin: 6,
            width: 4,
            height: 3,
            coverage: [[0, 255, 255, 0]; 3].concat(),
        }
    }

    #[test]
    fn thickening_grows_a_stems_edges_by_the_dilation_and_keeps_its_place() {
        let thick = stem().thickened(0.5);
        // A pixel on every side, the origin moved so the ink stays where it was.
        assert_eq!((thick.xmin, thick.ymin), (3, 5));
        assert_eq!((thick.width, thick.height), (6, 5));
        let row = |r: usize| thick.coverage[r * 6..(r + 1) * 6].to_vec();
        // Half a pixel of coverage on each side of the stem, the solid inside untouched.
        assert_eq!(row(2), vec![0, 128, 255, 255, 128, 0]);
        assert_eq!(row(1), row(2));
        // The ink spilling over the top and the bottom, above the stem's columns only.
        assert_eq!(row(0), vec![0, 0, 128, 128, 0, 0]);
        assert_eq!(row(4), row(0));
    }

    #[test]
    fn thickening_by_a_whole_pixel_inks_the_neighbours_and_by_nothing_changes_no_ink() {
        let full = stem().thickened(1.0);
        assert_eq!(&full.coverage[2 * 6..3 * 6], &[0, 255, 255, 255, 255, 0]);
        let same = stem().thickened(0.0);
        assert_eq!(&same.coverage[2 * 6..3 * 6], &[0, 0, 255, 255, 0, 0]);
        // Out-of-range dilations are clamped, not wrapped.
        assert_eq!(stem().thickened(7.0).coverage, full.coverage);
        assert_eq!(stem().thickened(-3.0).coverage, same.coverage);
    }

    #[test]
    fn the_dilation_follows_the_font_thickness_clamped_to_its_range() {
        let table = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
        assert_eq!(dilation_in(&table, 1), 0.0);
        assert_eq!(dilation_in(&table, 5), 0.4);
        assert_eq!(dilation_in(&table, 10), 0.9);
        assert_eq!(dilation_in(&table, 0), 0.0);
        assert_eq!(dilation_in(&table, 99), 0.9);
        assert_eq!(dilation_in(&table, i32::MIN), 0.0);
    }

    #[test]
    fn the_calibrated_table_is_a_sane_dilation_per_thickness() {
        assert!(
            STEM_DILATION_LOOKUP.iter().all(|d| (0.0..=1.0).contains(d)),
            "{STEM_DILATION_LOOKUP:?}"
        );
        // A thicker font never gets thinner stems.
        assert!(STEM_DILATION_LOOKUP.windows(2).all(|w| w[0] <= w[1]));
        let fonts = FontEngine::new();
        assert_eq!(fonts.thickness_dilation(), STEM_DILATION_LOOKUP[4]);
    }

    /// The ink of a red glyph on `frame`: its red channel summed.
    fn red_ink(frame: &FrameBuffer) -> u32 {
        (0..24)
            .flat_map(|y| (0..24).map(move |x| (x, y)))
            .filter_map(|(x, y)| frame.get_pixel(x, y))
            .map(|p| u32::from(p.r))
            .sum()
    }

    #[test]
    fn a_thickness_with_dilation_draws_more_ink_and_a_change_drops_the_kept_glyphs() {
        let mut fonts = engine();
        let plain = drawn(&fonts, 0, 'm');
        let plain_ink = red_ink(&plain);
        assert!(plain_ink > 0);
        // The same thickness again keeps what was rasterized.
        fonts.set_thickness_variable(5);
        assert!(fonts.glyph_cache_count() > 0);

        fonts.stem_dilation = [0.5; 10];
        // The kept glyph was rasterized before the table changed: a new thickness drops it.
        fonts.set_thickness_variable(7);
        assert_eq!(fonts.glyph_cache_count(), 0);
        let thick = drawn(&fonts, 0, 'm');
        assert!(
            red_ink(&thick) > plain_ink,
            "{} <= {plain_ink}",
            red_ink(&thick)
        );
        // Back to a thickness the table gives no dilation for: the plain glyph again.
        fonts.stem_dilation = [0.0; 10];
        fonts.set_thickness_variable(6);
        assert_eq!(drawn(&fonts, 0, 'm'), plain);
    }

    #[test]
    fn the_font_thickness_variable_is_clamped_to_one_through_ten() {
        let mut fonts = FontEngine::new();
        fonts.stem_dilation = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
        fonts.set_thickness_variable(0);
        assert_eq!(fonts.thickness_dilation(), 0.0);
        fonts.set_thickness_variable(1_000);
        assert_eq!(fonts.thickness_dilation(), 0.9);
    }

    /// An engine whose primary font is the synthetic one.
    fn engine() -> FontEngine {
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font("Test Sans"))
            .unwrap();
        fonts
    }

    /// The glyph `c` drawn through `slot` on a fresh frame.
    fn drawn(fonts: &FontEngine, slot: usize, c: char) -> FrameBuffer {
        let mut frame = FrameBuffer::new(24, 24);
        fonts.draw_glyph_painted(
            &mut frame,
            (3, 2),
            slot,
            c,
            16,
            &GlyphPaint::new(Color::RED),
        );
        frame
    }

    #[test]
    fn slots_loaded_from_the_same_face_share_one_parsed_font() {
        let bytes = synthetic_font("Test Sans");
        let mut fonts = FontEngine::new();
        fonts.load_font_bytes(0, &bytes).unwrap();
        fonts.load_font_bytes(2, &bytes).unwrap();
        fonts.load_fallback_bytes(&bytes, 0).unwrap();
        let first = fonts.fonts[0].clone().unwrap();
        assert!(Rc::ptr_eq(&first, fonts.fonts[2].as_ref().unwrap()));
        assert!(Rc::ptr_eq(&first, fonts.fonts[FALLBACK].as_ref().unwrap()));
        // Other bytes are another font, and the shared one stays with the others.
        fonts
            .load_font_bytes(1, &synthetic_font("Other Sans"))
            .unwrap();
        assert!(!Rc::ptr_eq(&first, fonts.fonts[1].as_ref().unwrap()));
        assert_eq!(fonts.font_name(1), Some("Other Sans"));
        assert_eq!(fonts.font_name(2), Some("Test Sans"));
    }

    #[test]
    fn a_shared_font_draws_what_a_font_of_its_own_draws() {
        let bytes = synthetic_font("Test Sans");
        let mut shared = FontEngine::new();
        shared.load_font_bytes(0, &bytes).unwrap();
        shared.load_font_bytes(3, &bytes).unwrap();
        let mut separate = FontEngine::new();
        separate.load_font_bytes(0, &bytes).unwrap();
        separate
            .load_font_bytes(3, &synthetic_font("Test Sans"))
            .unwrap();
        for c in "mW.".chars() {
            for slot in [0, 3] {
                assert_eq!(drawn(&shared, slot, c), drawn(&separate, slot, c), "{c:?}");
            }
        }
    }

    #[test]
    fn trimming_the_glyph_caches_empties_them_and_changes_no_drawing() {
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font("Test Sans"))
            .unwrap();
        assert_eq!(fonts.glyph_cache_count(), 0);
        let before = drawn(&fonts, 0, 'm');
        assert!(!fonts.cache.borrow().is_empty());
        assert_eq!(fonts.glyph_cache_count(), fonts.cache.borrow().len());
        fonts.trim_glyph_caches();
        assert_eq!(fonts.glyph_cache_count(), 0);
        assert!(fonts.cache.borrow().is_empty());
        assert!(fonts.strike_cache.borrow().is_empty());
        assert_eq!(drawn(&fonts, 0, 'm'), before);
        assert!(!fonts.cache.borrow().is_empty(), "refilled on demand");
    }

    #[test]
    fn loading_a_slots_own_face_again_keeps_its_font_and_glyphs() {
        let bytes = synthetic_font("Test Sans");
        let mut fonts = FontEngine::new();
        fonts.load_font_bytes(0, &bytes).unwrap();
        let before = drawn(&fonts, 0, 'm');
        let font = fonts.fonts[0].clone().unwrap();
        assert!(!fonts.cache.borrow().is_empty());
        fonts.load_font_bytes(0, &bytes).unwrap();
        assert!(Rc::ptr_eq(&font, fonts.fonts[0].as_ref().unwrap()));
        assert!(
            !fonts.cache.borrow().is_empty(),
            "the glyph cache was dropped"
        );
        assert_eq!(drawn(&fonts, 0, 'm'), before);
        // A different face replaces it and empties the cache.
        fonts
            .load_font_bytes(0, &synthetic_font("Other Sans"))
            .unwrap();
        assert!(!Rc::ptr_eq(&font, fonts.fonts[0].as_ref().unwrap()));
        assert!(fonts.cache.borrow().is_empty());
        assert_eq!(fonts.font_name(0), Some("Other Sans"));
    }

    fn built(fonts: &FontEngine, place: usize) -> usize {
        fonts.fonts[place].as_ref().unwrap().built_chars()
    }

    #[test]
    fn a_face_is_not_built_until_a_glyph_is_drawn() {
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font("Test Sans"))
            .unwrap();
        // Everything that asks what the face has, and its name, answers from the tables.
        assert!(fonts.covers('m') && fonts.covers('あ') && !fonts.covers('漢'));
        assert_eq!(fonts.uncovered_chars("mあ漢漢✔"), ['漢', '✔']);
        assert_eq!(fonts.drawing_font(0, 'm'), Some((0, "Test Sans")));
        assert_eq!(fonts.drawing_font(2, 'm'), Some((0, "Test Sans")));
        assert_eq!(fonts.drawing_font(0, '漢'), None);
        assert_eq!(fonts.font_name(0), Some("Test Sans"));
        assert_eq!(fonts.cell_height(0, 'm', 24), 24);
        assert_eq!(built(&fonts, 0), 0, "nothing was measured or drawn");
        // A glyph that is measured or drawn builds the face.
        assert_eq!(fonts.advance(0, 'm', 24), 19);
        assert!(built(&fonts, 0) > 0);
    }

    #[test]
    fn a_fallback_face_is_never_built_while_the_fonts_before_it_cover_the_text() {
        let latin = [TEST_GLYPHS[1], TEST_GLYPHS[3]];
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font_with("Latin", &latin, 800))
            .unwrap();
        fonts
            .load_fallback_bytes(&synthetic_font("Kana"), 0)
            .unwrap();
        fonts
            .load_symbol_fallback_bytes(&synthetic_font_with("Symbols", &[TEST_GLYPHS[2]], 800), 0)
            .unwrap();
        assert!(fonts.covers('あ'), "the fallback is asked, not built");
        let mut frame = FrameBuffer::new(64, 64);
        fonts.draw_text(&mut frame, (0, 0), "imim", 16, Color::WHITE);
        assert!(built(&fonts, 0) > 0);
        assert_eq!(built(&fonts, FALLBACK), 0);
        assert_eq!(built(&fonts, SYMBOL_FALLBACK), 0);
        // The first glyph only the fallback has builds it, and not the face after it.
        fonts.draw_text(&mut frame, (0, 0), "あ", 16, Color::WHITE);
        assert!(built(&fonts, FALLBACK) > 0);
        assert_eq!(built(&fonts, SYMBOL_FALLBACK), 0);
    }

    #[test]
    fn the_baseline_of_a_lazy_face_is_the_eager_fonts() {
        let bytes = synthetic_font_with("Test Sans", &TEST_GLYPHS, 730);
        let reference = Font::from_bytes(&bytes[..], fontdue::FontSettings::default()).unwrap();
        let mut fonts = FontEngine::new();
        fonts.load_font_bytes(0, &bytes).unwrap();
        let face = fonts.fonts[0].as_ref().unwrap();
        for size in 6..=64 {
            let size_px = px(size);
            let expected = match reference.horizontal_line_metrics(size_px) {
                Some(line) if line.ascent > line.descent => {
                    round_px(line.ascent * size_px / (line.ascent - line.descent))
                }
                _ => round_px(size_px * 0.8),
            };
            assert_eq!(ascent(face, size), expected, "size {size}");
        }
    }

    #[test]
    fn glyphs_outlined_on_first_use_draw_the_same_in_any_order() {
        // The font outlines a glyph when it is first drawn: two engines that meet the glyphs in
        // opposite orders, and a third that has drawn them all before, agree on every pixel.
        let bytes = synthetic_font("Test Sans");
        let load = || {
            let mut fonts = FontEngine::new();
            fonts.load_font_bytes(0, &bytes).unwrap();
            fonts
        };
        let chars: Vec<char> = "mW. Hi!".chars().collect();
        let (forward, backward, warm) = (load(), load(), load());
        for &c in &chars {
            drawn(&warm, 0, c);
        }
        for &c in &chars {
            let ahead = drawn(&forward, 0, c);
            assert_eq!(drawn(&warm, 0, c), ahead, "{c:?}");
        }
        for &c in chars.iter().rev() {
            assert_eq!(drawn(&backward, 0, c), drawn(&forward, 0, c), "{c:?}");
        }
        // A glyph the font does not have still draws nothing, before and after others were drawn.
        assert_eq!(
            drawn(&forward, 0, '\u{4e00}'),
            drawn(&load(), 0, '\u{4e00}')
        );
    }

    #[test]
    fn deferred_glyphs_are_painted_enlarged_with_a_shadow_of_presentation_pixels() {
        let fonts = engine();
        let paint = GlyphPaint {
            shadow: Some(Color::BLUE),
            smooth: false,
            ..GlyphPaint::new(Color::RED)
        };
        let ink = |frame: &FrameBuffer, color: Color| -> Vec<(i32, i32)> {
            (0..frame.height)
                .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
                .filter(|&(x, y)| frame.get_pixel(x, y) == Some(color))
                .map(|(x, y)| (i32::try_from(x).unwrap(), i32::try_from(y).unwrap()))
                .collect()
        };
        // Drawn plainly: the logical face.
        let mut plain = FrameBuffer::new(24, 24);
        let unshadowed = GlyphPaint {
            shadow: None,
            ..paint
        };
        fonts.draw_glyph_painted(&mut plain, (3, 2), 0, 'm', 16, &unshadowed);
        let face = ink(&plain, Color::RED);
        assert!(!face.is_empty());
        // Deferred: nothing is painted until `draw_enlarged`.
        let mut scratch = FrameBuffer::new(24, 24);
        let glyphs = fonts.defer_glyphs(|| {
            fonts.draw_glyph_painted(&mut scratch, (3, 2), 0, 'm', 16, &paint);
        });
        assert_eq!(scratch, FrameBuffer::new(24, 24));
        assert_eq!(glyphs.len(), 1);
        let mut big = FrameBuffer::new(48, 48);
        fonts.draw_enlarged(&mut big, &glyphs, 2);
        // Every face pixel is a 2 x 2 block.
        let mut expected: Vec<(i32, i32)> = face
            .iter()
            .flat_map(|&(x, y)| (0..4).map(move |i| (x * 2 + i % 2, y * 2 + i / 2)))
            .collect();
        expected.sort_unstable();
        let mut painted = ink(&big, Color::RED);
        painted.sort_unstable();
        assert_eq!(painted, expected);
        // The shadow is the face's blocks one pixel down and right, under it.
        let shadow = ink(&big, Color::BLUE);
        assert!(!shadow.is_empty());
        for &(x, y) in &shadow {
            assert!(
                expected.contains(&(x - 1, y - 1)) && !expected.contains(&(x, y)),
                "{x},{y}"
            );
        }
    }

    #[test]
    fn a_linked_fallback_glyph_is_drawn_as_large_as_it_is_measured() {
        // The kana's square is 1000 units: 16 px of ink from a slot, about 4.3% more
        // (16.7 px, a wider and taller box of partly covered edge pixels) as the
        // linked fallback face.
        let kana = [TestGlyph {
            c: 'あ',
            advance: 1000,
            bottom: 0,
        }];
        let kana_font = synthetic_font_with("Kana", &kana, 800);
        let mut slot_fonts = FontEngine::new();
        slot_fonts.load_font_bytes(0, &kana_font).unwrap();
        let latin: Vec<TestGlyph> = TEST_GLYPHS.into_iter().filter(|g| g.c != 'あ').collect();
        let mut linked = FontEngine::new();
        linked
            .load_font_bytes(0, &synthetic_font_with("Latin", &latin, 800))
            .unwrap();
        linked.load_fallback_bytes(&kana_font, 0).unwrap();
        let area = |fonts: &FontEngine, size: i32| {
            let mut fb = FrameBuffer::new(160, 160);
            fonts.draw_glyph(&mut fb, (8, 8), 0, 'あ', size, Color::WHITE);
            (0..fb.height)
                .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
                .map(|(x, y)| f64::from(fb.get_pixel(x, y).map_or(0, |c| c.r)))
                .sum::<f64>()
        };
        let ratio = area(&linked, 64) / area(&slot_fonts, 64);
        assert!(
            (ratio - 1.043 * 1.043).abs() < 0.03,
            "the linked glyph's ink is {ratio:.3} times the slot's"
        );
    }

    #[test]
    fn a_linked_fallback_face_is_scaled_before_its_advance_is_measured() {
        // 'あ' is 1000 units wide in the synthetic font: a 16 px em, 16 px.
        let kana = [TestGlyph {
            c: 'あ',
            advance: 1000,
            bottom: 0,
        }];
        let kana_font = synthetic_font_with("Kana", &kana, 800);
        let mut slot_fonts = FontEngine::new();
        slot_fonts.load_font_bytes(0, &kana_font).unwrap();
        let mut linked = FontEngine::new();
        let latin: Vec<TestGlyph> = TEST_GLYPHS.into_iter().filter(|g| g.c != 'あ').collect();
        linked
            .load_font_bytes(0, &synthetic_font_with("Latin", &latin, 800))
            .unwrap();
        linked.load_fallback_bytes(&kana_font, 0).unwrap();
        // A slot's own font is as wide as it is; the font linked to it, 4.3% more
        // (16 * 1.043 = 16.69, which DxLib's 8x measure rounds to 17).
        assert_eq!(slot_fonts.advance(0, 'あ', 16), 16);
        assert_eq!(linked.advance(0, 'あ', 16), 17);
        // The scale is of the face, before the rounding: 64 px stays 66.75 -> 67.
        assert_eq!(linked.advance(0, 'あ', 64), 67);
        // The glyph's cell is as tall as the size, linked or not.
        assert_eq!(linked.cell_height(0, 'あ', 16), 16);
        assert_eq!(linked.cell_height(0, 'i', 16), 16);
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
    fn the_advance_is_dxlibs_eight_times_supersampled_integer() {
        // 274 units of 1000 at 24 px is 6.576: the 8x cell is 52.6, so
        // 53, and (53 + 2) / 8 = 6, where plain rounding gives 7.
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
                        TestGlyph {
                            c: 'a',
                            advance: 277,
                            bottom: 0,
                        },
                    ],
                    800,
                ),
            )
            .unwrap();
        assert_eq!(fonts.supersample(), 8);
        assert_eq!(fonts.advance(0, 'e', 24), 6);
        // 13.44 -> 8x 107.52 -> 108; 110 / 8 = 13.
        assert_eq!(fonts.advance(0, 'n', 24), 13);
        // 0.6875 and above rounds up: 560 units at 25 px is 14.0.
        assert_eq!(fonts.advance(0, 'n', 25), 14);
        // 6.648 is below 0.6875 and still rounds down at N = 8: 8x is 53.2,
        // 53, (53 + 2) / 8 = 6; the 4x types would give (27 + 1) / 4 = 7.
        assert_eq!(fonts.advance(0, 'a', 24), 6);
        // The 1-bit types have `N` = 1: the plain rounded advance.
        fonts.set_font_mode(FontMode::OneBit);
        assert_eq!(fonts.supersample(), 1);
        assert_eq!(fonts.advance(0, 'a', 24), 7);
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

    /// The synthetic font with strikes of 9 and 10 pixels: `あ` (glyph 8) is a
    /// 3 x 3 bitmap in both, advancing 9 and 10, the 10-pixel one with `i`
    /// (glyph 2) as well.
    fn font_with_strikes() -> Vec<u8> {
        use crate::bitmap_strike::test_tables::{TestStrike, TestStrikeGlyph, tables};
        use crate::test_font::{TEST_GLYPHS, synthetic_font_with_tables};
        let (eblc, ebdt) = tables(&[
            TestStrike {
                ppem: 9,
                ascender: 6,
                descender: -3,
                glyphs: vec![TestStrikeGlyph {
                    id: 8,
                    rows: &["#.#", ".#.", "#.#"],
                    bearing: (1, 6),
                    advance: 9,
                }],
            },
            TestStrike {
                ppem: 10,
                ascender: 8,
                descender: -2,
                glyphs: vec![
                    TestStrikeGlyph {
                        id: 2,
                        rows: &["##"],
                        bearing: (0, 8),
                        advance: 5,
                    },
                    TestStrikeGlyph {
                        id: 8,
                        rows: &["###", "#.#", "###"],
                        bearing: (0, 8),
                        advance: 10,
                    },
                ],
            },
        ]);
        synthetic_font_with_tables(
            "Strike Sans",
            &TEST_GLYPHS,
            800,
            vec![(*b"EBLC", eblc), (*b"EBDT", ebdt)],
        )
    }

    fn strike_engine() -> FontEngine {
        let mut fonts = FontEngine::new();
        fonts.load_font_bytes(0, &font_with_strikes()).unwrap();
        fonts
    }

    /// The ink of `fonts` drawing `c` at size `size` at (2, 1) in one bit,
    /// on the logical layer: its pixels, row by row.
    fn logical_ink(fonts: &FontEngine, c: char, size: i32) -> Vec<(i32, i32)> {
        let mut fb = FrameBuffer::new(16, 16);
        fb.clear(Color::TRANSPARENT);
        let paint = GlyphPaint {
            smooth: false,
            ..GlyphPaint::new(Color::WHITE)
        };
        fonts.on_logical_layer(|| {
            fonts.draw_glyph_painted(&mut fb, (2, 1), 0, c, size, &paint);
        });
        (0..16)
            .flat_map(|y| (0..16).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x as u32, y as u32).is_some_and(|p| p.a > 0))
            .collect()
    }

    #[test]
    fn picture_text_draws_the_strike_the_size_names() {
        let fonts = strike_engine();
        // At 9 pixels `あ` is the 9-pixel strike's bitmap: its left edge
        // 1 pixel from the pen, its top at the baseline 8 down (ascender 6
        // plus descender 3, less 1) minus its bearing 6.
        assert_eq!(
            logical_ink(&fonts, 'あ', 9),
            vec![(3, 3), (5, 3), (4, 4), (3, 5), (5, 5)]
        );
        // At 10 pixels the 10-pixel strike's: baseline 9, bearing 8.
        let ten = logical_ink(&fonts, 'あ', 10);
        assert_eq!(ten.len(), 8);
        assert_eq!(ten[0], (2, 2));
    }

    #[test]
    fn picture_text_moves_the_pen_as_the_strike_says() {
        let fonts = strike_engine();
        // Off the logical layer the outline's advance: 1000 units to the em.
        assert_eq!(fonts.advance(0, 'あ', 9), 9);
        fonts.on_logical_layer(|| {
            // By default the advance of the 10-pixel strike, at 9 pixels too.
            assert_eq!(fonts.advance(0, 'あ', 9), 10);
            assert_eq!(fonts.advance(0, 'あ', 10), 10);
            assert_eq!(fonts.advance(0, 'i', 10), 5);
            // `i` has no 9-pixel glyph: the outline's advance, 300 units.
            assert_eq!(fonts.advance(0, 'i', 9), 3);
        });
        let strike = |extra, advance_from| PictureText::Strike {
            extra,
            advance_from,
            threshold: DEFAULT_THRESHOLD,
        };
        fonts.set_picture_text(strike(0, 0));
        fonts.on_logical_layer(|| {
            assert_eq!(fonts.advance(0, 'あ', 9), 9, "the size's own strike");
        });
        fonts.set_picture_text(strike(1, 0));
        fonts.on_logical_layer(|| {
            assert_eq!(fonts.advance(0, 'あ', 9), 10, "one more than the strike");
        });
    }

    #[test]
    fn picture_text_falls_back_to_the_outlines() {
        let fonts = strike_engine();
        // 11 pixels has no strike, and `m` has no glyph in any: the outline
        // thresholded, the same on and off the logical layer.
        let mut outline = FrameBuffer::new(16, 16);
        outline.clear(Color::TRANSPARENT);
        let sharp = GlyphPaint {
            smooth: false,
            ..GlyphPaint::new(Color::WHITE)
        };
        fonts.draw_glyph_painted(&mut outline, (2, 1), 0, 'あ', 11, &sharp);
        let drawn: Vec<_> = (0..16)
            .flat_map(|y| (0..16).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                outline
                    .get_pixel(x as u32, y as u32)
                    .is_some_and(|p| p.a > 0)
            })
            .collect();
        assert!(drawn.len() > 8);
        assert_eq!(logical_ink(&fonts, 'あ', 11), drawn);
        assert!(!logical_ink(&fonts, 'm', 9).is_empty());
        fonts.set_picture_text(PictureText::Vector {
            threshold: DEFAULT_THRESHOLD,
        });
        assert_ne!(
            logical_ink(&fonts, 'あ', 9).len(),
            5,
            "outlines, not the strike"
        );
    }
}
