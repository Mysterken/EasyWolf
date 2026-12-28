use super::*;
use crate::font_face::Hinting;
use crate::test_font::{TEST_GLYPHS, TestGlyph, synthetic_font_with, synthetic_font_with_tables};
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
    fonts.set_thickness_variable(4);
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
fn the_fallback_face_is_never_a_slots_font_and_the_glyph_face_may_be() {
    let glyph = |c: char| TestGlyph {
        c,
        advance: 600,
        bottom: 0,
    };
    let mut fonts = FontEngine::new();
    fonts
        .load_font_bytes(
            0,
            &synthetic_font_with("Slot", &[glyph('a'), glyph('b')], 800),
        )
        .unwrap();
    assert!(fonts.fallback_face('a').is_none(), "no fallback loaded");
    assert_eq!(
        fonts.glyph_face(0, 'a').and_then(FontFace::name),
        Some("Slot")
    );
    fonts
        .load_fallback_bytes(
            &synthetic_font_with("Kana", &[glyph('a'), glyph('あ')], 800),
            0,
        )
        .unwrap();
    fonts
        .load_symbol_fallback_bytes(&synthetic_font_with("Symbols", &[glyph('✔')], 800), 0)
        .unwrap();
    let name = |face: Option<&FontFace>| face.and_then(FontFace::name).map(str::to_owned);
    assert_eq!(name(fonts.fallback_face('a')).as_deref(), Some("Kana"));
    assert_eq!(name(fonts.fallback_face('あ')).as_deref(), Some("Kana"));
    assert_eq!(name(fonts.fallback_face('✔')).as_deref(), Some("Symbols"));
    assert!(fonts.fallback_face('b').is_none(), "only the slot has it");
    assert_eq!(name(fonts.glyph_face(0, 'a')).as_deref(), Some("Slot"));
    assert_eq!(name(fonts.glyph_face(0, 'あ')).as_deref(), Some("Kana"));
}

#[test]
fn slots_loaded_from_the_same_face_share_one_parsed_font() {
    let bytes = synthetic_font("Test Sans");
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &bytes).unwrap();
    fonts.load_font_bytes(2, &bytes).unwrap();
    fonts.load_fallback_bytes(&bytes, 0).unwrap();
    let first = fonts.fonts[0].clone().unwrap();
    assert!(Arc::ptr_eq(&first, fonts.fonts[2].as_ref().unwrap()));
    assert!(Arc::ptr_eq(&first, fonts.fonts[FALLBACK].as_ref().unwrap()));
    // Other bytes are another font, and the shared one stays with the others.
    fonts
        .load_font_bytes(1, &synthetic_font("Other Sans"))
        .unwrap();
    assert!(!Arc::ptr_eq(&first, fonts.fonts[1].as_ref().unwrap()));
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
    assert!(Arc::ptr_eq(&font, fonts.fonts[0].as_ref().unwrap()));
    assert!(
        !fonts.cache.borrow().is_empty(),
        "the glyph cache was dropped"
    );
    assert_eq!(drawn(&fonts, 0, 'm'), before);
    // A different face replaces it and empties the cache.
    fonts
        .load_font_bytes(0, &synthetic_font("Other Sans"))
        .unwrap();
    assert!(!Arc::ptr_eq(&font, fonts.fonts[0].as_ref().unwrap()));
    assert!(fonts.cache.borrow().is_empty());
    assert_eq!(fonts.font_name(0), Some("Other Sans"));
}

#[test]
fn what_a_face_covers_is_answered_from_its_tables() {
    let mut fonts = FontEngine::new();
    fonts
        .load_font_bytes(0, &synthetic_font("Test Sans"))
        .unwrap();
    assert!(fonts.covers('m') && fonts.covers('あ') && !fonts.covers('漢'));
    assert_eq!(fonts.uncovered_chars("mあ漢漢✔"), ['漢', '✔']);
    assert_eq!(fonts.drawing_font(0, 'm'), Some((0, "Test Sans")));
    assert_eq!(fonts.drawing_font(2, 'm'), Some((0, "Test Sans")));
    assert_eq!(fonts.drawing_font(0, '漢'), None);
    assert_eq!(fonts.font_name(0), Some("Test Sans"));
    assert_eq!(fonts.cell_height(0, 'm', 24), 24);
    assert_eq!(fonts.advance(0, 'm', 24), 19);
}

#[test]
fn the_baseline_spans_the_cell_by_the_faces_ascent_and_descent() {
    // Ascent 730 and descent 270 of an em of 1000: the baseline is 73% down the cell.
    let bytes = synthetic_font_with("Test Sans", &TEST_GLYPHS, 730);
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &bytes).unwrap();
    let face = fonts.fonts[0].as_ref().unwrap();
    for size in 6..=64 {
        assert_eq!(ascent(face, size), round_px(0.73 * px(size)), "size {size}");
    }
}

/// A version 0 `OS/2` table that is zero but for `usWinAscent` and `usWinDescent`.
fn os2_with_win_metrics(win_ascent: u16, win_descent: u16) -> Vec<u8> {
    let mut table = vec![0; 74];
    table.extend(win_ascent.to_be_bytes());
    table.extend(win_descent.to_be_bytes());
    table
}

/// The face of [`synthetic_font_with_tables`] (`hhea` 730 / -270 on an em of 1000) with a
/// Windows cell of `win_ascent + win_descent`.
fn face_with_win_metrics(win_ascent: u16, win_descent: u16) -> FontFace {
    let bytes = synthetic_font_with_tables(
        "Test Sans",
        &TEST_GLYPHS,
        730,
        vec![(*b"OS/2", os2_with_win_metrics(win_ascent, win_descent))],
    );
    FontFace::from_bytes(&bytes, 0).unwrap()
}

#[test]
fn the_baseline_leaves_the_scaled_win_descent_below_it_when_the_cell_is_the_em() {
    // A Windows cell of 800 + 200, no internal leading: `size - round(size × 200 / 1000)`.
    let plain =
        FontFace::from_bytes(&synthetic_font_with("Test Sans", &TEST_GLYPHS, 730), 0).unwrap();
    assert_eq!(plain.gdi_ascent(20), None);
    assert_eq!(ascent(&plain, 20), 15);
    let with_os2 = face_with_win_metrics(800, 200);
    // Scaling `hhea` over the cell would give 15.
    assert_eq!(with_os2.gdi_ascent(20), Some(16));
    for size in 6..=64 {
        let expected = size - round_px(0.2 * px(size));
        assert_eq!(ascent(&with_os2, size), expected, "size {size}");
    }
}

#[test]
fn a_cell_taller_than_the_em_draws_the_baseline_up_by_half_the_added_height() {
    // DxLib's `FontAddHeight >> 1`: the cell's ascent less half of
    // the height the internal leading added.
    // 900 + 300 on an em of 1000 at 20: 18 - (24 - 20) / 2.
    let tall = face_with_win_metrics(900, 300);
    assert_eq!(tall.gdi_ascent(20), Some(16));
    assert_eq!(ascent(&tall, 20), 16);
    // 1000 + 250 on an em of 1000 (1024 + 256 on 1024) at 24: 24 - (30 - 24) / 2.
    assert_eq!(face_with_win_metrics(1000, 250).gdi_ascent(24), Some(21));
    for size in 6..=64 {
        let added = (round_px(1.2 * px(size)) - size).max(0);
        let expected = round_px(0.9 * px(size)) - added / 2;
        assert_eq!(ascent(&tall, size), expected, "size {size}");
    }
}

#[test]
fn glyphs_outlined_on_first_use_draw_the_same_in_any_order() {
    // A glyph is outlined when it is first drawn and then kept: two engines that meet the glyphs
    // in opposite orders, and a third that has drawn them all before, agree on every pixel.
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
fn a_space_rounds_half_up_at_the_supersampled_size_when_the_game_asks() {
    // 271 units of 1000 at 24 px is 6.504: the 8x cell is 52, half a pixel over 6.
    let glyph = |c| TestGlyph {
        c,
        advance: 271,
        bottom: 0,
    };
    let mut fonts = FontEngine::new();
    fonts
        .load_font_bytes(
            0,
            &synthetic_font_with("Half", &[glyph(' '), glyph('\u{3000}'), glyph('e')], 800),
        )
        .unwrap();
    assert_eq!(fonts.supersample(), 8);
    for c in [' ', '\u{3000}', 'e'] {
        assert_eq!(fonts.advance(0, c, 24), 6, "{c:?}: (52 + 2) / 8");
    }
    fonts.set_space_advance_half_round(true);
    assert_eq!(fonts.advance(0, ' ', 24), 7, "(52 + 4) / 8");
    assert_eq!(fonts.advance(0, '\u{3000}', 24), 7);
    assert_eq!(fonts.advance(0, 'e', 24), 6, "a glyph keeps the quarter");
}

#[test]
fn a_space_keeps_the_quarter_when_laid_out_above_presentation_scale_one() {
    let glyph = |c| TestGlyph {
        c,
        advance: 271,
        bottom: 0,
    };
    let mut fonts = FontEngine::new();
    fonts
        .load_font_bytes(0, &synthetic_font_with("Half", &[glyph(' ')], 800))
        .unwrap();
    fonts.set_space_advance_half_round(true);
    assert_eq!(fonts.advance(0, ' ', 24), 7);
    assert_eq!(fonts.with_layout_scale(1, || fonts.advance(0, ' ', 24)), 7);
    assert_eq!(
        fonts.with_layout_scale(2, || fonts.advance(0, ' ', 24)),
        6,
        "native measures at the logical size, so scale 2 keeps n / 4"
    );
    assert_eq!(fonts.advance(0, ' ', 24), 7, "the scale is restored");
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
    // The left edge lands on a whole pixel; partial coverage mixes at the right one.
    assert_eq!(fb.get_pixel(13, 25), Some(Color::rgb(200, 0, 0)));
    let mixed = (14..48).any(|x| {
        let edge = fb.get_pixel(x, 25).unwrap();
        edge.r > 0 && edge.r < 200 && edge.b > 0 && edge.b < 100
    });
    assert!(mixed, "no partly covered pixel on the row");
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
fn a_bordered_glyphs_shadow_is_as_wide_as_its_border() {
    let fonts = engine();
    let mut face = canvas();
    fonts.draw_glyph(&mut face, (10, 10), 0, 'm', 32, Color::WHITE);
    let (_, y0, x1, _) = ink(&face).unwrap();
    let paint = GlyphPaint {
        border: Some((1, Color::BLUE)),
        shadow: Some(Color::RED),
        ..GlyphPaint::new(Color::WHITE)
    };
    let mut fb = canvas();
    fonts.draw_glyph_painted(&mut fb, (10, 10), 0, 'm', 32, &paint);
    // One past the border: the shadow of the bordered glyph.
    let beyond = fb.get_pixel(x1 + 2, y0 + 8).unwrap();
    assert!(beyond.a > 0 && beyond.r > 0 && beyond.b == 0, "{beyond:?}");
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
fn one_bit_screen_text_draws_the_strike_the_size_names() {
    let mut fonts = strike_engine();
    fonts.set_font_mode(FontMode::OneBit);
    let ink = |fonts: &FontEngine| {
        let mut fb = FrameBuffer::new(16, 16);
        fb.clear(Color::TRANSPARENT);
        let paint = GlyphPaint {
            smooth: false,
            ..GlyphPaint::new(Color::WHITE)
        };
        fonts.draw_glyph_painted(&mut fb, (2, 1), 0, 'あ', 9, &paint);
        (0..16)
            .flat_map(|y| (0..16).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x as u32, y as u32).is_some_and(|p| p.a > 0))
            .collect::<Vec<(i32, i32)>>()
    };
    // The 9-pixel strike's five pixels, on the baseline of the screen text (the
    // face's ascent) and not the strike's own of 8.
    let shift = ascent(fonts.fonts[0].as_deref().unwrap(), 9) - 8;
    let strike: Vec<(i32, i32)> = [(3, 3), (5, 3), (4, 4), (3, 5), (5, 5)]
        .into_iter()
        .map(|(x, y)| (x, y + shift))
        .collect();
    assert_eq!(ink(&fonts), strike);
    // The pen still moves as the outline says.
    assert_eq!(fonts.advance(0, 'あ', 9), 9);
    // Smooth mode keeps the outline.
    fonts.set_font_mode(FontMode::Smooth);
    let smooth = ink(&fonts);
    assert_ne!(smooth, strike);
    assert!(smooth.len() > strike.len(), "{smooth:?}");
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

/// `FontEngine` of the synthetic font with an `OS/2` table of `win_ascent + win_descent`.
fn fonts_with_win_cell(win_ascent: u16, win_descent: u16) -> FontEngine {
    // Version 0 of the table: 78 bytes, `usWinAscent` at 74 and `usWinDescent` at 76.
    let mut os2 = vec![0u8; 78];
    os2[74..76].copy_from_slice(&win_ascent.to_be_bytes());
    os2[76..78].copy_from_slice(&win_descent.to_be_bytes());
    let bytes = synthetic_font_with_tables("Cell", &TEST_GLYPHS, 800, vec![(*b"OS/2", os2)]);
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &bytes).unwrap();
    // One pixel per `N` unit: GDI is asked for whole pixels per em.
    fonts.set_font_mode(FontMode::Retro);
    fonts
}

#[test]
fn a_face_with_a_short_win_cell_is_measured_at_the_size_gdi_gives_it() {
    // `m` is 800 units wide: at size 11 a plain face gives 9 (8.8), a face whose cell is 936 of
    // 1000 units is drawn at 12 and gives 10 (9.6); one whose cell is as tall as the em, or
    // taller, is not changed.
    let width = |fonts: &FontEngine| fonts.advance(0, 'm', 11);
    assert_eq!(width(&fonts_with_win_cell(702, 234)), 10);
    assert_eq!(width(&fonts_with_win_cell(800, 200)), 9);
    assert_eq!(width(&fonts_with_win_cell(900, 300)), 9);
    // The cell is not the line: the glyph still sits on the line of the size asked.
    assert_eq!(fonts_with_win_cell(702, 234).cell_height(0, 'm', 11), 11);
}

/// A face with a Windows cell of 900 + 300 and an `hhea` of 900 / -300 with `line_gap`, on an em
/// of 1000, its `m` as wide as the em.
fn line_gap_bytes(line_gap: i16) -> Vec<u8> {
    let mut os2 = vec![0u8; 78];
    os2[74..76].copy_from_slice(&900u16.to_be_bytes());
    os2[76..78].copy_from_slice(&300u16.to_be_bytes());
    let glyphs = [TestGlyph {
        c: 'm',
        advance: 1000,
        bottom: 0,
    }];
    let mut hhea = vec![0, 1, 0, 0];
    for v in [900i16, -300, line_gap, 1000, 0, 0, 1000, 1, 0, 0] {
        hhea.extend(v.to_be_bytes());
    }
    hhea.extend([0; 10]); // reserved, metric data format
    hhea.extend(2u16.to_be_bytes()); // metrics for `.notdef` and `m`
    let tables = vec![(*b"OS/2", os2), (*b"hhea", hhea)];
    synthetic_font_with_tables("Gap", &glyphs, 900, tables)
}

/// The advance and the baseline of `m` at size 16 in slot 0 of [`line_gap_bytes`].
fn line_gap_metrics(line_gap: i16) -> (i32, i32) {
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &line_gap_bytes(line_gap)).unwrap();
    fonts.set_font_mode(FontMode::Smooth);
    let face = fonts.fonts[0].as_ref().unwrap();
    (fonts.advance(0, 'm', 16), fonts.baseline(0, face, 16).0)
}

#[test]
fn line_gap_enlarges_the_em() {
    assert_eq!(line_gap_metrics(100), (18, 14));
}

#[test]
fn no_line_gap_keeps_the_em() {
    assert_eq!(line_gap_metrics(0), (16, 13));
}

#[test]
fn line_gap_leaves_a_linked_face_at_its_size() {
    // `m` is only in the linked face: the same advance with and without its line gap.
    let linked = |line_gap| {
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font_with("Primary", &TEST_GLYPHS[..1], 800))
            .unwrap();
        fonts
            .load_fallback_bytes(&line_gap_bytes(line_gap), 0)
            .unwrap();
        fonts.set_font_mode(FontMode::Smooth);
        fonts.advance(0, 'm', 16)
    };
    assert_eq!(linked(100), linked(0));
}

/// [`Raster::dilated`] as the disc of offsets it grows by is defined: every cell the maximum
/// coverage of the cells within `radius` of it.
fn dilated_by_disc(raster: &Raster, radius: u8) -> Vec<u8> {
    let r = i32::from(radius);
    let grow = usize::from(radius);
    let width = raster.width + 2 * grow;
    let mut coverage = vec![0u8; width * (raster.height + 2 * grow)];
    for (index, &ink) in raster.coverage.iter().enumerate() {
        let (col, row) = (index % raster.width, index / raster.width);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    let x = usize::try_from(i32::try_from(col + grow).unwrap() + dx).unwrap();
                    let y = usize::try_from(i32::try_from(row + grow).unwrap() + dy).unwrap();
                    let slot = &mut coverage[y * width + x];
                    *slot = (*slot).max(ink);
                }
            }
        }
    }
    coverage
}

#[test]
fn borders_grow_glyphs_by_the_disc_of_their_radius() {
    // A small glyph of varied coverage, grown by every border width.
    let coverage: Vec<u8> = (0..35u8).map(|i| i.wrapping_mul(53) % 7 * 40).collect();
    let raster = Raster {
        xmin: 2,
        ymin: -3,
        width: 5,
        height: 7,
        coverage,
    };
    for radius in 1..=MAX_BORDER_WIDTH {
        let grown = raster.dilated(radius);
        let r = usize::from(radius);
        assert_eq!((grown.width, grown.height), (5 + 2 * r, 7 + 2 * r));
        assert_eq!(
            (grown.xmin, grown.ymin),
            (2 - i32::from(radius), -3 - i32::from(radius))
        );
        assert_eq!(
            grown.coverage,
            dilated_by_disc(&raster, radius),
            "radius {radius}"
        );
    }
}

/// A bitmap of `rows` by itself, its corner at the pen.
fn pattern(rows: &[&[u8]]) -> Raster {
    Raster {
        xmin: 0,
        ymin: 0,
        width: rows[0].len(),
        height: rows.len(),
        coverage: rows.concat(),
    }
}

#[test]
fn a_smooth_outline_of_one_pixel_blends_the_glyph_over_all_eight_neighbours() {
    let rows = blended_rows(1).unwrap();
    // Two half-covered pixels side by side: where both reach, 1 - (127/255)^2 = 192/255.
    let grown = pattern(&[&[128, 128]]).blended(1, rows);
    assert_eq!((grown.xmin, grown.ymin, grown.width), (-1, -1, 4));
    assert_eq!(grown.coverage, [[128, 192, 192, 128]; 3].concat());
    // A diagonal: the corners are reached, and 1 - (155/255)(55/255) = 222/255 in the middle.
    let grown = pattern(&[&[100, 0], &[0, 200]]).blended(1, rows);
    #[rustfmt::skip]
    let expected = [
        100, 100, 100,   0,
        100, 222, 222, 200,
        100, 222, 222, 200,
          0, 200, 200, 200,
    ];
    assert_eq!(grown.coverage, expected);
    // A solid pixel stays solid whatever is blended with it.
    let grown = pattern(&[&[255, 60]]).blended(1, rows);
    assert_eq!(grown.coverage, [[255, 255, 255, 60]; 3].concat());
}

#[test]
fn a_smooth_outline_of_four_pixels_reaches_the_offsets_within_the_square_root_of_twenty() {
    let rows = blended_rows(4).unwrap();
    let shape = [
        "..#####..",
        ".#######.",
        "#########",
        "#########",
        "#########",
        "#########",
        "#########",
        ".#######.",
        "..#####..",
    ];
    let grown = pattern(&[&[128]]).blended(4, rows);
    assert_eq!(
        (grown.xmin, grown.ymin, grown.width, grown.height),
        (-4, -4, 9, 9)
    );
    let drawn: Vec<u8> = shape
        .iter()
        .flat_map(|row| row.bytes().map(|c| if c == b'#' { 128 } else { 0 }))
        .collect();
    assert_eq!(grown.coverage, drawn);
    // Two pixels side by side accumulate where both reach.
    let grown = pattern(&[&[128, 128]]).blended(4, rows);
    assert_eq!(
        grown.coverage[4 * 10..5 * 10],
        [128, 192, 192, 192, 192, 192, 192, 192, 192, 128]
    );
}

#[test]
fn only_smooth_text_at_a_measured_width_gets_the_blended_outline() {
    let fonts = engine();
    let face = fonts.font_at(0).unwrap();
    for width in 1..=MAX_BORDER_WIDTH {
        let plain = fonts.raster(0, face, 'm', 31, (0, 0, true));
        // The sharp one first: the smooth one must not be answered from its kept glyph.
        let sharp = fonts.raster(0, face, 'm', 31, (width, 0, false));
        let smooth = fonts.raster(0, face, 'm', 31, (width, 0, true));
        assert_eq!(
            sharp.coverage,
            plain.dilated(width).coverage,
            "width {width}"
        );
        let measured = width == 1 || width == 4;
        assert_eq!(smooth.coverage != sharp.coverage, measured, "width {width}");
    }
}

#[test]
fn a_full_glyph_cache_keeps_the_glyphs_still_drawn() {
    let mut cache = GlyphCache::default();
    let glyph = || Raster {
        xmin: 0,
        ymin: 0,
        width: 0,
        height: 0,
        coverage: Vec::new(),
    };
    let key = |n: usize| (0, 'a', i32::try_from(n).unwrap(), 0, 0, false);
    let kept = cache.get_or_insert_with(key(0), glyph);
    // Twice a generation of other glyphs, glyph 0 drawn between them all along.
    for n in 1..=2 * GlyphCache::GENERATION {
        cache.get_or_insert_with(key(n), glyph);
        let again = cache.get_or_insert_with(key(0), || unreachable!("glyph 0 was dropped"));
        assert!(Arc::ptr_eq(&kept, &again));
        assert!(cache.len() <= CACHE_LIMIT);
    }
    // Glyph 1, not drawn since, aged out.
    let mut rasterized = false;
    cache.get_or_insert_with(key(1), || {
        rasterized = true;
        glyph()
    });
    assert!(rasterized);
}

#[test]
fn the_generation_changes_only_when_a_setting_does() {
    let mut fonts = FontEngine::new();
    let start = fonts.generation();
    fonts.set_base_size(DEFAULT_BASE_FONT_SIZE);
    fonts.set_shadow_variable(0);
    fonts.set_thickness_variable(DEFAULT_FONT_THICKNESS);
    fonts.set_message_spacing(fonts.message_spacing);
    fonts.set_font_mode(fonts.font_mode());
    fonts.set_palette(Vec::new());
    fonts.set_picture_text(fonts.picture_text());
    assert_eq!(fonts.generation(), start, "the same values change nothing");
    let mut seen = vec![start];
    let mut changed = |fonts: &FontEngine, what: &str| {
        assert!(!seen.contains(&fonts.generation()), "{what}");
        seen.push(fonts.generation());
    };
    fonts.set_base_size(20);
    changed(&fonts, "base size");
    fonts.set_shadow_variable(2);
    changed(&fonts, "shadow");
    fonts.set_thickness_variable(8);
    changed(&fonts, "thickness");
    fonts.set_message_spacing(7);
    changed(&fonts, "message spacing");
    fonts.set_font_mode(FontMode::Retro);
    changed(&fonts, "font mode");
    fonts.set_palette(vec![Color::RED]);
    changed(&fonts, "palette");
    fonts.set_picture_text(PictureText::Vector { threshold: 1 });
    changed(&fonts, "picture text");
    fonts
        .load_font_bytes(0, &synthetic_font("Test Sans"))
        .unwrap();
    changed(&fonts, "font");
}

/// A reader of `bytes` that counts in `reads` how many times it runs.
fn counted_reader(
    key: &str,
    bytes: Vec<u8>,
    reads: &Arc<std::sync::atomic::AtomicUsize>,
) -> FontReader {
    let reads = Arc::clone(reads);
    FontReader::new(key, move |load| {
        reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        load(&bytes, 0);
    })
}

/// A counter of reader runs.
fn reads() -> Arc<std::sync::atomic::AtomicUsize> {
    Arc::new(std::sync::atomic::AtomicUsize::new(0))
}

/// How many times `reads` counted a reader run.
fn count(reads: &Arc<std::sync::atomic::AtomicUsize>) -> usize {
    reads.load(std::sync::atomic::Ordering::SeqCst)
}

/// A font named `name` drawing each of `chars` one em wide.
fn font_of(name: &str, chars: &[char]) -> Vec<u8> {
    let glyphs: Vec<TestGlyph> = chars
        .iter()
        .map(|&c| TestGlyph {
            c,
            advance: 1000,
            bottom: 0,
        })
        .collect();
    synthetic_font_with(name, &glyphs, 800)
}

#[test]
fn a_deferred_fallback_is_not_read_until_a_glyph_misses_every_other_font() {
    let symbol_reads = reads();
    let hangul_reads = reads();
    let mut fonts = engine();
    fonts.defer_symbol_fallback(counted_reader(
        "symbols",
        font_of("Symbols", &['✔']),
        &symbol_reads,
    ));
    fonts.defer_hangul_fallback(counted_reader(
        "hangul",
        font_of("Hangul", &['한']),
        &hangul_reads,
    ));
    assert_eq!(fonts.pending_fallbacks(), 2);
    assert!(fonts.held_face(SYMBOL_FALLBACK).is_none());
    assert!(fonts.held_face(HANGUL_FALLBACK).is_none());
    assert!(!fonts.covers_held('✔'), "an unread fallback covers nothing");
    #[cfg(feature = "mem-stats")]
    {
        let memory = fonts.memory();
        assert_eq!(memory.fonts, 1, "only the primary font is held");
        assert_eq!(
            memory.face_bytes,
            fonts.held_face(0).map_or(0, |face| face.held_bytes())
        );
    }
    // Text the primary font draws never reaches the fallbacks.
    let _ = drawn(&fonts, 0, 'm');
    assert!(fonts.covers('a'));
    assert_eq!(fonts.uncovered_chars("lima"), Vec::<char>::new());
    assert_eq!((count(&symbol_reads), count(&hangul_reads)), (0, 0));

    // The symbol font is searched before the Hangul one, and only it is read for its glyph.
    assert!(fonts.covers('✔'));
    assert_eq!((count(&symbol_reads), count(&hangul_reads)), (1, 0));
    assert_eq!(fonts.pending_fallbacks(), 1);
    let _ = drawn(&fonts, 0, '✔');
    assert!(fonts.covers('✔'));
    assert_eq!(count(&symbol_reads), 1, "a reader runs once");

    assert!(fonts.covers('한'));
    assert_eq!((count(&symbol_reads), count(&hangul_reads)), (1, 1));
    assert_eq!(fonts.pending_fallbacks(), 0);
    assert!(fonts.covers_held('한'));
    #[cfg(feature = "mem-stats")]
    assert_eq!(fonts.memory().fonts, 3);
}

#[test]
fn a_deferred_fallback_draws_and_measures_as_a_loaded_one() {
    let symbols = font_of("Symbols", &['✔', '✨']);
    let hangul = font_of("Hangul", &['한', '글']);
    let mut loaded = engine();
    loaded.load_symbol_fallback_bytes(&symbols, 0).unwrap();
    loaded.load_hangul_fallback_bytes(&hangul, 0).unwrap();
    let mut deferred = engine();
    deferred.defer_symbol_fallback(FontReader::from_vec(symbols, 0));
    deferred.defer_hangul_fallback(FontReader::from_vec(hangul, 0));
    for c in ['✔', '✨', '한', '글', 'm', 'z'] {
        assert_eq!(
            deferred.advance(0, c, 16),
            loaded.advance(0, c, 16),
            "{c:?}"
        );
        assert_eq!(deferred.covers(c), loaded.covers(c), "{c:?}");
        for slot in [0, 2] {
            assert_eq!(drawn(&deferred, slot, c), drawn(&loaded, slot, c), "{c:?}");
        }
    }
    assert_eq!(
        deferred.uncovered_chars("✔한z"),
        loaded.uncovered_chars("✔한z")
    );
    assert_eq!(deferred.min_size(), loaded.min_size());
    #[cfg(feature = "mem-stats")]
    {
        let (deferred, loaded) = (deferred.memory(), loaded.memory());
        assert_eq!(deferred.fonts, loaded.fonts);
        assert_eq!(deferred.face_bytes, loaded.face_bytes);
    }
}

#[test]
fn a_deferred_fallback_that_cannot_be_read_leaves_its_place_empty() {
    let none = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut fonts = FontEngine::new();
    let counter = Arc::clone(&none);
    fonts.defer_symbol_fallback(FontReader::new("missing", move |_| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    assert_eq!(fonts.min_size(), *FONT_SIZES.start());
    assert!(!fonts.covers('✔'));
    assert!(!fonts.covers('✔'));
    assert_eq!(count(&none), 1, "a failed read is not retried");
    assert_eq!(fonts.pending_fallbacks(), 0);
    assert_eq!(fonts.min_size(), BITMAP_SIZE, "no font is left");
    assert_eq!(drawn(&fonts, 0, '✔'), drawn(&FontEngine::new(), 0, '✔'));

    let corrupt = reads();
    fonts.defer_hangul_fallback(counted_reader("corrupt", b"junk".to_vec(), &corrupt));
    assert!(!fonts.covers('한'));
    assert!(!fonts.covers('한'));
    assert_eq!(count(&corrupt), 1);
    assert_eq!(fonts.pending_fallbacks(), 0);
    assert!(fonts.held_face(HANGUL_FALLBACK).is_none());
    assert_eq!(fonts.uncovered_chars("한"), vec!['한']);
}

#[test]
fn a_reader_of_the_registered_key_keeps_what_the_first_one_read() {
    let first = reads();
    let again = reads();
    let mut fonts = FontEngine::new();
    fonts.defer_symbol_fallback(counted_reader(
        "seguisym",
        font_of("Symbols", &['✔']),
        &first,
    ));
    assert!(fonts.covers('✔'));
    fonts.defer_symbol_fallback(counted_reader(
        "seguisym",
        font_of("Other", &['✨']),
        &again,
    ));
    assert!(fonts.covers('✔') && !fonts.covers('✨'));
    assert_eq!((count(&first), count(&again)), (1, 0));
    assert_eq!(fonts.pending_fallbacks(), 0);

    // Another key replaces the font, read again at its first use.
    let other = reads();
    fonts.defer_symbol_fallback(counted_reader("other", font_of("Other", &['✨']), &other));
    assert_eq!(fonts.pending_fallbacks(), 1);
    assert!(fonts.covers('✨') && !fonts.covers('✔'));
    assert_eq!(count(&other), 1);
}

#[test]
fn loading_a_fallback_over_a_deferred_one_drops_its_reader_unread() {
    let deferred = reads();
    let mut fonts = FontEngine::new();
    fonts.defer_symbol_fallback(counted_reader(
        "symbols",
        font_of("Deferred", &['✔']),
        &deferred,
    ));
    fonts
        .load_symbol_fallback_bytes(&font_of("Loaded", &['✨']), 0)
        .unwrap();
    assert_eq!(fonts.pending_fallbacks(), 0);
    assert!(fonts.covers('✨') && !fonts.covers('✔'));
    assert_eq!(count(&deferred), 0);
}

#[test]
fn a_deferred_fallback_of_a_slots_face_shares_its_parsed_font() {
    let bytes = font_of("Both", &['m', '✔']);
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(1, &bytes).unwrap();
    fonts.defer_symbol_fallback(FontReader::from_vec(bytes, 0));
    assert!(fonts.font_at(SYMBOL_FALLBACK).is_some());
    let slot = fonts.held_face(1).unwrap();
    assert!(Arc::ptr_eq(slot, fonts.held_face(SYMBOL_FALLBACK).unwrap()));
    #[cfg(feature = "mem-stats")]
    assert_eq!(fonts.memory().fonts, 1, "one face held for both places");
}

/// The synthetic font of `weight` in slot 0, at thickness `thickness`.
fn thick_fonts(weight: u16, thickness: i32) -> FontEngine {
    let mut os2 = vec![0u8; 78];
    os2[4..6].copy_from_slice(&weight.to_be_bytes());
    let bytes = synthetic_font_with_tables("Thick", &TEST_GLYPHS, 800, vec![(*b"OS/2", os2)]);
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &bytes).unwrap();
    fonts.set_font_mode(FontMode::Smooth);
    fonts.set_thickness_variable(thickness);
    fonts
}

/// `m` drawn at size 12 by [`thick_fonts`]: every pixel's alpha.
fn thick_ink(weight: u16, thickness: i32) -> Vec<u8> {
    let fonts = thick_fonts(weight, thickness);
    let mut frame = FrameBuffer::new(16, 16);
    frame.clear(Color::TRANSPARENT);
    fonts.draw_glyph(&mut frame, (2, 1), 0, 'm', 12, Color::WHITE);
    (0..16)
        .flat_map(|y| (0..16).map(move |x| (x, y)))
        .map(|(x, y)| frame.get_pixel(x, y).map_or(0, |p| p.a))
        .collect()
}

#[test]
fn font_thickness_six_widens_each_advance_at_the_supersampled_size() {
    // `m` is 800 units wide: 77 supersampled pixels at size 12, 78 emboldened.
    let advance = |weight, thickness| thick_fonts(weight, thickness).advance(0, 'm', 12);
    assert_eq!(advance(400, 5), 9);
    assert_eq!(advance(400, 6), 10);
    assert_eq!(advance(700, 6), 9, "a bold face is not emboldened");
}

#[test]
fn font_thickness_five_and_below_leaves_glyphs_unchanged() {
    assert_eq!(
        thick_fonts(400, 1).advance(0, 'm', 12),
        thick_fonts(400, 5).advance(0, 'm', 12)
    );
    assert_eq!(thick_ink(400, 1), thick_ink(400, 5));
}

#[test]
fn font_thickness_six_draws_a_heavier_glyph() {
    let covered = |ink: Vec<u8>| ink.iter().map(|&a| u32::from(a)).sum::<u32>();
    assert!(covered(thick_ink(400, 6)) > covered(thick_ink(400, 5)));
    assert_eq!(thick_ink(700, 6), thick_ink(700, 5));
}

/// A font whose face holds a `CFF ` table (the outlines stay `glyf`, which is what is drawn),
/// of `weight`, with `m` 780 units wide, at thickness `thickness`.
fn cff_fonts(weight: u16, thickness: i32) -> FontEngine {
    let mut os2 = vec![0u8; 78];
    os2[4..6].copy_from_slice(&weight.to_be_bytes());
    let m = TestGlyph {
        c: 'm',
        advance: 780,
        bottom: 0,
    };
    let bytes = synthetic_font_with_tables(
        "Cff",
        &[m],
        800,
        vec![(*b"OS/2", os2), (*b"CFF ", vec![1, 0, 4, 1])],
    );
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &bytes).unwrap();
    fonts.set_font_mode(FontMode::Smooth);
    fonts.set_thickness_variable(thickness);
    fonts
}

/// The columns and rows holding ink when `m` is drawn at size 22 by [`cff_fonts`].
fn cff_ink_box(weight: u16, thickness: i32) -> (usize, usize) {
    let fonts = cff_fonts(weight, thickness);
    let mut frame = FrameBuffer::new(48, 48);
    frame.clear(Color::TRANSPARENT);
    fonts.draw_glyph(&mut frame, (8, 8), 0, 'm', 22, Color::WHITE);
    let inked: Vec<(u32, u32)> = (0..48)
        .flat_map(|y| (0..48).map(move |x| (x, y)))
        .filter(|&(x, y)| frame.get_pixel(x, y).is_some_and(|p| p.a > 0))
        .collect();
    let mut columns: Vec<u32> = inked.iter().map(|p| p.0).collect();
    let mut rows: Vec<u32> = inked.iter().map(|p| p.1).collect();
    columns.sort_unstable();
    columns.dedup();
    rows.sort_unstable();
    rows.dedup();
    (columns.len(), rows.len())
}

#[test]
fn a_cff_face_adds_a_37th_of_the_em_to_each_supersampled_advance() {
    // `m` at size 22 is 137 supersampled pixels on an em of 176: round(176 / 37) = 5 more
    // reaches 18 pixels, where the TrueType rule's 1 stays at 17.
    let advance = |weight, thickness, size| cff_fonts(weight, thickness).advance(0, 'm', size);
    assert_eq!(advance(400, 6, 22), 18);
    // 187 on an em of 240, and 6 more.
    assert_eq!(advance(400, 6, 30), 24);
    assert_eq!(advance(400, 5, 22), 17);
    assert_eq!(advance(700, 6, 22), 17, "a bold face is not emboldened");
}

#[test]
fn a_cff_face_is_emboldened_sideways_only() {
    let (plain_columns, plain_rows) = cff_ink_box(700, 6);
    let (bold_columns, bold_rows) = cff_ink_box(400, 6);
    assert!(
        bold_columns > plain_columns,
        "{bold_columns} > {plain_columns}"
    );
    assert_eq!(bold_rows, plain_rows);
}

/// `m` rasterized at `size` by [`thick_fonts`] in `mode`: its left and bottom offsets, and the
/// ink across its middle row and up its middle column, in pixels of coverage.
fn stem_box(weight: u16, mode: FontMode, size: i32) -> (i32, i32, f32, f32) {
    let mut fonts = thick_fonts(weight, 6);
    fonts.set_font_mode(mode);
    let face = fonts.font_at(0).unwrap();
    let raster = fonts.raster(0, face, 'm', size, (0, 0, false));
    let ink =
        |cells: &mut dyn Iterator<Item = &u8>| cells.map(|&c| f32::from(c)).sum::<f32>() / 255.0;
    let (width, height) = (raster.width, raster.height);
    let middle_row = raster.coverage.chunks(width).nth(height / 2).unwrap();
    let middle_column = raster.coverage.iter().skip(width / 2).step_by(width);
    (
        raster.xmin,
        raster.ymin,
        ink(&mut middle_row.iter()),
        ink(&mut { middle_column }),
    )
}

#[test]
fn an_emboldened_truetype_glyph_grows_rightward_and_up_from_a_smaller_em() {
    // Size 48 is 384 supersampled pixels: the outline is drawn 7 smaller and smeared 8 right
    // and 7 up, so the 600-unit box gains about half a pixel of width and a quarter of height.
    let (left, bottom, width, height) = stem_box(700, FontMode::Smooth, 48);
    let (bold_left, bold_bottom, bold_width, bold_height) = stem_box(400, FontMode::Smooth, 48);
    // The smaller em may round its left edge to the pixel before.
    assert_eq!(bold_bottom, bottom);
    assert!(
        (0..=1).contains(&(left - bold_left)),
        "{left} vs {bold_left}"
    );
    assert!(
        (0.3..0.7).contains(&(bold_width - width)),
        "{bold_width} vs {width}"
    );
    assert!(
        (0.1..0.4).contains(&(bold_height - height)),
        "{bold_height} vs {height}"
    );
}

#[test]
fn a_small_one_bit_truetype_glyph_is_emboldened_one_pixel_to_the_right() {
    let (left, bottom, width, height) = stem_box(700, FontMode::OneBit, 20);
    let (bold_left, bold_bottom, bold_width, bold_height) = stem_box(400, FontMode::OneBit, 20);
    assert_eq!((bold_left, bold_bottom), (left, bottom));
    assert!(
        (0.99..1.01).contains(&(bold_width - width)),
        "{bold_width} vs {width}"
    );
    assert!(
        (bold_height - height).abs() < 0.01,
        "{bold_height} vs {height}"
    );
}

#[test]
fn a_face_with_internal_leading_keeps_the_fraction_of_its_baseline() {
    // A Windows cell of 1160 + 288 on an em of 1000 (Noto Sans JP's): GDI's ascent of the
    // second font, less half the rows it added, in eighths of a pixel.
    let face = face_with_win_metrics(1160, 288);
    for (size, eighths) in [
        (13, 104),
        (17, 133),
        (26, 200),
        (27, 203),
        (31, 240),
        (35, 269),
    ] {
        assert_eq!(face.slot_baseline(size, 8), Some(eighths), "size {size}");
    }
}

#[test]
fn a_substitute_face_keeps_the_size_asked_for() {
    let mut fonts = FontEngine::new();
    let bytes = line_gap_bytes(100);
    fonts.load_substitute_face(0, &bytes, 0).unwrap();
    assert_eq!(fonts.advance(0, 'm', 16), 16);
    // The same file named by its own name is asked for again, taller.
    fonts.load_font_bytes(1, &bytes).unwrap();
    assert_eq!(fonts.advance(1, 'm', 16), 18);
}

/// A glyph drawn from a bitmap several times larger starts on a whole pixel, the one its left
/// column in that bitmap rounds to; only the fraction above the column's pixel is carried up.
#[test]
fn a_supersampled_glyph_starts_on_the_pixel_its_origin_rounds_to() {
    let fonts = engine();
    let face = fonts.font_at(0).unwrap();
    let true_left = face.rasterize('m', 32.0);
    let placed = face.rasterize_placed('m', 32.0, Hinting::None, 0.0, 8);
    // Left side bearing 3.2 px: column 25 of the bitmap, (25 + 2) / 8 = 3.
    assert_eq!((true_left.xmin, placed.xmin), (3, 3));
    assert_eq!(
        true_left.coverage[true_left.width * (true_left.height / 2)],
        203
    );
    assert_eq!(placed.coverage[placed.width * (placed.height / 2)], 255);
    let cases = [(0, 0), (5, 0), (6, 1), (13, 1), (14, 2)];
    // Left of the pen: rounding toward zero would put -3 and -11 a pixel to the right.
    let left = [(-2, 0), (-3, -1), (-7, -1), (-11, -2)];
    for (origin, pixel) in cases.into_iter().chain(left) {
        assert_eq!(crate::font_face::reduced_left(origin, 8), pixel, "{origin}");
    }
}
