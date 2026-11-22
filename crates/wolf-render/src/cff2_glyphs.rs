//! Regression tests for CFF2 glyph outlines (the phone's `Noto Sans CJK JP`
//! is a CFF2 font). The `ttf-parser` 0.25.1 that `fontdue` read fonts with
//! never closed the last contour of a CFF2 glyph, and `fontdue` filled an
//! unclosed contour's whole box, so the engine carried a patched copy of it;
//! `skrifa` closes every contour itself. The curves of a glyph are filled to
//! within a fraction of a pixel of their area.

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

/// A circle of radius `r` units around `(cx, cy)` from four `rrcurveto`s, counter-clockwise from
/// its rightmost point (the control points a quarter arc's cubic takes, `0.5523 r` along the
/// tangents).
fn circle_charstring(cx: i16, cy: i16, r: i16) -> Vec<u8> {
    let k = i16::try_from((i32::from(r) * 5523 + 5000) / 10000).unwrap();
    let (a, b) = (r - k, k);
    let mut out = Vec::new();
    for v in [cx + r, cy] {
        out.extend(operand(v));
    }
    out.push(21); // rmoveto
    let curves = [
        [0, b, -a, a, -b, 0],
        [-b, 0, -a, -a, 0, -b],
        [0, -b, a, -a, b, 0],
        [b, 0, a, a, 0, b],
    ];
    for v in curves.into_iter().flatten() {
        out.extend(operand(v));
    }
    out.push(8); // rrcurveto
    out
}

#[test]
fn a_cff2_circle_is_filled_to_its_area() {
    let glyphs = [TestGlyph {
        c: 'O',
        advance: 1000,
        bottom: 0,
    }];
    let font = synthetic_cff2_font(
        "Test CFF2",
        &glyphs,
        &[Vec::new(), circle_charstring(500, 400, 300)],
    );
    let face = crate::font_face::FontFace::from_vec(font, 0).unwrap();
    // 300 units of an em of 1000 at 20 pixels per em: a radius of 6 pixels.
    let glyph = face.rasterize('O', 20.0);
    let ink: f64 = glyph.coverage.iter().map(|&a| f64::from(a) / 255.0).sum();
    let area = std::f64::consts::PI * 36.0;
    // Curves flattened to within a quarter or half of a pixel (`zeno`'s own tolerance) lose
    // over a pixel of the area to the chords; the pen's flattening loses a hundredth of that.
    assert!(
        (ink - area).abs() < 0.3,
        "{ink:.3} pixels of ink for {area:.3}"
    );
    assert_eq!(
        (glyph.xmin, glyph.ymin, glyph.width, glyph.height),
        (4, 2, 12, 12)
    );
}
