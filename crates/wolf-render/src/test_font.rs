//! A minimal TrueType font built in code, so tests of font loading need no
//! font file in the repository (`test-support` feature, for other crates'
//! tests).

/// One glyph of [`synthetic_font`]: a filled box `advance` wide (1000 units
/// to the em), its ink from 100 units in to 100 units short of the advance
/// and from `bottom` up to 700 above the baseline.
#[derive(Debug, Clone, Copy)]
pub struct TestGlyph {
    /// The character the glyph draws.
    pub c: char,
    /// Horizontal advance, in font units (1000 to the em).
    pub advance: u16,
    /// Lowest ink row, in font units from the baseline.
    pub bottom: i16,
}

/// The characters [`synthetic_font`] draws, narrow `i` and wide `m` among
/// them, `g` with a descender, and the kana `あ`.
pub const TEST_GLYPHS: [TestGlyph; 8] = [
    TestGlyph {
        c: ' ',
        advance: 300,
        bottom: 0,
    },
    TestGlyph {
        c: 'i',
        advance: 300,
        bottom: 0,
    },
    TestGlyph {
        c: 'l',
        advance: 300,
        bottom: 0,
    },
    TestGlyph {
        c: 'm',
        advance: 800,
        bottom: 0,
    },
    TestGlyph {
        c: 'W',
        advance: 900,
        bottom: 0,
    },
    TestGlyph {
        c: 'g',
        advance: 500,
        bottom: -200,
    },
    TestGlyph {
        c: 'a',
        advance: 500,
        bottom: 0,
    },
    TestGlyph {
        c: 'あ',
        advance: 1000,
        bottom: 0,
    },
];

/// A minimal TrueType font of [`TEST_GLYPHS`] (a space draws nothing), 1000
/// units to the em, ascent 800 and descent 200. Built here so the tests
/// need no font file.
pub fn synthetic_font(name: &str) -> Vec<u8> {
    synthetic_font_with(name, &TEST_GLYPHS, 800)
}

/// [`synthetic_font`] whose full name and `PostScript` name differ from its family name.
pub fn synthetic_font_named(family: &str, full: &str, postscript: &str) -> Vec<u8> {
    synthetic_font_named_with_tables(family, full, postscript, Vec::new())
}

/// [`synthetic_font_named`] holding `extra` tables as well (such as `OS/2`).
pub fn synthetic_font_named_with_tables(
    family: &str,
    full: &str,
    postscript: &str,
    extra: Vec<([u8; 4], Vec<u8>)>,
) -> Vec<u8> {
    assemble_font(
        [family, full, postscript],
        &TEST_GLYPHS,
        800,
        [0, 1, 0, 0],
        truetype_outlines(&TEST_GLYPHS),
        extra,
    )
}

/// [`synthetic_font`] with only `glyphs` and the given `ascent` (units of
/// 1000 to the em; the descent is the rest of the em), for tests of fonts
/// that differ in coverage and baseline.
pub fn synthetic_font_with(name: &str, glyphs: &[TestGlyph], ascent: i16) -> Vec<u8> {
    synthetic_font_with_tables(name, glyphs, ascent, Vec::new())
}

/// [`synthetic_font_with`] holding `extra` tables as well (such as `EBLC` and
/// `EBDT`). An `extra` table takes the place of the default table of its tag.
pub fn synthetic_font_with_tables(
    name: &str,
    glyphs: &[TestGlyph],
    ascent: i16,
    extra: Vec<([u8; 4], Vec<u8>)>,
) -> Vec<u8> {
    assemble_font(
        [name; 3],
        glyphs,
        ascent,
        [0, 1, 0, 0],
        truetype_outlines(glyphs),
        extra,
    )
}

/// [`synthetic_font`] with a half-width `m`, half an em wide, that its `hwid`
/// feature puts in the place of the proportional one.
pub fn synthetic_half_width_font(name: &str) -> Vec<u8> {
    let mut glyphs = TEST_GLYPHS.to_vec();
    glyphs.push(TestGlyph {
        c: '\u{E000}',
        advance: 500,
        bottom: 0,
    });
    // Glyph ids count from 1, after the missing glyph.
    let id = |c: char| {
        glyphs
            .iter()
            .position(|glyph| glyph.c == c)
            .and_then(|at| u16::try_from(at + 1).ok())
            .unwrap_or(0)
    };
    let gsub = hwid_table(id('m'), id('\u{E000}'));
    synthetic_font_with_tables(name, &glyphs, 800, vec![(*b"GSUB", gsub)])
}

/// A `GSUB` table whose one feature, `hwid`, substitutes glyph `to` for `from`.
fn hwid_table(from: u16, to: u16) -> Vec<u8> {
    let words: [u16; 23] = [
        // Version 1.0, then the script, feature and lookup lists' offsets.
        1,
        0,
        10,
        12,
        26,
        // No script.
        0,
        // One feature, `hwid`, 8 bytes from the list's start.
        1,
        u16::from_be_bytes(*b"hw"),
        u16::from_be_bytes(*b"id"),
        8,
        // The feature: no parameters, lookup 0.
        0,
        1,
        0,
        // One lookup, 4 bytes from the list's start.
        1,
        4,
        // A single substitution with one subtable, 8 bytes in.
        1,
        0,
        1,
        8,
        // Format 1: coverage 6 bytes in, the glyph id's difference.
        1,
        6,
        to.wrapping_sub(from),
        // Coverage format 1 of one glyph.
        1,
    ];
    words
        .into_iter()
        .chain([1, from])
        .flat_map(u16::to_be_bytes)
        .collect()
}

/// A minimal OpenType font with CFF2 outlines in place of `glyf`: the
/// metrics and `cmap` of [`synthetic_font_with`] for `glyphs`, and
/// `charstrings` as the CFF2 charstrings of glyph 0 (`.notdef`) and then of
/// each of `glyphs`. The font has an empty variation store (`ttf-parser`
/// needs one to outline anything) and no axes.
pub fn synthetic_cff2_font(name: &str, glyphs: &[TestGlyph], charstrings: &[Vec<u8>]) -> Vec<u8> {
    assert_eq!(
        charstrings.len(),
        glyphs.len() + 1,
        "one per glyph + .notdef"
    );
    // CharStrings INDEX: count, offset size, offsets (from 1), data.
    let mut index = u32::try_from(charstrings.len())
        .unwrap()
        .to_be_bytes()
        .to_vec();
    index.push(2);
    let mut end = 1u16;
    index.extend(end.to_be_bytes());
    for charstring in charstrings {
        end += u16::try_from(charstring.len()).unwrap();
        index.extend(end.to_be_bytes());
    }
    for charstring in charstrings {
        index.extend(charstring);
    }
    // Header (5 bytes), Top DICT (two 32-bit offsets), empty global subrs,
    // then the CharStrings INDEX and the variation store.
    const TOP_DICT_LEN: u32 = 12;
    let charstrings_at = 5 + TOP_DICT_LEN + 4;
    let store_at = charstrings_at + u32::try_from(index.len()).unwrap();
    let mut cff2 = vec![2, 0, 5];
    cff2.extend(u16::try_from(TOP_DICT_LEN).unwrap().to_be_bytes());
    for (offset, operator) in [(charstrings_at, 17u8), (store_at, 24)] {
        cff2.push(29); // a 32-bit operand
        cff2.extend(offset.to_be_bytes());
        cff2.push(operator); // CharStrings, VariationStore
    }
    cff2.extend(0u32.to_be_bytes()); // global subrs INDEX: no entries
    cff2.extend(index);
    // Variation store: length, format 1, the region list at 12 (no axes, no
    // regions), one data subtable at 16 (no items, no regions).
    cff2.extend(22u16.to_be_bytes());
    cff2.extend(1u16.to_be_bytes());
    cff2.extend(12u32.to_be_bytes());
    cff2.extend(1u16.to_be_bytes());
    cff2.extend(16u32.to_be_bytes());
    cff2.extend([0; 4]); // region list: axis count, region count
    cff2.extend([0; 6]); // data: item count, word delta count, region index count
    assemble_font(
        [name; 3],
        glyphs,
        800,
        *b"OTTO",
        vec![(*b"CFF2", cff2)],
        Vec::new(),
    )
}

/// The `glyf` and `loca` tables of `glyphs`.
fn truetype_outlines(glyphs: &[TestGlyph]) -> Vec<([u8; 4], Vec<u8>)> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    // glyf: glyph 0 (.notdef) is empty; then one box per character.
    let mut glyf = Vec::new();
    let mut loca = vec![0u32];
    for glyph in glyphs {
        if glyph.c != ' ' {
            let (left, right) = (100i16, i16::try_from(glyph.advance).unwrap() - 100);
            let (bottom, top) = (glyph.bottom, 700i16);
            glyf.extend(1i16.to_be_bytes());
            for v in [left, bottom, right, top] {
                glyf.extend(v.to_be_bytes());
            }
            glyf.extend(be16(3)); // last point of the only contour
            glyf.extend(be16(0)); // no instructions
            glyf.extend([1u8; 4]); // on-curve, 16-bit deltas
            // Clockwise from the bottom left.
            let points = [(left, bottom), (left, top), (right, top), (right, bottom)];
            let mut last = 0;
            for (x, _) in points {
                glyf.extend((x - last).to_be_bytes());
                last = x;
            }
            last = 0;
            for (_, y) in points {
                glyf.extend((y - last).to_be_bytes());
                last = y;
            }
            while !glyf.len().is_multiple_of(4) {
                glyf.push(0);
            }
        }
        loca.push(u32::try_from(glyf.len()).unwrap());
    }
    loca.insert(0, 0); // glyph 0 occupies no bytes
    let loca: Vec<u8> = loca.iter().flat_map(|v| v.to_be_bytes()).collect();
    vec![(*b"glyf", glyf), (*b"loca", loca)]
}

/// The font of `glyphs` as an sfnt of `version`: `outlines`, `extra`, and
/// the metric, `cmap` and `name` tables.
fn assemble_font(
    names: [&str; 3],
    glyphs: &[TestGlyph],
    ascent: i16,
    version: [u8; 4],
    outlines: Vec<([u8; 4], Vec<u8>)>,
    extra: Vec<([u8; 4], Vec<u8>)>,
) -> Vec<u8> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    let glyph_count = u16::try_from(glyphs.len() + 1).unwrap();
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend(be16(glyph_count));
    let mut hmtx = vec![0; 4]; // .notdef: advance 0
    for glyph in glyphs {
        hmtx.extend(be16(glyph.advance));
        hmtx.extend(be16(100));
    }
    let mut tables = vec![
        (*b"cmap", cmap_table(glyphs)),
        (*b"head", head_table()),
        (*b"hhea", hhea_table(ascent, glyph_count)),
        (*b"hmtx", hmtx),
        (*b"maxp", maxp),
        (*b"name", name_table(names)),
    ];
    tables.extend(outlines);
    tables.retain(|(tag, _)| extra.iter().all(|(replaced, _)| replaced != tag));
    tables.extend(extra);
    tables.sort_by_key(|(tag, _)| *tag);
    sfnt(version, &tables)
}

/// The `head` table: long `loca` offsets, 1000 units per em.
fn head_table() -> Vec<u8> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    let mut head = vec![0, 1, 0, 0, 0, 1, 0, 0]; // version, revision
    head.extend([0; 4]); // checksum adjustment
    head.extend(0x5F0F_3CF5u32.to_be_bytes());
    head.extend(be16(0)); // flags
    head.extend(be16(1000)); // units per em
    head.extend([0; 16]); // created, modified
    for v in [0i16, -200, 1000, 800] {
        head.extend(v.to_be_bytes()); // bounding box
    }
    head.extend([0; 4]); // mac style, lowest rec ppem
    head.extend(be16(2)); // font direction hint
    head.extend(be16(1)); // long loca
    head.extend(be16(0)); // glyph data format
    head
}

/// The `hhea` table of a font of `glyph_count` glyphs rising `ascent` units.
fn hhea_table(ascent: i16, glyph_count: u16) -> Vec<u8> {
    let mut hhea = vec![0, 1, 0, 0];
    for v in [ascent, ascent - 1000, 0, 1000, 0, 0, 1000, 1, 0, 0] {
        hhea.extend(v.to_be_bytes());
    }
    hhea.extend([0; 8]); // reserved
    hhea.extend(0u16.to_be_bytes()); // metric data format
    hhea.extend(glyph_count.to_be_bytes()); // metrics for every glyph
    hhea
}

/// The `cmap` table: one format 12 group per character, as a Windows Unicode table.
/// Groups must be sorted by character.
fn cmap_table(glyphs: &[TestGlyph]) -> Vec<u8> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    let mut sorted: Vec<_> = (1u32..).zip(glyphs).collect();
    sorted.sort_by_key(|(_, glyph)| glyph.c);
    let mut groups = Vec::new();
    for (index, glyph) in sorted {
        for v in [u32::from(glyph.c), u32::from(glyph.c), index] {
            groups.extend(v.to_be_bytes());
        }
    }
    let mut cmap = [0u16, 1, 3, 10]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect::<Vec<_>>();
    cmap.extend(12u32.to_be_bytes()); // subtable offset
    cmap.extend(be16(12));
    cmap.extend(be16(0));
    let group_count = u32::try_from(glyphs.len()).unwrap();
    cmap.extend((16 + 12 * group_count).to_be_bytes());
    cmap.extend(0u32.to_be_bytes()); // language
    cmap.extend(group_count.to_be_bytes());
    cmap.extend(groups);
    cmap
}

/// The `name` table: the family (ID 1), full name (4) and PostScript name (6), all the
/// one UTF-16BE string.
fn name_table(names: [&str; 3]) -> Vec<u8> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    let strings = names.map(|name| {
        name.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<u8>>()
    });
    let mut name_table = Vec::new();
    name_table.extend(be16(0));
    name_table.extend(be16(3));
    name_table.extend(be16(6 + 3 * 12));
    let mut offset = 0u16;
    for (id, string) in [1u16, 4, 6].into_iter().zip(&strings) {
        let length = u16::try_from(string.len()).unwrap();
        for v in [3u16, 1, 0x409, id, length, offset] {
            name_table.extend(be16(v));
        }
        offset += length;
    }
    name_table.extend(strings.concat());
    name_table
}

/// The sfnt of `version` holding `tables` (sorted by tag): the table directory, then each
/// table padded to four bytes.
fn sfnt(version: [u8; 4], tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let be16 = |v: u16| v.to_be_bytes().to_vec();
    let count = u16::try_from(tables.len()).unwrap();
    let mut font = version.to_vec();
    font.extend(be16(count));
    let entry_selector = count.ilog2();
    let search_range = 16 << entry_selector;
    font.extend(be16(u16::try_from(search_range).unwrap()));
    font.extend(be16(u16::try_from(entry_selector).unwrap()));
    font.extend(be16(count * 16 - u16::try_from(search_range).unwrap())); // range shift
    let mut offset = u32::from(12 + 16 * count);
    for (tag, data) in tables {
        font.extend(tag);
        font.extend(0u32.to_be_bytes()); // checksum, unchecked
        font.extend(offset.to_be_bytes());
        font.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        offset += u32::try_from(data.len().next_multiple_of(4)).unwrap();
    }
    for (_, data) in tables {
        font.extend(data);
        while !font.len().is_multiple_of(4) {
            font.push(0);
        }
    }
    font
}
