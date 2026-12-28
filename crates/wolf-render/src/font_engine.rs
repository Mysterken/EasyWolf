//! Font slots, glyph metrics and text drawing: TrueType / OpenType fonts
//! outlined by `skrifa` and filled by `zeno` into 8-bit coverage masks
//! ([`crate::font_face`]), with the built-in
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
use std::sync::Arc;

use wolf_core::system_info::{DEFAULT_LINE_SPACING_UNITS, FontMode, LineSpacing};

use crate::bitmap_strike::BitmapStrikes;
use crate::color::Color;
use crate::error::RenderError;
use crate::font::{draw_char_scaled, glyph_scale};
use crate::font_face::{FontFace, Hinting};
use crate::framebuffer::FrameBuffer;
use crate::text_layout::GlyphStyle;
use crate::typography_constants::STEM_DILATION_LOOKUP;

mod cache;
mod deferred;
mod raster;
mod substitute;

use cache::GlyphCache;
pub use deferred::FontReader;
use deferred::{Deferred, Shared};
use raster::{Raster, blended_rows};

/// Fonts `Game.dat` names: the primary font and three sub-fonts.
pub const FONT_SLOTS: usize = 4;
/// The base font size `Game.dat` starts with (settings byte 0).
pub const DEFAULT_BASE_FONT_SIZE: u32 = 16;
/// Font sizes Game.exe accepts (version 2.20 and later, screen
/// multiplier 1).
pub const FONT_SIZES: std::ops::RangeInclusive<i32> = 4..=128;
/// The smallest size the bitmap font draws: one glyph.
const BITMAP_SIZE: i32 = 8;
/// Rasterized glyphs kept, at most: two generations of half as many ([`GlyphCache`]).
const CACHE_LIMIT: usize = 4096;

/// The fallback font's place in [`FontEngine::fonts`], after the slots.
const FALLBACK: usize = FONT_SLOTS;
/// The symbol fallback font's place, after the fallback font: it draws
/// what neither the slots nor the fallback have, such as `✔` (U+2714).
const SYMBOL_FALLBACK: usize = FONT_SLOTS + 1;
/// The Hangul fallback font's place, after the symbol fallback: it draws
/// the Korean text the other fonts lack, as Windows links Malgun Gothic.
const HANGUL_FALLBACK: usize = FONT_SLOTS + 2;
/// The slots, the fallback, the symbol fallback and the Hangul fallback.
const TOTAL_SLOTS: usize = FONT_SLOTS + 3;
/// The `DxLib` default font's place, after the fallbacks and outside the search every glyph
/// takes: only text drawn in it ([`FontEngine::default_ui_slot`]) uses it.
const DEFAULT_UI: usize = TOTAL_SLOTS;
/// The places beneath the four slots' and the default font's, where a stand-in face covers the
/// font that draws what it lacks ([`FontEngine::cover_with_stand_in`]).
const BENEATH: usize = DEFAULT_UI + 1;
/// Every place a font is held in.
const PLACES: usize = BENEATH + FONT_SLOTS + 1;

/// The place beneath `place`; `None` for a fallback's place, which holds no stand-in.
fn beneath(place: usize) -> Option<usize> {
    match place {
        0..FONT_SLOTS => Some(BENEATH + place),
        DEFAULT_UI => Some(BENEATH + FONT_SLOTS),
        _ => None,
    }
}

/// The "Font Thickness" from which the primary font is bold: the variable is `lfWeight` in
/// hundreds, and GDI emboldens a face no heavier than [`REGULAR_WEIGHT`] from 600.
const SYNTHETIC_BOLD_THICKNESS: i32 = 6;

/// The heaviest `usWeightClass` GDI emboldens.
const REGULAR_WEIGHT: u16 = 400;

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

/// `thickness` (clamped to 1..=10) looked up in `table`.
fn dilation_in(table: &[f32; 10], thickness: i32) -> f32 {
    let index = usize::try_from(thickness.clamp(1, 10) - 1).unwrap_or(0);
    table[index]
}

/// Which font drew a glyph, which character, how large, the radius it
/// is grown by (0: the glyph itself), and how far it is drawn below the pixel grid, in
/// supersampled pixels.
type GlyphKey = (usize, char, i32, u8, u8, bool);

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
    /// Whether the face draws its ASCII in half-width forms.
    half_width: bool,
    /// Whether the face covers the font beneath it ([`FontEngine::cover_with_stand_in`]).
    stand_in: bool,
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
            half_width: false,
            stand_in: false,
        }
    }
}

/// The four fonts of a game and the text drawn with them.
pub struct FontEngine {
    /// The slots, then the fallback font and the symbol fallback font.
    fonts: [Option<Arc<FontFace>>; PLACES],
    /// What each loaded slot's font was parsed from, so that a face that serves several slots is
    /// parsed once and a slot assigned the same face again keeps what it has.
    sources: [Option<FontSource>; PLACES],
    /// The fonts of the places registered to be read at their first use (the symbol and Hangul
    /// fallbacks, [`Self::defer_symbol_fallback`]); a place holds either one of these or a font
    /// in [`Self::fonts`].
    lazy: [Deferred; PLACES],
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
    cache: RefCell<GlyphCache>,
    /// Bumped whenever a setting that changes how text is laid out or drawn changes
    /// ([`Self::generation`]).
    generation: Cell<u64>,
    /// The embedded bitmap strikes of each font, where it has any.
    strikes: [Option<Arc<BitmapStrikes>>; PLACES],
    /// How text on the logical layer (picture text) is rasterised.
    picture_text: Cell<PictureText>,
    /// Whether text is being laid out and drawn on the logical layer.
    on_logical_layer: Cell<bool>,
    /// Whether the layout being measured is at presentation scale 1, the only
    /// scale where [`Self::set_space_advance_half_round`] applies: above it the
    /// game measures at the unscaled size, which this engine's scaled
    /// measurement already differs from.
    half_round_layer: Cell<bool>,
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
    /// System variable 157 "Letter Spacing", taken off every character's advance in
    /// units of half the draw multiplier ([`Self::set_default_letter_spacing`]).
    letter_spacing_units: i32,
    strike_cache: RefCell<HashMap<GlyphKey, Option<Arc<StrikeRaster>>>>,
    /// Whether outlines are hinted before they are filled ([`Self::set_hinting`]).
    hinting: Hinting,
    /// How many times larger Game.exe draws its windows and text than the game's logical
    /// screen (2 for a game no larger than 320 x 240, else 1): `\ax`, `\ay`, `\mx` and `\my`
    /// are written in 640 x 480 units, so smooth and 1-bit text divides them by it.
    resolution_multiplier: u32,
    /// A bordered ASCII space is widened by the presentation scale, as before Ver 3.00.
    bordered_space_scale: bool,
    /// A bordered ASCII space adds no width, as in a game built before editor 2.20.
    bordered_space_zero: bool,
    /// A space's advance rounds half up at the supersampled size, as in a game built before
    /// editor 2.20 ([`Self::set_space_advance_half_round`]).
    space_advance_half_round: bool,
    /// `\ay[n]` resets the line's height so far (a rule of the game's editor version).
    ay_resets_line_height: bool,
    /// Set by [`Self::set_pen_y_records_before_move`].
    pub(crate) pen_y_records_before_move: bool,
    /// Whether a line holding nothing takes no line spacing
    /// ([`Self::set_empty_line_skips_spacing`]).
    empty_line_skips_spacing: bool,
    /// The slots whose text reads its Shift-JIS bytes as Windows-1252 characters
    /// ([`Self::set_slot_reads_code_page`]).
    code_page_slots: [bool; FONT_SLOTS],
}

/// How picture text, drawn on the logical layer one bit per pixel, picks its
/// glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureText {
    /// The font's outlines at the font size, a pixel inked when its coverage
    /// reaches `threshold`.
    Vector {
        /// Coverage at which a pixel counts as inked.
        threshold: u8,
    },
    /// The font's embedded bitmap strike of the font size's pixels (the
    /// next size's for a glyph the strike lacks), moving the pen by the
    /// advance of the glyph in the strike of `advance_from` pixels at least,
    /// plus `extra`; outlines (at `threshold`) for a glyph without strikes.
    Strike {
        /// Pixels added to the advance of each glyph.
        extra: i32,
        /// Smallest strike size, in pixels, whose advance is used.
        advance_from: u8,
        /// Coverage at which an outline pixel counts as inked, for a glyph without a strike.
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
    /// 10 pixels does (the native pitch of MS Gothic's 9-pixel text is 10),
    /// else the outlines.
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
    /// above its bottom (measured against the original engine's output).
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
    /// Coverage bytes of the cached rasterised glyphs.
    pub glyph_bytes: usize,
    /// Bitmap-strike glyphs cached, and their coverage bytes.
    pub strike_glyphs: usize,
    /// Coverage bytes of the cached bitmap-strike glyphs.
    pub strike_glyph_bytes: usize,
    /// The `EBLC`/`EBDT` table bytes the fonts keep.
    pub strike_table_bytes: usize,
    /// The font files and character maps the faces keep.
    pub face_bytes: usize,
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
            fonts: std::array::from_fn(|_| None),
            sources: [None; PLACES],
            lazy: std::array::from_fn(|_| Deferred::default()),
            base_size: to_i32(DEFAULT_BASE_FONT_SIZE),
            shadow: 0,
            thickness: DEFAULT_FONT_THICKNESS,
            stem_dilation: STEM_DILATION_LOOKUP,
            palette: Vec::new(),
            cache: RefCell::new(GlyphCache::default()),
            generation: Cell::new(0),
            strikes: std::array::from_fn(|_| None),
            picture_text: Cell::new(PictureText::default()),
            on_logical_layer: Cell::new(false),
            half_round_layer: Cell::new(true),
            bordered_space_scale: false,
            bordered_space_zero: false,
            space_advance_half_round: false,
            ay_resets_line_height: true,
            pen_y_records_before_move: false,
            empty_line_skips_spacing: true,
            code_page_slots: [false; FONT_SLOTS],
            deferred: RefCell::new(None),
            font_mode: FontMode::default(),
            line_spacing: LineSpacing::default(),
            message_spacing: DEFAULT_LINE_SPACING_UNITS,
            letter_spacing_units: 0,
            strike_cache: RefCell::new(HashMap::new()),
            hinting: Hinting::None,
            resolution_multiplier: 1,
        }
    }

    /// The engine with native text scale `multiplier` ([`Self::set_resolution_multiplier`]).
    #[must_use]
    pub fn with_resolution_multiplier(mut self, multiplier: u32) -> Self {
        self.set_resolution_multiplier(multiplier);
        self
    }

    /// The native text scale: 2 for a game no larger than 320 x 240, else 1.
    pub fn resolution_multiplier(&self) -> u32 {
        self.resolution_multiplier
    }

    /// Sets the native text scale, at least 1.
    pub fn set_resolution_multiplier(&mut self, multiplier: u32) {
        let multiplier = multiplier.max(1);
        if self.resolution_multiplier != multiplier {
            self.resolution_multiplier = multiplier;
            self.touch();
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
        let size = to_i32(size).clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        if self.base_size != size {
            self.base_size = size;
            self.touch();
        }
    }

    /// A number that changes whenever a setting that changes how text is laid out or drawn
    /// does (a font loaded, the base size, the font mode, the line spacing, the shadow, the
    /// thickness, the text colors, how picture text is rasterised): text laid out or drawn
    /// under one generation looks the same while it holds, so a caller may keep it
    /// ([`crate::picture::TextPictureCache`]). Setting a value it already has changes nothing.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    fn touch(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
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

    /// Empties font slot `slot`: its text falls back as for a slot the game names no font for.
    pub fn unload_font(&mut self, slot: usize) {
        if slot >= FONT_SLOTS {
            return;
        }
        self.fonts[slot] = None;
        self.strikes[slot] = None;
        self.sources[slot] = None;
        self.lazy[slot] = Deferred::default();
        self.code_page_slots[slot] = false;
        self.clear_beneath(slot);
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        self.touch();
    }

    /// Loads face `index` of `bytes` as the fallback font: it draws what no
    /// slot's font has, such as kana when the game's fonts are Latin. No
    /// `\font[n]` selects it.
    pub fn load_fallback_bytes(&mut self, bytes: &[u8], index: u32) -> Result<(), RenderError> {
        self.load_into(FALLBACK, bytes, index)
    }

    /// Loads face `index` of `bytes` as `DxLib`'s default font, the one the key input box draws in
    /// ([`Self::default_ui_slot`]). No `\font[n]` selects it, and no glyph is searched in it.
    pub fn load_default_ui_font_face(
        &mut self,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_into(DEFAULT_UI, bytes, index)
    }

    /// The slot text drawn in `DxLib`'s default font takes: its own once loaded, else slot 0.
    pub fn default_ui_slot(&self) -> usize {
        if self.fonts[DEFAULT_UI].is_some() {
            DEFAULT_UI
        } else {
            0
        }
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

    /// Loads face `index` of `bytes` as the Hangul fallback font, searched
    /// last: it draws the Korean text (`한국어`) that no other font has.
    pub fn load_hangul_fallback_bytes(
        &mut self,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_into(HANGUL_FALLBACK, bytes, index)
    }

    /// Registers the symbol fallback font ([`Self::load_symbol_fallback_bytes`]) to be read by
    /// `reader` the first time a glyph is found in none of the fonts searched before it: until
    /// then none of its bytes are held. Once read, it draws as the loaded font would have. A
    /// reader of the key already registered keeps what that one has read; a font that cannot be
    /// read or parsed leaves the place empty.
    pub fn defer_symbol_fallback(&mut self, reader: FontReader) {
        self.defer_into(SYMBOL_FALLBACK, reader);
    }

    /// Registers the Hangul fallback font ([`Self::load_hangul_fallback_bytes`]) to be read at
    /// its first use, as [`Self::defer_symbol_fallback`] does the symbol fallback.
    pub fn defer_hangul_fallback(&mut self, reader: FontReader) {
        self.defer_into(HANGUL_FALLBACK, reader);
    }

    /// How many fallback fonts are registered to be read at their first use and not read yet.
    pub fn pending_fallbacks(&self) -> usize {
        self.lazy.iter().filter(|place| place.is_pending()).count()
    }

    fn defer_into(&mut self, place: usize, reader: FontReader) {
        if self.fonts[place].is_none() && self.lazy[place].key() == Some(reader.key()) {
            return;
        }
        self.fonts[place] = None;
        self.strikes[place] = None;
        self.sources[place] = None;
        self.lazy[place] = Deferred::new(reader);
        self.clear_beneath(place);
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        self.touch();
    }

    fn load_into(&mut self, place: usize, bytes: &[u8], index: u32) -> Result<(), RenderError> {
        self.load_source(place, bytes, FontSource::of(bytes, index))
    }

    /// What the face of `place` was parsed from, if it is in memory.
    fn source_at(&self, place: usize) -> Option<FontSource> {
        self.sources
            .get(place)
            .copied()
            .flatten()
            .or_else(|| Some(self.lazy.get(place)?.peek()?.source))
    }

    /// The face of `place` if it is in memory; a deferred font not read yet is not read.
    fn held_face(&self, place: usize) -> Option<&Arc<FontFace>> {
        match self.fonts.get(place)? {
            Some(face) => Some(face),
            None => Some(&self.lazy.get(place)?.peek()?.face),
        }
    }

    /// The face of `place`, a deferred font read and parsed now if it was not yet.
    fn font_at(&self, place: usize) -> Option<&FontFace> {
        match self.fonts.get(place)? {
            Some(face) => Some(&**face),
            None => {
                let parsed = self.lazy.get(place)?;
                Some(&parsed.get(|source| self.shared(place, source))?.face)
            }
        }
    }

    /// The bitmap strikes of the face of `place`, if it is in memory and has any.
    fn strikes_at(&self, place: usize) -> Option<&Arc<BitmapStrikes>> {
        match self.fonts.get(place)? {
            Some(_) => self.strikes.get(place)?.as_ref(),
            None => self.lazy.get(place)?.peek()?.strikes.as_ref(),
        }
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
        // A face that serves several places is held once.
        let mut faces: Vec<&Arc<FontFace>> = Vec::new();
        for face in Self::searched(0).filter_map(|place| self.held_face(place)) {
            if !faces.iter().any(|seen| Arc::ptr_eq(seen, face)) {
                faces.push(face);
            }
        }
        FontMemory {
            face_bytes: faces.iter().map(|face| face.held_bytes()).sum(),
            fonts: faces.len(),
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
                Self::searched(0)
                    .filter_map(|place| self.strikes_at(place))
                    .filter(|strikes| {
                        let at = Arc::as_ptr(strikes);
                        let fresh = !seen.contains(&at);
                        seen.push(at);
                        fresh
                    })
                    .map(|strikes| strikes.table_bytes())
                    .sum()
            },
        }
    }

    /// Whether glyph outlines are hinted before they are filled: [`Hinting::None`] unless set. The
    /// stem dilation of the font thickness ([`STEM_DILATION_LOOKUP`]) was fitted to unhinted
    /// outlines against Game.exe's captures, so hinted text is for comparing against those
    /// captures (the typography inspector's `--hinted`), not yet for play.
    pub fn hinting(&self) -> Hinting {
        self.hinting
    }

    /// Sets [`Self::hinting`]; the glyphs drawn so far are drawn again.
    pub fn set_hinting(&mut self, hinting: Hinting) {
        if self.hinting != hinting {
            self.hinting = hinting;
            self.cache.borrow_mut().clear();
            self.touch();
        }
    }

    /// The game's font mode (`Game.dat` settings byte 14).
    pub fn font_mode(&self) -> FontMode {
        self.font_mode
    }

    /// Whether a bordered ASCII space is 2 screen pixels wider (else the presentation
    /// scale): a rule of the game's editor version, on by default.
    pub fn set_bordered_space_two_px(&mut self, on: bool) {
        self.bordered_space_scale = !on;
    }

    /// Whether a bordered ASCII space adds no width past its borders (a game built before
    /// editor 2.20); it takes precedence over [`Self::set_bordered_space_two_px`].
    pub fn set_bordered_space_zero(&mut self, on: bool) {
        self.bordered_space_zero = on;
    }

    /// Whether the advance of a space (ASCII or ideographic) rounds half up at the supersampled
    /// size, `+ N / 2` rather than `+ N / 4`: off by default, on in a game built before editor 2.20.
    pub fn set_space_advance_half_round(&mut self, on: bool) {
        self.space_advance_half_round = on;
    }

    /// Whether `\ay[n]` resets the line's height so far: on by default.
    pub fn set_ay_resets_line_height(&mut self, on: bool) {
        self.ay_resets_line_height = on;
    }

    /// Whether `\ay[n]` resets the line's height so far.
    pub(crate) fn ay_resets_line_height(&self) -> bool {
        self.ay_resets_line_height
    }

    /// Sets whether `\ay[n]` and `\my[n]` record the line before moving the pen; off by default.
    pub fn set_pen_y_records_before_move(&mut self, on: bool) {
        self.pen_y_records_before_move = on;
    }

    /// Sets whether a line with no character, image or pen move takes no line spacing, as
    /// data before Ver 3.66 lays it out.
    pub fn set_empty_line_skips_spacing(&mut self, on: bool) {
        self.empty_line_skips_spacing = on;
    }

    /// Whether the text of `slot` is drawn as its Shift-JIS bytes read in Windows-1252: a
    /// full-width character is two Latin characters, as a pre-v2.20 build on an English host
    /// draws text through the ANSI fallback face. Off for every slot unless set.
    pub fn set_slot_reads_code_page(&mut self, slot: usize, on: bool) {
        if let Some(flag) = self.code_page_slots.get_mut(slot)
            && std::mem::replace(flag, on) != on
        {
            self.touch();
        }
    }

    /// Whether the text of `slot` reads its Shift-JIS bytes as Windows-1252
    /// ([`Self::set_slot_reads_code_page`]).
    pub fn slot_reads_code_page(&self, slot: usize) -> bool {
        self.code_page_slots.get(slot).copied().unwrap_or(false)
    }

    /// Whether a line with no character, image or pen move takes no line spacing.
    pub(crate) fn empty_line_skips_spacing(&self) -> bool {
        self.empty_line_skips_spacing
    }

    /// The extra width of a bordered ASCII space at presentation `scale`.
    pub(crate) fn bordered_space_extra(&self, scale: i32) -> i32 {
        if self.bordered_space_zero {
            0
        } else if self.bordered_space_scale {
            scale
        } else {
            2
        }
    }

    /// Sets the game's font mode: text is smoothed by default only in
    /// [`FontMode::Smooth`], and [`FontMode::Retro`] draws picture text on the
    /// logical layer.
    pub fn set_font_mode(&mut self, mode: FontMode) {
        if self.font_mode != mode {
            self.font_mode = mode;
            self.touch();
        }
    }

    /// Sets where the gap between text lines comes from
    /// ([`SystemInfo::line_spacing`](wolf_core::system_info::SystemInfo)).
    pub fn set_line_spacing(&mut self, rule: LineSpacing) {
        if self.line_spacing != rule {
            self.line_spacing = rule;
            self.touch();
        }
    }

    /// Sets the default letter spacing from system variable 157 "Letter Spacing"; a `\-[n]`
    /// code takes off more.
    pub fn set_default_letter_spacing(&mut self, units: i32) {
        self.letter_spacing_units = units;
    }

    /// The default letter spacing in pixels at presentation `scale`: `units * scale / 2`,
    /// truncated toward zero.
    pub fn default_letter_spacing_px(&self, scale: i32) -> i32 {
        self.letter_spacing_units.saturating_mul(scale) / 2
    }

    /// Sets the spacing of message text from system variable 158 "Line
    /// Spacing", which the layout reads as it breaks a line.
    pub fn set_message_spacing(&mut self, units: i32) {
        if self.message_spacing != units {
            self.message_spacing = units;
            self.touch();
        }
    }

    /// The default spacing of message text in units, for [`Self::line_spacing_px`]: system variable
    /// 158, or `fixed` where the game's build is not confirmed.
    pub fn message_line_spacing(&self, fixed: i32) -> i32 {
        self.line_spacing.message_units(fixed, self.message_spacing)
    }

    /// The pixels a line break adds for a spacing of `units` (the message
    /// default or the choice separation) in a window drawn `scale` times
    /// larger than the frame the text is laid out on ([`LineSpacing::pixels`]).
    pub fn line_spacing_px(&self, units: i32, scale: i32) -> i32 {
        self.line_spacing.pixels(units, scale)
    }

    /// The gap a choice window's `units` of row separation (system variable
    /// 159) leaves between rows at `scale`; `legacy_tile` is the tile size of
    /// a window sized from it ([`LineSpacing::choice_pixels`]).
    pub fn choice_spacing_px(&self, units: i32, scale: i32, legacy_tile: Option<i32>) -> i32 {
        self.line_spacing.choice_pixels(units, scale, legacy_tile)
    }

    /// [`Self::line_spacing_px`] for a `\space` override
    /// ([`LineSpacing::override_pixels`]).
    pub fn line_spacing_override_px(&self, units: i32, scale: i32) -> i32 {
        self.line_spacing.override_pixels(units, scale)
    }

    /// Sets how picture text is rasterised on the logical layer.
    pub fn set_picture_text(&self, mode: PictureText) {
        if self.picture_text.get() != mode {
            self.picture_text.set(mode);
            self.strike_cache.borrow_mut().clear();
            self.touch();
        }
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

    /// Runs `layout`, which measures text at presentation `scale`: the pre-2.20
    /// space rounding only applies at scale 1.
    pub fn with_layout_scale<R>(&self, scale: i32, layout: impl FnOnce() -> R) -> R {
        let before = self.half_round_layer.replace(scale <= 1);
        let result = layout();
        self.half_round_layer.set(before);
        result
    }

    /// Runs `draw`, which lays out and draws text on the logical layer, and
    /// returns its glyphs unpainted, for [`Self::draw_enlarged`].
    pub fn defer_glyphs(&self, draw: impl FnOnce()) -> Vec<DeferredGlyph> {
        self.defer_glyphs_into(Vec::new(), draw)
    }

    /// [`Self::defer_glyphs`] keeping the glyphs in `kept` (emptied first), so a caller that
    /// hands back the list of the frame before reuses its allocation.
    pub fn defer_glyphs_into(
        &self,
        mut kept: Vec<DeferredGlyph>,
        draw: impl FnOnce(),
    ) -> Vec<DeferredGlyph> {
        kept.clear();
        let before = self.deferred.replace(Some(kept));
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
        self.on_logical_layer(|| {
            for pass in 0..3 {
                for glyph in glyphs {
                    self.draw_enlarged_pass(dest, glyph, pass, (block, distance));
                }
            }
        });
    }

    /// Pass `pass` of [`Self::draw_enlarged`] for `glyph`: its shadow (0), its border (1) or its
    /// face (2); nothing when it has no shadow or border.
    fn draw_enlarged_pass(
        &self,
        dest: &mut FrameBuffer,
        glyph: &DeferredGlyph,
        pass: u8,
        (block, distance): (i32, i32),
    ) {
        let alpha = |color: Color, paint: &GlyphPaint| Color {
            a: u8::try_from((u32::from(color.a) * u32::from(paint.color.a) + 127) / 255)
                .unwrap_or(u8::MAX),
            ..color
        };
        let (slot, c, size) = (glyph.slot, glyph.c, glyph.size);
        let paint = &glyph.paint;
        let (width, color, shift) = match (pass, paint.shadow, paint.border) {
            (0, Some(color), _) => (0, alpha(color, paint), distance),
            (1, _, Some((width, color))) if width > 0 => {
                (width.min(MAX_BORDER_WIDTH), alpha(color, paint), 0)
            }
            (2, ..) => (0, paint.color, 0),
            _ => return,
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

    /// The strike glyph for `c` at `size` when the logical layer asks for
    /// strikes and the font has one.
    fn strike_raster(
        &self,
        used: usize,
        face: &FontFace,
        c: char,
        size: i32,
    ) -> Option<Arc<StrikeRaster>> {
        if !self.on_logical_layer.get()
            || !matches!(self.picture_text.get(), PictureText::Strike { .. })
        {
            return None;
        }
        self.strike_glyph(used, face, c, size)
    }

    /// The strike glyph for `c` of the `size`-pixel strike, if the font has one, cached.
    fn strike_glyph(
        &self,
        used: usize,
        face: &FontFace,
        c: char,
        size: i32,
    ) -> Option<Arc<StrikeRaster>> {
        let key = (used, c, size, 0, 0, false);
        if let Some(found) = self.strike_cache.borrow().get(&key) {
            return found.clone();
        }
        let built = (|| {
            let strikes = self.strikes_at(used)?;
            let ppem = u8::try_from(size).ok()?;
            // Only the logical layer reads this advance; screen text moves by the outline's.
            let advance_from = match self.picture_text.get() {
                PictureText::Strike { advance_from, .. } => advance_from,
                PictureText::Vector { .. } => 0,
            };
            let id = face.glyph_index(c);
            let glyph = strikes.glyph(ppem, id)?;
            let (ascender, descender) = strikes.line_metrics(ppem)?;
            let advance = strikes
                .glyph(ppem.max(advance_from), id)
                .map_or(glyph.advance, |glyph| glyph.advance);
            Some(Arc::new(StrikeRaster {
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

    /// Whether a loaded font, the fallback included, has a glyph for `c`. A deferred fallback
    /// font is read if no font before it has the glyph.
    pub fn covers(&self, c: char) -> bool {
        self.face(0, c).is_some()
    }

    /// [`Self::covers`] without reading a deferred fallback font: one not read yet counts as
    /// lacking `c`. For deciding which fallback fonts to register.
    pub fn covers_held(&self, c: char) -> bool {
        Self::searched(0)
            .filter_map(|place| self.held_face(place))
            .any(|face| face.has_glyph(c))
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

    /// The first fallback face (the fallback font, then the symbol and the Hangul fallbacks) that
    /// has a glyph for `c`, never a slot's font: the plain device faces behind the game's own,
    /// for text outside the game (the developer panel) that should not take the look of a
    /// decorative game font.
    pub fn fallback_face(&self, c: char) -> Option<&FontFace> {
        [FALLBACK, SYMBOL_FALLBACK, HANGUL_FALLBACK]
            .into_iter()
            .filter_map(|s| self.font_at(s))
            .find(|face| face.has_glyph(c))
    }

    /// The face that draws `c` for `slot`, as [`Self::drawing_font`] finds it: the slot's own
    /// font if it has the glyph, else the first loaded font that does, the fallbacks last.
    pub fn glyph_face(&self, slot: usize, c: char) -> Option<&FontFace> {
        self.face(slot, c).map(|(_, face)| face)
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
        if self.shadow != value {
            self.shadow = value;
            self.touch();
        }
    }

    /// Sets system variable 125 "Font Thickness": the rasterized glyphs are thickened by
    /// [`Self::thickness_dilation`] of it and, from 6, the primary font is emboldened, so the
    /// glyphs kept for the old value are dropped.
    pub fn set_thickness_variable(&mut self, value: i32) {
        let value = value.clamp(1, 10);
        if self.thickness != value {
            self.thickness = value;
            self.cache.borrow_mut().clear();
            self.touch();
        }
    }

    /// The stem dilation, in pixels per side, of the current font thickness.
    pub fn thickness_dilation(&self) -> f32 {
        dilation_in(&self.stem_dilation, self.thickness)
    }

    /// Sets the colors `\cE` and `\cS` choose from (type 12 "Text Colors").
    pub fn set_palette(&mut self, colors: Vec<Color>) {
        if self.palette != colors {
            self.palette = colors;
            self.touch();
        }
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
        if self.fonts.iter().any(Option::is_some) || self.lazy.iter().any(Deferred::is_registered) {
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
    /// else the first loaded font that does, the fallbacks last. A deferred fallback is read
    /// only when the search reaches it.
    fn face(&self, slot: usize, c: char) -> Option<(usize, &FontFace)> {
        // The missing glyph is the first face's own box (glyph 0), no fallback's: the box of the
        // font beneath, where a stand-in covers it.
        let missing = c == crate::text_layout::MISSING_GLYPH;
        let slot = match beneath(slot) {
            Some(under) if missing && self.fonts[under].is_some() => under,
            _ => slot,
        };
        Self::searched(slot)
            .filter_map(|s| Some((s, self.font_at(s)?)))
            .find(|(_, face)| missing || face.has_glyph(c))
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
        match self.face(slot, c) {
            Some((used, face)) => {
                if let (Some(strike), PictureText::Strike { extra, .. }) = (
                    self.strike_raster(used, face, c, size),
                    self.picture_text.get(),
                ) {
                    return strike.advance.saturating_add(extra);
                }
                let n = self.supersample();
                // The linked face is scaled before its advance is measured.
                let em = self.em_px(used, size) * px(n);
                // GDI's synthetic bold moves the pen further at the size measured: one pixel
                // for TrueType outlines, a 37th of the em for CFF ones.
                let bold = match self.synthetic_bold(used, face) {
                    false => 0,
                    true if face.is_cff() => round_px(em / 37.0),
                    true => 1,
                };
                let rounding = if self.space_advance_half_round
                    && self.half_round_layer.get()
                    && matches!(c, ' ' | '\u{3000}')
                {
                    n / 2
                } else {
                    n / 4
                };
                (round_px(face.advance_width(c, em)) + bold + rounding) / n
            }
            None => bitmap_advance(size),
        }
    }

    /// The pixels per em face `used` is measured and drawn at for a font
    /// `size`: the size, but for a face GDI sizes by a cell shorter than its
    /// em ([`FontFace::gdi_em`]) or a slot's face with a line gap
    /// ([`FontFace::slot_em`]), asked for at `N` times the size as `DxLib`
    /// does; a linked face is also scaled ([`GDI_LINK_SCALE`]).
    fn em_px(&self, used: usize, size: i32) -> f32 {
        let n = px(self.supersample());
        let em = match self.held_face(used) {
            Some(face) if Self::is_slot_font(used) => {
                face.slot_em(size.saturating_mul(self.supersample())) / n
            }
            Some(face) => face.gdi_em(px(size) * n) / n,
            None => px(size),
        };
        em * Self::link_scale(used)
    }

    /// The baseline's distance below the top of a cell of `size` in `face`, the font `used`:
    /// whole pixels, and the supersampled pixels past them.
    fn baseline(&self, used: usize, face: &FontFace, size: i32) -> (i32, u8) {
        let n = self.supersample();
        if Self::is_slot_font(used)
            && let Some(baseline) = face.slot_baseline(size, n)
        {
            let past = u8::try_from(baseline.rem_euclid(n)).unwrap_or(0);
            return (baseline.div_euclid(n), past);
        }
        (ascent(face, size), 0)
    }

    /// Whether `face`, the font `used`, is emboldened: the primary font alone, by the
    /// "Font Thickness" variable.
    fn synthetic_bold(&self, used: usize, face: &FontFace) -> bool {
        (used == 0 || Some(used) == beneath(0))
            && self.thickness >= SYNTHETIC_BOLD_THICKNESS
            && face.weight() <= REGULAR_WEIGHT
    }

    /// Whether the font at `place` is created as `DxLib` creates a slot's: the game's four and the
    /// default font.
    fn is_slot_font(place: usize) -> bool {
        !(FONT_SLOTS..DEFAULT_UI).contains(&place)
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
    /// border, then the face. A bordered glyph's shadow is as wide as its border.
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
                (
                    paint
                        .border
                        .map_or(0, |(width, _)| width.min(MAX_BORDER_WIDTH)),
                    paint.smooth,
                    Place::PLAIN,
                ),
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
        let Some((used, face)) = self.face(slot, c) else {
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
        // 1-bit text outside pictures draws the font's strike where it has one, placed on
        // the baseline of the outlines and advancing as they do.
        let strike =
            (!smooth && !self.on_logical_layer.get() && self.font_mode == FontMode::OneBit)
                .then(|| self.strike_glyph(used, face, c, size))
                .flatten();
        // The baseline is the requested font's, so a fallback's glyphs sit on
        // the line of the text around them.
        let (baseline_used, baseline_face) = [slot, 0]
            .into_iter()
            .find_map(|s| Some((s, self.fonts.get(s)?.as_deref()?)))
            .unwrap_or((used, face));
        let (baseline, drop) = self.baseline(baseline_used, baseline_face, size);
        let (grown, outline);
        let raster: &Raster = match &strike {
            Some(strike) if grow == 0 => &strike.raster,
            Some(strike) => {
                grown = strike.raster.dilated(grow);
                &grown
            }
            None => {
                outline = self.raster(used, face, c, size, (grow, drop, smooth));
                &outline
            }
        };
        let left = x.saturating_add(raster.xmin);
        let top = y
            .saturating_add(baseline)
            .saturating_sub(raster.ymin)
            .saturating_sub(to_i32_usize(raster.height));
        let threshold = if self.on_logical_layer.get() {
            self.picture_text.get().threshold()
        } else {
            DEFAULT_THRESHOLD
        };
        if smooth {
            paint_smooth(dest, raster, (left, top), color, place);
        } else {
            paint_raster(dest, raster, (left, top), (grow, color, threshold), place);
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

    /// `c` rasterized at `size` by font `used`, grown by `grow` pixels (as smoothed text grows
    /// when `smooth`) and drawn `drop` supersampled pixels below the pixel grid, kept for the
    /// next frame.
    fn raster(
        &self,
        used: usize,
        face: &FontFace,
        c: char,
        size: i32,
        (grow, drop, smooth): (u8, u8, bool),
    ) -> Arc<Raster> {
        let blended = blended_rows(grow).filter(|_| smooth);
        self.cache.borrow_mut().get_or_insert_with(
            (used, c, size, grow, drop, blended.is_some()),
            || {
                // A linked face is drawn as large as it is measured ([`GDI_LINK_SCALE`]).
                let em = self.em_px(used, size);
                let bold = self.synthetic_bold(used, face);
                let mut plain = if bold && !face.is_cff() {
                    self.emboldened_truetype(face, c, em, drop)
                } else {
                    let drop = f32::from(drop) / px(self.supersample());
                    let n = self.supersample();
                    Raster::new(face.rasterize_placed(c, em, self.hinting, drop, n))
                };
                let dilation = self.thickness_dilation();
                if dilation > 0.0 && plain.width > 0 && plain.height > 0 {
                    plain = plain.thickened(dilation);
                }
                if bold && face.is_cff() && plain.width > 0 && plain.height > 0 {
                    // GDI widens CFF ink by `(em + 10) / 37 + 1` supersampled pixels.
                    let n = self.supersample();
                    let em = round_px(em * px(n));
                    let extra = em.saturating_add(10) / 37 + 1;
                    plain = plain.widened(px(extra) / (2.0 * px(n)));
                }
                match blended {
                    _ if grow == 0 => plain,
                    Some(rows) => plain.blended(grow, rows),
                    None => plain.dilated(grow),
                }
            },
        )
    }

    /// `c` of a `TrueType` face at `em` pixels per em, emboldened as GDI does it at the
    /// supersampled em `E`: the outline is drawn at `E - E / 51` and its ink grows `E / 51`
    /// supersampled pixels upward and one more than that rightward.
    fn emboldened_truetype(&self, face: &FontFace, c: char, em: f32, drop: u8) -> Raster {
        let n = self.supersample();
        let full = round_px(em * px(n));
        let grow = full / 51;
        let glyph = face.rasterize_with(c, px(full.saturating_sub(grow)), self.hinting);
        let mut plain = Raster::new(glyph);
        plain.ymin = plain.ymin.saturating_sub(i32::from(drop));
        if plain.width == 0 || plain.height == 0 {
            return plain;
        }
        let up = usize::try_from(grow).unwrap_or(0);
        plain.smeared_down(up + 1, up, n)
    }

    /// Draws `text` on one line in the primary font at `size`, its top-left
    /// at `at`, each character moving the pen by its advance.
    pub fn draw_text(
        &self,
        dest: &mut FrameBuffer,
        at: (i32, i32),
        text: &str,
        size: i32,
        color: Color,
    ) {
        self.draw_text_in_slot(dest, at, 0, text, size, color);
    }

    /// [`Self::draw_text`] in the font of `slot`.
    pub fn draw_text_in_slot(
        &self,
        dest: &mut FrameBuffer,
        (x, y): (i32, i32),
        slot: usize,
        text: &str,
        size: i32,
        color: Color,
    ) {
        let mut pen = x;
        for c in text.chars() {
            self.draw_glyph(dest, (pen, y), slot, c, size, color);
            pen = pen.saturating_add(self.advance(slot, c, size));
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

/// The baseline's distance below the top of a cell of `size`: GDI's
/// ([`FontFace::gdi_ascent`]), else for a face without an `OS/2` table the
/// font's ascent, scaled so ascent and descent together span the cell.
fn ascent(face: &FontFace, size: i32) -> i32 {
    if let Some(ascent) = face.gdi_ascent(size) {
        return ascent;
    }
    let size_px = px(size);
    match face.line_ascent_descent(size_px) {
        (ascent, descent) if ascent > descent => round_px(ascent * size_px / (ascent - descent)),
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
mod tests;
