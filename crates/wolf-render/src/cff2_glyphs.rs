//! Regression tests for CFF2 glyph outlines (the phone's `Noto Sans CJK JP`
//! is a CFF2 font): `ttf-parser` 0.25.1 never closes the last contour of a
//! CFF2 glyph, and `fontdue` fills an unclosed contour's whole box. The fix
//! is the patched copy in `third_party/ttf-parser` (see its `PATCHES.md`).

use crate::color::Color;
use crate::font_engine::FontEngine;
use crate::framebuffer::FrameBuffer;
use crate::test_font::{TestGlyph, synthetic_cff2_font};

/// CFF2 charstring numbers as 3-byte `shortint`s.
fn operand(v: i16) -> [u8; 3] {
    let [hi, lo] = v.to_be_bytes();
    [28, hi, lo]
}

/// `moveto` then `lineto`s, as CFF2 charstring bytes (no `endchar`: CFF2
/// has none).
fn charstring(start: (i16, i16), steps: &[(i16, i16)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(operand(start.0));
    out.extend(operand(start.1));
    out.push(21); // rmoveto
    for &(dx, dy) in steps {
        out.extend(operand(dx));
        out.extend(operand(dy));
    }
    out.push(5); // rlineto
    out
}

/// An `L`, counter-clockwise from (101, 0), whose last point is (102, 734):
/// the closing edge back to the start is slightly slanted, as in the Noto
/// glyphs, and is left to the font parser (a horizontal closing edge would
/// add no coverage even unclosed).
fn l_charstring() -> Vec<u8> {
    charstring(
        (101, 0),
        &[(699, 0), (0, 150), (-550, 0), (0, 584), (-148, 0)],
    )
}

fn cff2_engine() -> FontEngine {
    let glyphs = [TestGlyph {
        c: 'L',
        advance: 900,
        bottom: 0,
    }];
    let font = synthetic_cff2_font("Test CFF2", &glyphs, &[Vec::new(), l_charstring()]);
    let mut fonts = FontEngine::new();
    fonts.load_font_bytes(0, &font).unwrap();
    fonts
}

#[test]
fn an_l_from_a_cff2_font_is_not_a_solid_box() {
    let fonts = cff2_engine();
    assert_eq!(
        fonts.drawing_font(0, 'L'),
        Some((0, "Test CFF2")),
        "the glyph must come from the CFF2 font, not a fallback"
    );
    let mut frame = FrameBuffer::new(64, 64);
    fonts.draw_glyph(&mut frame, (8, 8), 0, 'L', 40, Color::WHITE);
    let lit = |x: u32, y: u32| frame.get_pixel(x, y).is_some_and(|c| c != Color::BLACK);
    let ink: Vec<(u32, u32)> = (0..64)
        .flat_map(|y| (0..64).map(move |x| (x, y)))
        .filter(|&(x, y)| lit(x, y))
        .collect();
    assert!(!ink.is_empty(), "the glyph draws nothing");
    let left = ink.iter().map(|p| p.0).min().unwrap();
    let right = ink.iter().map(|p| p.0).max().unwrap();
    let top = ink.iter().map(|p| p.1).min().unwrap();
    let bottom = ink.iter().map(|p| p.1).max().unwrap();
    let area = u32::try_from(ink.len()).unwrap();
    let bounds = (right - left + 1) * (bottom - top + 1);
    // The L covers about 38% of its box; a solid block covers all of it.
    assert!(area * 100 < bounds * 60, "{area} of {bounds} pixels lit");
    assert!(lit(left + 1, bottom - 1), "the foot of the L is ink");
    assert!(lit(left + 1, top + 1), "the stem of the L is ink");
    assert!(!lit(right - 1, top + 1), "the box above the foot is empty");
}

/// The patch for `ttf-parser` must not be dropped silently: either the
/// workspace builds the patched path crate, or the registry crate is a
/// release newer than 0.25.1 (which the test above then has to accept).
#[test]
fn the_patched_ttf_parser_is_resolved_until_upstream_releases_the_fix() {
    let lock = include_str!("../../../Cargo.lock");
    let package = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"ttf-parser\"") && p.contains("version = \"0.25."))
        .expect("the lock file lists ttf-parser 0.25");
    let patched = !package.contains("source = ");
    let newer =
        !package.contains("version = \"0.25.0\"") && !package.contains("version = \"0.25.1\"");
    assert!(
        patched || newer,
        "ttf-parser 0.25.1 from crates.io has no CFF2 close; keep [patch.crates-io] \
         pointing at third_party/ttf-parser (see its PATCHES.md)"
    );
}
