//! Layout of text pictures: where each character of an [`ExpandedText`]
//! goes, following Game.exe's text layout.
//!
//! Game.exe lays a text out twice, measuring then drawing (codes
//! handled by the same draw):
//!
//! - a pen starts at `(0, 0)`; each character is drawn at the pen and moves
//!   it right by its width less the letter spacing (`\-`);
//! - `\ax` / `\ay` move the pen to a position, `\mx` / `\my` by an offset, the
//!   argument `n` standing for `n * 100 / S` pixels where the text scale `S` is
//!   200 in retro font mode (the argument is written for the doubled frame);
//! - a line break puts the pen back at `x = 0` and moves it down by the
//!   line's height (its largest font, or `\m`) plus the line spacing
//!   (`\space`);
//! - each line's width is the furthest the pen reached on it, recorded
//!   after each character, after `\ax` and `\mx`, and before `\ay` and
//!   `\my`, so `\ax` past the text widens its line;
//! - what stands on a line is aligned within the widest line: shifted by
//!   `(widest - width) × align / 2`, align 0 left, 1 center, 2 right, the alignment being
//!   the one in force where it was placed (`<L>`, `<C>` and `<R>` change it at their place
//!   in the text and it carries over line breaks, so in `Juice<R>` followed by a line
//!   `-100G` only the second line is right-aligned);
//! - a character sits on the bottom of its line: smaller fonts are moved
//!   down by `line height - font size`;
//! - an icon (`\i[n]`) or image (`\img[path]`) goes
//!   through the characters' path: its image size times the
//!   `\isize` percentage (default 100) over 100, it raises the line's height
//!   to its own, sits on the line's bottom (top at `pen y + line height -
//!   height`), and moves the pen by its width less the letter
//!   spacing. An image that did not load is skipped,
//!   pen and line unchanged;
//! - a ruby (`\r[base,ruby]`) lays its base
//!   out character by character, each moving the pen by its width less the
//!   letter spacing, never back; its ruby, in the
//!   font size `\fR` last set (code `0x2c`), else system variable 23 "Ruby Font
//!   Size" as the text was shown ([`ExpandedText::ruby_size`]), and
//!   for a size of 0 half the base's (at least 1; provisional: Game.exe
//!   asks `DxLib` for a font of size 0, whose answer is
//!   not confirmed), and the `\cR` color (row 13 of `SysDataBase` type 12 by
//!   default), measured without the letter spacing, is
//!   centered over the base (`(base - ruby) × 0.5`) and stands
//!   on the base's top; the pen ends past the wider of the two.
//!   The font size and letter spacing are the base's again
//!   after the `]`: the ruby's size only goes to its font.
//!
//! Characters are measured by a [`FontEngine`]: a vector font gives each character its
//! own advance at the font size (`GetDrawStringWidthToHandle`)
//! and sits in a cell as tall as the size; a character no loaded font has
//! is the built-in 8 x 8 bitmap glyph, drawn `size / 8` times larger (at
//! least 1), with fonts smaller than a glyph laid out as 8 pixels tall so
//! lines never overlap. Text starts at the engine's base font size
//! (`Game.dat`'s, 16 in the Sample Game), in the primary font; `\font[n]`
//! switches to sub-font `n` clamped to `0..=3`. A ruby over
//! the default font is as large as its base.

use wolf_core::message::Reveal;
use wolf_core::system_info::FontMode;
use wolf_core::text_codes::{Align, ExpandedText, FormatCode, InlineImage, LayoutCode, TextSpan};

use crate::font_engine::{FONT_SLOTS, FontEngine, MAX_BORDER_WIDTH};

/// Units of spacing added at a line break without `\space` where the game's build is not confirmed
/// (`LineSpacing::Fixed`: the v2 game, v2.24): the gap between dialog lines,
/// `crate::dialog::LINE_HEIGHT` less a glyph. Confirmed builds read `Game.dat` instead
/// (`FontEngine::message_line_spacing`).
pub const DEFAULT_LINE_SPACING: i32 = 2;
/// Icon and image size before any `\isize`, in percent of the image.
pub const DEFAULT_ICON_SIZE: i32 = 100;
/// The ruby color before any `\cR`: `SysDataBase` type 12 "Text Colors" row
/// 13, "`Sys` Ruby Text".
pub const DEFAULT_RUBY_COLOR: i32 = 13;

/// The character that draws the face's own missing-glyph box (glyph 0): what Windows draws for a
/// byte its code page leaves undefined.
pub const MISSING_GLYPH: char = '\u{FFFF}';

/// The characters `c` is drawn as where the text is read in Windows-1252: each byte of its
/// Shift-JIS encoding is a character of its own, and a byte that code page leaves undefined
/// (`0x81`, `0x8D`, `0x8F`, `0x90`, `0x9D`) is [`MISSING_GLYPH`]. An ASCII character, and one
/// Shift-JIS cannot encode, is itself.
fn code_page_cells(c: char, cells: &mut Vec<char>) {
    cells.clear();
    if c.is_ascii() {
        cells.push(c);
        return;
    }
    let mut utf8 = [0; 4];
    let (bytes, _, unmappable) = encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut utf8));
    if unmappable {
        cells.push(c);
        return;
    }
    cells.extend(bytes.iter().map(|&byte| match byte {
        0x81 | 0x8D | 0x8F | 0x90 | 0x9D => MISSING_GLYPH,
        _ => {
            let single = [byte];
            let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&single);
            text.chars().next().unwrap_or(MISSING_GLYPH)
        }
    }));
}

/// How a character is painted, set by the codes before it: `\E`
/// `\N` `\wE` `\cE` (border), `\sh+` `\sh-` `\cS` (shadow), `\A+` `\A-`
/// (smoothing), and `\c` the face color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphStyle {
    /// The face color: a row of `SysDataBase` type 12 "Text Colors", 0 (the
    /// default) its first row (`\c[n]`).
    pub font_color: i32,
    /// The border's width in screen pixels, `0..=9`, whatever the presentation scale; 0 draws
    /// none.
    pub border_width: u8,
    /// The border's color: a row of `SysDataBase` type 12 "Text Colors",
    /// -1 (the default) black (`\cE`).
    pub border_color: i32,
    /// Whether the glyph casts a shadow: from system variable 21 above 0,
    /// switched by `\sh+` and `\sh-`.
    pub shadow: bool,
    /// The shadow's color, as [`Self::border_color`] (`\cS`).
    pub shadow_color: i32,
    /// Smooth edges (`\A+`, the default) or not (`\A-`; the default of the
    /// 1-bit font mode).
    pub smooth: bool,
}

impl GlyphStyle {
    /// The style text starts with, its shadow as `fonts` has it.
    pub fn initial(fonts: &FontEngine) -> Self {
        Self {
            font_color: 0,
            border_width: 0,
            border_color: -1,
            shadow: fonts.text_shadow(),
            shadow_color: -1,
            // The antialias flag starts at 1 in smooth mode only; `\A+` and
            // `\A-` switch it per string.
            smooth: fonts.font_mode() == FontMode::Smooth,
        }
    }
}

/// One character placed by [`layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedGlyph {
    /// The character.
    pub c: char,
    /// Top-left of the glyph, relative to the text's top-left.
    pub x: i32,
    /// Top of the glyph, relative to the text's top.
    pub y: i32,
    /// The font size it is drawn at.
    pub size: i32,
    /// The font slot it is drawn from (`\font[n]`).
    pub font: usize,
    /// Its border, shadow and smoothing.
    pub style: GlyphStyle,
}

/// One icon or image placed by [`layout_with_images`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedImage {
    /// Which icon or image is placed.
    pub image: InlineImage,
    /// Top-left of the image, relative to the text's top-left.
    pub x: i32,
    /// Top of the image, relative to the text's top.
    pub y: i32,
    /// The size it is drawn at (the image's, scaled by `\isize`).
    pub width: u32,
    /// The height it is drawn at, in pixels.
    pub height: u32,
}

/// The ruby of a `\r[base,ruby]` placed by [`layout`], drawn at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedRuby {
    /// The ruby text.
    pub text: String,
    /// Top-left of its first glyph, relative to the text's top-left; the
    /// glyphs follow one another.
    pub x: i32,
    /// Top of its first glyph, relative to the text's top.
    pub y: i32,
    /// The font size its glyphs are drawn at.
    pub size: i32,
    /// The font slot they are drawn from.
    pub font: usize,
    /// Where each glyph starts, from `x`: the advances added.
    pub offsets: Vec<i32>,
    /// Its color: a row of `SysDataBase` type 12 "Text Colors".
    pub color: i32,
    /// The glyphs placed before it, its base's included: it shows once
    /// the typewriter shows them.
    pub after_glyphs: usize,
}

impl PlacedRuby {
    /// Each character of the ruby and its top-left.
    pub fn glyphs(&self) -> impl Iterator<Item = (char, i32, i32)> + '_ {
        self.text
            .chars()
            .zip(&self.offsets)
            .map(|(c, &offset)| (c, self.x.saturating_add(offset), self.y))
    }
}

/// A text laid out: its characters, its icons and images, and its size.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLayout {
    /// The placed characters.
    pub glyphs: Vec<PlacedGlyph>,
    /// The placed icons and images.
    pub images: Vec<PlacedImage>,
    /// The placed ruby annotations.
    pub rubies: Vec<PlacedRuby>,
    /// Width of the text, in pixels.
    pub width: u32,
    /// Height of the text, in pixels.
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

    /// This layout cut to what `reveal` shows ([`Self::shown`], [`Self::shown_rubies`]); `None`
    /// keeps all of it. The size stays the whole text's, so the box does not move while the
    /// text is typed. [`Self::view`] is the same cut borrowed, without copying.
    pub fn revealed(&self, reveal: Option<Reveal>) -> Self {
        self.view(reveal).to_layout()
    }

    /// What `reveal` shows of this layout, borrowed ([`Self::revealed`] without the copies): a
    /// typewriter redrawn every frame allocates nothing for it.
    pub fn view(&self, reveal: Option<Reveal>) -> TextView<'_> {
        let (glyphs, images) = self.shown(reveal);
        TextView {
            glyphs,
            images,
            rubies: self.shown_rubies(reveal),
            width: self.width,
            height: self.height,
            image_spans: self.image_spans.get(..images.len()).unwrap_or(&[]),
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

/// Part of a [`TextLayout`], borrowed: what a typewriter shows of it ([`TextLayout::view`]). The
/// size is the whole text's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextView<'a> {
    /// The placed characters shown.
    pub glyphs: &'a [PlacedGlyph],
    /// The placed icons and images shown.
    pub images: &'a [PlacedImage],
    /// The placed ruby annotations shown.
    pub rubies: &'a [PlacedRuby],
    /// Width of the whole text, in pixels.
    pub width: u32,
    /// Height of the whole text, in pixels.
    pub height: u32,
    /// For each image shown, its place among the text's image spans.
    pub image_spans: &'a [usize],
}

impl TextView<'_> {
    /// This view copied into a layout of its own.
    pub fn to_layout(&self) -> TextLayout {
        TextLayout {
            glyphs: self.glyphs.to_vec(),
            images: self.images.to_vec(),
            rubies: self.rubies.to_vec(),
            width: self.width,
            height: self.height,
            image_spans: self.image_spans.to_vec(),
        }
    }
}

impl<'a> From<&'a TextLayout> for TextView<'a> {
    fn from(layout: &'a TextLayout) -> Self {
        layout.view(None)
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
    /// Whether anything was recorded: a line break opening the line, a
    /// character, an image or a pen move.
    recorded: bool,
}

/// The pen and the settings that carry from code to code.
struct Pen {
    /// How many times larger than the logical screen the text is drawn.
    scale: i32,
    x: i32,
    y: i32,
    /// The font size.
    font: i32,
    /// The font slot, `\font[n]`.
    slot: usize,
    letter_spacing: i32,
    /// `\space`, in units before the draw multiplier.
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
    style: GlyphStyle,
    /// The alignment in force: `<L>`, `<C>` and `<R>` change it where they stand in the
    /// spans, and it carries over line breaks. What is placed takes the alignment it is
    /// placed under.
    align: Align,
}

impl Pen {
    fn record(&self, extent: &mut LineExtent) {
        extent.width = extent.width.max(self.x);
        extent.y = self.y;
        extent.height = self.line_height;
        extent.recorded = true;
    }
}

/// Places every character of `text`; its icons and images are skipped
/// (see [`layout_with_images`]).
pub fn layout(fonts: &FontEngine, text: &ExpandedText) -> TextLayout {
    layout_with_images(fonts, text, |_| None)
}

/// Places every character, icon and image of `text`. `image_size` gives
/// the size of an icon's or image's file, `None` when it is missing (the
/// span is then skipped, as Game.exe skips images it could not load).
pub fn layout_with_images(
    fonts: &FontEngine,
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
) -> TextLayout {
    layout_with_images_scaled(fonts, text, image_size, 1)
}

/// [`layout_with_images`] for a window drawn `scale` times larger than the
/// logical screen: every size in the text, the font sizes, the
/// spacings, the pen moves, the icon and image sizes and the rubies', is
/// `scale` times its logical pixels, and the clamp of `\f` applies to the
/// logical size. At scale 1 it is [`layout_with_images`].
pub fn layout_with_images_scaled(
    fonts: &FontEngine,
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
    scale: u32,
) -> TextLayout {
    let scale = i32::try_from(scale.max(1)).unwrap_or(i32::MAX);
    fonts.with_layout_scale(scale, || layout_at_scale(fonts, text, image_size, scale))
}

fn layout_at_scale(
    fonts: &FontEngine,
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
    scale: i32,
) -> TextLayout {
    let mut pen = Pen {
        scale,
        x: 0,
        y: 0,
        font: fonts.scaled_layout_size(fonts.base_size(), scale),
        slot: 0,
        letter_spacing: 0,
        line_spacing: None,
        line_height: 0,
        icon_size: DEFAULT_ICON_SIZE,
        ruby_color: DEFAULT_RUBY_COLOR,
        ruby_size: text.ruby_size.saturating_mul(scale),
        style: GlyphStyle::initial(fonts),
        align: Align::Left,
    };
    let mut extents = vec![LineExtent::default(); text.lines.len()];
    // Pen positions, the line and the alignment of each character and image, before
    // alignment.
    let mut out = Placements::default();
    let mut recorded = false;
    for (index, (line, extent)) in text.lines.iter().zip(&mut extents).enumerate() {
        if index > 0 {
            next_line(fonts, &mut pen, recorded);
            // A line break records the line it opens, so only the first
            // line can be left with nothing recorded.
            extent.recorded = pen.font > 0;
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => {
                    place_text(fonts, &mut pen, extent, &mut out, (index, text));
                }
                TextSpan::Ruby { base, ruby } => {
                    place_ruby(
                        fonts,
                        &mut pen,
                        extent,
                        &mut out,
                        index,
                        (base.as_str(), ruby.as_str()),
                    );
                }
                TextSpan::Code(code) => apply(fonts, *code, &mut pen, extent),
                &TextSpan::Format(FormatCode::Font(n)) => pen.slot = font_slot(n),
                &TextSpan::Format(FormatCode::RubyColor(row)) => pen.ruby_color = row,
                &TextSpan::Format(FormatCode::RubyFontSize(size)) => {
                    pen.ruby_size = size.saturating_mul(scale);
                }
                &TextSpan::Format(FormatCode::Align(align)) => pen.align = align,
                TextSpan::Format(code) => apply_format(fonts, code, &mut pen),
                TextSpan::Control(_) => {}
                TextSpan::Image(image) => {
                    out.image_span += 1;
                    if let Some(size) = image_size(image) {
                        out.image_spans.push(out.image_span - 1);
                        place_image(fonts, &mut pen, extent, &mut out, (index, image), size);
                    }
                }
            }
        }
        recorded = extent.recorded;
    }
    finish_layout(&extents, out)
}

/// What a layout has placed so far, before alignment: the glyphs, images and rubies with
/// their line and alignment, and the image spans that had a size.
#[derive(Default)]
struct Placements {
    glyphs: Vec<(usize, Align, PlacedGlyph)>,
    images: Vec<((usize, Align), PlacedImage)>,
    rubies: Vec<((usize, Align), PlacedRuby)>,
    image_spans: Vec<usize>,
    image_span: usize,
}

/// The pen goes to the start of the next line: down by the line's height (the font's when
/// nothing set one) and the line spacing, which an empty first line (`recorded` false)
/// does not take in data before Ver 3.66.
fn next_line(fonts: &FontEngine, pen: &mut Pen, recorded: bool) {
    let height = if pen.line_height == 0 {
        pen.font
    } else {
        pen.line_height
    };
    let spacing = match pen.line_spacing {
        _ if !recorded && fonts.empty_line_skips_spacing() => 0,
        Some(units) => fonts.line_spacing_override_px(units, pen.scale),
        None => fonts.line_spacing_px(fonts.message_line_spacing(DEFAULT_LINE_SPACING), pen.scale),
    };
    pen.x = 0;
    pen.y = pen.y.saturating_add(height).saturating_add(spacing);
    pen.line_height = pen.font;
}

/// Places character `c` of line `index` at the pen, which then advances.
fn place_char(
    fonts: &FontEngine,
    pen: &mut Pen,
    extent: &mut LineExtent,
    out: &mut Placements,
    (index, c): (usize, char),
) {
    let glyph = place_glyph(fonts, pen, c);
    out.glyphs.push((index, pen.align, glyph));
    pen.x = pen.x.saturating_add(glyph_advance(fonts, pen, glyph));
    pen.record(extent);
}

/// Places the characters of `text`, line `index`, at the pen: each one, or the characters it is
/// drawn as where the slot reads its text in Windows-1252 ([`code_page_cells`]).
fn place_text(
    fonts: &FontEngine,
    pen: &mut Pen,
    extent: &mut LineExtent,
    out: &mut Placements,
    (index, text): (usize, &str),
) {
    let mut cells = Vec::new();
    for c in text.chars() {
        if fonts.slot_reads_code_page(pen.slot) {
            code_page_cells(c, &mut cells);
        } else {
            cells.clear();
            cells.push(c);
        }
        for &cell in &cells {
            place_char(fonts, pen, extent, out, (index, cell));
        }
    }
}

/// Places a ruby: its base's characters, then the ruby text centered over them, half the
/// font size unless set; the pen advances past the wider of the two.
fn place_ruby(
    fonts: &FontEngine,
    pen: &mut Pen,
    extent: &mut LineExtent,
    out: &mut Placements,
    index: usize,
    (base, ruby): (&str, &str),
) {
    let start = pen.x;
    let mut base_width = 0i32;
    for c in base.chars() {
        let glyph = place_glyph(fonts, pen, c);
        out.glyphs.push((index, pen.align, glyph));
        let advance = glyph_advance(fonts, pen, glyph);
        pen.x = pen.x.saturating_add(advance);
        base_width = base_width.saturating_add(advance);
        pen.record(extent);
    }
    pen.line_height = pen.line_height.max(pen.font);
    let base_cell = fonts.cell_height(pen.slot, base.chars().next().unwrap_or(' '), pen.font);
    let base_top = pen.y.saturating_add(pen.line_height - base_cell);
    let size = if pen.ruby_size > 0 {
        pen.ruby_size
    } else {
        (pen.font / 2).max(1)
    };
    // Measured without the letter spacing.
    let mut ruby_width = 0i32;
    let offsets: Vec<i32> = ruby
        .chars()
        .map(|c| {
            let at = ruby_width;
            ruby_width = ruby_width.saturating_add(fonts.advance(pen.slot, c, size));
            at
        })
        .collect();
    let ruby_cell = fonts.cell_height(pen.slot, ruby.chars().next().unwrap_or(' '), size);
    out.rubies.push((
        (index, pen.align),
        PlacedRuby {
            text: ruby.to_owned(),
            x: start.saturating_add(base_width.saturating_sub(ruby_width) / 2),
            y: base_top.saturating_sub(ruby_cell),
            size,
            font: pen.slot,
            offsets,
            color: pen.ruby_color,
            after_glyphs: out.glyphs.len(),
        },
    ));
    pen.x = pen
        .x
        .saturating_add(ruby_width.saturating_sub(base_width).max(0));
    pen.record(extent);
}

/// Places an icon or image of file size `size` at the pen, scaled by the icon size, on the
/// line's bottom; the pen advances by its width less the letter spacing.
fn place_image(
    fonts: &FontEngine,
    pen: &mut Pen,
    extent: &mut LineExtent,
    out: &mut Placements,
    (index, image): (usize, &InlineImage),
    size: (u32, u32),
) {
    let scale = pen.scale;
    let (width, height) = (
        scaled(size.0, pen.icon_size).saturating_mul(scale),
        scaled(size.1, pen.icon_size).saturating_mul(scale),
    );
    pen.line_height = pen.line_height.max(height);
    out.images.push((
        (index, pen.align),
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
        .saturating_sub(total_letter_spacing(fonts, pen));
    pen.record(extent);
}

/// The layout of what was placed: what stands on a line is shifted within the widest, by
/// the alignment it was placed under.
fn finish_layout(extents: &[LineExtent], out: Placements) -> TextLayout {
    let width = extents.iter().map(|e| e.width).max().unwrap_or(0).max(0);
    let height = extents
        .iter()
        .map(|e| e.y.saturating_add(e.height))
        .max()
        .unwrap_or(0)
        .max(0);
    let shift = |index: usize, align: Align| {
        let free = width.saturating_sub(extents[index].width);
        match align {
            Align::Left => 0,
            Align::Center => free / 2,
            Align::Right => free,
        }
    };
    let glyphs = out
        .glyphs
        .into_iter()
        .map(|(index, align, glyph)| PlacedGlyph {
            x: glyph.x.saturating_add(shift(index, align)),
            ..glyph
        })
        .collect();
    let images = out
        .images
        .into_iter()
        .map(|((index, align), image)| PlacedImage {
            x: image.x.saturating_add(shift(index, align)),
            ..image
        })
        .collect();
    let rubies = out
        .rubies
        .into_iter()
        .map(|((index, align), ruby)| PlacedRuby {
            x: ruby.x.saturating_add(shift(index, align)),
            ..ruby
        })
        .collect();
    TextLayout {
        glyphs,
        images,
        rubies,
        width: u32::try_from(width).unwrap_or(0),
        height: u32::try_from(height).unwrap_or(0),
        image_spans: out.image_spans,
    }
}

/// Places character `c` at the pen, on the bottom of its line (raised to
/// the font); the pen does not move. A bordered glyph's face is inset by the
/// border width across and down, so it sits in the middle of its cell (see [`glyph_width`]).
fn place_glyph(fonts: &FontEngine, pen: &mut Pen, c: char) -> PlacedGlyph {
    pen.line_height = pen.line_height.max(pen.font);
    PlacedGlyph {
        c,
        x: pen.x.saturating_add(i32::from(pen.style.border_width)),
        y: pen
            .y
            .saturating_add(pen.line_height - fonts.cell_height(pen.slot, c, pen.font))
            .saturating_add(i32::from(pen.style.border_width)),
        size: pen.font,
        font: pen.slot,
        style: pen.style,
    }
}

/// The least advance of a visible glyph at a presentation scale of 2 or more.
const MIN_SCALED_ADVANCE: i32 = 3;

/// The width of a placed glyph: its font's advance plus its border width on
/// each side, in screen pixels at any scale (a bordered cell grows by the edge size both left and right, and
/// the face sits in the middle of it, see [`place_glyph`]), and 2 more for a bordered ASCII space
/// (the scale before Ver 3.00, [`FontEngine::set_bordered_space_two_px`]).
fn glyph_width(fonts: &FontEngine, pen: &Pen, glyph: PlacedGlyph) -> i32 {
    let advance = fonts.advance(glyph.font, glyph.c, glyph.size);
    let border = i32::from(glyph.style.border_width);
    let space_extra = if border > 0 && glyph.c == ' ' {
        fonts.bordered_space_extra(pen.scale)
    } else {
        0
    };
    advance
        .saturating_add(border.saturating_mul(2))
        .saturating_add(space_extra)
}

/// The pen's move past a placed glyph: its width less the letter spacing,
/// but not below half the width (rounded up), nor, for a visible glyph at a
/// presentation scale of 2 or more, below 3 px (the glyph's own width if
/// that is narrower): a narrow glyph such as `l` under `\-[1]` at 2x would
/// otherwise overlap its neighbour.
fn glyph_advance(fonts: &FontEngine, pen: &Pen, glyph: PlacedGlyph) -> i32 {
    let width = glyph_width(fonts, pen, glyph);
    let half = width.saturating_add(1) / 2;
    let floor = if pen.scale >= 2 && !glyph.c.is_whitespace() {
        half.max(MIN_SCALED_ADVANCE.min(width))
    } else {
        half
    };
    width
        .saturating_sub(total_letter_spacing(fonts, pen))
        .max(floor)
        .max(0)
}

/// What a character's advance loses: the game's default letter spacing and the `\-[n]` one.
fn total_letter_spacing(fonts: &FontEngine, pen: &Pen) -> i32 {
    fonts
        .default_letter_spacing_px(pen.scale)
        .saturating_add(pen.letter_spacing)
}

/// The font slot `\font[n]` selects: `n` within `0..=3`.
pub(crate) fn font_slot(n: i32) -> usize {
    usize::try_from(n).map_or(0, |n| n.min(FONT_SLOTS - 1))
}

/// The pixels `\ax`, `\ay`, `\mx` and `\my` move the pen by for the argument `n`, which is
/// written in 640 x 480 units. Retro font mode halves it first (`(n / 2) * scale`); smooth
/// and 1-bit text scale it, then divide by the engine's resolution multiplier (2 for a game
/// no larger than 320 x 240).
fn pen_units(fonts: &FontEngine, n: i32, scale: i32) -> i32 {
    match fonts.font_mode() {
        FontMode::Retro => (n / 2).saturating_mul(scale),
        FontMode::Smooth | FontMode::OneBit => {
            let multiplier = i32::try_from(fonts.resolution_multiplier()).unwrap_or(i32::MAX);
            n.saturating_mul(scale) / multiplier.max(1)
        }
    }
}

/// Applies one layout code, recording the line where Game.exe does.
fn apply(fonts: &FontEngine, code: LayoutCode, pen: &mut Pen, extent: &mut LineExtent) {
    match code {
        LayoutCode::FontSize(size) => {
            pen.font = fonts.scaled_layout_size(size, pen.scale);
            pen.line_height = pen.line_height.max(pen.font);
        }
        LayoutCode::LineSize(size) => {
            pen.line_height = fonts.scaled_layout_size(size, pen.scale);
        }
        LayoutCode::LetterSpacing(spacing) => {
            pen.letter_spacing = spacing.saturating_mul(pen.scale);
        }
        LayoutCode::LineSpacing(spacing) => {
            pen.line_spacing = Some(spacing);
        }
        LayoutCode::PenX(x) => {
            pen.x = pen_units(fonts, x, pen.scale);
            pen.record(extent);
        }
        LayoutCode::MoveX(dx) => {
            pen.x = pen.x.saturating_add(pen_units(fonts, dx, pen.scale));
            pen.record(extent);
        }
        // A line keeps what was last recorded for it, so whether `\ay` and `\my` record
        // before or after the move sets the box height of a line ending in one of them.
        LayoutCode::PenY(y) => {
            let before = fonts.pen_y_records_before_move;
            if before {
                pen.record(extent);
            }
            pen.y = pen_units(fonts, y, pen.scale);
            if fonts.ay_resets_line_height() {
                pen.line_height = 0;
            }
            if !before {
                pen.record(extent);
            }
            // Game.exe records the zero height over the line, so in data before
            // Ver 3.66 the line break after it takes no line spacing.
            if fonts.ay_resets_line_height() && fonts.empty_line_skips_spacing() {
                extent.recorded = false;
            }
        }
        LayoutCode::MoveY(dy) => {
            let before = fonts.pen_y_records_before_move;
            if before {
                pen.record(extent);
            }
            pen.y = pen.y.saturating_add(pen_units(fonts, dy, pen.scale));
            if !before {
                pen.record(extent);
            }
        }
        LayoutCode::IconSize(percent) => pen.icon_size = percent,
    }
}

/// Applies a formatting code that changes how later characters are drawn
/// or how large (`\f+`).
fn apply_format(fonts: &FontEngine, code: &FormatCode, pen: &mut Pen) {
    match *code {
        FormatCode::FontSizeUp(delta) => {
            pen.font =
                fonts.scaled_layout_size((pen.font / pen.scale).saturating_add(delta), pen.scale);
            pen.line_height = pen.line_height.max(pen.font);
        }
        // A border's width is in screen pixels at every presentation scale: Game.exe draws a
        // `\wE[n]` outline n px thick and widens the cell by n on each side whether the game
        // is drawn at 1x or 2x.
        FormatCode::Border(on) => pen.style.border_width = u8::from(on),
        FormatCode::BorderWidth(width) => {
            pen.style.border_width = u8::try_from(width.clamp(0, i32::from(MAX_BORDER_WIDTH)))
                .unwrap_or(MAX_BORDER_WIDTH);
        }
        FormatCode::Color(row) => pen.style.font_color = row,
        FormatCode::BorderColor(row) => pen.style.border_color = row,
        FormatCode::Shadow(on) => pen.style.shadow = on,
        FormatCode::ShadowColor(row) => pen.style.shadow_color = row,
        FormatCode::AntiAlias(on) => pen.style.smooth = on,
        _ => {}
    }
}

/// `size` pixels at `percent`, as Game.exe scales icons and images (`size × percent /
/// 100`, toward zero). A negative percentage draws nothing here (Game.exe's
/// negative sizes are not confirmed).
fn scaled(size: u32, percent: i32) -> i32 {
    let pixels = i64::from(size) * i64::from(percent.max(0)) / 100;
    i32::try_from(pixels).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::line_height;
    use crate::test_support::{bitmap_fonts as bitmap, vector_fonts};
    use pretty_assertions::assert_eq;
    use wolf_core::system_info::LineSpacing;
    use wolf_core::text_codes::expand;

    fn laid_out(raw: &str) -> TextLayout {
        layout(&bitmap(), &expand(raw, |_, _| None))
    }

    fn vector_laid_out(raw: &str) -> TextLayout {
        layout(&vector_fonts(), &expand(raw, |_, _| None))
    }

    /// `(char, x, y)` of each glyph.
    fn positions(layout: &TextLayout) -> Vec<(char, i32, i32)> {
        layout.glyphs.iter().map(|g| (g.c, g.x, g.y)).collect()
    }

    /// The pre-2.20 half-up space rounding is native only at presentation scale 1.
    #[test]
    fn the_half_up_space_rounding_applies_only_at_presentation_scale_one() {
        use crate::test_font::{TestGlyph, synthetic_font_with};
        let glyph = |c| TestGlyph {
            c,
            advance: 271,
            bottom: 0,
        };
        let width = |half_round: bool, base: u32, scale: u32| {
            let mut fonts = FontEngine::new();
            fonts
                .load_font_bytes(
                    0,
                    &synthetic_font_with("Half", &[glyph(' '), glyph('A')], 800),
                )
                .unwrap();
            fonts.set_base_size(base);
            fonts.set_space_advance_half_round(half_round);
            layout_with_images_scaled(&fonts, &expand("A A", |_, _| None), |_| None, scale).width
        };
        // 24 px: the space's 8x cell is 52 + 2 or + 4 over 8, 6 against 7.
        assert_eq!(width(true, 12, 1), width(false, 12, 1));
        assert_eq!(width(true, 24, 1), width(false, 24, 1) + 1);
        assert_eq!(
            width(true, 12, 2),
            width(false, 12, 2),
            "scale 2 keeps n / 4"
        );
    }

    #[test]
    fn reveals_cut_the_characters_and_image_spans() {
        let images = |image: &InlineImage| match image {
            InlineImage::Icon(1) => None,
            _ => Some((12, 12)),
        };
        let text = layout_with_images(
            &bitmap(),
            &expand("Pro\\.fes\\i[1]\\i[2]sor\\^", |_, _| None),
            images,
        );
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

    /// `\ay[n]` forgets the line's height so far (editor 2.20 on); `\ax`, `\mx` and `\my` keep it.
    #[test]
    fn ay_resets_the_line_height_so_far_but_the_other_pen_moves_do_not() {
        let y_of_x = |fonts: &FontEngine, raw: &str| {
            let text = layout_with_images(fonts, &expand(raw, |_, _| None), |_| None);
            text.glyphs
                .iter()
                .find(|g| g.c == 'X')
                .map(|g| g.y)
                .unwrap()
        };
        let mut fonts = vector_fonts();
        let spacing = y_of_x(&fonts, "\\f[14]a\nX") - 14;
        // Before Ver 3.66 the zeroed line height also skips the line spacing (`spacing`
        // holds the glyph's offset in its cell as well).
        let offset = y_of_x(&fonts, "\\f[14]X");
        assert_eq!(
            y_of_x(&fonts, "\\f[19]a\\ay[60]\\f[14]\nX"),
            60 + 14 + offset
        );
        assert_eq!(y_of_x(&fonts, "a\n\\ay[60]\\f[14]\nX"), 60 + 14 + offset);
        fonts.set_empty_line_skips_spacing(false);
        assert_eq!(
            y_of_x(&fonts, "\\f[19]a\\ay[60]\\f[14]\nX"),
            60 + 14 + spacing
        );
        assert_eq!(y_of_x(&fonts, "a\n\\ay[60]\\f[14]\nX"), 60 + 14 + spacing);
        fonts.set_empty_line_skips_spacing(true);
        for (keep, shift) in [("\\ax[10]", 0), ("\\mx[10]", 0), ("\\my[10]", 10)] {
            let raw = format!("\\f[19]a{keep}\\f[14]\nX");
            let y = y_of_x(&fonts, &raw);
            let tall = y_of_x(&fonts, "\\f[19]a\\f[14]\nX");
            assert_eq!(y, tall + shift, "{keep} keeps the line height");
            assert_eq!(tall, 19 + spacing);
        }
        fonts.set_ay_resets_line_height(false);
        assert_eq!(
            y_of_x(&fonts, "\\f[19]a\\ay[60]\\f[14]\nX"),
            60 + 19 + spacing
        );
    }

    #[test]
    fn an_empty_first_line_takes_no_line_spacing_in_data_before_3_66() {
        let code = "\\space[25]\\c[5]\\f[20]\n";
        let mut fonts = vector_fonts();
        // The empty first line is 20 high; `a`, `b` and `c` are 24, 24 and 24.
        let lines = format!("{code}\\f[24]a\nb\nc");
        let y_of = |fonts: &FontEngine, c: char| {
            let text = layout(fonts, &expand(&lines, |_, _| None));
            text.glyphs.iter().find(|g| g.c == c).map(|g| g.y)
        };
        assert_eq!(y_of(&fonts, 'a'), Some(20));
        assert_eq!(y_of(&fonts, 'b'), Some(20 + 24 + 25));
        assert_eq!(layout(&fonts, &expand(&lines, |_, _| None)).height, 142);
        // A line holding a space takes its spacing.
        let spaced = expand("\\space[25]\\f[20] \na", |_, _| None);
        assert_eq!(layout(&fonts, &spaced).glyphs[1].y, 45);
        fonts.set_empty_line_skips_spacing(false);
        assert_eq!(y_of(&fonts, 'a'), Some(45));
        assert_eq!(layout(&fonts, &spaced).glyphs[1].y, 45);
    }

    /// Only the first line can be empty enough to take no spacing: a line break
    /// records the line it opens.
    #[test]
    fn empty_lines_after_the_first_keep_their_line_spacing() {
        let fonts = vector_fonts();
        let text = expand("\\space[6]\\f[20]a\n\na\n\na", |_, _| None);
        let ys: Vec<i32> = layout(&fonts, &text).glyphs.iter().map(|g| g.y).collect();
        assert_eq!(ys, [ys[0], ys[0] + 52, ys[0] + 104]);
    }

    /// A font of 12 px glyphs (at size 20) for the characters of the code page tests, and the
    /// engine with it in slot 0, the slot read as Windows-1252 when `reads` says so.
    fn code_page_fonts(reads: bool) -> FontEngine {
        use crate::test_font::{TestGlyph, synthetic_font_with};
        let glyphs: Vec<TestGlyph> = "\u{201A}PF@Iron\u{B1}\u{FF11}\u{FF1A}1:"
            .chars()
            .map(|c| TestGlyph {
                c,
                advance: 600,
                bottom: 0,
            })
            .collect();
        let mut fonts = FontEngine::new();
        fonts
            .load_font_bytes(0, &synthetic_font_with("Fixed", &glyphs, 800))
            .unwrap();
        fonts.set_slot_reads_code_page(0, reads);
        fonts
    }

    fn drawn(fonts: &FontEngine, raw: &str) -> (Vec<char>, i32) {
        let text = layout(fonts, &expand(&format!("\\f[20]{raw}"), |_, _| None));
        (text.glyphs.iter().map(|g| g.c).collect(), text.width as i32)
    }

    #[test]
    fn a_code_page_slot_draws_each_shift_jis_byte_as_a_windows_1252_character() {
        let on = code_page_fonts(true);
        let (glyphs, width) = drawn(&on, "\u{FF11}\u{FF1A}Iron");
        assert_eq!(
            glyphs,
            ['\u{201A}', 'P', MISSING_GLYPH, 'F', 'I', 'r', 'o', 'n'],
            "0x82 0x50 0x81 0x46"
        );
        // Every byte takes the face's own advance; the test font's missing glyph has none.
        assert_eq!(width, 7 * 12);
        let (glyphs, width) = drawn(&on, "\u{FF71}");
        assert_eq!(glyphs, ['\u{B1}'], "a half-width katakana byte is Latin-1");
        assert_eq!(width, 12);
        let (glyphs, _) = drawn(&on, "\u{3000}");
        assert_eq!(glyphs, [MISSING_GLYPH, '@'], "0x81 0x40");
        // Only the bytes Windows-1252 leaves undefined are the missing glyph.
        let (glyphs, _) = drawn(&on, "\u{FF5E}");
        assert_eq!(glyphs, [MISSING_GLYPH, '`'], "0x81 0x60");
    }

    #[test]
    fn a_slot_that_reads_shift_jis_and_ascii_text_are_not_changed() {
        let (off, on) = (code_page_fonts(false), code_page_fonts(true));
        assert_eq!(
            drawn(&off, "\u{FF11}\u{FF1A}Iron"),
            (vec!['\u{FF11}', '\u{FF1A}', 'I', 'r', 'o', 'n'], 6 * 12)
        );
        assert_eq!(drawn(&on, "1:Iron"), drawn(&off, "1:Iron"));
        assert_eq!(drawn(&on, "Iron").0, ['I', 'r', 'o', 'n']);
    }

    #[test]
    fn a_character_shift_jis_cannot_encode_is_drawn_as_itself() {
        let on = code_page_fonts(true);
        assert_eq!(drawn(&on, "\u{1F600}").0, ['\u{1F600}']);
    }

    #[test]
    fn a_bordered_glyph_is_inset_by_its_border_across_and_down() {
        let plain = vector_laid_out("a").glyphs[0];
        let bordered = vector_laid_out("\\E\\wE[2]a").glyphs[0];
        assert_eq!((bordered.x, bordered.y), (plain.x + 2, plain.y + 2));
    }

    #[test]
    fn plain_lines_stack_at_the_dialog_line_height() {
        let text = laid_out("ab\nc");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 8, 0), ('c', 0, 10)]);
        assert_eq!((text.width, text.height), (16, 18));
        assert_eq!(line_height(&bitmap()), 8 + DEFAULT_LINE_SPACING);
    }

    #[test]
    fn pen_moves_place_the_ally_box_hp_row() {
        // CE 178 line 318 as the battle shows it: "HP", the pen moved to the
        // gauge width 42, then the value on the label's row, right-aligned.
        let text = laid_out("\\f[6]\\EHP\\ax[42]\n<R>\\-[1]\\f[8]\\ay[0]\\my[-2]20\\my[2]");
        // A bordered glyph advances 8 + 2 (the border on each side) less the
        // letter spacing 1 on the value's line: the value is 18 wide, ending
        // at 42, and each face sits one pixel into its cell, across and down.
        assert_eq!(
            positions(&text),
            [('H', 1, 1), ('P', 11, 1), ('2', 25, -1), ('0', 34, -1)]
        );
        // Both lines are 8 tall and end at y 0.
        assert_eq!((text.width, text.height), (42, 8));
    }

    /// A status panel's rows: a label, then the value moved back up onto its line. Recorded
    /// after the move the box is 2 px taller than recorded before it.
    #[test]
    fn the_order_of_record_and_move_sets_the_box_height() {
        let hp = "\\f[14]HP\\ax[112]\n<R>\\-[1]\\f[19]\\ay[0]\\my[-2]32\\my[2]";
        let tp = "\\f[14]TP\\ax[112]\n<R>\\-[1]\\f[19]\\my[-2]\\ay[0]100\\my[2]";
        let mut fonts = bitmap();
        let height =
            |fonts: &FontEngine, raw: &str| layout(fonts, &expand(raw, |_, _| None)).height;
        assert_eq!((height(&fonts, hp), height(&fonts, tp)), (19, 21));
        // A closing `\ay` alone reaches down to where it left the pen.
        assert_eq!(height(&fonts, "a\\ay[60]"), 60);
        fonts.set_pen_y_records_before_move(true);
        assert_eq!((height(&fonts, hp), height(&fonts, tp)), (17, 19));
        assert!(height(&fonts, "a\\ay[60]") < 60);
    }

    #[test]
    fn line_spacing_and_centering_place_the_enemy_box() {
        // CE 179 lines 197 / 203: name and HP line, centered, no spacing.
        let text = laid_out("\\-[1]<C>\\E\\space[0]\\f[6]Black Dragon\nHP \\font[1]2000");
        // 11 letters at 9 and a space at 11: 110 wide; "HP 2000" is
        // 65, centered: 22 in, and the face one pixel into its cell, across and down.
        assert_eq!((text.width, text.height), (110, 16));
        let first_of_line_2 = text.glyphs[12];
        assert_eq!(
            (first_of_line_2.c, first_of_line_2.x, first_of_line_2.y),
            ('H', 23, 9)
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
    fn an_alignment_tag_at_the_end_of_a_line_leaves_that_line_alone() {
        // "Juice<R>" then "-100G": the tag applies to the text after it, so the narrow
        // first line stays at the left of the wide second one.
        let text = laid_out("Hi<R>\nabcd");
        assert_eq!(text.width, 32);
        assert_eq!(
            positions(&text),
            [
                ('H', 0, 0),
                ('i', 8, 0),
                ('a', 0, 10),
                ('b', 8, 10),
                ('c', 16, 10),
                ('d', 24, 10)
            ]
        );
        // Right-aligned lines after the tag are shifted within the widest, the tag
        // carrying over line breaks.
        let text = laid_out("abcd\nHi<R>\n-1\ng");
        let lines: Vec<(char, i32, i32)> = positions(&text);
        assert_eq!(lines[4..6], [('H', 0, 10), ('i', 8, 10)]);
        assert_eq!(lines[6..], [('-', 16, 20), ('1', 24, 20), ('g', 24, 30)]);
    }

    #[test]
    fn an_alignment_tag_inside_a_line_splits_its_text() {
        // "ab" left, "c" right, within a line 24 wide in a text 32 wide.
        let text = laid_out("ab<R>c\nwxyz");
        assert_eq!(
            positions(&text)[..3],
            [('a', 0, 0), ('b', 8, 0), ('c', 24, 0)]
        );
        // Center, then back to the left: "ab" left, "c" centered by 16 / 2... of 32 free.
        let text = laid_out("ab<C>c<L>d\nlongerli");
        assert_eq!(text.width, 64);
        assert_eq!(
            positions(&text)[..4],
            [('a', 0, 0), ('b', 8, 0), ('c', 16 + 16, 0), ('d', 24, 0)]
        );
        // A tag at the start of a line still aligns the whole line.
        let text = laid_out("<C>ab\nabcd");
        assert_eq!(positions(&text)[..2], [('a', 8, 0), ('b', 16, 0)]);
    }

    #[test]
    fn images_and_rubies_take_the_alignment_in_force_where_they_stand() {
        // Icons are 12 wide: "a" and the first icon at the left, the second right-aligned.
        let text = with_icons("a\\i[2]<R>\\i[2]\nabcdefgh");
        assert_eq!(text.width, 64);
        let xs: Vec<i32> = text.images.iter().map(|i| i.x).collect();
        assert_eq!(xs, [8, 20 + 64 - 32]);
        let text = laid_out("\\r[a,b]<R>\\r[c,d]\nabcd");
        let xs: Vec<i32> = text.rubies.iter().map(|r| r.x).collect();
        // The bitmap font draws the size-4 ruby at the built-in 8 px glyph size, as wide
        // as its 8 px base, so there is no centering offset: the first ruby sits at 0;
        // the second, over a base at 8, is moved by the 16 free pixels of its line.
        assert_eq!(xs, [0, 8 + 16]);
    }

    #[test]
    fn retro_pen_moves_are_half_their_argument() {
        // `n * 100 / S` with S = 200: the title menu of the retro game writes
        // `\ay[30]` for the row 15 logical pixels down; the other modes move
        // the pen by the argument itself. Odd arguments truncate toward zero.
        let place = |mode: FontMode, raw: &str| {
            let mut fonts = bitmap();
            fonts.set_font_mode(mode);
            positions(&layout(&fonts, &expand(raw, |_, _| None)))
        };
        let raw = "a\\ax[30]b\\mx[-5]c\n\\ay[30]d\\my[7]e";
        assert_eq!(
            place(FontMode::Retro, raw),
            [
                ('a', 0, 0),
                ('b', 15, 0),
                ('c', 21, 0),
                ('d', 0, 15),
                ('e', 8, 18)
            ]
        );
        let plain = place(FontMode::Smooth, raw);
        assert_eq!(plain[1], ('b', 30, 0));
        assert_eq!(plain[3], ('d', 0, 30));
        assert_eq!(place(FontMode::OneBit, raw), plain);
    }

    /// Lays `raw` out at window `scale` with the font `mode` and resolution `multiplier`.
    fn placed_at(mode: FontMode, multiplier: u32, scale: u32, raw: &str) -> TextLayout {
        let mut fonts = bitmap();
        fonts.set_font_mode(mode);
        fonts.set_resolution_multiplier(multiplier);
        layout_with_images_scaled(&fonts, &expand(raw, |_, _| None), |_| None, scale)
    }

    #[test]
    fn pen_moves_are_640_units_on_a_320x240_game_in_every_font_mode() {
        // \ax/\mx: `a`, `\ax[30]b`, `\mx[-5]c`; \ay/\my on line 2: `\ay[30]d`, `\my[7]e`.
        // Smooth/OneBit scale then divide by the multiplier 2; Retro halves then scales.
        let raw = "a\\ax[30]b\\mx[-5]c\n\\ay[30]d\\my[7]e";
        // (mode, scale, b.x, c.x, d.y, e.y); a glyph advances 8 * scale.
        let cases = [
            (FontMode::Smooth, 1, 15, 21, 15, 18),
            (FontMode::Smooth, 2, 30, 41, 30, 37),
            (FontMode::OneBit, 1, 15, 21, 15, 18),
            (FontMode::OneBit, 2, 30, 41, 30, 37),
            (FontMode::Retro, 1, 15, 21, 15, 18),
            (FontMode::Retro, 2, 30, 42, 30, 36),
        ];
        for (mode, scale, bx, cx, dy, ey) in cases {
            let text = placed_at(mode, 2, scale, raw);
            let g = positions(&text);
            assert_eq!(g[1].1, bx, "{mode:?} x{scale} b.x");
            assert_eq!(g[2].1, cx, "{mode:?} x{scale} c.x");
            assert_eq!(g[3].2, dy, "{mode:?} x{scale} d.y");
            assert_eq!(g[4].2, ey, "{mode:?} x{scale} e.y");
        }
        // Multiplier 1 (a 640 x 480 game) keeps smooth text at the argument itself.
        let g = positions(&placed_at(FontMode::Smooth, 1, 1, raw));
        assert_eq!((g[1].1, g[3].2), (30, 30));
    }

    #[test]
    fn a_centered_line_is_not_shifted_by_a_later_pen_move_on_a_320x240_game() {
        // The battle/menu template: line 0 centered, line 1 widened to \ax[80] = 40 logical
        // pixels, right-aligned line 2.
        for scale in [1_u32, 2] {
            let full = placed_at(FontMode::Smooth, 2, scale, "<C>\\f[10]ab\n\\ax[80]\n<R>");
            let alone = placed_at(FontMode::Smooth, 2, scale, "<C>\\f[10]ab");
            let box_width = 40 * scale;
            assert_eq!(full.width, box_width, "x{scale} box width");
            assert_eq!(
                full.glyphs[0].x,
                alone.glyphs[0].x + i32::try_from((box_width - alone.width) / 2).unwrap(),
                "x{scale} line 0 centered in the 40 logical px box"
            );
        }
    }

    /// Every icon is 12 x 12, as the Sample Game's, except icon 7 (missing);
    /// image `face.png` is 20 x 30, other images are missing.
    fn with_icons(raw: &str) -> TextLayout {
        let size = |image: &InlineImage| match image {
            &InlineImage::Icon(id) => (id != 7).then_some((12, 12)),
            InlineImage::File(path) => (path == "face.png").then_some((20, 30)),
        };
        layout_with_images(&bitmap(), &expand(raw, |_, _| None), size)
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
                size: 16,
                font: 0,
                offsets: vec![0],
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
        assert_eq!((ruby.x, ruby.y, ruby.size), (-8, -8, 4));
        assert_eq!(
            ruby.glyphs().map(|(_, x, _)| x).collect::<Vec<_>>(),
            [-8, 0, 8]
        );
        assert_eq!(text.width, 32);
        // A letter spacing wider than a glyph still advances the pen by half
        // the glyph, in plain text and in a ruby's base alike.
        let text = laid_out("\\-[10]\\r[ab,c]d");
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 4, 0), ('d', 8, 0)]);
        assert_eq!(text.rubies[0].x, 0);
        assert_eq!(
            positions(&laid_out("\\-[10]ab")),
            [('a', 0, 0), ('b', 4, 0)]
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
    fn letter_spacing_keeps_a_readable_advance() {
        // \-[n] never takes more than half a glyph's advance.
        let fonts = vector_fonts();
        let wide = |raw: &str| {
            layout(&fonts, &expand(raw, |_, _| None))
                .glyphs
                .iter()
                .map(|g| g.x)
                .collect::<Vec<_>>()
        };
        let plain = wide("ll");
        let tight = wide("\\-[100]ll");
        let advance = plain[1];
        assert!(advance > 0);
        assert_eq!(tight[1], (advance + 1) / 2);
        // A spacing within the floor is exact.
        assert_eq!(wide("\\-[1]ll")[1], advance - 1);
    }

    /// `Game.dat` byte 10 (system variable 157) takes off every advance on top of `\-[n]`:
    /// a game with -6 widens each glyph by 3 px at the 640 x 480 scale of 1.
    #[test]
    fn the_default_letter_spacing_adds_to_the_letter_spacing_code() {
        let mut fonts = vector_fonts();
        let pitch = |fonts: &FontEngine, raw: &str| {
            let text = layout(fonts, &expand(raw, |_, _| None));
            text.glyphs[1].x - text.glyphs[0].x
        };
        let plain = pitch(&fonts, "WW");
        fonts.set_default_letter_spacing(-6);
        assert_eq!(pitch(&fonts, "WW"), plain + 3);
        assert_eq!(pitch(&fonts, "\\-[1]WW"), plain + 3 - 1);
        fonts.set_default_letter_spacing(0);
        assert_eq!(pitch(&fonts, "WW"), plain);
    }

    #[test]
    fn a_bordered_glyph_is_as_wide_as_its_border_twice_and_a_space_two_pixels_more() {
        // A bordered cell grows by the edge size on both sides, and a bordered
        // ASCII space adds 2 screen pixels at any scale; the face sits one border
        // in. Under `\E\-[1]` the letter spacing takes the scale off each advance.
        // `\E`'s border is 1 screen pixel at either scale.
        let mut fonts = vector_fonts();
        let xs = |fonts: &FontEngine, raw: &str, scale| {
            layout_with_images_scaled(fonts, &expand(raw, |_, _| None), |_| None, scale)
                .glyphs
                .iter()
                .map(|g| g.x)
                .collect::<Vec<_>>()
        };
        for scale in [1u32, 2] {
            let (plain, border) = (xs(&fonts, "l l", scale), 1);
            // `\-[1]` is scaled: it takes the scale off each advance.
            let spacing = i32::try_from(scale).unwrap();
            let bordered = xs(&fonts, "\\E\\-[1]l l", scale);
            assert_eq!(bordered[0], border, "the face sits a border into its cell");
            assert_eq!(
                bordered[1] - bordered[0],
                plain[1] - plain[0] + 2 * border - spacing,
                "visible glyph: advance + 2 borders - spacing (1x: +2 - 1, 2x: +2 - 2)"
            );
            assert_eq!(
                bordered[2] - bordered[1],
                plain[2] - plain[1] + 2 * border + 2 - spacing,
                "bordered space: advance + 2 borders + 2 - spacing"
            );
            let wide = xs(&fonts, "\\wE[3]l l", scale);
            assert_eq!(
                wide[2] - wide[1],
                plain[2] - plain[1] + 2 * 3 + 2,
                "the space extra is 2 for any border"
            );
            // Before 2.20 the extra is the scale.
            fonts.set_bordered_space_two_px(false);
            let old = xs(&fonts, "\\E\\-[1]l l", scale);
            assert_eq!(
                old[2] - old[1],
                plain[2] - plain[1] + 2 * border + spacing - spacing,
                "v2: advance + 2 borders + scale - spacing"
            );
            fonts.set_bordered_space_two_px(true);
            // A build before 2.20 adds nothing at all.
            fonts.set_bordered_space_zero(true);
            let zero = xs(&fonts, "\\E\\-[1]l l", scale);
            assert_eq!(
                zero[2] - zero[1],
                plain[2] - plain[1] + 2 * border - spacing,
                "pre-2.20 exe: advance + 2 borders - spacing"
            );
            let unbordered = xs(&fonts, "l l", scale);
            assert_eq!(
                unbordered[2] - unbordered[1],
                plain[2] - plain[1],
                "unbordered space"
            );
            fonts.set_bordered_space_zero(false);
        }
    }

    /// Game.exe (v2.24 .. v3.736) widens a glyph by `2n` screen pixels for a border of `n` and
    /// sets its face `n` in, at 1x and at 2x alike: a 320 x 240 game's `\wE[5]` adds 5 logical
    /// pixels per glyph, a 640 x 480 game's 10.
    #[test]
    fn a_border_widens_a_glyph_by_its_width_on_each_side_in_screen_pixels_at_any_scale() {
        let fonts = vector_fonts();
        let xs = |raw: &str, scale| {
            layout_with_images_scaled(&fonts, &expand(raw, |_, _| None), |_| None, scale)
                .glyphs
                .iter()
                .map(|g| g.x)
                .collect::<Vec<_>>()
        };
        for scale in [1u32, 2] {
            let plain = xs("WWWW", scale);
            let pitch = plain[1] - plain[0];
            for n in [1, 3, 5] {
                let bordered = xs(&format!("\\wE[{n}]WWWW"), scale);
                assert_eq!(bordered[0], n, "the face sits {n} px in at {scale}x");
                assert_eq!(bordered[1] - bordered[0], pitch + 2 * n, "{n} at {scale}x");
            }
        }
    }

    #[test]
    fn ruby_font_size_and_letter_spacing() {
        // `\fR` sets the ruby's size for the rubies after it,
        // whatever the base's font.
        let text = laid_out("\\f[32]\\r[ab,c]\\fR[8]\\r[ab,c]\\fR[24]\\r[a,b]");
        let rubies: Vec<(i32, i32, i32)> = text.rubies.iter().map(|r| (r.x, r.y, r.size)).collect();
        assert_eq!(
            rubies,
            [(24, -16, 16), (64 + 28, -8, 8), (128 + 4, -24, 24)]
        );
        // The ruby is measured without the letter spacing:
        // a base of two 6-pixel advances under a 16-pixel ruby.
        let text = laid_out("\\-[2]\\r[ab,cd]e");
        assert_eq!(text.rubies[0].x, -2);
        assert_eq!(positions(&text)[2], ('e', 16, 0));
    }

    #[test]
    fn system_variable_23_sizes_the_rubies_before_any_fr() {
        // The rubies start from system variable 23 as the text was
        // shown; 0, its value until an event sets it, is half the base's.
        let shown = |raw: &str, ruby_size: i32| {
            layout(
                &bitmap(),
                &ExpandedText {
                    ruby_size,
                    ..expand(raw, |_, _| None)
                },
            )
        };
        let sizes = |text: &TextLayout| text.rubies.iter().map(|r| r.size).collect::<Vec<_>>();
        // A 32-pixel base: half is 16; system variable 23 at 24 until
        // `\fR[8]`, and `\fR[0]` is half again.
        assert_eq!(sizes(&shown("\\f[32]\\r[a,b]", 0)), [16]);
        let text = shown("\\f[32]\\r[a,b]\\fR[8]\\r[a,b]\\fR[0]\\r[a,b]", 24);
        assert_eq!(sizes(&text), [24, 8, 16]);
        // The ruby's size goes to its font only: the text after the `]`
        // has the base's font and letter spacing.
        let text = shown("\\f[32]\\-[2]\\r[ab,c]de", 8);
        let glyphs: Vec<(char, i32, i32)> =
            text.glyphs.iter().map(|g| (g.c, g.x, g.size)).collect();
        assert_eq!(
            glyphs,
            [('a', 0, 32), ('b', 30, 32), ('d', 60, 32), ('e', 90, 32)]
        );
        // A ruby larger than the line moves the pen past it, but the line
        // keeps the base's height.
        let text = shown("\\r[a,b]c", 64);
        let c = &text.glyphs[1];
        assert_eq!((c.c, c.x, c.y, c.size), ('c', 64, 0, 8));
        assert_eq!((text.rubies[0].size, text.height), (64, 8));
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
        let placed: Vec<(char, i32, i32, i32)> = text
            .glyphs
            .iter()
            .map(|g| (g.c, g.x, g.y, g.size))
            .collect();
        // 'a' was placed while the line was 8 tall; 'B' grows it to 16;
        // 'c' (12, one 8-pixel glyph) sits on the bottom of 16.
        assert_eq!(placed, [('a', 0, 0, 8), ('B', 8, 0, 16), ('c', 24, 8, 12)]);
        assert_eq!((text.width, text.height), (32, 16));
        // Out-of-range sizes are clamped; \\m sets the line height.
        assert_eq!(laid_out("\\f[999]a").height, 128);
        assert_eq!(laid_out("\\m[20]a\nb").glyphs[1].y, 22);
    }

    #[test]
    fn vector_text_starts_at_the_base_size_with_proportional_advances() {
        // 'i' 300, 'm' 800 and 'W' 900 units of 1000 at 16 pixels: 5, 13, 14.
        let text = vector_laid_out("imW");
        assert_eq!(positions(&text), [('i', 0, 0), ('m', 5, 0), ('W', 18, 0)]);
        assert!(text.glyphs.iter().all(|g| g.size == 16 && g.font == 0));
        assert_eq!((text.width, text.height), (32, 16));
        // The letter spacing is taken off each advance.
        let text = vector_laid_out("\\-[2]im");
        assert_eq!(text.glyphs[1].x, 3);
    }

    #[test]
    fn the_base_size_sets_the_size_of_the_first_line() {
        let fonts = vector_fonts().with_base_size(24);
        let text = layout(&fonts, &expand("m", |_, _| None));
        assert_eq!((text.glyphs[0].size, text.width, text.height), (24, 19, 24));
        // Without fonts the bitmap glyphs scale to it: 16 is 2 x 8.
        let text = layout(&FontEngine::new(), &expand("ab", |_, _| None));
        assert_eq!(positions(&text), [('a', 0, 0), ('b', 16, 0)]);
        assert_eq!((text.width, text.height), (32, 16));
    }

    #[test]
    fn font_markers_switch_the_slot_within_zero_to_three() {
        let text = vector_laid_out("a\\font[1]b\\font[9]c\\font[-3]d");
        let slots: Vec<usize> = text.glyphs.iter().map(|g| g.font).collect();
        assert_eq!(slots, [0, 1, 3, 0]);
        // Switching fonts does not move the pen by itself.
        assert_eq!(text.glyphs[1].x, 8);
    }

    #[test]
    fn vector_glyphs_sit_on_the_bottom_of_a_taller_line() {
        // `pen_y + line_height - font_size`: the 16-pixel 'i'
        // after the 24-pixel 'W' stands on the line's bottom.
        let text = vector_laid_out("\\f[24]W\\f[16]i");
        assert_eq!(positions(&text), [('W', 0, 0), ('i', 21, 8)]);
        assert_eq!((text.width, text.height), (26, 24));
        // Lines are a font size plus the line spacing apart.
        let text = vector_laid_out("i\nm");
        assert_eq!(text.glyphs[1].y, 16 + DEFAULT_LINE_SPACING);
    }

    #[test]
    fn rubies_center_over_proportional_bases() {
        // The base "mm" is 26 wide, the ruby "ii" at half size (8) 2 + 2:
        // centered 11 in, standing on the base's top.
        let text = vector_laid_out("\\r[mm,ii]a");
        assert_eq!(positions(&text), [('m', 0, 0), ('m', 13, 0), ('a', 26, 0)]);
        let ruby = &text.rubies[0];
        assert_eq!((ruby.x, ruby.y, ruby.size), (11, -8, 8));
        assert_eq!(
            ruby.glyphs().collect::<Vec<_>>(),
            [('i', 11, -8), ('i', 13, -8)]
        );
    }

    /// The style of each glyph of `raw`.
    fn styles(raw: &str) -> Vec<GlyphStyle> {
        vector_laid_out(raw)
            .glyphs
            .iter()
            .map(|g| g.style)
            .collect()
    }

    #[test]
    fn glyphs_start_unstyled_and_take_the_shadow_from_system_variable_21() {
        let plain = GlyphStyle {
            font_color: 0,
            border_width: 0,
            border_color: -1,
            shadow: false,
            shadow_color: -1,
            smooth: true,
        };
        assert_eq!(styles("a"), [plain]);
        let mut fonts = vector_fonts();
        fonts.set_shadow_variable(2);
        let shadowed = layout(&fonts, &expand("a\\sh-b", |_, _| None));
        let flags: Vec<bool> = shadowed.glyphs.iter().map(|g| g.style.shadow).collect();
        assert_eq!(flags, [true, false]);
    }

    #[test]
    fn color_codes_set_the_face_color_of_the_glyphs_after_them() {
        let colors: Vec<i32> = styles("a\\c[1]b\\c[0]c")
            .iter()
            .map(|s| s.font_color)
            .collect();
        assert_eq!(colors, [0, 1, 0]);
    }

    #[test]
    fn border_codes_set_width_and_color_up_to_nine() {
        let widths = |raw| -> Vec<u8> { styles(raw).iter().map(|s| s.border_width).collect() };
        assert_eq!(widths("a\\Eb\\Nc"), [0, 1, 0]);
        assert_eq!(widths("\\wE[3]a\\wE[12]b\\wE[-4]c\\wE[0]d"), [3, 9, 0, 0]);
        // `\E` is a border of 1, whatever `\wE` set before.
        assert_eq!(widths("\\wE[4]a\\Eb"), [4, 1]);
        let colors: Vec<i32> = styles("a\\cE[7]b").iter().map(|s| s.border_color).collect();
        assert_eq!(colors, [-1, 7]);
    }

    #[test]
    fn shadow_codes_switch_and_color_the_shadow() {
        let shadows = |raw| -> Vec<bool> { styles(raw).iter().map(|s| s.shadow).collect() };
        assert_eq!(shadows("a\\sh+b\\sh-c"), [false, true, false]);
        let colors: Vec<i32> = styles("a\\cS[9]b").iter().map(|s| s.shadow_color).collect();
        assert_eq!(colors, [-1, 9]);
    }

    #[test]
    fn smoothing_codes_toggle_anti_aliasing() {
        let smooth: Vec<bool> = styles("a\\A-b\\A+c").iter().map(|s| s.smooth).collect();
        assert_eq!(smooth, [true, false, true]);
    }

    #[test]
    fn relative_font_size_adds_to_the_size_within_four_and_128() {
        let sizes =
            |raw| -> Vec<i32> { vector_laid_out(raw).glyphs.iter().map(|g| g.size).collect() };
        assert_eq!(sizes("a\\f+[8]b\\f+[-4]c"), [16, 24, 20]);
        assert_eq!(sizes("\\f+[-100]a\\f+[500]b"), [4, 128]);
        // It adds to a size `\f` set, and raises the line.
        assert_eq!(sizes("\\f[20]a\\f+[2]b"), [20, 22]);
        let text = vector_laid_out("a\\f+[16]b\nc");
        assert_eq!(text.glyphs[2].y, 32 + DEFAULT_LINE_SPACING, "line 2");
        // The bitmap font keeps its glyph-sized floor.
        let small: Vec<i32> = laid_out("\\f+[-100]a")
            .glyphs
            .iter()
            .map(|g| g.size)
            .collect();
        assert_eq!(small, [8]);
    }

    /// The pixels `rule` adds between the two lines of `raw` laid out at
    /// `scale` with system variable 158 at `message`, beyond the line height
    /// the layout gives with no spacing.
    fn added(
        fonts: &mut FontEngine,
        rule: LineSpacing,
        message: i32,
        raw: &str,
        scale: u32,
    ) -> i32 {
        let second_line = |fonts: &mut FontEngine, rule, message, raw: &str| {
            fonts.set_line_spacing(rule);
            fonts.set_message_spacing(message);
            let text = expand(raw, |_, _| None);
            let layout = layout_with_images_scaled(fonts, &text, |_| None, scale);
            layout.glyphs[layout.glyphs.len() - 1].y
        };
        // No spacing at all: the `Game.dat` rule with variable 158 at 0.
        let none = game_dat(false);
        let base = second_line(fonts, none, 0, "a\nb");
        second_line(fonts, rule, message, raw) - base
    }

    /// The UTF-8 3.x game's legacy rule at tile 16, or the Sample Game's screen one.
    fn game_dat(legacy: bool) -> LineSpacing {
        LineSpacing::GameDat { tile: 16, legacy }
    }

    #[test]
    fn two_lines_are_a_font_and_variable_158_apart_at_the_sample_games_values() {
        // Section 10.1: the Sample Game's 12 px base font at 2x is 24 px, and
        // variable 158 = 3 adds `trunc(4 * 3 / 2) = 6`: the native pitch of 30
        // (line tops 349 / 379 / 409), where the constant gave 28.
        let mut fonts = vector_fonts().with_base_size(12);
        assert_eq!(added(&mut fonts, LineSpacing::Fixed, 3, "a\nb", 2), 4);
        assert_eq!(added(&mut fonts, game_dat(false), 3, "a\nb", 2), 6);
        let text = expand("a\nb\nc", |_, _| None);
        fonts.set_line_spacing(game_dat(false));
        fonts.set_message_spacing(3);
        let ys: Vec<i32> = layout_with_images_scaled(&fonts, &text, |_| None, 2)
            .glyphs
            .iter()
            .map(|g| g.y)
            .collect();
        assert_eq!(ys, [0, 30, 60]);
        // Unscaled: `trunc(2 * 3 / 2) = 3`.
        assert_eq!(added(&mut fonts, game_dat(false), 3, "a\nb", 1), 3);
    }

    #[test]
    fn a_new_value_of_variable_158_moves_the_next_line_break() {
        let mut fonts = vector_fonts().with_base_size(12);
        fonts.set_line_spacing(game_dat(false));
        let second_line = |fonts: &FontEngine| {
            let text = expand("a\nb", |_, _| None);
            layout_with_images_scaled(fonts, &text, |_| None, 2).glyphs[1].y
        };
        fonts.set_message_spacing(3);
        let before = second_line(&fonts);
        fonts.set_message_spacing(5);
        assert_eq!(second_line(&fonts), before + 4, "2 units at 2x");
        // The older builds ignore the variable.
        fonts.set_line_spacing(LineSpacing::Fixed);
        fonts.set_message_spacing(9);
        assert_eq!(second_line(&fonts), before - 6 + 2 * DEFAULT_LINE_SPACING);
    }

    #[test]
    fn the_space_override_wins_in_both_branches() {
        let mut fonts = vector_fonts().with_base_size(12);
        // Screen: `\space[5]` at 2x is `trunc(4 * 5 / 2) = 10`, not variable
        // 158's 6; at scale 1 it is `trunc(2 * 5 / 2) = 5`.
        let screen = game_dat(false);
        assert_eq!(added(&mut fonts, screen, 3, "\\space[5]a\nb", 2), 10);
        assert_eq!(added(&mut fonts, screen, 3, "\\space[5]a\nb", 1), 5);
        assert_eq!(added(&mut fonts, screen, 3, "\\space[3]a\nb", 1), 3);
        // Legacy (tile 16): `trunc(e0 * 5 / 2)`, then `* 16 / 32`: 10 -> 5 at
        // 2x, 5 -> 2 at 1x, where the variable's 6 would give 3 at 1x.
        let legacy = game_dat(true);
        assert_eq!(added(&mut fonts, legacy, 6, "\\space[5]a\nb", 2), 5);
        assert_eq!(added(&mut fonts, legacy, 6, "\\space[5]a\nb", 1), 2);
        assert_eq!(added(&mut fonts, legacy, 6, "a\nb", 1), 3);
    }

    #[test]
    fn the_older_builds_keep_the_constant() {
        let mut fonts = vector_fonts().with_base_size(12);
        let fixed = LineSpacing::Fixed;
        assert_eq!(
            added(&mut fonts, fixed, 6, "a\nb", 2),
            2 * DEFAULT_LINE_SPACING
        );
        assert_eq!(added(&mut fonts, fixed, 6, "a\nb", 1), DEFAULT_LINE_SPACING);
        // The constant is not halved in retro mode.
        fonts.set_font_mode(FontMode::Retro);
        assert_eq!(added(&mut fonts, fixed, 6, "a\nb", 1), DEFAULT_LINE_SPACING);
    }

    #[test]
    fn v300_utf8_lines_are_spaced_by_the_legacy_branch_on_the_logical_frame() {
        // Variable 158 = 6, tile 16, scale 1 (e0 = 2): `trunc(6 * 16 / 32) =
        // 3`, `trunc(2 * 3 / 2) = 3`, not the 6 of the screen rule.
        let mut fonts = vector_fonts().with_base_size(12);
        fonts.set_font_mode(FontMode::Retro);
        assert_eq!(added(&mut fonts, game_dat(true), 6, "a\nb", 1), 3);
        assert_eq!(added(&mut fonts, game_dat(false), 6, "a\nb", 1), 6);
    }

    #[test]
    fn a_view_is_the_revealed_layout_borrowed() {
        let fonts = FontEngine::new();
        let text = expand("ab\\r[cd,x]e\\i[1]f", |_, _| None);
        let layout = layout_with_images(&fonts, &text, |_| Some((4, 4)));
        for chars in 0..=layout.glyphs.len() + 1 {
            for images in 0..=2 {
                let reveal = Some(Reveal { chars, images });
                assert_eq!(layout.view(reveal).to_layout(), layout.revealed(reveal));
            }
        }
        assert_eq!(layout.view(None).to_layout(), layout);
        assert_eq!(TextView::from(&layout), layout.view(None));
    }
}
