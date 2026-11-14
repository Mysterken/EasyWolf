//! Embedded 1-bit bitmap strikes of an `OpenType` font: the `EBLC` (location)
//! and `EBDT` (data) tables, read from the font's own bytes. Windows' MS
//! Gothic carries a strike for every size from 7 to 22 pixels, which GDI draws
//! instead of the outlines.
//!
//! Index subtable formats 1 to 5 and image formats 1, 2, 5, 6 and 7 are read
//! (the monochrome ones); a strike of another bit depth, or a glyph in a
//! compound format, is not drawn.

/// One glyph of a strike: a `width` x `height` 1-bit image and where it sits
/// on the pen, as the font says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrikeGlyph {
    /// Width of the glyph image in pixels.
    pub width: u8,
    /// Height of the glyph image in pixels.
    pub height: u8,
    /// Pixels from the pen to the image's left edge.
    pub bearing_x: i8,
    /// Pixels from the baseline up to the image's top edge.
    pub bearing_y: i8,
    /// Pixels the pen moves.
    pub advance: u8,
    /// `width * height` pixels, row by row, 255 for ink and 0 for none.
    pub coverage: Vec<u8>,
}

/// The `EBLC` and `EBDT` tables of one font face.
#[derive(Debug, Clone)]
pub struct BitmapStrikes {
    eblc: Vec<u8>,
    ebdt: Vec<u8>,
    strikes: Vec<Strike>,
}

impl BitmapStrikes {
    /// The bytes of the two tables this keeps (the memory report).
    #[cfg(feature = "mem-stats")]
    pub fn table_bytes(&self) -> usize {
        self.eblc.capacity() + self.ebdt.capacity()
    }
}

#[derive(Debug, Clone)]
struct Strike {
    ppem: u8,
    /// The strike's horizontal line metrics: pixels above and below the
    /// baseline.
    ascender: i8,
    descender: i8,
    /// By first glyph.
    subtables: Vec<IndexSubtable>,
}

#[derive(Debug, Clone, Copy)]
struct IndexSubtable {
    first: u16,
    last: u16,
    index_format: u16,
    image_format: u16,
    image_data_offset: u32,
    /// The subtable's place in `EBLC`.
    at: usize,
}

/// The metrics a glyph's index or image data gives.
#[derive(Clone, Copy)]
struct Metrics {
    height: u8,
    width: u8,
    bearing_x: i8,
    bearing_y: i8,
    advance: u8,
}

impl BitmapStrikes {
    /// The strikes of face `face` of the font (or collection) in `font`, or
    /// `None` when it has no `EBLC` / `EBDT` pair or they are malformed.
    pub fn parse(font: &[u8], face: u32) -> Option<Self> {
        let face_at = if font.get(..4)? == b"ttcf" {
            let count = be32(font, 8)?;
            if face >= count {
                return None;
            }
            usize::try_from(be32(font, 12 + 4 * usize::try_from(face).ok()?)?).ok()?
        } else if face == 0 {
            0
        } else {
            return None;
        };
        let table_count = usize::from(be16(font, face_at + 4)?);
        let table = |tag: &[u8; 4]| -> Option<Vec<u8>> {
            (0..table_count).find_map(|index| {
                let record = face_at + 12 + 16 * index;
                (font.get(record..record + 4)? == tag).then(|| {
                    let offset = usize::try_from(be32(font, record + 8)?).ok()?;
                    let length = usize::try_from(be32(font, record + 12)?).ok()?;
                    font.get(offset..offset.checked_add(length)?)
                        .map(<[u8]>::to_vec)
                })?
            })
        };
        let eblc = table(b"EBLC")?;
        let ebdt = table(b"EBDT")?;
        let strikes = read_strikes(&eblc)?;
        Some(Self {
            eblc,
            ebdt,
            strikes,
        })
    }

    /// Whether the font has a strike of `ppem` pixels.
    pub fn has_strike(&self, ppem: u8) -> bool {
        self.strike(ppem).is_some()
    }

    /// The strike of `ppem`'s pixels above and below the baseline.
    pub fn line_metrics(&self, ppem: u8) -> Option<(i8, i8)> {
        self.strike(ppem)
            .map(|strike| (strike.ascender, strike.descender))
    }

    /// Glyph `glyph_id` of the strike of `ppem` pixels, if the strike has it.
    pub fn glyph(&self, ppem: u8, glyph_id: u16) -> Option<StrikeGlyph> {
        let strike = self.strike(ppem)?;
        let after = strike
            .subtables
            .partition_point(|subtable| subtable.first <= glyph_id);
        let subtable = strike.subtables.get(after.checked_sub(1)?)?;
        if glyph_id > subtable.last {
            return None;
        }
        let (offset, length, indexed) = self.locate(subtable, glyph_id)?;
        let start = usize::try_from(subtable.image_data_offset)
            .ok()?
            .checked_add(offset)?;
        let data = self.ebdt.get(start..start.checked_add(length)?)?;
        decode(subtable.image_format, data, indexed)
    }

    fn strike(&self, ppem: u8) -> Option<&Strike> {
        self.strikes.iter().find(|strike| strike.ppem == ppem)
    }

    /// Where `glyph_id`'s image lies from the subtable's image data offset,
    /// its length, and the metrics the index gives it (formats 2 and 5).
    fn locate(
        &self,
        subtable: &IndexSubtable,
        glyph_id: u16,
    ) -> Option<(usize, usize, Option<Metrics>)> {
        let eblc = &self.eblc[..];
        let at = subtable.at;
        let slot = usize::from(glyph_id - subtable.first);
        match subtable.index_format {
            1 => {
                let start = usize::try_from(be32(eblc, at + 8 + 4 * slot)?).ok()?;
                let end = usize::try_from(be32(eblc, at + 12 + 4 * slot)?).ok()?;
                Some((start, end.checked_sub(start).filter(|&n| n > 0)?, None))
            }
            2 => {
                let size = usize::try_from(be32(eblc, at + 8)?).ok()?;
                Some((slot.checked_mul(size)?, size, big_metrics(eblc, at + 12)))
            }
            3 => {
                let start = usize::from(be16(eblc, at + 8 + 2 * slot)?);
                let end = usize::from(be16(eblc, at + 10 + 2 * slot)?);
                Some((start, end.checked_sub(start).filter(|&n| n > 0)?, None))
            }
            4 => {
                let count = usize::try_from(be32(eblc, at + 8)?).ok()?;
                let pair = |index: usize| -> Option<(u16, usize)> {
                    Some((
                        be16(eblc, at + 12 + 4 * index)?,
                        usize::from(be16(eblc, at + 14 + 4 * index)?),
                    ))
                };
                let index =
                    (0..count).find(|&index| pair(index).is_some_and(|(id, _)| id == glyph_id))?;
                let (_, start) = pair(index)?;
                let (_, end) = pair(index + 1)?;
                Some((start, end.checked_sub(start).filter(|&n| n > 0)?, None))
            }
            5 => {
                let size = usize::try_from(be32(eblc, at + 8)?).ok()?;
                let count = usize::try_from(be32(eblc, at + 20)?).ok()?;
                let index =
                    (0..count).find(|&index| be16(eblc, at + 24 + 2 * index) == Some(glyph_id))?;
                Some((index.checked_mul(size)?, size, big_metrics(eblc, at + 12)))
            }
            _ => None,
        }
    }
}

/// The monochrome strikes `EBLC` lists, with their index subtables.
fn read_strikes(eblc: &[u8]) -> Option<Vec<Strike>> {
    let count = usize::try_from(be32(eblc, 4)?).ok()?;
    let mut strikes = Vec::new();
    for index in 0..count {
        let record = 8 + 48 * index;
        let array = usize::try_from(be32(eblc, record)?).ok()?;
        let subtable_count = usize::try_from(be32(eblc, record + 8)?).ok()?;
        let (ppem_x, ppem_y, bit_depth) = (
            *eblc.get(record + 44)?,
            *eblc.get(record + 45)?,
            *eblc.get(record + 46)?,
        );
        if bit_depth != 1 || ppem_x != ppem_y {
            continue;
        }
        let mut subtables = Vec::new();
        for entry in 0..subtable_count {
            let entry_at = array.checked_add(8 * entry)?;
            let first = be16(eblc, entry_at)?;
            let last = be16(eblc, entry_at + 2)?;
            let at = array.checked_add(usize::try_from(be32(eblc, entry_at + 4)?).ok()?)?;
            subtables.push(IndexSubtable {
                first,
                last,
                index_format: be16(eblc, at)?,
                image_format: be16(eblc, at + 2)?,
                image_data_offset: be32(eblc, at + 4)?,
                at,
            });
        }
        subtables.sort_by_key(|subtable| subtable.first);
        strikes.push(Strike {
            ppem: ppem_y,
            ascender: i8::from_be_bytes([*eblc.get(record + 16)?]),
            descender: i8::from_be_bytes([*eblc.get(record + 17)?]),
            subtables,
        });
    }
    Some(strikes)
}

/// A glyph image in `data` of image format `format`; `indexed` are the
/// metrics the index gave (format 5 has none of its own).
fn decode(format: u16, data: &[u8], indexed: Option<Metrics>) -> Option<StrikeGlyph> {
    let (metrics, bits, aligned) = match format {
        1 | 2 => (small_metrics(data, 0)?, data.get(5..)?, format == 1),
        6 | 7 => (big_metrics(data, 0)?, data.get(8..)?, format == 6),
        5 => (indexed?, data, false),
        _ => return None,
    };
    let (width, height) = (usize::from(metrics.width), usize::from(metrics.height));
    let row_bytes = width.div_ceil(8);
    let mut coverage = Vec::with_capacity(width * height);
    for row in 0..height {
        for col in 0..width {
            let bit = if aligned {
                bits.get(row * row_bytes + col / 8)? >> (7 - col % 8)
            } else {
                let index = row * width + col;
                bits.get(index / 8)? >> (7 - index % 8)
            };
            coverage.push(if bit & 1 == 1 { u8::MAX } else { 0 });
        }
    }
    Some(StrikeGlyph {
        width: metrics.width,
        height: metrics.height,
        bearing_x: metrics.bearing_x,
        bearing_y: metrics.bearing_y,
        advance: metrics.advance,
        coverage,
    })
}

/// `SmallGlyphMetrics` at `at`: height, width, bearings and advance.
fn small_metrics(bytes: &[u8], at: usize) -> Option<Metrics> {
    let m = bytes.get(at..at + 5)?;
    Some(Metrics {
        height: m[0],
        width: m[1],
        bearing_x: i8::from_be_bytes([m[2]]),
        bearing_y: i8::from_be_bytes([m[3]]),
        advance: m[4],
    })
}

/// `BigGlyphMetrics` at `at`: the horizontal ones are the first five bytes.
fn big_metrics(bytes: &[u8], at: usize) -> Option<Metrics> {
    bytes.get(at..at + 8)?;
    small_metrics(bytes, at)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn push16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn push32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    /// One strike of `ppem` pixels, 1 bit deep, whose index subtable array
    /// at 56 holds `subtables` (each already encoded, with its first and
    /// last glyph).
    fn eblc(ppem: u8, subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let array = 8 + 48;
        let mut out = Vec::new();
        push32(&mut out, 0x0002_0000);
        push32(&mut out, 1);
        // BitmapSize: array offset, tables size, count, color ref.
        push32(&mut out, u32::try_from(array).unwrap());
        push32(&mut out, 0);
        push32(&mut out, u32::try_from(subtables.len()).unwrap());
        push32(&mut out, 0);
        // Horizontal line metrics: ascender 6, descender -3, then zeros.
        out.extend_from_slice(&[6, 0xfd, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&[0; 12]);
        push16(&mut out, subtables.first().map_or(0, |s| s.0));
        push16(&mut out, subtables.last().map_or(0, |s| s.1));
        out.extend_from_slice(&[ppem, ppem, 1, 1]);
        assert_eq!(out.len(), array);
        let mut offset = 8 * subtables.len();
        for (first, last, body) in subtables {
            push16(&mut out, *first);
            push16(&mut out, *last);
            push32(&mut out, u32::try_from(offset).unwrap());
            offset += body.len();
        }
        for (_, _, body) in subtables {
            out.extend_from_slice(body);
        }
        out
    }

    /// A font file of one face holding `EBLC` and `EBDT`.
    fn font(eblc: &[u8], ebdt: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        push32(&mut out, 0x0001_0000);
        push16(&mut out, 2);
        out.extend_from_slice(&[0; 6]);
        let first = 12 + 32;
        for (tag, offset, length) in [
            (b"EBDT", first + eblc.len(), ebdt.len()),
            (b"EBLC", first, eblc.len()),
        ] {
            out.extend_from_slice(tag);
            push32(&mut out, 0);
            push32(&mut out, u32::try_from(offset).unwrap());
            push32(&mut out, u32::try_from(length).unwrap());
        }
        out.extend_from_slice(eblc);
        out.extend_from_slice(ebdt);
        out
    }

    /// Index subtable header: format, image format, image data offset.
    fn header(index_format: u16, image_format: u16, image_data: u32) -> Vec<u8> {
        let mut out = Vec::new();
        push16(&mut out, index_format);
        push16(&mut out, image_format);
        push32(&mut out, image_data);
        out
    }

    fn rows(glyph: &StrikeGlyph) -> Vec<String> {
        glyph
            .coverage
            .chunks(usize::from(glyph.width))
            .map(|row| {
                row.iter()
                    .map(|&c| if c == 0 { '.' } else { '#' })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn constant_size_glyphs_are_read_bit_aligned() {
        // Index format 2, image format 5: glyphs 10 and 11, 3 x 3 pixels
        // (9 bits, 2 bytes), metrics in the index.
        let mut body = header(2, 5, 4);
        push32(&mut body, 2);
        body.extend_from_slice(&[3, 3, 0, 2, 4, 0, 0, 0]);
        let ebdt = [
            0,
            2,
            0,
            0, // version
            0b1010_1010,
            0b0000_0000, // glyph 10: #.# / .#. / #..  (bits 101 010 100)
            0b0111_0000,
            0b0000_0000, // glyph 11: .## / #.. / ...  (bits 011 100 000)
        ];
        let file = font(&eblc(9, &[(10, 11, body)]), &ebdt);
        let strikes = BitmapStrikes::parse(&file, 0).unwrap();
        assert!(strikes.has_strike(9));
        assert!(!strikes.has_strike(10));
        assert_eq!(strikes.line_metrics(9), Some((6, -3)));
        let glyph = strikes.glyph(9, 10).unwrap();
        assert_eq!(rows(&glyph), vec!["#.#", ".#.", "#.."]);
        assert_eq!((glyph.bearing_x, glyph.bearing_y, glyph.advance), (0, 2, 4));
        assert_eq!(
            rows(&strikes.glyph(9, 11).unwrap()),
            vec![".##", "#..", "..."]
        );
        assert_eq!(strikes.glyph(9, 12), None);
        assert_eq!(strikes.glyph(9, 9), None);
        assert_eq!(strikes.glyph(8, 10), None);
    }

    #[test]
    fn offset_indexes_with_big_metrics_are_read() {
        // Index format 3 (u16 offsets), image format 7: 8 bytes of big
        // metrics, then bit-aligned data. Glyph 20 is 4 x 2 at bytes 0..9,
        // glyph 21 is absent (empty range), glyph 22 is 2 x 2.
        let mut body = header(3, 7, 4);
        for offset in [0u16, 9, 9, 18] {
            push16(&mut body, offset);
        }
        body.extend_from_slice(&[0, 0]); // pad: the array is 2-aligned
        let mut ebdt = vec![0, 2, 0, 0];
        ebdt.extend_from_slice(&[2, 4, 255, 5, 6, 0, 0, 0, 0b1001_0110]);
        ebdt.extend_from_slice(&[2, 2, 0, 1, 3, 0, 0, 0, 0b1001_0000]);
        let file = font(&eblc(12, &[(20, 22, body)]), &ebdt);
        let strikes = BitmapStrikes::parse(&file, 0).unwrap();
        let glyph = strikes.glyph(12, 20).unwrap();
        assert_eq!(rows(&glyph), vec!["#..#", ".##."]);
        assert_eq!(
            (glyph.bearing_x, glyph.bearing_y, glyph.advance),
            (-1, 5, 6)
        );
        assert_eq!(strikes.glyph(12, 21), None, "an empty range is no glyph");
        assert_eq!(rows(&strikes.glyph(12, 22).unwrap()), vec!["#.", ".#"]);
    }

    #[test]
    fn byte_aligned_rows_pad_to_whole_bytes() {
        // Index format 1 (u32 offsets), image format 1: small metrics, one
        // byte per row for a 3-wide glyph.
        let mut body = header(1, 1, 4);
        push32(&mut body, 0);
        push32(&mut body, 8);
        let mut ebdt = vec![0, 2, 0, 0];
        ebdt.extend_from_slice(&[3, 3, 0, 3, 3, 0b1010_0000, 0b0100_0000, 0b1110_0000]);
        let file = font(&eblc(7, &[(5, 5, body)]), &ebdt);
        let glyph = BitmapStrikes::parse(&file, 0).unwrap().glyph(7, 5).unwrap();
        assert_eq!(rows(&glyph), vec!["#.#", ".#.", "###"]);
    }

    #[test]
    fn sparse_indexes_find_their_glyphs() {
        // Index format 5: constant size, a list of glyph IDs. Glyphs 30 and
        // 40 are 2 x 2 (1 byte each).
        let mut body = header(5, 5, 4);
        push32(&mut body, 1);
        body.extend_from_slice(&[2, 2, 0, 2, 2, 0, 0, 0]);
        push32(&mut body, 2);
        push16(&mut body, 30);
        push16(&mut body, 40);
        let ebdt = [0, 2, 0, 0, 0b1000_0000, 0b0110_0000];
        let file = font(&eblc(10, &[(30, 40, body)]), &ebdt);
        let strikes = BitmapStrikes::parse(&file, 0).unwrap();
        assert_eq!(rows(&strikes.glyph(10, 30).unwrap()), vec!["#.", ".."]);
        assert_eq!(rows(&strikes.glyph(10, 40).unwrap()), vec![".#", "#."]);
        assert_eq!(strikes.glyph(10, 35), None);
    }

    #[test]
    fn a_font_without_strikes_or_with_bad_tables_gives_none() {
        assert!(BitmapStrikes::parse(&[], 0).is_none());
        assert!(BitmapStrikes::parse(b"OTTO\0\0\0\0", 0).is_none());
        let file = font(&[0, 2, 0, 0, 0, 0, 0, 9], &[0, 2, 0, 0]);
        assert!(
            BitmapStrikes::parse(&file, 0).is_none(),
            "nine strikes announced, none there"
        );
        let mut body = header(2, 5, 4);
        push32(&mut body, 100);
        body.extend_from_slice(&[9, 9, 0, 8, 9, 0, 0, 0]);
        let file = font(&eblc(9, &[(1, 1, body)]), &[0, 2, 0, 0, 1]);
        let strikes = BitmapStrikes::parse(&file, 0).unwrap();
        assert_eq!(strikes.glyph(9, 1), None, "the image lies past EBDT");
        assert!(BitmapStrikes::parse(&file, 1).is_none(), "one face only");
    }

    #[test]
    fn collections_are_read_by_face() {
        let mut body = header(2, 5, 4);
        push32(&mut body, 1);
        body.extend_from_slice(&[1, 1, 0, 1, 1, 0, 0, 0]);
        let single = font(&eblc(8, &[(3, 3, body)]), &[0, 2, 0, 0, 0x80]);
        // A collection of two faces whose second is the font above, its
        // table offsets shifted by the collection header.
        let shift = 20;
        let mut collection = b"ttcf".to_vec();
        push32(&mut collection, 0x0001_0000);
        push32(&mut collection, 2);
        push32(&mut collection, 0);
        push32(&mut collection, u32::try_from(shift).unwrap());
        let mut shifted = single.clone();
        for record in 0..2 {
            let at = 12 + 16 * record + 8;
            let offset = be32(&shifted, at).unwrap() + u32::try_from(shift).unwrap();
            shifted[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        collection.extend_from_slice(&shifted);
        assert!(BitmapStrikes::parse(&collection, 0).is_none());
        let strikes = BitmapStrikes::parse(&collection, 1).unwrap();
        assert_eq!(rows(&strikes.glyph(8, 3).unwrap()), vec!["#"]);
        assert!(BitmapStrikes::parse(&collection, 2).is_none());
    }

    /// MS Gothic, when this machine has it: katakana `デ` (glyph 2233) at 9
    /// pixels is the 8 x 8 bitmap of Game.exe's save menu (advance 9) and at
    /// 10 pixels a 10 x 10 one.
    #[test]
    fn ms_gothic_strikes_when_installed() {
        let Some(bytes) = [
            "/mnt/c/Windows/Fonts/msgothic.ttc",
            "/c/Windows/Fonts/msgothic.ttc",
        ]
        .iter()
        .find_map(|path| std::fs::read(path).ok()) else {
            return;
        };
        let strikes = BitmapStrikes::parse(&bytes, 0).unwrap();
        for ppem in 7..=22 {
            assert!(strikes.has_strike(ppem), "ppem {ppem}");
        }
        let nine = strikes.glyph(9, 2233).unwrap();
        assert_eq!((nine.width, nine.height, nine.advance), (8, 8, 9));
        assert_eq!(
            rows(&nine),
            vec![
                ".......#", "..####.#", "........", ".######.", "....#...", "....#...", "..##....",
                "........",
            ]
        );
        let ten = strikes.glyph(10, 2233).unwrap();
        assert_eq!((ten.width, ten.height, ten.advance), (10, 10, 10));
        assert_eq!(strikes.line_metrics(10), Some((8, -2)));
    }
}

/// `EBLC` and `EBDT` tables built in code for tests of the font engine.
#[cfg(test)]
pub(crate) mod test_tables {
    /// One glyph of a [`TestStrike`]: a bitmap of `rows` (`#` for ink, all
    /// the same length) for glyph `id`.
    pub struct TestStrikeGlyph {
        pub id: u16,
        pub rows: &'static [&'static str],
        pub bearing: (i8, i8),
        pub advance: u8,
    }

    /// A strike of `ppem` pixels with its line metrics.
    pub struct TestStrike {
        pub ppem: u8,
        pub ascender: i8,
        pub descender: i8,
        pub glyphs: Vec<TestStrikeGlyph>,
    }

    fn push16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn push32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    /// The `EBLC` and `EBDT` tables of `strikes`: one index subtable per
    /// glyph (format 2), bit-aligned images (format 5).
    pub fn tables(strikes: &[TestStrike]) -> (Vec<u8>, Vec<u8>) {
        let mut ebdt = vec![0, 2, 0, 0];
        let mut eblc = Vec::new();
        push32(&mut eblc, 0x0002_0000);
        push32(&mut eblc, u32::try_from(strikes.len()).unwrap());
        let mut arrays = Vec::new();
        let mut array_at = 8 + 48 * strikes.len();
        for strike in strikes {
            let count = strike.glyphs.len();
            push32(&mut eblc, u32::try_from(array_at).unwrap());
            push32(&mut eblc, 0);
            push32(&mut eblc, u32::try_from(count).unwrap());
            push32(&mut eblc, 0);
            eblc.extend_from_slice(&[
                strike.ascender.to_be_bytes()[0],
                strike.descender.to_be_bytes()[0],
            ]);
            eblc.extend_from_slice(&[strike.ppem, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            eblc.extend_from_slice(&[0; 12]);
            push16(&mut eblc, strike.glyphs.first().map_or(0, |g| g.id));
            push16(&mut eblc, strike.glyphs.last().map_or(0, |g| g.id));
            eblc.extend_from_slice(&[strike.ppem, strike.ppem, 1, 1]);
            let mut array = Vec::new();
            let mut bodies = Vec::new();
            for glyph in &strike.glyphs {
                let (width, height) = (glyph.rows[0].len(), glyph.rows.len());
                let bits: Vec<bool> = glyph
                    .rows
                    .iter()
                    .flat_map(|row| row.chars().map(|c| c == '#'))
                    .collect();
                let image: Vec<u8> = bits
                    .chunks(8)
                    .map(|byte| {
                        byte.iter()
                            .enumerate()
                            .fold(0u8, |acc, (bit, &on)| acc | (u8::from(on) << (7 - bit)))
                    })
                    .collect();
                let mut body = Vec::new();
                push16(&mut body, 2);
                push16(&mut body, 5);
                push32(&mut body, u32::try_from(ebdt.len()).unwrap());
                push32(&mut body, u32::try_from(image.len()).unwrap());
                body.extend_from_slice(&[
                    u8::try_from(height).unwrap(),
                    u8::try_from(width).unwrap(),
                    glyph.bearing.0.to_be_bytes()[0],
                    glyph.bearing.1.to_be_bytes()[0],
                    glyph.advance,
                    0,
                    0,
                    0,
                ]);
                ebdt.extend_from_slice(&image);
                push16(&mut array, glyph.id);
                push16(&mut array, glyph.id);
                push32(
                    &mut array,
                    u32::try_from(8 * count + bodies.iter().map(Vec::len).sum::<usize>()).unwrap(),
                );
                bodies.push(body);
            }
            array_at += array.len() + bodies.iter().map(Vec::len).sum::<usize>();
            arrays.push([array, bodies.concat()].concat());
        }
        for array in arrays {
            eblc.extend_from_slice(&array);
        }
        (eblc, ebdt)
    }
}
