//! A font face that is built when a glyph of it is drawn, with only the glyphs drawn so far.
//!
//! `fontdue::Font::from_bytes` outlines every glyph the font's `cmap` names and keeps all of the
//! outlines: 330 MiB for one face of Android's Noto Sans CJK, 482 MiB for Noto Serif CJK, for a game
//! that draws a few hundred characters. `fontdue` has no setting to stop that, so the face is built
//! from a copy of the file whose `cmap` names only the characters wanted so far (every one with the
//! glyph index the file's own `cmap` gives it): the glyph outlines, metrics and names are the file's
//! own, so what is drawn is the same, and the outlines of the other glyphs are never made.
//!
//! * Whether the face has a glyph for a character, and its name, are answered from the file's tables
//!   (`glyphs`, `name`) without building anything.
//! * Building costs a fixed time whatever it builds (`fontdue` hashes the whole file and sizes its
//!   tables by the glyph count: about 6 ms for Noto Sans CJK), so the first character met of a
//!   script also builds the characters nearly every text of it uses (a [`Block`]: the ASCII
//!   printables, the kana, the 2965 kanji of JIS level 1), and a character met later is built into a
//!   small second face that is folded into the large one when it grows.
//! * The file is patched in place and put back: the directory record of `cmap` points at a new table
//!   appended after the file for the length of one build. The room for it is reserved when the face is
//!   opened, so a build copies no more than the table.

use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fontdue::{Font, FontSettings};
use ttf_parser::Face;

/// How many characters the small face may hold before it is folded into the large one.
const YOUNG_LIMIT: usize = 128;

/// A run of characters the first of which to be drawn brings the rest: nearly every text that
/// draws one of them draws several others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Latin,
    Punctuation,
    Hiragana,
    Katakana,
    Fullwidth,
    /// The kanji of JIS X 0208 level 1, the 2965 that make nearly all of a Japanese text.
    Kanji,
}

impl Block {
    fn of(c: char) -> Option<Self> {
        Some(match u32::from(c) {
            0x20..=0x7e => Self::Latin,
            0x3000..=0x303f => Self::Punctuation,
            0x3040..=0x309f => Self::Hiragana,
            0x30a0..=0x30ff => Self::Katakana,
            0xff00..=0xffef => Self::Fullwidth,
            0x3400..=0x9fff | 0xf900..=0xfaff => Self::Kanji,
            _ => return None,
        })
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    fn chars(self) -> Vec<char> {
        let range = |first: u32, last: u32| (first..=last).filter_map(char::from_u32).collect();
        match self {
            Self::Latin => range(0x20, 0x7e),
            Self::Punctuation => range(0x3000, 0x303f),
            Self::Hiragana => range(0x3040, 0x309f),
            Self::Katakana => range(0x30a0, 0x30ff),
            Self::Fullwidth => range(0xff00, 0xffef),
            Self::Kanji => jis_level1_kanji(),
        }
    }
}

/// The kanji of JIS X 0208 level 1: Shift-JIS `889F` to `9872`, decoded.
fn jis_level1_kanji() -> Vec<char> {
    (0x88u8..=0x98)
        .flat_map(|lead| (0x40u8..=0xfc).map(move |trail| [lead, trail]))
        .filter(|code| code[1] != 0x7f)
        .filter(|&[lead, trail]| (lead, trail) >= (0x88, 0x9f) && (lead, trail) <= (0x98, 0x72))
        .filter_map(|code| {
            let text = wolf_parsers::text::decode_shift_jis(&code);
            let mut chars = text.chars();
            let c = chars.next()?;
            (chars.next().is_none() && c != char::REPLACEMENT_CHARACTER).then_some(c)
        })
        .collect()
}

/// Why a face could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FaceError(pub(crate) String);

/// One face of a font file, built as its glyphs are asked for.
pub(crate) struct LazyFace {
    index: u32,
    name: Option<String>,
    /// The horizontal line metrics in font units, and the font's units per em.
    ascender: i16,
    descender: i16,
    units_per_em: f32,
    /// `OS/2` `usWinAscent + usWinDescent`: the cell GDI sizes the font by.
    win_extent: Option<u32>,
    /// The character map `fontdue` would make of the whole file, by character.
    glyphs: Vec<(char, NonZeroU16)>,
    state: Mutex<State>,
    /// How many builds ran and how long they took (the memory report).
    #[cfg(feature = "mem-stats")]
    stats: Mutex<BuildStats>,
}

/// What building the face cost.
#[cfg(feature = "mem-stats")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuildStats {
    pub builds: u32,
    pub total: std::time::Duration,
    pub worst: std::time::Duration,
}

struct State {
    /// The file, with room after it for a `cmap` table.
    bytes: Vec<u8>,
    /// The file's length: `bytes` is this long between two builds.
    len: usize,
    /// The characters of the large face and of the small one.
    old: Built,
    young: Built,
    /// The [`Block`]s already built into the large face.
    seeded: u8,
}

#[derive(Default)]
struct Built {
    chars: BTreeSet<char>,
    font: Option<Arc<Font>>,
}

impl LazyFace {
    /// The face `index` of the font file `bytes`, nothing outlined.
    pub(crate) fn open(bytes: &[u8], index: u32) -> Result<Self, FaceError> {
        let face = Face::parse(bytes, index).map_err(|e| FaceError(e.to_string()))?;
        let glyph_count = face.number_of_glyphs();
        let mut glyphs: Vec<(char, NonZeroU16)> = Vec::new();
        if let Some(cmap) = face.tables().cmap {
            for subtable in cmap.subtables {
                subtable.codepoints(|codepoint| {
                    if let Some(mapped) = subtable.glyph_index(codepoint)
                        && let Some(mapped) = NonZeroU16::new(mapped.0)
                        && let Some(c) = char::from_u32(codepoint)
                    {
                        glyphs.push((c, mapped));
                    }
                });
            }
        }
        // A later table's entry replaces an earlier one's, as `fontdue` inserts them.
        let mut order: Vec<usize> = (0..glyphs.len()).collect();
        order.sort_by_key(|&at| (glyphs[at].0, at));
        let mut unique: Vec<(char, NonZeroU16)> = Vec::with_capacity(glyphs.len());
        for at in order {
            match unique.last_mut() {
                Some(last) if last.0 == glyphs[at].0 => *last = glyphs[at],
                _ => unique.push(glyphs[at]),
            }
        }
        if unique.iter().any(|(_, glyph)| glyph.get() >= glyph_count) {
            return Err(FaceError(
                "Attempted to map a codepoint out of bounds.".to_owned(),
            ));
        }
        // Room for the longest `cmap` a build writes: the header and one group per character.
        let mut owned =
            Vec::with_capacity(bytes.len() + CMAP_FIXED + CMAP_GROUP * unique.len() + 4);
        owned.extend_from_slice(bytes);
        Ok(Self {
            index,
            name: family_name(&face),
            ascender: face.ascender(),
            descender: face.descender(),
            units_per_em: f32::from(face.units_per_em()),
            win_extent: face.tables().os2.and_then(|os2| {
                let ascent = i32::from(os2.windows_ascender());
                // `windows_descender` is `usWinDescent` negated.
                let extent = ascent.checked_sub(i32::from(os2.windows_descender()))?;
                u32::try_from(extent).ok().filter(|&extent| extent > 0)
            }),
            glyphs: unique,
            #[cfg(feature = "mem-stats")]
            stats: Mutex::default(),
            state: Mutex::new(State {
                len: bytes.len(),
                bytes: owned,
                old: Built::default(),
                young: Built::default(),
                seeded: 0,
            }),
        })
    }

    /// The build state. A build that panicked leaves the sets and fonts consistent (they are
    /// assigned after a build succeeds), so a poisoned lock is taken over, not propagated.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The name the face gives itself (name ID 4), as `fontdue::Font::name`.
    pub(crate) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The ascent and descent of the face's horizontal lines scaled to `px` pixels per em, as
    /// `fontdue::Font::horizontal_line_metrics` gives them.
    pub(crate) fn line_ascent_descent(&self, px: f32) -> Option<(f32, f32)> {
        let scale = px / self.units_per_em;
        Some((
            f32::from(self.ascender) * scale,
            f32::from(self.descender) * scale,
        ))
    }

    /// The pixels per em GDI gives this face when the game asks for a cell
    /// `height` pixels tall (a positive `lfHeight`): the cell is the face's
    /// `usWinAscent + usWinDescent`, so a face whose cell is shorter than its
    /// em (the sum below the units per em) is drawn larger than `height`
    /// (`round(height * upem / sum)`). Game.exe then measures the face's
    /// internal leading and, only when it is positive, asks again for a
    /// height that restores the em to the size asked: a face with none is
    /// left as GDI sized it, and one with a taller cell is drawn at `height`.
    pub(crate) fn gdi_em(&self, height: f32) -> f32 {
        match self.win_extent {
            // `extent` is at most 2 * 32767: exact in an `f32`.
            #[allow(clippy::cast_precision_loss)]
            Some(extent) if (extent as f32) < self.units_per_em => {
                (height * self.units_per_em / extent as f32).round()
            }
            _ => height,
        }
    }

    /// The glyph index of `c` in the face, 0 if it has none: `fontdue::Font::lookup_glyph_index`.
    pub(crate) fn glyph_index(&self, c: char) -> u16 {
        self.glyphs
            .binary_search_by_key(&c, |&(c, _)| c)
            .map_or(0, |at| self.glyphs[at].1.get())
    }

    /// The bytes the face holds: the file, and the characters built.
    #[cfg(feature = "mem-stats")]
    pub(crate) fn held_bytes(&self) -> usize {
        let state = self.lock();
        state.bytes.capacity() + self.glyphs.capacity() * std::mem::size_of::<(char, NonZeroU16)>()
    }

    /// What the builds of the face cost so far.
    #[cfg(feature = "mem-stats")]
    pub(crate) fn build_stats(&self) -> BuildStats {
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many characters the face has built (the large face's and the small one's).
    #[cfg(test)]
    pub(crate) fn built_chars(&self) -> usize {
        let state = self.lock();
        state.old.chars.len() + state.young.chars.len()
    }

    /// A built font that holds the glyph of `c`, building it if no font does yet. `None` for a
    /// character the face lacks.
    pub(crate) fn font_for(&self, c: char) -> Option<Arc<Font>> {
        if self.glyph_index(c) == 0 {
            return None;
        }
        let mut state = self.lock();
        if state.young.chars.contains(&c)
            && let Some(font) = &state.young.font
        {
            return Some(Arc::clone(font));
        }
        if state.old.chars.contains(&c)
            && let Some(font) = &state.old.font
        {
            return Some(Arc::clone(font));
        }
        if let Some(block) = Block::of(c).filter(|block| state.seeded & block.bit() == 0) {
            // The first character of a script: the large face takes the script's usual characters.
            let mut chars: BTreeSet<char> =
                state.old.chars.union(&state.young.chars).copied().collect();
            chars.extend(
                block
                    .chars()
                    .into_iter()
                    .filter(|&seed| self.glyph_index(seed) != 0),
            );
            chars.insert(c);
            let font = self.build(&mut state, &chars)?;
            state.seeded |= block.bit();
            state.old = Built {
                chars,
                font: Some(Arc::clone(&font)),
            };
            state.young = Built::default();
            return Some(font);
        }
        let mut chars = state.young.chars.clone();
        chars.insert(c);
        if chars.len() > YOUNG_LIMIT {
            // Fold the small face into the large one.
            chars.extend(state.old.chars.iter().copied());
            let font = self.build(&mut state, &chars)?;
            state.old = Built {
                chars,
                font: Some(Arc::clone(&font)),
            };
            state.young = Built::default();
            return Some(font);
        }
        let font = self.build(&mut state, &chars)?;
        state.young = Built {
            chars,
            font: Some(Arc::clone(&font)),
        };
        Some(font)
    }

    /// A font of the file whose `cmap` holds `chars` only.
    fn build(&self, state: &mut State, chars: &BTreeSet<char>) -> Option<Arc<Font>> {
        #[cfg(feature = "mem-stats")]
        let started = std::time::Instant::now();
        let font = self.build_font(state, chars);
        #[cfg(feature = "mem-stats")]
        {
            let took = started.elapsed();
            let mut stats = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
            stats.builds += 1;
            stats.total += took;
            stats.worst = stats.worst.max(took);
        }
        font
    }

    fn build_font(&self, state: &mut State, chars: &BTreeSet<char>) -> Option<Arc<Font>> {
        let settings = FontSettings {
            collection_index: self.index,
            // The engine draws characters, never the glyphs only a substitution reaches.
            load_substitutions: false,
            ..FontSettings::default()
        };
        let mapped: Vec<(u32, u16)> = chars
            .iter()
            .map(|&c| (u32::from(c), self.glyph_index(c)))
            .filter(|&(_, glyph)| glyph != 0)
            .collect();
        let record = cmap_record(&state.bytes[..state.len], self.index)?;
        let table = cmap_table(&mapped);
        let file_len = state.len;
        let saved: [u8; 8] = state.bytes[record + 8..record + 16].try_into().ok()?;
        state.bytes.truncate(file_len);
        while !state.bytes.len().is_multiple_of(4) {
            state.bytes.push(0);
        }
        let offset = u32::try_from(state.bytes.len()).ok()?;
        let length = u32::try_from(table.len()).ok()?;
        state.bytes.extend_from_slice(&table);
        state.bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
        state.bytes[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
        let font = Font::from_bytes(&state.bytes[..], settings).ok();
        state.bytes[record + 8..record + 16].copy_from_slice(&saved);
        state.bytes.truncate(file_len);
        font.map(Arc::new)
    }
}

/// The bytes of the header of a `cmap` table with one encoding record, and of its format 12 subtable.
const CMAP_FIXED: usize = 4 + 8 + 16;
/// The bytes of one group of a format 12 subtable.
const CMAP_GROUP: usize = 12;

/// A `cmap` table: one Windows Unicode (3, 10) encoding record and a format 12 subtable mapping
/// `chars`, sorted by code point, to their glyph indices.
fn cmap_table(chars: &[(u32, u16)]) -> Vec<u8> {
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for &(c, glyph) in chars {
        match groups.last_mut() {
            Some((first, last, start_glyph))
                if *last + 1 == c && *start_glyph + (c - *first) == u32::from(glyph) =>
            {
                *last = c;
            }
            _ => groups.push((c, c, u32::from(glyph))),
        }
    }
    let count = u32::try_from(groups.len()).unwrap_or(u32::MAX);
    let mut table = Vec::with_capacity(CMAP_FIXED + CMAP_GROUP * groups.len());
    table.extend(0u16.to_be_bytes()); // version
    table.extend(1u16.to_be_bytes()); // one encoding record
    table.extend(3u16.to_be_bytes()); // platform: Windows
    table.extend(10u16.to_be_bytes()); // encoding: Unicode full repertoire
    table.extend(12u32.to_be_bytes()); // the subtable follows the record
    table.extend(12u16.to_be_bytes()); // format
    table.extend(0u16.to_be_bytes());
    table.extend((16 + count * 12).to_be_bytes()); // subtable length
    table.extend(0u32.to_be_bytes()); // language
    table.extend(count.to_be_bytes());
    for (first, last, glyph) in groups {
        table.extend(first.to_be_bytes());
        table.extend(last.to_be_bytes());
        table.extend(glyph.to_be_bytes());
    }
    table
}

/// Where in `file` the table directory record of `cmap` of face `index` starts.
fn cmap_record(file: &[u8], index: u32) -> Option<usize> {
    let be32 = |at: usize| -> Option<usize> {
        let word: [u8; 4] = file.get(at..at.checked_add(4)?)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(word)).ok()
    };
    let sfnt = if file.starts_with(b"ttcf") {
        let faces = be32(8)?;
        let index = usize::try_from(index).ok().filter(|&i| i < faces)?;
        be32(12 + 4 * index)?
    } else {
        0
    };
    let tables = {
        let pair: [u8; 2] = file.get(sfnt + 4..sfnt + 6)?.try_into().ok()?;
        usize::from(u16::from_be_bytes(pair))
    };
    (0..tables)
        .map(|n| sfnt + 12 + 16 * n)
        .find(|&at| file.get(at..at + 4) == Some(b"cmap".as_slice()))
        .filter(|&at| at + 16 <= file.len())
}

/// The face's full name (name ID 4), as `fontdue` reads it.
fn family_name(face: &Face) -> Option<String> {
    face.names()
        .into_iter()
        .find(|name| name.name_id == 4 && name.is_unicode())
        .map(|name| {
            char::decode_utf16(
                name.name
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_be_bytes(pair)),
            )
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_font::{TestGlyph, synthetic_font_with, synthetic_font_with_tables};
    use fontdue::Font;
    use pretty_assertions::assert_eq;

    /// `count` glyphs for the characters from `first` on, each a box of its own width and depth.
    fn glyphs_from(first: u32, count: u32) -> Vec<TestGlyph> {
        (first..first + count)
            .filter_map(char::from_u32)
            .zip(0u16..)
            .map(|(c, n)| TestGlyph {
                c,
                advance: 400 + (n % 7) * 100,
                bottom: -i16::try_from(n % 5).unwrap() * 50,
            })
            .collect()
    }

    /// A font with ASCII letters, kana, kanji of level 1 and 2, symbols and full-width forms.
    fn mixed_font(name: &str) -> Vec<u8> {
        let mut glyphs = glyphs_from(0x21, 0x5e);
        glyphs.extend(glyphs_from(0x3041, 0x53));
        glyphs.extend(glyphs_from(0xff21, 0x1a));
        glyphs.extend(glyphs_from(0x2714, 3));
        glyphs.extend(glyphs_from(0x25a0, 4));
        // 亜 (level 1) to 熙 and on: 700 kanji of both levels
        glyphs.extend(glyphs_from(0x4e9c, 200));
        glyphs.extend(glyphs_from(0x5800, 500));
        synthetic_font_with(name, &glyphs, 800)
    }

    fn eager(bytes: &[u8], index: u32) -> Font {
        Font::from_bytes(
            bytes,
            FontSettings {
                collection_index: index,
                ..FontSettings::default()
            },
        )
        .unwrap()
    }

    /// The faces `faces` as one `.ttc`.
    fn collection(faces: &[Vec<u8>]) -> Vec<u8> {
        let header = 12 + 4 * faces.len();
        let mut out = b"ttcf".to_vec();
        out.extend(0x0001_0000u32.to_be_bytes());
        out.extend(u32::try_from(faces.len()).unwrap().to_be_bytes());
        let mut base = header;
        for face in faces {
            out.extend(u32::try_from(base).unwrap().to_be_bytes());
            base += face.len();
        }
        let mut base = header;
        for face in faces {
            let mut face = face.clone();
            let tables = usize::from(u16::from_be_bytes([face[4], face[5]]));
            for n in 0..tables {
                let at = 12 + 16 * n + 8;
                let offset = u32::from_be_bytes(face[at..at + 4].try_into().unwrap());
                face[at..at + 4]
                    .copy_from_slice(&(offset + u32::try_from(base).unwrap()).to_be_bytes());
            }
            base += face.len();
            out.extend(face);
        }
        out
    }

    #[test]
    fn opening_a_face_builds_nothing_and_still_answers() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        let reference = eager(&bytes, 0);
        assert_eq!(face.built_chars(), 0);
        assert_eq!(face.name(), reference.name());
        assert_eq!(face.name(), Some("Mixed Face"));
        for c in ['a', 'あ', '漢', '✔', 'Ａ', '\u{1f600}'] {
            let _ = face.glyph_index(c);
        }
        assert!(face.line_ascent_descent(16.0).is_some());
        assert_eq!(face.built_chars(), 0, "nothing was drawn");
    }

    #[test]
    fn coverage_is_the_eager_fonts_for_every_character() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        let reference = eager(&bytes, 0);
        let mut covered = 0;
        for code in 0..0x11_0000u32 {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            assert_eq!(
                face.glyph_index(c),
                reference.lookup_glyph_index(c),
                "U+{code:04X}"
            );
            covered += usize::from(face.glyph_index(c) != 0);
        }
        assert_eq!(covered, 0x5e + 0x53 + 0x1a + 3 + 4 + 200 + 500);
        assert_eq!(face.built_chars(), 0);
    }

    #[test]
    fn a_built_glyph_is_the_eager_fonts_glyph() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        let reference = eager(&bytes, 0);
        // In an order that meets every kind: new scripts, the small face filling up and folding.
        let mut order: Vec<char> = (0x5800..0x5800 + 500).filter_map(char::from_u32).collect();
        order.extend(['あ', 'a', '✔', 'Ａ', '■', '亜']);
        order.extend((0x4e9c..0x4e9c + 200).filter_map(char::from_u32));
        order.extend((0x21..0x7f).filter_map(char::from_u32));
        for c in order {
            let font = face.font_for(c).unwrap_or_else(|| panic!("{c:?}"));
            for px in [12.0, 16.0, 40.0] {
                assert_eq!(
                    font.rasterize(c, px),
                    reference.rasterize(c, px),
                    "{c:?} at {px}"
                );
                assert_eq!(font.metrics(c, px), reference.metrics(c, px));
            }
        }
        assert_eq!(
            face.line_ascent_descent(24.0),
            reference
                .horizontal_line_metrics(24.0)
                .map(|line| (line.ascent, line.descent))
        );
    }

    #[test]
    fn a_character_the_face_lacks_builds_nothing() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        assert!(face.font_for('\u{1f600}').is_none());
        assert!(face.font_for('\u{0}').is_none());
        assert_eq!(face.built_chars(), 0);
    }

    #[test]
    fn the_first_character_of_a_script_brings_the_scripts_usual_ones() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        face.font_for('a').unwrap();
        assert_eq!(face.built_chars(), 0x5e, "the ASCII glyphs the face has");
        face.font_for('あ').unwrap();
        assert_eq!(face.built_chars(), 0x5e + 0x53, "and the kana it has");
        face.font_for('亜').unwrap();
        // Level 1 kanji of the face (the first 200 of its run are all level 1 up to 4eff).
        let level1 = jis_level1_kanji();
        let expected = level1.iter().filter(|&&c| face.glyph_index(c) != 0).count();
        assert!(expected > 100, "{expected}");
        assert_eq!(face.built_chars(), 0x5e + 0x53 + expected);
        // A kanji outside level 1 goes to the small face and costs one glyph.
        let outside = (0x5800..0x6000)
            .filter_map(char::from_u32)
            .find(|c| !level1.contains(c) && face.glyph_index(*c) != 0)
            .unwrap();
        let before = face.built_chars();
        face.font_for(outside).unwrap();
        assert_eq!(face.built_chars(), before + 1);
    }

    #[test]
    fn jis_level_1_is_2965_kanji() {
        let kanji = jis_level1_kanji();
        assert_eq!(kanji.len(), 2965);
        assert_eq!(kanji.first(), Some(&'亜'));
        assert_eq!(kanji.last(), Some(&'腕'));
        assert!(kanji.contains(&'日') && kanji.contains(&'本') && kanji.contains(&'語'));
        let mut sorted = kanji.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 2965, "all different");
    }

    #[test]
    fn every_face_of_a_collection_is_read_from_its_own_directory() {
        let first = mixed_font("First Face");
        let second = synthetic_font_with("Second Face", &glyphs_from(0x41, 8), 700);
        let file = collection(&[first, second]);
        for (index, name) in [(0, "First Face"), (1, "Second Face")] {
            let face = LazyFace::open(&file, index).unwrap();
            let reference = eager(&file, index);
            assert_eq!(face.name(), Some(name));
            for c in ['A', 'H', 'a', 'あ'] {
                assert_eq!(face.glyph_index(c), reference.lookup_glyph_index(c));
                if face.glyph_index(c) != 0 {
                    let font = face.font_for(c).unwrap();
                    assert_eq!(font.rasterize(c, 20.0), reference.rasterize(c, 20.0));
                }
            }
        }
        assert!(LazyFace::open(&file, 2).is_err(), "no third face");
    }

    #[test]
    fn building_leaves_the_file_as_it_was() {
        let bytes = mixed_font("Mixed Face");
        let face = LazyFace::open(&bytes, 0).unwrap();
        for c in ['a', 'あ', '亜', '漢'] {
            let _ = face.font_for(c);
        }
        let state = face.lock();
        assert_eq!(state.bytes, bytes);
    }

    #[test]
    fn bytes_that_are_no_font_are_refused() {
        assert!(LazyFace::open(b"not a font", 0).is_err());
        assert!(LazyFace::open(&[], 0).is_err());
    }

    #[test]
    fn a_character_map_beyond_the_glyphs_is_refused_as_the_eager_font_does() {
        let mut bytes = synthetic_font_with("Broken", &glyphs_from(0x41, 4), 800);
        // maxp's glyph count: 2 glyphs, but the character map names 4.
        let count = u16::from_be_bytes([bytes[4], bytes[5]]);
        let maxp = (0..usize::from(count))
            .map(|n| 12 + 16 * n)
            .find(|&at| &bytes[at..at + 4] == b"maxp")
            .unwrap();
        let offset = usize::try_from(u32::from_be_bytes(
            bytes[maxp + 8..maxp + 12].try_into().unwrap(),
        ))
        .unwrap();
        bytes[offset + 4..offset + 6].copy_from_slice(&2u16.to_be_bytes());
        assert!(Font::from_bytes(&bytes[..], FontSettings::default()).is_err());
        assert!(LazyFace::open(&bytes, 0).is_err());
    }

    /// A face whose `OS/2` table gives `win_ascent + win_descent` (1000 units to the em).
    fn with_win_cell(win_ascent: u16, win_descent: u16) -> LazyFace {
        // Version 0 of the table: 78 bytes, `usWinAscent` at 74 and `usWinDescent` at 76.
        let mut os2 = vec![0u8; 78];
        os2[74..76].copy_from_slice(&win_ascent.to_be_bytes());
        os2[76..78].copy_from_slice(&win_descent.to_be_bytes());
        let bytes =
            synthetic_font_with_tables("Cell", &glyphs_from(0x41, 2), 800, vec![(*b"OS/2", os2)]);
        LazyFace::open(&bytes, 0).unwrap()
    }

    #[test]
    fn gdi_draws_a_face_with_a_short_cell_larger_than_asked() {
        // The pixel font of a reference game: cell 702 + 234 = 936 of 1000.
        let short = with_win_cell(702, 234);
        assert_eq!(short.gdi_em(11.0), 12.0, "11 / 0.936 = 11.75");
        assert_eq!(short.gdi_em(12.0), 13.0, "12.82");
        assert_eq!(short.gdi_em(88.0), 94.0, "at N times the size");
        // A cell as tall as the em, or taller (the leading Game.exe
        // compensates for), keeps the size asked.
        assert_eq!(with_win_cell(800, 200).gdi_em(11.0), 11.0);
        assert_eq!(with_win_cell(900, 300).gdi_em(11.0), 11.0);
        // Without an `OS/2` table there is no cell to read.
        let plain = synthetic_font_with("Plain", &glyphs_from(0x41, 2), 800);
        assert_eq!(LazyFace::open(&plain, 0).unwrap().gdi_em(11.0), 11.0);
    }
}
