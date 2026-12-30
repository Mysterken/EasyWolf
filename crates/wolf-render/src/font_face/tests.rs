use super::*;
use crate::test_font::{TEST_GLYPHS, synthetic_font, synthetic_font_with_tables};
use pretty_assertions::assert_eq;
use std::sync::atomic::{AtomicUsize, Ordering};

/// An `OS/2` table of `version` with the typographic and Windows line metrics given, and
/// `fs_selection` (bit 7 is `USE_TYPO_METRICS`).
fn os2(version: u16, fs_selection: u16, typo: (i16, i16), win: (u16, u16)) -> Vec<u8> {
    let mut table = vec![0u8; 96];
    let mut put = |at: usize, bytes: [u8; 2]| table[at..at + 2].copy_from_slice(&bytes);
    put(0, version.to_be_bytes());
    put(62, fs_selection.to_be_bytes());
    put(68, typo.0.to_be_bytes());
    put(70, typo.1.to_be_bytes());
    put(74, win.0.to_be_bytes());
    put(76, win.1.to_be_bytes());
    table
}

/// The synthetic font (ascent 800, descent 200 in `hhea`) with an `OS/2` table.
fn face_with_os2(table: Vec<u8>) -> FontFace {
    let bytes = synthetic_font_with_tables("Test Sans", &TEST_GLYPHS, 800, vec![(*b"OS/2", table)]);
    FontFace::from_vec(bytes, 0).unwrap()
}

#[test]
fn line_metrics_are_hhea_unless_os2_asks_for_its_typographic_ones() {
    let face = FontFace::from_vec(synthetic_font("Test Sans"), 0).unwrap();
    assert_eq!(face.line_ascent_descent(10.0), (8.0, -2.0), "no OS/2");
    let typo = (700, -300);
    let win = (1100, 400);
    let plain = face_with_os2(os2(4, 0, typo, win));
    assert_eq!(plain.line_ascent_descent(10.0), (8.0, -2.0));
    let flagged = face_with_os2(os2(4, 0x80, typo, win));
    assert_eq!(flagged.line_ascent_descent(10.0), (7.0, -3.0));
    // The flag is defined from version 4 on: an older table's bit 7 is not it.
    let old = face_with_os2(os2(3, 0x80, typo, win));
    assert_eq!(old.line_ascent_descent(10.0), (8.0, -2.0));
}

#[test]
fn gdi_sizes_a_face_by_its_windows_cell_only_when_the_cell_is_shorter_than_the_em() {
    // A cell of 800 units on an em of 1000: a 16-pixel cell is an em of round(16 * 1000 / 800).
    let short = face_with_os2(os2(4, 0, (800, -200), (600, 200)));
    assert_eq!(short.gdi_em(16.0), 20.0);
    let tall = face_with_os2(os2(4, 0, (800, -200), (1100, 400)));
    assert_eq!(tall.gdi_em(16.0), 16.0);
    let none = FontFace::from_vec(synthetic_font("Test Sans"), 0).unwrap();
    assert_eq!(none.gdi_em(16.0), 16.0);
}

#[test]
fn a_cell_taller_than_the_em_is_asked_for_again_in_whole_rows() {
    // A cell of 920 + 291 on an em of 1000 and no line gap, 80 rows: an em of 66, a leading
    // of 14, so a second font of 96 rows (80 * 80 / 66, truncated) and an em of 79.
    let tall = face_with_os2(os2(4, 0, (920, -280), (920, 291)));
    assert_eq!(tall.slot_em(80), 79.0);
    // No leading, no second font.
    let flat = face_with_os2(os2(4, 0, (800, -200), (800, 200)));
    assert_eq!(flat.slot_em(80), 80.0);
}

#[test]
fn the_character_map_name_and_advances_come_from_the_tables() {
    let face = FontFace::from_bytes(&synthetic_font("Test Sans"), 0).unwrap();
    assert_eq!(face.name(), Some("Test Sans"));
    for (glyph, id) in TEST_GLYPHS.iter().zip(1u16..) {
        assert_eq!(face.glyph_index(glyph.c), id, "{:?}", glyph.c);
        // 1000 units to the em: an advance of 800 units is 8 pixels at 10 per em.
        assert_eq!(
            face.advance_width(glyph.c, 10.0),
            f32::from(glyph.advance) / 100.0
        );
    }
    assert!(!face.has_glyph('漢'));
    assert_eq!(face.glyph_index('漢'), 0);
}

#[test]
fn a_glyph_is_filled_by_the_area_of_each_pixel_inside_its_outline() {
    let face = FontFace::from_bytes(&synthetic_font("Test Sans"), 0).unwrap();
    // `m` is the box x 100..700, y 0..700 units: at 15 pixels per em, x 1.5..10.5 and y 0..10.5.
    let glyph = face.rasterize('m', 15.0);
    assert_eq!(
        (glyph.xmin, glyph.ymin, glyph.width, glyph.height),
        (1, 0, 10, 11)
    );
    assert_eq!(glyph.advance_width, 12.0);
    let at = |col: usize, row: usize| glyph.coverage[row * glyph.width + col];
    let half = 127..=128;
    assert!(
        half.contains(&at(0, 5)) && half.contains(&at(9, 5)),
        "side columns"
    );
    assert!(half.contains(&at(4, 0)), "the top row is half inside");
    assert!((63..=64).contains(&at(0, 0)), "a quarter of the corner");
    assert_eq!(at(4, 5), 255);
    assert_eq!(at(4, 10), 255, "the bottom row is whole");
    // A space has no outline and nothing to fill, only its advance.
    let space = face.rasterize(' ', 15.0);
    assert_eq!(
        (space.width, space.height, space.advance_width),
        (0, 0, 4.5)
    );
    assert!(space.coverage.is_empty());
}

#[test]
fn hinted_outlines_fall_back_to_the_unhinted_ones_without_hints() {
    // The synthetic font carries no bytecode: hinting it changes nothing but the grid fitting,
    // and a box already on the grid stays where it is.
    let face = FontFace::from_bytes(&synthetic_font("Test Sans"), 0).unwrap();
    let plain = face.rasterize('m', 20.0);
    let hinted = face.rasterize_with('m', 20.0, Hinting::Embedded);
    assert_eq!(hinted.advance_width, plain.advance_width);
    assert_eq!(hinted, plain);
    assert!(
        face.hinters.lock().unwrap().len() == 1,
        "the size's hinting state is kept"
    );
}

#[test]
fn a_font_that_is_not_one_is_refused() {
    assert!(FontFace::from_bytes(b"not a font", 0).is_err());
    assert!(FontFace::from_bytes(&synthetic_font("Test Sans"), 3).is_err());
}

#[test]
fn a_line_gap_asks_for_a_taller_font() {
    // A cell of 1101 + 328 on an em of 1024 with a gap of 92, at size 22 supersampled by 8.
    let gap = LineGap {
        excess: 92,
        extent: 1429,
        units_per_em: 1024,
        win_ascent: 1101,
    };
    assert_eq!(gap.cell(176), Cell { em: 193, added: 93 });
    assert_eq!(gap.baseline(22, 8), 21);
}

/// A face of Latin letters only, whose Japanese letters come from the face of
/// [`synthetic_font`] (it has `あ`), and how often that one was asked for.
fn with_japanese(japanese: bool) -> (FontFace, Arc<AtomicUsize>) {
    let latin: Vec<_> = TEST_GLYPHS.into_iter().filter(|g| g.c.is_ascii()).collect();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let face = FontFace::from_vec(
        synthetic_font_with_tables("Latin", &latin, 800, Vec::new()),
        0,
    )
    .unwrap()
    .with_japanese_fallback(move || {
        count.fetch_add(1, Ordering::Relaxed);
        japanese.then(|| FontFace::from_vec(synthetic_font("Kana"), 0).unwrap())
    });
    (face, asked)
}

#[test]
fn the_japanese_face_is_not_asked_for_without_a_japanese_letter() {
    let (face, asked) = with_japanese(true);
    for c in ['a', 'm', 'é', '한', 'Ж', '…'] {
        let _ = (
            face.has_glyph(c),
            face.advance_width(c, 20.0),
            face.rasterize(c, 20.0),
        );
    }
    assert_eq!(asked.load(Ordering::Relaxed), 0);
}

#[test]
fn a_japanese_letter_the_face_lacks_is_the_japanese_faces() {
    let (face, asked) = with_japanese(true);
    assert!(face.has_glyph('あ'));
    assert_eq!(face.advance_width('あ', 20.0), 20.0);
    assert!(face.rasterize('あ', 20.0).width > 0);
    assert!(!face.has_glyph('漢'), "neither face has it");
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}

#[test]
fn without_a_japanese_face_the_letter_stays_missing() {
    let (face, asked) = with_japanese(false);
    assert!(!face.has_glyph('あ'));
    assert!(!face.has_glyph('あ'));
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}
