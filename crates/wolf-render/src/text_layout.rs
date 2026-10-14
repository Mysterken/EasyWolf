//! Layout of text pictures: where each character of an [`ExpandedText`]
//! goes, following Game.exe's text layout.
//!
//! Game.exe lays a text out twice, measuring then drawing (codes
//! handled):
//!
//! - a pen starts at `(0, 0)`; each character is drawn at the pen and moves
//!   it right by its width less the letter spacing (`\-`);
//! - `\ax` / `\ay` move the pen to a position, `\mx` / `\my` by an offset;
//! - a line break puts the pen back at `x = 0` and moves it down by the
//!   line's height (its largest font, or `\m`) plus the line spacing
//!   (`\space`);
//! - each line's width is the furthest the pen reached on it, recorded
//!   after each character, after `\ax` and `\mx`, and before `\ay` and
//!   `\my`, so `\ax` past the text widens its line;
//! - a line is aligned within the widest line: shifted by
//!   `(widest - width) × align / 2`, align 0 left, 1 center, 2 right;
//! - a character sits on the bottom of its line: smaller fonts are moved
//!   down by `line height - font size`.
//!
//! The built-in font has one 8 x 8 face. A font size draws it scaled by
//! `size / 8` (at least 1), and fonts smaller than a glyph are laid out as
//! 8 pixels tall, so lines never overlap; each character advances by the
//! scaled glyph width. Game.exe measures real fonts instead (not
//! reproduced).

use wolf_core::text_codes::{Align, ExpandedText, LayoutCode, TextSpan};

use crate::font::GLYPH_SIZE;

/// Font size of text before any `\f` (Game.exe uses its default font size,
/// global, not decoded): the built-in glyph size.
pub const DEFAULT_FONT_SIZE: i32 = 8;
/// Pixels added at a line break without `\space` (Game.exe reads it from
/// `Game.dat`; which setting text pictures use is open): the gap between
/// dialog lines, [`crate::dialog::LINE_HEIGHT`] less a glyph.
pub const DEFAULT_LINE_SPACING: i32 = 2;
/// Font sizes Game.exe accepts (version 2.20 and later, screen
/// multiplier 1).
const FONT_SIZES: std::ops::RangeInclusive<i32> = 4..=128;

/// One character placed by [`layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedGlyph {
    pub c: char,
    /// Top-left of the glyph, relative to the text's top-left.
    pub x: i32,
    pub y: i32,
    /// How many times larger than 8 x 8 the glyph is drawn.
    pub scale: u32,
}

/// A text laid out: its characters and its size.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLayout {
    pub glyphs: Vec<PlacedGlyph>,
    pub width: u32,
    pub height: u32,
}

/// What Game.exe records of a line.
#[derive(Debug, Clone, Copy, Default)]
struct LineExtent {
    /// The furthest pen x recorded.
    width: i32,
    /// The pen y and line height at the last record.
    y: i32,
    height: i32,
}

/// The pen and the settings that carry from code to code.
struct Pen {
    x: i32,
    y: i32,
    font: i32,
    letter_spacing: i32,
    line_spacing: Option<i32>,
    /// The line's height so far: its largest font, or `\m`.
    line_height: i32,
}

impl Pen {
    fn record(&self, extent: &mut LineExtent) {
        extent.width = extent.width.max(self.x);
        extent.y = self.y;
        extent.height = self.line_height;
    }
}

/// Places every character of `text`.
pub fn layout(text: &ExpandedText) -> TextLayout {
    let mut pen = Pen {
        x: 0,
        y: 0,
        font: layout_size(DEFAULT_FONT_SIZE),
        letter_spacing: 0,
        line_spacing: None,
        line_height: 0,
    };
    let mut extents = vec![LineExtent::default(); text.lines.len()];
    // Pen positions and the line of each character, before alignment.
    let mut placed = Vec::new();
    for (index, (line, extent)) in text.lines.iter().zip(&mut extents).enumerate() {
        if index > 0 {
            let height = if pen.line_height == 0 {
                pen.font
            } else {
                pen.line_height
            };
            let spacing = pen.line_spacing.unwrap_or(DEFAULT_LINE_SPACING);
            pen.x = 0;
            pen.y = pen.y.saturating_add(height).saturating_add(spacing);
            pen.line_height = pen.font;
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => {
                    for c in text.chars() {
                        pen.line_height = pen.line_height.max(pen.font);
                        let scale = glyph_scale(pen.font);
                        let glyph_height = to_i32(GLYPH_SIZE.saturating_mul(scale));
                        placed.push((
                            index,
                            PlacedGlyph {
                                c,
                                x: pen.x,
                                y: pen.y.saturating_add(pen.line_height - glyph_height),
                                scale,
                            },
                        ));
                        pen.x = pen
                            .x
                            .saturating_add(glyph_height)
                            .saturating_sub(pen.letter_spacing);
                        pen.record(extent);
                    }
                }
                TextSpan::Code(code) => apply(*code, &mut pen, extent),
            }
        }
    }
    let width = extents.iter().map(|e| e.width).max().unwrap_or(0).max(0);
    let height = extents
        .iter()
        .map(|e| e.y.saturating_add(e.height))
        .max()
        .unwrap_or(0)
        .max(0);
    let glyphs = placed
        .into_iter()
        .map(|(index, glyph)| {
            let line = &text.lines[index];
            let free = width.saturating_sub(extents[index].width);
            let shift = match line.align {
                Align::Left => 0,
                Align::Center => free / 2,
                Align::Right => free,
            };
            PlacedGlyph {
                x: glyph.x.saturating_add(shift),
                ..glyph
            }
        })
        .collect();
    TextLayout {
        glyphs,
        width: u32::try_from(width).unwrap_or(0),
        height: u32::try_from(height).unwrap_or(0),
    }
}

/// Applies one layout code, recording the line where Game.exe does.
fn apply(code: LayoutCode, pen: &mut Pen, extent: &mut LineExtent) {
    match code {
        LayoutCode::FontSize(size) => {
            pen.font = layout_size(size);
            pen.line_height = pen.line_height.max(pen.font);
        }
        LayoutCode::LineSize(size) => pen.line_height = layout_size(size),
        LayoutCode::LetterSpacing(spacing) => pen.letter_spacing = spacing,
        LayoutCode::LineSpacing(spacing) => pen.line_spacing = Some(spacing),
        LayoutCode::PenX(x) => {
            pen.x = x;
            pen.record(extent);
        }
        LayoutCode::MoveX(dx) => {
            pen.x = pen.x.saturating_add(dx);
            pen.record(extent);
        }
        LayoutCode::PenY(y) => {
            pen.record(extent);
            pen.y = y;
        }
        LayoutCode::MoveY(dy) => {
            pen.record(extent);
            pen.y = pen.y.saturating_add(dy);
        }
    }
}

/// A font size as laid out: within Game.exe's sizes, and at least one
/// glyph tall.
fn layout_size(size: i32) -> i32 {
    size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
        .max(to_i32(GLYPH_SIZE))
}

/// How many times larger than 8 x 8 a font size draws the built-in glyphs.
fn glyph_scale(font: i32) -> u32 {
    u32::try_from(font)
        .map_or(1, |font| font / GLYPH_SIZE)
        .max(1)
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::LINE_HEIGHT;
    use pretty_assertions::assert_eq;
    use wolf_core::text_codes::expand;

    fn laid_out(raw: &str) -> TextLayout {
        layout(&expand(raw, |_, _| None))
    }

    /// `(char, x, y)` of each glyph.
    fn positions(layout: &TextLayout) -> Vec<(char, i32, i32)> {
        layout.glyphs.iter().map(|g| (g.c, g.x, g.y)).collect()
    }

    #[test]
    fn plain_lines_stack_at_the_dialog_line_height() {
        let text = laid_out("ab\nc");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 8, 0), ('c', 0, 10)]);
        assert_eq!((text.width, text.height), (16, 18));
        assert_eq!(
            to_i32(LINE_HEIGHT),
            DEFAULT_FONT_SIZE + DEFAULT_LINE_SPACING
        );
    }

    #[test]
    fn pen_moves_place_the_ally_box_hp_row() {
        // CE 178 line 318 as the battle shows it: "HP", the pen moved to the
        // gauge width 42, then the value on the label's row, right-aligned.
        let text = laid_out("\\f[6]\\EHP\\ax[42]\n<R>\\-[1]\\f[8]\\ay[0]\\my[-2]20\\my[2]");
        // The value advances 8 - 1 per digit: 14 wide, ending at 42.
        assert_eq!(
            positions(&text),
            [('H', 0, 0), ('P', 8, 0), ('2', 28, -2), ('0', 35, -2)]
        );
        // Line 1 is 8 tall; line 2 was last recorded at y -2 (before
        // "\\my[2]").
        assert_eq!((text.width, text.height), (42, 8));
    }

    #[test]
    fn line_spacing_and_centering_place_the_enemy_box() {
        // CE 179 lines 197 / 203: name and HP line, centered, no spacing.
        let text = laid_out("\\-[1]<C>\\E\\space[0]\\f[6]Black Dragon\nHP \\font[1]2000");
        // 12 letters at 7: 84 wide; "HP 2000" is 49, centered: 17 in.
        assert_eq!((text.width, text.height), (84, 16));
        let first_of_line_2 = text.glyphs[12];
        assert_eq!(
            (first_of_line_2.c, first_of_line_2.x, first_of_line_2.y),
            ('H', 17, 8)
        );
    }

    #[test]
    fn pen_x_widens_its_line_for_alignment() {
        // CE 64 command entries: an empty line moved to x 50 makes the box
        // 50 wide; the centered name is placed within it.
        let text = laid_out("\\f[10]<C>Attack\n\\ax[50]\n<R>\\ay[0]");
        assert_eq!(text.width, 50);
        assert_eq!(text.glyphs[0].x, 1);
        // A pen move back does not narrow the line.
        let text = laid_out("abcd\\ax[0]x\n<R>y");
        assert_eq!(text.width, 32);
        assert_eq!(positions(&text)[4..], [('x', 0, 0), ('y', 24, 10)]);
    }

    #[test]
    fn fonts_scale_glyphs_and_sit_on_the_line_bottom() {
        let text = laid_out("a\\f[16]B\\f[12]c");
        let placed: Vec<(char, i32, i32, u32)> = text
            .glyphs
            .iter()
            .map(|g| (g.c, g.x, g.y, g.scale))
            .collect();
        // 'a' was placed while the line was 8 tall; 'B' grows it to 16;
        // 'c' (12, one 8-pixel glyph) sits on the bottom of 16.
        assert_eq!(placed, [('a', 0, 0, 1), ('B', 8, 0, 2), ('c', 24, 8, 1)]);
        assert_eq!((text.width, text.height), (32, 16));
        // Out-of-range sizes are clamped; \\m sets the line height.
        assert_eq!(laid_out("\\f[999]a").height, 128);
        assert_eq!(laid_out("\\m[20]a\nb").glyphs[1].y, 22);
    }
}
