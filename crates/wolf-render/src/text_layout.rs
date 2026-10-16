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
//!   down by `line height - font size`;
//! - an icon (`\i[n]`) or image (`\img[path]`) goes
//!   through the characters' path (then): its image size times the
//!   `\isize` percentage (default 100) over 100, it raises the line's height
//!   to its own, sits on the line's bottom (top at `pen y + line height -
//!   height`), and moves the pen by its width less the letter
//!   spacing. An image that did not load is skipped,
//!   pen and line unchanged;
//! - a ruby (`\r[base,ruby]`) lays its base
//!   out character by character, each moving the pen by its width less the
//!   letter spacing, never back; its ruby, in the
//!   font size `\fR` last set (code `0x2c`, read for the ruby's font), else system variable 23 "Ruby Font
//!   Size" as the text was shown ([`ExpandedText::ruby_size`]), and
//!   for a size of 0 half the base's (at least 1; provisional: Game.exe
//!   asks `DxLib` for a font of size 0, whose answer is
//!   not confirmed), and the `\cR` color (row 13 of `SysDataBase` type 12 by
//!   default), measured without the letter spacing, is
//!   centered over the base (`(base - ruby) × 0.5`) and stands
//!   on the base's top; the pen ends past the wider of the two. The font size and letter spacing are the base's again
//!   after the `]` (saved, set back ): the ruby's size only goes to its font.
//!
//! The built-in font has one 8 x 8 face. A font size draws it scaled by
//! `size / 8` (at least 1), and fonts smaller than a glyph are laid out as
//! 8 pixels tall, so lines never overlap; each character advances by the
//! scaled glyph width. Game.exe measures real fonts instead (not
//! reproduced). So a ruby over the default font is as large as its base.

use wolf_core::message::Reveal;
use wolf_core::text_codes::{Align, ExpandedText, FormatCode, InlineImage, LayoutCode, TextSpan};

use crate::font::GLYPH_SIZE;

/// Font size of text before any `\f` (Game.exe uses its default font size,
/// global, not decoded): the built-in glyph size.
pub const DEFAULT_FONT_SIZE: i32 = 8;
/// Pixels added at a line break without `\space` (Game.exe reads it from
/// `Game.dat`; which setting text pictures use is open): the gap between
/// dialog lines, [`crate::dialog::LINE_HEIGHT`] less a glyph.
pub const DEFAULT_LINE_SPACING: i32 = 2;
/// Icon and image size before any `\isize`, in percent of the image.
pub const DEFAULT_ICON_SIZE: i32 = 100;
/// The ruby color before any `\cR`: `SysDataBase` type 12 "Text Colors" row
/// 13, "[Sys] Ruby Text".
pub const DEFAULT_RUBY_COLOR: i32 = 13;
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

/// One icon or image placed by [`layout_with_images`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedImage {
    pub image: InlineImage,
    /// Top-left of the image, relative to the text's top-left.
    pub x: i32,
    pub y: i32,
    /// The size it is drawn at (the image's, scaled by `\isize`).
    pub width: u32,
    pub height: u32,
}

/// The ruby of a `\r[base,ruby]` placed by [`layout`], drawn at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedRuby {
    pub text: String,
    /// Top-left of its first glyph, relative to the text's top-left; the
    /// glyphs follow one another.
    pub x: i32,
    pub y: i32,
    /// How many times larger than 8 x 8 its glyphs are drawn.
    pub scale: u32,
    /// Its color: a row of `SysDataBase` type 12 "Text Colors".
    pub color: i32,
    /// The glyphs placed before it, its base's included: it shows once
    /// the typewriter shows them.
    pub after_glyphs: usize,
}

impl PlacedRuby {
    /// Each character of the ruby and its top-left.
    pub fn glyphs(&self) -> impl Iterator<Item = (char, i32, i32)> + '_ {
        let advance = to_i32(GLYPH_SIZE.saturating_mul(self.scale));
        let mut x = self.x;
        self.text.chars().map(move |c| {
            let at = x;
            x = x.saturating_add(advance);
            (c, at, self.y)
        })
    }
}

/// A text laid out: its characters, its icons and images, and its size.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLayout {
    pub glyphs: Vec<PlacedGlyph>,
    pub images: Vec<PlacedImage>,
    pub rubies: Vec<PlacedRuby>,
    pub width: u32,
    pub height: u32,
    /// For each image placed, its place among the text's image spans
    /// (those that did not load are not placed).
    pub image_spans: Vec<usize>,
}

impl TextLayout {
    /// The glyphs and images a message's typewriter shows (`None`: all of
    /// them): the first `reveal.chars` characters and the images of the
    /// first `reveal.images` image spans.
    pub fn shown(&self, reveal: Option<Reveal>) -> (&[PlacedGlyph], &[PlacedImage]) {
        match reveal {
            Some(reveal) => {
                let glyphs = reveal.chars.min(self.glyphs.len());
                let images = self.image_spans.partition_point(|&n| n < reveal.images);
                (&self.glyphs[..glyphs], &self.images[..images])
            }
            None => (&self.glyphs, &self.images),
        }
    }

    /// The rubies a message's typewriter shows (`None`: all of them): those
    /// whose base is all shown.
    pub fn shown_rubies(&self, reveal: Option<Reveal>) -> &[PlacedRuby] {
        match reveal {
            Some(reveal) => {
                let shown = self
                    .rubies
                    .partition_point(|ruby| ruby.after_glyphs <= reveal.chars);
                &self.rubies[..shown]
            }
            None => &self.rubies,
        }
    }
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
    /// The line's height so far: its largest font or image, or `\m`.
    line_height: i32,
    /// `\isize`: icons' and images' size in percent of their image.
    icon_size: i32,
    /// `\cR`: the rubies' color.
    ruby_color: i32,
    /// `\fR`, else system variable 23: the rubies' font size, 0 for half
    /// the base's.
    ruby_size: i32,
}

impl Pen {
    fn record(&self, extent: &mut LineExtent) {
        extent.width = extent.width.max(self.x);
        extent.y = self.y;
        extent.height = self.line_height;
    }
}

/// Places every character of `text`; its icons and images are skipped
/// (see [`layout_with_images`]).
pub fn layout(text: &ExpandedText) -> TextLayout {
    layout_with_images(text, |_| None)
}

/// Places every character, icon and image of `text`. `image_size` gives
/// the size of an icon's or image's file, `None` when it is missing (the
/// span is then skipped, as Game.exe skips images it could not load).
pub fn layout_with_images(
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
) -> TextLayout {
    let mut pen = Pen {
        x: 0,
        y: 0,
        font: layout_size(DEFAULT_FONT_SIZE),
        letter_spacing: 0,
        line_spacing: None,
        line_height: 0,
        icon_size: DEFAULT_ICON_SIZE,
        ruby_color: DEFAULT_RUBY_COLOR,
        ruby_size: text.ruby_size,
    };
    let mut extents = vec![LineExtent::default(); text.lines.len()];
    // Pen positions and the line of each character and image, before
    // alignment.
    let mut placed = Vec::new();
    let mut placed_images = Vec::new();
    let mut placed_rubies = Vec::new();
    let mut image_spans = Vec::new();
    let mut image_span = 0;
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
                        let glyph = place_glyph(&mut pen, c);
                        placed.push((index, glyph));
                        pen.x = pen
                            .x
                            .saturating_add(glyph_width(glyph))
                            .saturating_sub(pen.letter_spacing);
                        pen.record(extent);
                    }
                }
                TextSpan::Ruby { base, ruby } => {
                    let start = pen.x;
                    let mut base_width = 0i32;
                    for c in base.chars() {
                        let glyph = place_glyph(&mut pen, c);
                        placed.push((index, glyph));
                        let advance = glyph_width(glyph).saturating_sub(pen.letter_spacing).max(0);
                        pen.x = pen.x.saturating_add(advance);
                        base_width = base_width.saturating_add(advance);
                        pen.record(extent);
                    }
                    pen.line_height = pen.line_height.max(pen.font);
                    let base_top = pen
                        .y
                        .saturating_add(pen.line_height - glyph_height(pen.font));
                    let size = if pen.ruby_size > 0 {
                        pen.ruby_size
                    } else {
                        (pen.font / 2).max(1)
                    };
                    let scale = glyph_scale(size);
                    let ruby_glyph = to_i32(GLYPH_SIZE.saturating_mul(scale));
                    let count = i32::try_from(ruby.chars().count()).unwrap_or(i32::MAX);
                    let ruby_width = ruby_glyph.saturating_mul(count);
                    placed_rubies.push((
                        index,
                        PlacedRuby {
                            text: ruby.clone(),
                            x: start.saturating_add(base_width.saturating_sub(ruby_width) / 2),
                            y: base_top.saturating_sub(ruby_glyph),
                            scale,
                            color: pen.ruby_color,
                            after_glyphs: placed.len(),
                        },
                    ));
                    pen.x = pen
                        .x
                        .saturating_add(ruby_width.saturating_sub(base_width).max(0));
                    pen.record(extent);
                }
                TextSpan::Code(code) => apply(*code, &mut pen, extent),
                &TextSpan::Format(FormatCode::RubyColor(row)) => pen.ruby_color = row,
                &TextSpan::Format(FormatCode::RubyFontSize(size)) => pen.ruby_size = size,
                TextSpan::Control(_) | TextSpan::Format(_) => {}
                TextSpan::Image(image) => {
                    image_span += 1;
                    let Some(size) = image_size(image) else {
                        continue;
                    };
                    image_spans.push(image_span - 1);
                    let (width, height) =
                        (scaled(size.0, pen.icon_size), scaled(size.1, pen.icon_size));
                    pen.line_height = pen.line_height.max(height);
                    placed_images.push((
                        index,
                        PlacedImage {
                            image: image.clone(),
                            x: pen.x,
                            y: pen.y.saturating_add(pen.line_height - height),
                            width: u32::try_from(width).unwrap_or(0),
                            height: u32::try_from(height).unwrap_or(0),
                        },
                    ));
                    pen.x = pen
                        .x
                        .saturating_add(width)
                        .saturating_sub(pen.letter_spacing);
                    pen.record(extent);
                }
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
    // Each line is shifted within the widest.
    let shift = |index: usize| {
        let free = width.saturating_sub(extents[index].width);
        match text.lines[index].align {
            Align::Left => 0,
            Align::Center => free / 2,
            Align::Right => free,
        }
    };
    let glyphs = placed
        .into_iter()
        .map(|(index, glyph)| PlacedGlyph {
            x: glyph.x.saturating_add(shift(index)),
            ..glyph
        })
        .collect();
    let images = placed_images
        .into_iter()
        .map(|(index, image)| PlacedImage {
            x: image.x.saturating_add(shift(index)),
            ..image
        })
        .collect();
    let rubies = placed_rubies
        .into_iter()
        .map(|(index, ruby)| PlacedRuby {
            x: ruby.x.saturating_add(shift(index)),
            ..ruby
        })
        .collect();
    TextLayout {
        glyphs,
        images,
        rubies,
        width: u32::try_from(width).unwrap_or(0),
        height: u32::try_from(height).unwrap_or(0),
        image_spans,
    }
}

/// Places character `c` at the pen, on the bottom of its line (raised to
/// the font); the pen does not move.
fn place_glyph(pen: &mut Pen, c: char) -> PlacedGlyph {
    pen.line_height = pen.line_height.max(pen.font);
    let scale = glyph_scale(pen.font);
    PlacedGlyph {
        c,
        x: pen.x,
        y: pen
            .y
            .saturating_add(pen.line_height - glyph_height(pen.font)),
        scale,
    }
}

/// The width of a placed glyph: its scaled glyph's.
fn glyph_width(glyph: PlacedGlyph) -> i32 {
    to_i32(GLYPH_SIZE.saturating_mul(glyph.scale))
}

/// The height of the glyphs a font draws.
fn glyph_height(font: i32) -> i32 {
    to_i32(GLYPH_SIZE.saturating_mul(glyph_scale(font)))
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
        LayoutCode::IconSize(percent) => pen.icon_size = percent,
    }
}

/// `size` pixels at `percent`, as Game.exe scales icons and images (`size × percent /
/// 100`, toward zero). A negative percentage draws nothing here (Game.exe's
/// negative sizes are not confirmed).
fn scaled(size: u32, percent: i32) -> i32 {
    let pixels = i64::from(size) * i64::from(percent.max(0)) / 100;
    i32::try_from(pixels).unwrap_or(i32::MAX)
}

/// A font size as laid out: within Game.exe's sizes, and at least one
/// glyph tall.
fn layout_size(size: i32) -> i32 {
    size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
        .max(to_i32(GLYPH_SIZE))
}

/// How many times larger than 8 x 8 a font size draws the built-in glyphs.
pub(crate) fn glyph_scale(font: i32) -> u32 {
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
    fn reveals_cut_the_characters_and_image_spans() {
        let images = |image: &InlineImage| match image {
            InlineImage::Icon(1) => None,
            _ => Some((12, 12)),
        };
        let text = layout_with_images(&expand("Pro\\.fes\\i[1]\\i[2]sor\\^", |_, _| None), images);
        assert_eq!(positions(&text).len(), 9);
        // Icon 1 did not load: icon 2 is the second image span.
        assert_eq!(text.image_spans, [1]);
        let shown = |chars, images| {
            let (glyphs, placed) = text.shown(Some(Reveal { chars, images }));
            (glyphs.len(), placed.len())
        };
        assert_eq!(shown(4, 0), (4, 0));
        assert_eq!(shown(6, 1), (6, 0), "the missing icon");
        assert_eq!(shown(6, 2), (6, 1));
        assert_eq!(shown(50, 50), (9, 1), "past the end");
        assert_eq!(text.shown(None).0.len(), 9);
        // Controls take no room; a ruby's base is laid out as text.
        assert_eq!(positions(&laid_out("a\\.b")), positions(&laid_out("ab")));
        assert_eq!(
            positions(&laid_out("\\r[ab,x]")),
            positions(&laid_out("ab"))
        );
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

    /// Every icon is 12 x 12, as the Sample Game's, except icon 7 (missing);
    /// image `face.png` is 20 x 30, other images are missing.
    fn with_icons(raw: &str) -> TextLayout {
        let size = |image: &InlineImage| match image {
            &InlineImage::Icon(id) => (id != 7).then_some((12, 12)),
            InlineImage::File(path) => (path == "face.png").then_some((20, 30)),
        };
        layout_with_images(&expand(raw, |_, _| None), size)
    }

    #[test]
    fn icons_advance_and_sit_on_the_line_bottom() {
        // "A", the 12 x 12 book icon, then "B": the icon makes the line 12
        // tall; "A" was placed while it was 8, "B" sits on the bottom.
        let text = with_icons("A\\i[2]B\nC");
        assert_eq!(positions(&text), [('A', 0, 0), ('B', 20, 4), ('C', 0, 14)]);
        assert_eq!(
            text.images,
            [PlacedImage {
                image: InlineImage::Icon(2),
                x: 8,
                y: 0,
                width: 12,
                height: 12
            }]
        );
        assert_eq!((text.width, text.height), (28, 22));
        // Letter spacing shortens the icon's advance too; on a 16-pixel line
        // the icon sits 4 pixels down.
        let text = with_icons("\\f[16]\\-[2]A\\i[2]B");
        assert_eq!(text.images[0].x, 14);
        assert_eq!(text.images[0].y, 4);
        assert_eq!(text.glyphs[1].x, 24);
    }

    #[test]
    fn rubies_are_centered_over_their_base_at_half_size() {
        // A 32-pixel font: its base "ab" 64 wide, its ruby "c" at 16 (2 x
        // 8), centered over the base and standing on its top; "d" after the
        // base.
        let text = laid_out("\\f[32]\\r[ab,c]d");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 32, 0), ('d', 64, 0)]);
        assert_eq!(
            text.rubies,
            [PlacedRuby {
                text: "c".to_owned(),
                x: 24,
                y: -16,
                scale: 2,
                color: DEFAULT_RUBY_COLOR,
                after_glyphs: 2,
            }]
        );
        assert_eq!(
            text.rubies[0].glyphs().collect::<Vec<_>>(),
            [('c', 24, -16)]
        );
        // A ruby wider than its base: the pen ends past the ruby. The
        // default font's ruby (4) draws at the built-in glyph's size.
        let text = laid_out("\\r[a,xyz]b");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 24, 0)]);
        let ruby = &text.rubies[0];
        assert_eq!((ruby.x, ruby.y, ruby.scale), (-8, -8, 1));
        assert_eq!(
            ruby.glyphs().map(|(_, x, _)| x).collect::<Vec<_>>(),
            [-8, 0, 8]
        );
        assert_eq!(text.width, 32);
        // A base character never moves the pen back, unlike
        // plain text.
        let text = laid_out("\\-[10]\\r[ab,c]d");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 0, 0), ('d', 8, 0)]);
        assert_eq!(text.rubies[0].x, -4);
        assert_eq!(
            positions(&laid_out("\\-[10]ab")),
            [('a', 0, 0), ('b', -2, 0)]
        );
        // `\cR` colors the rubies after it; rubies are aligned with their
        // line.
        let text = laid_out("\\r[a,b]\\cR[2]\\r[c,d]");
        let colors: Vec<i32> = text.rubies.iter().map(|r| r.color).collect();
        assert_eq!(colors, [DEFAULT_RUBY_COLOR, 2]);
        let text = laid_out("<C>\\r[a,b]\nabcd");
        assert_eq!(text.rubies[0].x, 12);
    }

    #[test]
    fn ruby_font_size_and_letter_spacing() {
        // `\fR` sets the ruby's size for the rubies after it,
        // whatever the base's font.
        let text = laid_out("\\f[32]\\r[ab,c]\\fR[8]\\r[ab,c]\\fR[24]\\r[a,b]");
        let rubies: Vec<(i32, i32, u32)> =
            text.rubies.iter().map(|r| (r.x, r.y, r.scale)).collect();
        assert_eq!(rubies, [(24, -16, 2), (64 + 28, -8, 1), (128 + 4, -24, 3)]);
        // The ruby is measured without the letter spacing:
        // a base of two 6-pixel advances under a 16-pixel ruby.
        let text = laid_out("\\-[2]\\r[ab,cd]e");
        assert_eq!(text.rubies[0].x, -2);
        assert_eq!(positions(&text)[2], ('e', 16, 0));
    }

    #[test]
    fn system_variable_23_sizes_the_rubies_before_any_fr() {
        // the rubies start from system variable 23 as the text was
        // shown; 0, its value until an event sets it, is half the base's.
        let shown = |raw: &str, ruby_size: i32| {
            layout(&ExpandedText {
                ruby_size,
                ..expand(raw, |_, _| None)
            })
        };
        let scales = |text: &TextLayout| text.rubies.iter().map(|r| r.scale).collect::<Vec<_>>();
        // A 32-pixel base: half is 16 (scale 2); system variable 23 at 24
        // (3) until `\fR[8]` (1), and `\fR[0]` is half again.
        assert_eq!(scales(&shown("\\f[32]\\r[a,b]", 0)), [2]);
        let text = shown("\\f[32]\\r[a,b]\\fR[8]\\r[a,b]\\fR[0]\\r[a,b]", 24);
        assert_eq!(scales(&text), [3, 1, 2]);
        // The ruby's size goes to its font only: the text after the `]`
        // has the base's font and letter spacing.
        let text = shown("\\f[32]\\-[2]\\r[ab,c]de", 8);
        let glyphs: Vec<(char, i32, u32)> =
            text.glyphs.iter().map(|g| (g.c, g.x, g.scale)).collect();
        assert_eq!(
            glyphs,
            [('a', 0, 4), ('b', 30, 4), ('d', 60, 4), ('e', 90, 4)]
        );
        // A ruby larger than the line moves the pen past it, but the line
        // keeps the base's height.
        let text = shown("\\r[a,b]c", 64);
        let c = &text.glyphs[1];
        assert_eq!((c.c, c.x, c.y, c.scale), ('c', 64, 0, 1));
        assert_eq!((text.rubies[0].scale, text.height), (8, 8));
    }

    #[test]
    fn rubies_show_once_their_base_is_shown() {
        let text = laid_out("x\\r[ab,c]\\r[d,e]");
        let shown = |chars| text.shown_rubies(Some(Reveal { chars, images: 0 })).len();
        assert_eq!([shown(0), shown(2), shown(3), shown(4)], [0, 0, 1, 2]);
        assert_eq!(text.shown_rubies(None).len(), 2);
    }

    #[test]
    fn icon_size_scales_and_missing_icons_are_skipped() {
        let text = with_icons("\\isize[50]\\i[2]a\\isize[200]\\i[3]");
        let sizes: Vec<(i32, u32, u32)> = text
            .images
            .iter()
            .map(|i| (i.x, i.width, i.height))
            .collect();
        assert_eq!(sizes, [(0, 6, 6), (14, 24, 24)]);
        assert_eq!(text.height, 24);
        // No image: no icon, no advance.
        let text = with_icons("a\\i[7]b");
        assert_eq!((text.images.len(), text.glyphs[1].x), (0, 8));
        // Plain layout knows no icon images.
        assert_eq!(laid_out("a\\i[2]b").images, []);
        // Icons are aligned with their line.
        let text = with_icons("<R>\\i[2]\nabcd");
        assert_eq!(text.images[0].x, 20);
    }

    #[test]
    fn images_are_scaled_bottom_aligned_and_advance_like_icons() {
        // `\img` at 50 %: 10 x 15, raising the 8-pixel line to 15; "b"
        // sits on its bottom and follows 10 pixels less the letter spacing.
        let text = with_icons("\\-[1]a\\isize[50]\\img[face.png]b\nc");
        assert_eq!(
            text.images,
            [PlacedImage {
                image: InlineImage::File("face.png".to_owned()),
                x: 7,
                y: 0,
                width: 10,
                height: 15,
            }]
        );
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 16, 7), ('c', 0, 17)]);
        // `pen_y + line_height - height`: an image after a taller font sits
        // on that line's bottom.
        let text = with_icons("\\f[32]A\\img[face.png]");
        assert_eq!((text.images[0].y, text.height), (2, 32));
        // A missing file is skipped like a missing icon.
        let text = with_icons("a\\img[none.png]b");
        assert_eq!((text.images.len(), text.glyphs[1].x), (0, 8));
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
