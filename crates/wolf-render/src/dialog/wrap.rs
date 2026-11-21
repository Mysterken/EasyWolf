//! Breaking message text into lines: the pieces of a line (glyphs, icons, spacing) and
//! the wrap at the window width.

use super::*;

/// A piece of a line being wrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Piece {
    /// A character and its advance.
    Char(char, u32),
    /// An icon or image that loaded, and its width.
    Image(InlineImage, u32),
    /// `\isize`, no width.
    IconSize(i32),
    /// A message control, no width.
    Control(DialogControl),
    /// A ruby and its base, kept on one row, and the width of the wider.
    Ruby {
        base: String,
        ruby: String,
        width: u32,
    },
    /// `\font[n]`, no width.
    Font(i32),
    /// `\cR`, no width.
    RubyColor(i32),
    /// `\fR`, no width.
    RubySize(i32),
    /// A code that sizes, paints or spaces the characters after it (`\f`, `\f+`,
    /// `\E`, `\wE`, `\cE`, `\sh+`, `\cS`, `\A+` and their kin, and the layout
    /// codes `\space`, `\-`, `\m`, `\ax`, `\ay`, `\mx`, `\my`), no width.
    Style(TextSpan),
}

impl Piece {
    pub(super) fn width(&self) -> u32 {
        match self {
            Self::Char(_, width) | Self::Ruby { width, .. } => *width,
            Self::Image(_, width) => *width,
            Self::IconSize(_)
            | Self::Control(_)
            | Self::RubyColor(_)
            | Self::RubySize(_)
            | Self::Style(_)
            | Self::Font(_) => 0,
        }
    }
}

/// The lines of `text` wrapped to `width` pixels as [`wrap_text`] wraps
/// characters (each as wide as its font's advance at the base size, the
/// sub-font `\font[n]` selected), icons and images as wide as their image
/// (`\isize` applied), and rubies as wide as the wider of base and ruby
/// (`\fR` applied), left aligned. A character is as wide as the font and
/// size the codes before it chose: `\font`, `\f` and `\f+`.
/// Icons and images that did not load and the format codes other than
/// `\cR`, `\fR`, `\font` and the color, border, shadow and smoothing codes
/// are left out. The layout codes are kept, with no width, for the layout
/// to apply: wrapping measures the characters as if they had no effect.
pub(super) fn wrap_lines(
    fonts: &FontEngine,
    text: &ExpandedText,
    width: u32,
    image_size: &impl Fn(&InlineImage) -> Option<(u32, u32)>,
    scale: u32,
) -> Vec<TextLine> {
    let scale = scale_i32(scale);
    let mut size = fonts.scaled_layout_size(fonts.base_size(), scale);
    let mut percent = DEFAULT_ICON_SIZE;
    let mut ruby_size = None;
    let mut slot = 0;
    let mut lines = Vec::new();
    for line in &text.lines {
        let mut pieces = Vec::new();
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => pieces.extend(
                    text.chars()
                        .map(|c| Piece::Char(c, advance_px(fonts, slot, c, size))),
                ),
                TextSpan::Ruby { base, ruby } => {
                    let ruby_size = ruby_size.unwrap_or((size / 2).max(1));
                    let base_width = fonts.text_width(slot, base, size);
                    let ruby_width = fonts.text_width(slot, ruby, ruby_size);
                    pieces.push(Piece::Ruby {
                        base: base.clone(),
                        ruby: ruby.clone(),
                        width: u32::try_from(base_width.max(ruby_width)).unwrap_or(0),
                    });
                }
                &TextSpan::Control(control) => pieces.push(Piece::Control(control)),
                &TextSpan::Format(FormatCode::RubyColor(row)) => pieces.push(Piece::RubyColor(row)),
                &TextSpan::Format(FormatCode::RubyFontSize(size)) => {
                    ruby_size = Some(size.saturating_mul(scale));
                    pieces.push(Piece::RubySize(size));
                }
                &TextSpan::Format(FormatCode::Font(n)) => {
                    slot = font_slot(n);
                    pieces.push(Piece::Font(n));
                }
                &TextSpan::Format(FormatCode::FontSizeUp(delta)) => {
                    size = fonts.scaled_layout_size((size / scale).saturating_add(delta), scale);
                    pieces.push(Piece::Style(span.clone()));
                }
                TextSpan::Format(
                    FormatCode::Color(_)
                    | FormatCode::Border(_)
                    | FormatCode::BorderWidth(_)
                    | FormatCode::BorderColor(_)
                    | FormatCode::Shadow(_)
                    | FormatCode::ShadowColor(_)
                    | FormatCode::AntiAlias(_),
                ) => pieces.push(Piece::Style(span.clone())),
                &TextSpan::Code(LayoutCode::FontSize(new)) => {
                    size = fonts.scaled_layout_size(new, scale);
                    pieces.push(Piece::Style(span.clone()));
                }
                TextSpan::Image(image) => {
                    if let Some((w, _)) = image_size(image) {
                        let scaled = i64::from(w) * i64::from(percent.max(0)) / 100;
                        let scaled = u32::try_from(scaled).unwrap_or(0);
                        let scaled = scaled.saturating_mul(scale.unsigned_abs());
                        pieces.push(Piece::Image(image.clone(), scaled));
                    }
                }
                &TextSpan::Code(LayoutCode::IconSize(size)) => {
                    percent = size;
                    pieces.push(Piece::IconSize(size));
                }
                // The layout codes that move the pen or set the spacing (`\space`, `\-`,
                // `\m`, `\ax`, `\ay`, `\mx`, `\my`) have no width here: they ride along to
                // the layout, which applies them.
                TextSpan::Code(_) => pieces.push(Piece::Style(span.clone())),
                TextSpan::Format(_) => {}
            }
        }
        for row in wrap_pieces(pieces, width) {
            lines.push(text_line(&row));
        }
    }
    lines
}

/// The advance of `c` in `slot` at `size`, never negative.
pub(super) fn advance_px(fonts: &FontEngine, slot: usize, c: char, size: i32) -> u32 {
    u32::try_from(fonts.advance(slot, c, size)).unwrap_or(0)
}

/// `pieces` broken into rows of at most `width` pixels, each break right
/// before the piece that overflows (at least one piece a row). Game.exe adds
/// each character's advance to the line and breaks when the sum passes the
/// window's width; it never looks back for a
/// space.
pub(super) fn wrap_pieces(mut rest: Vec<Piece>, width: u32) -> Vec<Vec<Piece>> {
    let mut rows = Vec::new();
    loop {
        let mut used = 0u32;
        let fits = rest
            .iter()
            .take_while(|piece| {
                used = used.saturating_add(piece.width());
                used <= width
            })
            .count();
        if fits == rest.len() {
            rows.push(rest);
            return rows;
        }
        let end = fits.max(1);
        rows.push(rest[..end].to_vec());
        rest.drain(..end);
    }
}

/// The text line of a wrapped row.
pub(super) fn text_line(row: &[Piece]) -> TextLine {
    let mut line = TextLine::default();
    for piece in row {
        match *piece {
            Piece::Ruby {
                ref base, ref ruby, ..
            } => {
                line.text.push_str(base);
                line.spans.push(TextSpan::Ruby {
                    base: base.clone(),
                    ruby: ruby.clone(),
                });
            }
            Piece::RubyColor(row) => line
                .spans
                .push(TextSpan::Format(FormatCode::RubyColor(row))),
            Piece::RubySize(size) => line
                .spans
                .push(TextSpan::Format(FormatCode::RubyFontSize(size))),
            Piece::Font(n) => line.spans.push(TextSpan::Format(FormatCode::Font(n))),
            Piece::Char(c, _) => {
                line.text.push(c);
                match line.spans.last_mut() {
                    Some(TextSpan::Text(text)) => text.push(c),
                    _ => line.spans.push(TextSpan::Text(c.to_string())),
                }
            }
            Piece::Image(ref image, _) => line.spans.push(TextSpan::Image(image.clone())),
            Piece::IconSize(size) => line.spans.push(TextSpan::Code(LayoutCode::IconSize(size))),
            Piece::Control(control) => line.spans.push(TextSpan::Control(control)),
            Piece::Style(ref span) => line.spans.push(span.clone()),
        }
    }
    line
}

/// Splits `text` at newlines, then wraps each line to at most `columns`
/// characters, breaking before the character that overflows. Spaces are
/// kept.
pub fn wrap_text(text: &str, columns: usize) -> Vec<String> {
    let width = u32::try_from(columns.max(1))
        .unwrap_or(u32::MAX)
        .saturating_mul(GLYPH_SIZE);
    text.split('\n')
        .flat_map(|line| {
            wrap_pieces(
                line.chars().map(|c| Piece::Char(c, GLYPH_SIZE)).collect(),
                width,
            )
        })
        .map(|row| text_line(&row).text)
        .collect()
}
