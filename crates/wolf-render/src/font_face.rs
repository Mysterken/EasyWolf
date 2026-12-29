//! One face of a TrueType / OpenType font file: its character map, line metrics and advances read
//! from the file's tables in place, and its glyphs outlined and filled into 8-bit coverage when they
//! are drawn.
//!
//! The tables are read by `skrifa` (Google Fonts' Fontations; `read-fonts` is its table layer,
//! [`skrifa::raw`]), which parses nothing ahead of time: a face of Android's Noto Sans CJK holds its
//! file and a character map, and a glyph costs only its own outline when it is first drawn. The
//! outlines (TrueType `glyf`, `CFF` and the variable `CFF2` at its default instance) are filled by
//! `zeno` with the nonzero rule, at their exact sub-pixel position on the pixel grid, as the
//! `fontdue` rasterizer this face replaced did: a bitmap's left column is `floor(xmin)` and its
//! bottom row `floor(ymin)` of the scaled outline, and the coverage is the area of the pixel inside
//! it.
//!
//! The metrics are those `ttf-parser` gave `fontdue`, so the text laid out is the same:
//!
//! * the character map is every subtable of `cmap` (formats 0, 4, 6, 10, 12 and 13), a later
//!   subtable's entry replacing an earlier one's for the same character;
//! * the line ascent and descent are `OS/2`'s typographic ones when its `USE_TYPO_METRICS` flag is
//!   set, else `hhea`'s, else (`hhea` zero) `OS/2`'s typographic, else its `usWin` ones;
//! * an advance is `hmtx`'s, scaled to the size without hinting.
//!
//! Outlines are drawn without hinting unless asked ([`Hinting::Embedded`]): the stem dilation of
//! the font thickness ([`crate::typography_constants::STEM_DILATION_LOOKUP`]) was fitted to
//! unhinted outlines against Game.exe's captures, so hinting the outlines needs that table fitted
//! again.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::font_data::FontData;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen};
use skrifa::raw::tables::cmap::Cmap;
use skrifa::raw::tables::gsub::{SingleSubst, SubstitutionSubtables};
use skrifa::raw::tables::name::Name;
use skrifa::raw::tables::os2::{Os2, SelectionFlags};
use skrifa::raw::types::{GlyphId16, Tag};
use skrifa::raw::{FontRef, TableProvider};
use skrifa::{GlyphId, MetadataProvider};
use zeno::{Command, Mask, Vector};

/// How many sizes of hinted outlines a face keeps the hinting state of.
const HINTED_SIZES: usize = 8;

/// Why a face could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceError(pub String);

impl std::fmt::Display for FaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FaceError {}

/// Whether a glyph's outline is fitted to the pixel grid before it is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hinting {
    /// The outline scaled to the size and nothing else (the default).
    #[default]
    None,
    /// The hints the font carries: the TrueType bytecode of a `glyf` font, the stem hints of a
    /// `CFF` one, run for anti-aliased output.
    Embedded,
}

/// A glyph filled into coverage, placed against the pen and the baseline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlyphBitmap {
    /// The bitmap's left column, in pixels right of the pen.
    pub xmin: i32,
    /// The bitmap's bottom row, in pixels above the baseline (negative below it).
    pub ymin: i32,
    /// Columns of `coverage`.
    pub width: usize,
    /// Rows of `coverage`.
    pub height: usize,
    /// How far the glyph moves the pen, in pixels.
    pub advance_width: f32,
    /// `width` x `height` coverage, `0..=255`, top row first.
    pub coverage: Vec<u8>,
}

/// One face of a font file. Cheap to share behind an `Arc`: drawing takes `&self`.
pub struct FontFace {
    bytes: FontData,
    index: u32,
    name: Option<String>,
    /// The horizontal line metrics in font units, and the font's units per em.
    ascender: i16,
    descender: i16,
    units_per_em: f32,
    /// `OS/2` `usWinAscent + usWinDescent`: the cell GDI sizes the font by.
    win_extent: Option<u32>,
    /// `OS/2` `usWinAscent`, `None` without an `OS/2` table.
    win_ascent: Option<u16>,
    /// `OS/2` `usWinDescent`, `None` without an `OS/2` table.
    win_descent: Option<u16>,
    /// `OS/2` `usWeightClass`, 400 without an `OS/2` table.
    weight: u16,
    /// Whether the file holds `CFF ` or `CFF2` outlines.
    is_cff: bool,
    /// The line gap GDI adds to the cell, `None` when it adds none.
    line_gap: Option<LineGap>,
    /// Whether the face has a `VDMX` table, which GDI takes its cell metrics from.
    has_vdmx: bool,
    /// The character map of every `cmap` subtable, by character.
    glyphs: Vec<(char, NonZeroU16)>,
    /// The hinting state of the last sizes drawn hinted, by pixels per em.
    hinters: Mutex<Vec<(u32, HintingInstance)>>,
    /// Where the Japanese letters the face lacks come from.
    japanese: Option<Arc<Japanese>>,
}

/// The face behind another for Japanese letters, loaded by the first letter that needs it.
struct Japanese {
    load: Box<dyn Fn() -> Option<FontFace> + Send + Sync>,
    face: OnceLock<Option<FontFace>>,
    /// The unhinted glyphs drawn, by letter and pixels per em (its bits): a library of
    /// Japanese titles repeats its letters many times over.
    drawn: Mutex<HashMap<(char, u32), GlyphBitmap>>,
    /// The advances asked for, in font units.
    advances: Mutex<HashMap<char, f32>>,
}

/// More distinct glyphs than the titles on a screen hold; the cache starts over when it is full.
const DRAWN_GLYPHS: usize = 2048;

impl Japanese {
    /// `c` of `face` at `px` pixels per em, drawn once and copied afterwards.
    fn glyph(&self, face: &FontFace, c: char, px: f32) -> GlyphBitmap {
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(glyph) = drawn.get(&(c, px.to_bits())) {
            return glyph.clone();
        }
        let glyph = face.rasterize(c, px);
        if drawn.len() >= DRAWN_GLYPHS {
            drawn.clear();
        }
        drawn.insert((c, px.to_bits()), glyph.clone());
        glyph
    }
}

/// Whether Japanese text writes `c`: kana, ideographs, their punctuation and full-width forms,
/// and the stars, shapes and notes a Japanese font draws.
const fn is_japanese(c: char) -> bool {
    matches!(c,
        '\u{25a0}'..='\u{266f}'
        | '\u{3000}'..='\u{30ff}'
        | '\u{31f0}'..='\u{33ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ffef}'
        | '\u{20000}'..='\u{2ffff}')
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontFace")
            .field("name", &self.name)
            .field("index", &self.index)
            .field("glyphs", &self.glyphs.len())
            .finish_non_exhaustive()
    }
}

impl FontFace {
    /// The face `index` of the font file `bytes` (0 for a file of one face, the face's place in a
    /// `.ttc` / `.otc` collection otherwise).
    pub fn from_bytes(bytes: &[u8], index: u32) -> Result<Self, FaceError> {
        Self::from_vec(bytes.to_vec(), index)
    }

    /// [`Self::from_bytes`] keeping `bytes` without a copy.
    pub fn from_vec(bytes: Vec<u8>, index: u32) -> Result<Self, FaceError> {
        Self::from_data(bytes.into(), index)
    }

    /// [`Self::from_bytes`] sharing `bytes`.
    pub fn from_data(bytes: FontData, index: u32) -> Result<Self, FaceError> {
        let font = FontRef::from_index(&bytes, index).map_err(|e| FaceError(e.to_string()))?;
        let units_per_em = font
            .head()
            .map_err(|e| FaceError(e.to_string()))?
            .units_per_em();
        let glyph_count = font
            .maxp()
            .map_err(|e| FaceError(e.to_string()))?
            .num_glyphs();
        let glyphs = character_map(&font, glyph_count)?;
        let os2 = font.os2().ok();
        let (ascender, descender) = line_metrics(&font, os2.as_ref());
        let win_extent = os2.as_ref().and_then(|os2| {
            let extent = u32::from(os2.us_win_ascent()) + u32::from(os2.us_win_descent());
            (extent > 0).then_some(extent)
        });
        let win_ascent = os2.as_ref().map(Os2::us_win_ascent);
        let win_descent = os2.as_ref().map(Os2::us_win_descent);
        let name = font.name().ok().and_then(|name| full_name(&name));
        let line_gap = win_extent.and_then(|extent| {
            let hhea = font.hhea().ok()?;
            let excess = i64::from(hhea.line_gap().to_i16())
                - (i64::from(extent)
                    - (i64::from(hhea.ascender().to_i16()) - i64::from(hhea.descender().to_i16())));
            (excess > 0).then(|| LineGap {
                excess,
                extent: i64::from(extent),
                units_per_em: i64::from(units_per_em.max(1)),
                win_ascent: i64::from(win_ascent.unwrap_or_default()),
            })
        });
        let weight = os2.as_ref().map_or(400, Os2::us_weight_class);
        let is_cff = [*b"CFF ", *b"CFF2"]
            .iter()
            .any(|tag| font.table_data(Tag::new(tag)).is_some());
        Ok(Self {
            is_cff,
            index,
            name,
            ascender,
            descender,
            units_per_em: f32::from(units_per_em.max(1)),
            win_extent,
            win_ascent,
            win_descent,
            weight,
            line_gap,
            has_vdmx: font.table_data(Tag::new(b"VDMX")).is_some(),
            glyphs,
            hinters: Mutex::new(Vec::new()),
            japanese: None,
            bytes,
        })
    }

    /// This face with the Japanese letters it lacks drawn by the face `load` gives, asked for
    /// once, when the first such letter is measured or drawn. The lines keep this face's
    /// metrics. `load` giving none leaves the face as it is.
    #[must_use]
    pub fn with_japanese_fallback(
        mut self,
        load: impl Fn() -> Option<Self> + Send + Sync + 'static,
    ) -> Self {
        self.japanese = Some(Arc::new(Japanese {
            load: Box::new(load),
            face: OnceLock::new(),
            drawn: Mutex::new(HashMap::new()),
            advances: Mutex::new(HashMap::new()),
        }));
        self
    }

    /// The Japanese face, when it is what draws `c`.
    fn japanese_for(&self, c: char) -> Option<&Self> {
        let japanese = self.japanese.as_ref()?;
        if !is_japanese(c) || self.glyph_index(c) != 0 {
            return None;
        }
        japanese
            .face
            .get_or_init(|| (japanese.load)())
            .as_ref()
            .filter(|face| face.glyph_index(c) != 0)
    }

    /// The file the face is parsed from.
    pub(crate) fn data(&self) -> FontData {
        self.bytes.clone()
    }

    /// This face with its printable ASCII drawn by the half-width forms its `hwid` feature
    /// names, where it has them; the file's bytes are shared, not copied.
    pub(crate) fn with_half_width_latin(&self) -> Self {
        let mut glyphs = self.glyphs.clone();
        if let Some(font) = self.font() {
            for (c, glyph) in &mut glyphs {
                if (' '..='~').contains(c)
                    && let Some(half) = half_width_form(&font, glyph.get())
                {
                    *glyph = half;
                }
            }
        }
        Self {
            bytes: self.bytes.clone(),
            name: self.name.clone(),
            glyphs,
            hinters: Mutex::new(Vec::new()),
            japanese: self.japanese.clone(),
            ..*self
        }
    }

    /// The face read from its bytes: a table directory, nothing parsed beyond it.
    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.bytes, self.index).ok()
    }

    /// The name the face gives itself (name ID 4, its first Unicode record).
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The weight the face gives itself (`OS/2` `usWeightClass`, 400 without the table).
    pub(crate) fn weight(&self) -> u16 {
        self.weight
    }

    /// Whether the face has OpenType `CFF` outlines, which GDI emboldens sideways only.
    pub(crate) fn is_cff(&self) -> bool {
        self.is_cff
    }

    /// The ascent (positive) and descent (negative) of the face's horizontal lines scaled to `px`
    /// pixels per em.
    pub fn line_ascent_descent(&self, px: f32) -> (f32, f32) {
        let scale = px / self.units_per_em;
        (
            f32::from(self.ascender) * scale,
            f32::from(self.descender) * scale,
        )
    }

    /// The baseline's distance below the top of a cell of `size` as the game draws it.
    /// `None` without an `OS/2` table.
    ///
    /// A face whose cell has no internal leading (`usWinAscent + usWinDescent` not above the units
    /// per em) puts it at `size` less `usWinDescent` scaled to a `size` pixel em and rounded. A
    /// face with internal leading is made again by `DxLib` at a size that restores the em, its
    /// glyphs placed from that cell's ascent, and the text is drawn up by half of the height that
    /// added (`FontAddHeight >> 1`): the baseline is
    /// `round(size * usWinAscent / upem)` less half of
    /// `round(size * (usWinAscent + usWinDescent) / upem) - size`.
    pub(crate) fn gdi_ascent(&self, size: i32) -> Option<i32> {
        let win_asc = f32::from(self.win_ascent?);
        let win_desc = f32::from(self.win_descent?);
        // A text size is far below the 2^24 an `f32` holds exactly, and the scaled metrics
        // saturate in the casts.
        #[allow(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation
        )]
        let scaled = |units: f32| (units * (size.max(1) as f32) / self.units_per_em).round() as i32;
        if win_asc + win_desc > self.units_per_em {
            let font_add_height = scaled(win_asc + win_desc).saturating_sub(size).max(0);
            Some(scaled(win_asc).saturating_sub(font_add_height / 2))
        } else {
            Some(size.saturating_sub(scaled(win_desc)))
        }
    }

    /// The pixels per em GDI gives this face when the game asks for a cell
    /// `height` pixels tall (a positive `lfHeight`): the cell is the face's
    /// `usWinAscent + usWinDescent`, so a face whose cell is shorter than its
    /// em (the sum below the units per em) is drawn larger than `height`
    /// (`round(height * upem / sum)`). Game.exe then measures the face's
    /// internal leading and, only when it is positive, asks again for a
    /// height that restores the em to the size asked: a face with none is
    /// left as GDI sized it, and one with a taller cell is drawn at `height`.
    pub fn gdi_em(&self, height: f32) -> f32 {
        match self.win_extent {
            // `extent` is at most 2 * 65535: exact in an `f32`.
            #[allow(clippy::cast_precision_loss)]
            Some(extent) if (extent as f32) < self.units_per_em => {
                (height * self.units_per_em / extent as f32).round()
            }
            _ => height,
        }
    }

    /// [`Self::gdi_em`] of a font the game asks for by name: a face with leading (a line
    /// gap, or a Windows cell taller than its em) is asked for again, taller ([`LineGap`]).
    /// The second height is a whole number of rows, so the em may come out under `height`.
    pub(crate) fn slot_em(&self, height: i32) -> f32 {
        // A supersampled text size is far below the 2^24 an `f32` holds exactly.
        #[allow(clippy::as_conversions, clippy::cast_precision_loss)]
        match self.line_gap.or_else(|| self.internal_leading()) {
            Some(gap) => gap.cell(i64::from(height)).em as f32,
            None => self.gdi_em(height as f32),
        }
    }

    /// The face with no line gap, so none is added to a size asked for.
    pub(crate) fn without_line_gap(mut self) -> Self {
        self.line_gap = None;
        self
    }

    /// A face without a line gap whose Windows cell is taller than its em, as the
    /// [`LineGap`] of no excess.
    fn internal_leading(&self) -> Option<LineGap> {
        let extent = i64::from(self.win_extent?);
        // An `OS/2` table's units per em is a whole number of at most 65535.
        #[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
        let units_per_em = self.units_per_em as i64;
        (extent > units_per_em).then(|| LineGap {
            excess: 0,
            extent,
            units_per_em,
            win_ascent: i64::from(self.win_ascent.unwrap_or_default()),
        })
    }

    /// The baseline of a font the game asks for by name, below the top of a cell of `size`,
    /// in pixels `supersample` times smaller than the logical ones: `DxLib` draws glyphs on
    /// that grid and averages it, so the baseline may fall between two logical pixels. A face
    /// with internal leading or a line gap is measured as [`Self::retried_baseline`] does;
    /// any other, and one with a `VDMX` table, on a whole pixel.
    pub(crate) fn slot_baseline(&self, size: i32, supersample: i32) -> Option<i32> {
        let (size, supersample) = (size.max(1), supersample.max(1));
        if !self.has_vdmx
            && let Some(baseline) = self.retried_baseline(size, supersample)
        {
            return Some(baseline);
        }
        match self.line_gap {
            Some(gap) => Some(gap.baseline(i64::from(size), i64::from(supersample))),
            None => self.gdi_ascent(size),
        }
        .map(|baseline| baseline.saturating_mul(supersample))
    }

    /// `DxLib`'s two font requests, with GDI's cell metrics (`usWinAscent` and
    /// `usWinDescent` scaled so that their sum is the height asked, each rounded): a first
    /// font of `H = size x supersample` rows; when it has internal or external leading, a
    /// second one `trunc(H / (1 - leading / height))` rows tall in `f32`. The baseline is the
    /// second ascent less half of the added logical rows. `None` without leading.
    fn retried_baseline(&self, size: i32, supersample: i32) -> Option<i32> {
        let win_asc = i64::from(self.win_ascent?);
        let win_desc = i64::from(self.win_descent?);
        let extent = i64::from(self.win_extent?);
        // An `OS/2` table's units per em is a whole number of at most 65535.
        #[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
        let units_per_em = self.units_per_em as i64;
        let height = i64::from(size).saturating_mul(i64::from(supersample));
        let excess = self.line_gap.map_or(0, |gap| gap.excess);
        let leading =
            height - rounded(height * units_per_em, extent) + rounded(excess * height, extent);
        let cell = |rows: i64| {
            (
                rounded(rows * win_asc, extent),
                rounded(rows * win_desc, extent),
            )
        };
        let (ascent, descent) = cell(height);
        let first = ascent + descent;
        if leading <= 0 || leading >= first {
            return None;
        }
        // Heights are far below the 2^24 an `f32` holds exactly.
        #[allow(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation
        )]
        let taller = (height as f32 / (1.0 - leading as f32 / first as f32)) as i64;
        let (ascent, descent) = cell(taller);
        let added = (ascent + descent - first) / i64::from(supersample);
        i32::try_from(ascent - (added >> 1) * i64::from(supersample)).ok()
    }

    /// The glyph index of `c` in the face, 0 if it has none.
    pub fn glyph_index(&self, c: char) -> u16 {
        self.glyphs
            .binary_search_by_key(&c, |&(c, _)| c)
            .map_or(0, |at| self.glyphs[at].1.get())
    }

    /// Whether `c` is drawn by the Japanese fallback face, whose letters are as tall as the pixel
    /// size asked, where a Latin capital is about seven tenths of it.
    pub fn borrows(&self, c: char) -> bool {
        self.japanese_for(c).is_some()
    }

    /// Whether the face has a glyph for `c`: its own, or its Japanese fallback's.
    pub fn has_glyph(&self, c: char) -> bool {
        self.glyph_index(c) != 0 || self.japanese_for(c).is_some()
    }

    /// How far `c` moves the pen at `px` pixels per em, unhinted: the glyph's `hmtx` advance
    /// times `px / units per em`, in `f32` (`skrifa`'s scaled advance is a 16.16 fixed-point
    /// product, up to 1/80 pixel away at the 128 pixels per em text is measured at). The advance
    /// of glyph 0 for a character the face lacks.
    pub fn advance_width(&self, c: char, px: f32) -> f32 {
        if let (Some(face), Some(japanese)) = (self.japanese_for(c), &self.japanese) {
            let mut advances = japanese
                .advances
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let units = *advances.entry(c).or_insert_with(|| face.advance_units(c));
            return units * (px / face.units_per_em);
        }
        self.advance_units(c) * (px / self.units_per_em)
    }

    /// The `hmtx` advance of the face's own glyph for `c`, in font units.
    fn advance_units(&self, c: char) -> f32 {
        let Some(font) = self.font() else {
            return 0.0;
        };
        font.glyph_metrics(Size::unscaled(), LocationRef::default())
            .advance_width(GlyphId::new(u32::from(self.glyph_index(c))))
            .unwrap_or(0.0)
    }

    /// The bytes the face holds: the file and the character map (the hinting state of the sizes
    /// drawn hinted is not counted).
    pub fn held_bytes(&self) -> usize {
        let file = if self.bytes.is_mapped() {
            0
        } else {
            self.bytes.len()
        };
        file + self.glyphs.capacity() * size_of::<(char, NonZeroU16)>()
    }

    /// `c` outlined at `px` pixels per em and filled, unhinted. A character the face lacks is drawn
    /// as glyph 0.
    pub fn rasterize(&self, c: char, px: f32) -> GlyphBitmap {
        self.rasterize_with(c, px, Hinting::None)
    }

    /// [`Self::rasterize`] with the outline hinted as `hinting` asks. A face without hints, or
    /// whose hints fail to run, is drawn unhinted.
    pub fn rasterize_with(&self, c: char, px: f32, hinting: Hinting) -> GlyphBitmap {
        self.rasterize_placed(c, px, hinting, 0.0, 1)
    }

    /// [`Self::rasterize_with`] for game text: the outline moved `drop` pixels down the pixel
    /// grid and, where Game.exe draws the glyph `supersample` times larger and reduces it, moved
    /// sideways to where that puts it ([`reduced_left`]).
    pub(crate) fn rasterize_placed(
        &self,
        c: char,
        px: f32,
        hinting: Hinting,
        drop: f32,
        supersample: i32,
    ) -> GlyphBitmap {
        if let Some(face) = self.japanese_for(c) {
            return match (hinting, &self.japanese) {
                (Hinting::None, Some(japanese)) if drop == 0.0 && supersample == 1 => {
                    japanese.glyph(face, c, px)
                }
                _ => face.rasterize_placed(c, px, hinting, drop, supersample),
            };
        }
        let advance_width = self.advance_width(c, px);
        let mut bitmap = GlyphBitmap {
            advance_width,
            ..GlyphBitmap::default()
        };
        if px <= 0.0 || !px.is_finite() {
            return bitmap;
        }
        let Some(font) = self.font() else {
            return bitmap;
        };
        let outlines = font.outline_glyphs();
        let Some(glyph) = outlines.get(GlyphId::new(u32::from(self.glyph_index(c)))) else {
            return bitmap;
        };
        let mut pen = ZenoPen::default();
        let drawn = match hinting {
            Hinting::Embedded => self.with_hinter(&outlines, px, |instance| {
                glyph
                    .draw(DrawSettings::hinted(instance, false), &mut pen)
                    .is_ok()
            }),
            Hinting::None => None,
        };
        if drawn != Some(true) {
            pen.path.clear();
            let size = DrawSettings::unhinted(Size::new(px), LocationRef::default());
            if glyph.draw(size, &mut pen).is_err() {
                return bitmap;
            }
        }
        if pen.path.is_empty() {
            return bitmap;
        }
        let slide = pen.slide_to_reduced_left(supersample);
        // The pen's path holds moves and lines alone, its curves already cut.
        for command in &mut pen.path {
            if let Command::MoveTo(point) | Command::LineTo(point) = command {
                point.x += slide;
                point.y += drop;
            }
        }
        let (coverage, placement) = Mask::new(&pen.path[..]).render();
        bitmap.xmin = placement.left;
        // The path is drawn y-down: its bottom row is `top + height` rows below the baseline.
        bitmap.ymin = placement
            .top
            .saturating_add(i32::try_from(placement.height).unwrap_or(i32::MAX))
            .saturating_neg();
        bitmap.width = usize::try_from(placement.width).unwrap_or(0);
        bitmap.height = usize::try_from(placement.height).unwrap_or(0);
        bitmap.coverage = coverage;
        bitmap
    }

    /// Runs `draw` with the hinting state of `px` pixels per em, made (and kept, the oldest
    /// dropped) when no state of that size is kept. `None` when the font's hints fail to set up.
    fn with_hinter<R>(
        &self,
        outlines: &skrifa::outline::OutlineGlyphCollection<'_>,
        px: f32,
        draw: impl FnOnce(&HintingInstance) -> R,
    ) -> Option<R> {
        let key = px.to_bits();
        // The kept states are only a cache: one left by a panicking draw is still whole.
        let mut hinters = self.hinters.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = hinters.iter().position(|(size, _)| *size == key) {
            return Some(draw(&hinters[at].1));
        }
        let options = HintingOptions::default();
        let instance =
            HintingInstance::new(outlines, Size::new(px), LocationRef::default(), options).ok()?;
        if hinters.len() >= HINTED_SIZES {
            hinters.remove(0);
        }
        hinters.push((key, instance));
        hinters.last().map(|(_, instance)| draw(instance))
    }
}

/// A face whose `hhea` line gap exceeds what its Windows cell already holds, in font units.
/// GDI reports that excess as external leading, and the game, finding leading, asks for the
/// font again with a height that restores the em, so the face is drawn larger than the size asked.
#[derive(Debug, Clone, Copy)]
struct LineGap {
    /// The line gap the Windows cell does not already hold.
    excess: i64,
    /// `usWinAscent + usWinDescent`, above 0.
    extent: i64,
    units_per_em: i64,
    win_ascent: i64,
}

/// The font GDI makes for a face with a [`LineGap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    /// Pixels per em.
    em: i64,
    /// The rows the second request added to the height.
    added: i64,
}

/// `value / divisor` rounded to the nearest, halves up, as GDI rounds. Both are positive.
fn rounded(value: i64, divisor: i64) -> i64 {
    (value + divisor / 2) / divisor
}

impl LineGap {
    /// The font made for a cell `height` pixels tall.
    fn cell(self, height: i64) -> Cell {
        let first_em = rounded(height * self.units_per_em, self.extent);
        let leading = (height - first_em) + rounded(self.excess * height, self.extent);
        let taller = if leading > 0 && leading < height {
            height * height / (height - leading)
        } else {
            height
        };
        Cell {
            em: rounded(taller * self.units_per_em, self.extent),
            added: taller - height,
        }
    }

    /// The baseline's distance below the cell's top at `size`, the font made at `supersample`
    /// times the size: the scaled `usWinAscent` less half of the added height.
    fn baseline(self, size: i64, supersample: i64) -> i32 {
        let cell = self.cell(size.saturating_mul(supersample));
        let ascent = rounded(cell.em * self.win_ascent, supersample * self.units_per_em);
        let baseline = ascent - ((cell.added / supersample) >> 1);
        i32::try_from(baseline).unwrap_or(i32::MAX)
    }
}

/// The glyph the `hwid` feature of `font` puts in the place of `glyph`, by a single
/// substitution; `None` when it names none.
fn half_width_form(font: &FontRef<'_>, glyph: u16) -> Option<NonZeroU16> {
    let gsub = font.gsub().ok()?;
    let features = gsub.feature_list().ok()?;
    let lookups = gsub.lookup_list().ok()?;
    let id = GlyphId16::new(glyph);
    features
        .feature_records()
        .iter()
        .filter(|record| record.feature_tag() == Tag::new(b"hwid"))
        .filter_map(|record| record.feature(features.offset_data()).ok())
        .flat_map(|feature| feature.lookup_list_indices().iter())
        .filter_map(|index| lookups.lookups().get(usize::from(index.get())).ok())
        .filter_map(|lookup| match lookup.subtables() {
            Ok(SubstitutionSubtables::Single(subtables)) => Some(subtables),
            _ => None,
        })
        .find_map(|subtables| {
            subtables.iter().flatten().find_map(|subtable| {
                let half = match subtable {
                    SingleSubst::Format1(table) => {
                        table.coverage().ok()?.get(id)?;
                        glyph.wrapping_add_signed(table.delta_glyph_id())
                    }
                    SingleSubst::Format2(table) => {
                        let at = table.coverage().ok()?.get(id)?;
                        table
                            .substitute_glyph_ids()
                            .get(usize::try_from(at).ok()?)?
                            .get()
                            .to_u16()
                    }
                    // Glyph ids past 16 bits, which no font here has.
                    _ => return None,
                };
                NonZeroU16::new(half)
            })
        })
}

/// The character map of every subtable of the face's `cmap`, sorted by character, a later
/// subtable's entry replacing an earlier one's. A face whose map names a glyph past its last is
/// refused.
fn character_map(
    font: &FontRef<'_>,
    glyph_count: u16,
) -> Result<Vec<(char, NonZeroU16)>, FaceError> {
    let mut glyphs: Vec<(char, NonZeroU16)> = Vec::new();
    if let Ok(cmap) = font.cmap() {
        collect_subtables(&cmap, &mut glyphs);
    }
    // A stable sort keeps the subtables' order within a character: the last entry wins.
    glyphs.sort_by_key(|&(c, _)| c);
    let mut unique: Vec<(char, NonZeroU16)> = Vec::with_capacity(glyphs.len());
    for entry in glyphs {
        match unique.last_mut() {
            Some(last) if last.0 == entry.0 => *last = entry,
            _ => unique.push(entry),
        }
    }
    if unique.iter().any(|(_, glyph)| glyph.get() >= glyph_count) {
        return Err(FaceError(
            "Attempted to map a codepoint out of bounds.".to_owned(),
        ));
    }
    Ok(unique)
}

fn collect_subtables(cmap: &Cmap<'_>, glyphs: &mut Vec<(char, NonZeroU16)>) {
    let data = cmap.offset_data();
    for record in cmap.encoding_records() {
        let Ok(subtable) = record.subtable(data) else {
            continue;
        };
        for (codepoint, glyph) in subtable.iter() {
            if let (Some(c), Ok(glyph)) = (char::from_u32(codepoint), u16::try_from(glyph.to_u32()))
                && let Some(glyph) = NonZeroU16::new(glyph)
            {
                glyphs.push((c, glyph));
            }
        }
    }
}

/// The face's ascender and descender in font units (see the module documentation).
fn line_metrics(font: &FontRef<'_>, os2: Option<&Os2<'_>>) -> (i16, i16) {
    if let Some(os2) = os2
        && os2.version() >= 4
        && os2
            .fs_selection()
            .contains(SelectionFlags::USE_TYPO_METRICS)
    {
        return (os2.s_typo_ascender(), os2.s_typo_descender());
    }
    let (mut ascender, mut descender) = font.hhea().map_or((0, 0), |hhea| {
        (hhea.ascender().to_i16(), hhea.descender().to_i16())
    });
    if let Some(os2) = os2 {
        if ascender == 0 {
            ascender = match os2.s_typo_ascender() {
                0 => i16::try_from(os2.us_win_ascent()).unwrap_or(i16::MAX),
                typo => typo,
            };
        }
        if descender == 0 {
            descender = match os2.s_typo_descender() {
                // `usWinDescent` is a positive distance below the baseline.
                0 => i16::try_from(os2.us_win_descent()).map_or(i16::MIN, |d| -d),
                typo => typo,
            };
        }
    }
    (ascender, descender)
}

/// The first full name (name ID 4) in a Unicode encoding: platform 0, or Windows' symbol or BMP
/// encodings (UTF-16BE).
fn full_name(name: &Name<'_>) -> Option<String> {
    let data = name.string_data();
    name.name_record()
        .iter()
        .find(|record| {
            record.name_id().to_u16() == 4
                && match record.platform_id() {
                    0 => true,
                    3 => matches!(record.encoding_id(), 0 | 1),
                    _ => false,
                }
        })
        .map(|record| {
            // An offset16 widened: it fits any `usize`.
            let start = usize::try_from(record.string_offset().to_u32()).unwrap_or(usize::MAX);
            let bytes = data
                .as_bytes()
                .get(start..start.saturating_add(usize::from(record.length())))
                .unwrap_or_default();
            char::decode_utf16(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_be_bytes(pair)),
            )
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
        })
}

/// How far a flattened curve may stray from the true one, in pixels. `zeno` flattens curves to
/// within a quarter (quadratic) or half (cubic) of a pixel, which shaves visible coverage off the
/// rounds of a glyph at dialogue sizes; the pen flattens them itself, finer than the 1/64-pixel
/// grid the outline's points sit on, and hands `zeno` only lines, whose coverage it computes
/// exactly.
const FLATNESS: f32 = 1.0 / 64.0;

/// The most lines one curve is cut into.
const MAX_CURVE_LINES: f32 = 256.0;

/// The pixel a glyph's left column lands on when its bitmap starts `origin` supersampled pixels
/// right of the pen: the bitmap is reduced from its own left edge and placed at the nearest
/// quarter-biased whole pixel, so the fraction of the left bearing is rounded away. A glyph
/// reaching left of the pen rounds down too, not toward the pen.
pub(crate) fn reduced_left(origin: i32, supersample: i32) -> i32 {
    origin
        .saturating_add(supersample / 4)
        .div_euclid(supersample)
}

/// Collects an outline as a `zeno` path of lines, y-down (the outline is y-up).
#[derive(Default)]
struct ZenoPen {
    path: Vec<Command>,
    /// Where the pen is, y-down.
    at: Vector,
}

impl ZenoPen {
    /// How far right to move the path, in pixels, so that its left edge
    /// lands on the pixel [`reduced_left`] gives for its supersampled column; 0 when the glyph is not supersampled.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "glyph coordinates are a few thousand pixels at most"
    )]
    fn slide_to_reduced_left(&self, supersample: i32) -> f32 {
        let left = self
            .path
            .iter()
            .filter_map(|command| match command {
                Command::MoveTo(point) | Command::LineTo(point) => Some(point.x),
                _ => None,
            })
            .reduce(f32::min);
        match left {
            Some(left) if supersample > 1 => {
                let n = supersample as f32;
                let origin = (left * n).floor() as i32;
                reduced_left(origin, supersample) as f32 - left
            }
            _ => 0.0,
        }
    }
}

impl ZenoPen {
    fn line(&mut self, to: Vector) {
        self.path.push(Command::LineTo(to));
        self.at = to;
    }

    /// How many lines a curve whose largest second difference is `bend` is cut into, for an error
    /// of at most [`FLATNESS`]: a curve cut into `n` equal steps of its parameter strays at most
    /// `bend / (8 n²)` from its chords (`bend` is `|p0 - 2 p1 + p2|` times 2 for a quadratic, 6
    /// for a cubic).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn lines_for(bend: f32) -> u32 {
        // In 1.0..=MAX_CURVE_LINES after the clamp: the cast neither truncates nor wraps.
        (bend / (8.0 * FLATNESS))
            .sqrt()
            .ceil()
            .clamp(1.0, MAX_CURVE_LINES) as u32
    }
}

/// `p` with its y flipped (the outline is y-up, the mask y-down).
fn down(x: f32, y: f32) -> Vector {
    Vector::new(x, -y)
}

/// The largest coordinate of `v`, by magnitude.
fn largest(v: Vector) -> f32 {
    v.x.abs().max(v.y.abs())
}

impl OutlinePen for ZenoPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = down(x, y);
        self.path.push(Command::MoveTo(self.at));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.line(down(x, y));
    }

    #[allow(clippy::cast_precision_loss)]
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (p0, p1, p2) = (self.at, down(cx0, cy0), down(x, y));
        let n = Self::lines_for(2.0 * largest(p0 - p1 * 2.0 + p2));
        for step in 1..n {
            // `step` and `n` are at most 256: exact in an `f32`.
            let t = step as f32 / n as f32;
            let u = 1.0 - t;
            self.line(p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t));
        }
        self.line(p2);
    }

    #[allow(clippy::cast_precision_loss)]
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (p0, p1, p2, p3) = (self.at, down(cx0, cy0), down(cx1, cy1), down(x, y));
        let bend = largest(p0 - p1 * 2.0 + p2).max(largest(p1 - p2 * 2.0 + p3));
        let n = Self::lines_for(6.0 * bend);
        for step in 1..n {
            let t = step as f32 / n as f32;
            let u = 1.0 - t;
            self.line(
                p0 * (u * u * u)
                    + p1 * (3.0 * u * u * t)
                    + p2 * (3.0 * u * t * t)
                    + p3 * (t * t * t),
            );
        }
        self.line(p3);
    }

    fn close(&mut self) {
        self.path.push(Command::Close);
    }
}

#[cfg(test)]
mod tests;
