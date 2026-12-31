//! Text codes: the `\name[arg]` escapes and `<C>`-style tags in message,
//! choice and text-picture strings.
//!
//! The editor's "Special Character List" (`Editor.Lang.dll`) documents them;
//! every one the Sample Game uses is handled here:
//!
//! - value codes, replaced by what they name (resolved by the caller, see
//!   [`expand`]): `\v[n]`, `\s[n]`, `\sys[n]`, `\sysS[n]`, `\self[n]`,
//!   `\cself[n]`, `\udb[a:b:c]`, `\cdb[a:b:c]`, `\sdb[a:b:c]`, and the XY
//!   array cells `\xy[a:x:y]` and `\xyN[name:x:y]`. They nest:
//!   `\f[\cself[18]]` resolves `\cself[18]` first;
//! - formatting codes, which display no text: `\f[n]` font size, `\m[n]` line size, `\c[n]` color,
//!   `\font[n]`, `\-[n]` letter spacing, `\mx[n]`, `\my[n]` shifts, `\ax[n]`, `\ay[n]` positions,
//!   `\sp[n]` speed, `\space[n]` line height, `\isize[n]` icon size, `\E` / `\N` borders, `\A+` /
//!   `\A-` anti-aliasing, and the display controls `\>`, `\<`; also, from the editor's help and
//!   Game.exe's markers, `\cR[n]` ruby color, `\fR[n]` ruby size, `\f+[n]`, `\wE[n]`, `\cE[n]`,
//!   `\cS[n]`, `\bx[n]`, `\sh+` / `\sh-` and `\se[file]`;
//! - the message controls `\.` (wait 16 frames), `\!` (wait for a key) and
//!   `\^` (close without one), kept as [`TextSpan::Control`];
//! - `\i[n]` / `\iS[n]` show icon `n` and `\img[path]` / `\imgS[path]` the
//!   image `path` (kept as [`TextSpan::Image`]);
//! - `\r[base,ruby]` shows its base with the ruby over it, kept as
//!   [`TextSpan::Ruby`]; `\\` is a backslash;
//! - `<L>`, `<C>`, `<R>` align the text after them (kept as
//!   [`ExpandedText`] line alignment).
//!
//! The codes that place text, `\f`, `\m`, `\-`, `\space`, `\ax`, `\ay`,
//! `\mx`, `\my` and `\isize`, are also kept in order among each line's
//! [`TextSpan`]s for the renderer's layout, with the icons and images. The other formatting
//! codes and the alignment tags are kept there too ([`TextSpan::Format`]):
//! each compiles to a marker the message typewriter counts.
//!
//! Escapes not in the list, and value codes the caller cannot resolve, stay
//! as written.
//!
//! Command 122 and 112 read their strings through [`encode_markers`], which compiles the recognised
//! codes into `0x01` markers the way Game.exe does; [`expand`] reads a marker like the code it came
//! from, so a string compiled when it was stored and one written out in full show alike.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Value codes, resolved by the caller.
const VALUE_CODES: [&str; 21] = [
    "v", "v0", "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8", "v9", "s", "sys", "sysS", "self",
    "cself", "udb", "cdb", "sdb", "xy", "xyN",
];
/// Escapes that take a bracketed argument and display nothing.
const BRACKETED_FORMATTING: [&str; 23] = [
    "f", "m", "c", "font", "-", "mx", "my", "ax", "ay", "sp", "space", "i", "iS", "isize", "img",
    "imgS", "cR", "fR", "wE", "cE", "cS", "bx", "se",
];
/// Escapes without an argument that display nothing, as written after the
/// backslash.
const BARE_FORMATTING: [(&str, FormatCode); 10] = [
    ("E", FormatCode::Border(true)),
    ("N", FormatCode::Border(false)),
    (">", FormatCode::Instant(true)),
    ("<", FormatCode::Instant(false)),
    ("A+", FormatCode::AntiAlias(true)),
    ("A-", FormatCode::AntiAlias(false)),
    ("sh+", FormatCode::Shadow(true)),
    ("sh-", FormatCode::Shadow(false)),
    ("sp+", FormatCode::Shadow(true)),
    ("sp-", FormatCode::Shadow(false)),
];
/// `\.`'s wait.
pub const DOT_WAIT_FRAMES: u32 = 16;
/// Passes resolving nested value codes, innermost first.
const MAX_VALUE_PASSES: usize = 16;
/// Game.exe stores pen positions and moves biased by 5000 in `0..=10000`, so they reach ±5000.
const MAX_PEN_OFFSET: i32 = 5000;
/// `\-[n]` is held within this either way.
const MAX_LETTER_SPACING: i32 = 100;
/// The bias of the one-byte letter spacing a marker compiled by the WOLF RPG
/// runtime holds.
const NATIVE_SPACING_BIAS: i32 = 120;
/// The largest icon number Game.exe draws (the editor's list
/// gives `0` to `9999`).
pub const MAX_ICON_ID: u32 = 9999;

/// Horizontal alignment of a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// Text aligned to the left edge.
    #[default]
    Left,
    /// Text centered.
    Center,
    /// Text aligned to the right edge.
    Right,
}

/// A formatting code that sizes or places the text after it. Arguments are read as Game.exe reads
/// them (like C's `atoi`, so a non-number is 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutCode {
    /// `\f[n]`: font size of the following text.
    FontSize(i32),
    /// `\m[n]`: the line's height, as if a font of size `n` were on it.
    LineSize(i32),
    /// `\-[n]`: each following letter advances `n` pixels less (±100).
    LetterSpacing(i32),
    /// `\space[n]`: line breaks add `n` pixels instead of the default.
    LineSpacing(i32),
    /// `\ax[n]`: the pen moves to `x = n` (±5000).
    PenX(i32),
    /// `\ay[n]`: the pen moves to `y = n` (±5000).
    PenY(i32),
    /// `\mx[n]`: the pen moves `n` pixels right (±5000).
    MoveX(i32),
    /// `\my[n]`: the pen moves `n` pixels down (±5000).
    MoveY(i32),
    /// `\isize[n]`: the following icons and images are drawn at `n` percent of their
    /// image size (the editor's "Change Size for \i, \iS, \img, \imgS to
    /// X%").
    IconSize(i32),
}

impl LayoutCode {
    /// The code `\name[arg]`, if it is one.
    fn parse(name: &str, arg: &str) -> Option<Self> {
        let value = atoi(arg);
        let pen = value.clamp(-MAX_PEN_OFFSET, MAX_PEN_OFFSET);
        Some(match name {
            "f" => Self::FontSize(value),
            "m" => Self::LineSize(value),
            "-" => Self::LetterSpacing(value.clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING)),
            "space" => Self::LineSpacing(value),
            "ax" => Self::PenX(pen),
            "ay" => Self::PenY(pen),
            "mx" => Self::MoveX(pen),
            "my" => Self::MoveY(pen),
            "isize" => Self::IconSize(value),
            _ => return None,
        })
    }
}

/// A formatting code the layout does not place text by: it draws nothing,
/// and is kept in its place for the typewriter, which counts the marker it
/// compiles to, and for the ruby's color. Described as the editor's
/// "Special Character List" does; only [`Self::RubyColor`] is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatCode {
    /// `\c[n]`: text color, row `n` of `SysDataBase` type 12 "Text Colors".
    Color(i32),
    /// `\cR[n]`: the ruby color, row `n` of type 12 (default row 13, "`Sys`
    /// Ruby Text").
    RubyColor(i32),
    /// `\fR[n]`: the ruby font size.
    RubyFontSize(i32),
    /// `\f+[n]`: adds `n` to the font size.
    FontSizeUp(i32),
    /// `\font[n]`: sub-font `n` (0 the default).
    Font(i32),
    /// `\sp[n]`: typing speed, `n` characters a second.
    Speed(i32),
    /// `\wE[n]`: a border `n` pixels thick.
    BorderWidth(i32),
    /// `\cE[n]`: the border color, row `n` of type 12.
    BorderColor(i32),
    /// `\cS[n]`: the shadow color, row `n` of type 12.
    ShadowColor(i32),
    /// `\bx[n]`: the lines after this one start at `x = n`.
    LineStartX(i32),
    /// `\se[file]`: plays the sound effect `file`.
    Sound(String),
    /// `\E` / `\N`: borders on the following text, or none.
    Border(bool),
    /// `\>` / `\<`: the rest of the line shows at once, or stops doing so.
    Instant(bool),
    /// `\A+` / `\A-`: anti-aliasing on or off.
    AntiAlias(bool),
    /// `\sh+` / `\sh-` (code `0x28` / `0x29`, not described).
    Shadow(bool),
    /// `<L>`, `<C>`, `<R>`: the alignment tag (applied as the line's
    /// [`TextLine::align`]).
    Align(Align),
}

impl FormatCode {
    /// The code `\name[arg]`, if it is one.
    fn parse(name: &str, arg: &str) -> Option<Self> {
        let value = atoi(arg);
        Some(match name {
            "c" => Self::Color(value),
            "cR" => Self::RubyColor(value),
            "fR" => Self::RubyFontSize(value),
            "font" => Self::Font(value),
            "sp" => Self::Speed(value),
            "wE" => Self::BorderWidth(value),
            "cE" => Self::BorderColor(value),
            "cS" => Self::ShadowColor(value),
            "bx" => Self::LineStartX(value),
            "se" => Self::Sound(arg.to_owned()),
            _ => return None,
        })
    }

    /// The escape without an argument at the start of `after` (the text
    /// after a backslash), and its length.
    fn bare(after: &str) -> Option<(Self, usize)> {
        BARE_FORMATTING
            .iter()
            .find(|(escape, _)| after.starts_with(escape))
            .map(|(escape, code)| (code.clone(), escape.len()))
    }
}

/// An image drawn in a text, placed like a character: sized by `\isize`,
/// standing on the bottom of its line, the pen moved by its width less the
/// letter spacing.
///
/// The `S` forms (`\iS`, `\imgS`) only draw the image without
/// anti-aliasing (the editor's "Show Icon Without Anti-Aliasing"), which
/// the built-in renderer never uses, so they are the same images.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InlineImage {
    /// `\i[n]` / `\iS[n]`: icon `n`, `BasicData/icon<n>.png` (`n` at least 3
    /// digits, `"icon%03d.png"`).
    Icon(u32),
    /// `\img[path]` / `\imgS[path]`: the image `path` under `Data`, as
    /// written: it may start with a `<DIV/X..>` or `<CUT/X..>` tag
    /// ([`ImageCrop`]), which [`InlineImage::file`] strips and
    /// [`InlineImage::crop`] reads.
    File(String),
}

/// The part of an image an `\img` tag selects (`<DIV/X<cols>/Y<rows>/<pattern>>`
/// or `<CUT/X<x0>-<x1>/Y<y0>-<y1>>` before the path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageCrop {
    /// `<DIV/X<cols>/Y<rows>/<pattern>>`: the image is a grid of `cols` by
    /// `rows` equal cells (each at least 1), and `pattern` (1-based, at least
    /// 1) numbers them row by row.
    Div {
        /// Cells per row.
        cols: u32,
        /// Rows of cells.
        rows: u32,
        /// The cell shown, from 1.
        pattern: u32,
    },
    /// `<CUT/X<x0>-<x1>/Y<y0>-<y1>>`: the rectangle `x0..x1` by `y0..y1`.
    Cut {
        /// Left edge.
        x0: i32,
        /// Right edge (excluded).
        x1: i32,
        /// Top edge.
        y0: i32,
        /// Bottom edge (excluded).
        y1: i32,
    },
}

impl ImageCrop {
    /// The `(x, y, width, height)` of the selection in a `width` by `height`
    /// image: a cell of a division, or the cut clamped to the image. `None`
    /// when it is empty or outside the image.
    pub fn rect(self, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
        let (x, y, w, h) = match self {
            Self::Div {
                cols,
                rows,
                pattern,
            } => {
                let (cols, rows) = (cols.max(1), rows.max(1));
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "`pattern.max(1) >= 1` cannot underflow, and `cols`/`rows` are \
                              clamped to at least 1, so the divisions and remainders never \
                              divide by zero"
                )]
                let ((column, row), (w, h)) = {
                    let cell = pattern.max(1) - 1;
                    ((cell % cols, cell / cols), (width / cols, height / rows))
                };
                if row >= rows {
                    return None;
                }
                (column.checked_mul(w)?, row.checked_mul(h)?, w, h)
            }
            Self::Cut { x0, x1, y0, y1 } => {
                let clamp = |v: i32, max: u32| u32::try_from(v.max(0)).map_or(0, |v| v.min(max));
                let (left, right) = (clamp(x0, width), clamp(x1, width));
                let (top, bottom) = (clamp(y0, height), clamp(y1, height));
                (
                    left,
                    top,
                    right.saturating_sub(left),
                    bottom.saturating_sub(top),
                )
            }
        };
        let inside = x.checked_add(w)? <= width && y.checked_add(h)? <= height;
        (w > 0 && h > 0 && inside).then_some((x, y, w, h))
    }

    /// Splits the tag off the start of `path`: the selection and the rest of
    /// the path. A path without a well-formed tag is returned as it is.
    pub fn split(path: &str) -> (Option<Self>, &str) {
        let Some((tag, rest)) = path
            .strip_prefix('<')
            .and_then(|inner| inner.split_once('>'))
        else {
            return (None, path);
        };
        let number = |text: &str| text.trim().parse::<i32>().ok();
        let mut parts = tag.split('/');
        let crop = match parts.next() {
            Some("DIV") => (|| {
                let cols = number(parts.next()?.strip_prefix('X')?)?;
                let rows = number(parts.next()?.strip_prefix('Y')?)?;
                let pattern = parts.next().map_or(Some(1), number)?;
                let natural = |v: i32| u32::try_from(v).unwrap_or(0).max(1);
                Some(Self::Div {
                    cols: natural(cols),
                    rows: natural(rows),
                    pattern: natural(pattern),
                })
            })(),
            Some("CUT") => (|| {
                let (x0, x1) = parts.next()?.strip_prefix('X')?.split_once('-')?;
                let (y0, y1) = parts.next()?.strip_prefix('Y')?.split_once('-')?;
                Some(Self::Cut {
                    x0: number(x0)?,
                    x1: number(x1)?,
                    y0: number(y0)?,
                    y1: number(y1)?,
                })
            })(),
            _ => None,
        };
        match crop {
            Some(crop) => (Some(crop), rest),
            None => (None, path),
        }
    }
}

impl InlineImage {
    /// The image's file, relative to `Data`, without the tag of an `\img` path.
    pub fn file(&self) -> String {
        match self {
            Self::Icon(id) => icon_file(*id),
            Self::File(path) => ImageCrop::split(path).1.to_owned(),
        }
    }

    /// The part of the file an `\img` path's tag selects; `None` for the
    /// whole image (an icon, or a path without a tag).
    pub fn crop(&self) -> Option<ImageCrop> {
        match self {
            Self::Icon(_) => None,
            Self::File(path) => ImageCrop::split(path).0,
        }
    }
}

/// A piece of a line: text to draw, a code placing what follows, or an
/// image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextSpan {
    /// Plain text to draw.
    Text(String),
    /// A code that places what follows.
    Code(LayoutCode),
    /// An icon or an image.
    Image(InlineImage),
    /// A message control: no text, no width.
    Control(DialogControl),
    /// Any other formatting code: no text, no width.
    Format(FormatCode),
    /// `\r[base,ruby]`: `base`, with `ruby` over it.
    Ruby {
        /// The text the ruby sits over.
        base: String,
        /// The ruby text.
        ruby: String,
    },
}

/// What a message control does when the message's display reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogControl {
    /// `\.`: the display waits this many frames.
    WaitFrames(u32),
    /// `\!`: the display waits for the confirm key.
    WaitConfirm,
    /// `\^`: the window closes once all is shown, without a key.
    InstantDismiss,
}

impl DialogControl {
    fn from_escape(c: char) -> Option<Self> {
        Some(match c {
            '.' => Self::WaitFrames(DOT_WAIT_FRAMES),
            '!' => Self::WaitConfirm,
            '^' => Self::InstantDismiss,
            _ => return None,
        })
    }
}

impl TextSpan {
    /// The image code `\name[arg]`, if it is one. An icon's number is read
    /// like `atoi`, within `0..=`[`MAX_ICON_ID`] (Game.exe draws no other
    /// number); an image's path is the argument as written,
    /// its value codes already expanded.
    fn image(name: &str, arg: &str) -> Option<Self> {
        let image = match name {
            "i" | "iS" => InlineImage::Icon(
                u32::try_from(atoi(arg))
                    .ok()
                    .filter(|&id| id <= MAX_ICON_ID)?,
            ),
            "img" | "imgS" => InlineImage::File(arg.to_owned()),
            _ => return None,
        };
        Some(Self::Image(image))
    }
}

/// The file name of icon `id`, under `Data` (`"icon%03d.png"`,
/// in `BasicData`).
pub fn icon_file(id: u32) -> String {
    format!("BasicData/icon{id:03}.png")
}

/// One line of expanded text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLine {
    /// The text shown, without codes.
    pub text: String,
    /// The line's horizontal alignment.
    pub align: Align,
    /// The text and the layout codes in order (`text` is their text).
    pub spans: Vec<TextSpan>,
}

impl TextLine {
    /// A line of plain text, without layout codes.
    pub fn plain(text: &str, align: Align) -> Self {
        let spans = if text.is_empty() {
            Vec::new()
        } else {
            vec![TextSpan::Text(text.to_owned())]
        };
        Self {
            text: text.to_owned(),
            align,
            spans,
        }
    }
}

/// Text with every code expanded, as lines.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExpandedText {
    /// The lines, top to bottom.
    pub lines: Vec<TextLine>,
    /// The rubies' font size before any `\fR`: system variable 23 as the
    /// text was shown, 0 for none set.
    pub ruby_size: i32,
}

impl ExpandedText {
    /// The text as the builds before `\wE[n]` show it
    /// ([`crate::CompatProfile::border_width_code`] off): each border width code is written
    /// back as its characters, backslash included (`\wE[3]`), joined to the text around it. A
    /// width written with leading zeros comes back without them.
    #[must_use]
    pub fn with_border_width_as_text(mut self) -> Self {
        let is_width =
            |span: &TextSpan| matches!(span, TextSpan::Format(FormatCode::BorderWidth(_)));
        for line in &mut self.lines {
            if !line.spans.iter().any(is_width) {
                continue;
            }
            let mut spans = Vec::with_capacity(line.spans.len());
            for span in std::mem::take(&mut line.spans) {
                match span {
                    TextSpan::Format(FormatCode::BorderWidth(n)) => {
                        push_text(&mut spans, &format!("\\wE[{n}]"));
                    }
                    TextSpan::Text(text) => push_text(&mut spans, &text),
                    other => spans.push(other),
                }
            }
            line.text = line_text(&spans);
            line.spans = spans;
        }
        self
    }

    /// The lines joined with `\n`, alignment dropped.
    pub fn plain(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
        lines.join("\n")
    }

    /// The text written back out as WOLF markup, every code in its place: the text a text picture
    /// is stored with in a save, which Game.exe keeps with its codes (`\f[n]`, `\c[n]`, `\i[n]`,
    /// `\font[n]`, `\ax[n]`, `\ay[n]`, `\space[n]`, `\img[path]`, the alignment tags, ...), so the
    /// picture loads back with its sizes, colors and icons, not as its bare [`Self::plain`] text.
    ///
    /// [`expand`] with no value code resolved reads it back as this text: a backslash in the text
    /// is written `\\`, so it is never read as a code, and a line whose alignment no tag of its own
    /// or of a line before it gives starts with its tag.
    pub fn to_wolf_markup(&self) -> String {
        let mut carried = Align::Left;
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|line| {
                let mut out = String::new();
                let tagged = line.spans.iter().find_map(|span| match span {
                    TextSpan::Format(FormatCode::Align(tag)) => Some(*tag),
                    _ => None,
                });
                if tagged.unwrap_or(carried) != line.align {
                    out.push_str(align_tag(line.align));
                    carried = line.align;
                }
                for span in &line.spans {
                    if let TextSpan::Format(FormatCode::Align(tag)) = span {
                        carried = *tag;
                    }
                    write_span(&mut out, span);
                }
                out
            })
            .collect();
        lines.join("\n")
    }
}

/// The tag `<L>`, `<C>` or `<R>` of `align`.
fn align_tag(align: Align) -> &'static str {
    match align {
        Align::Left => "<L>",
        Align::Center => "<C>",
        Align::Right => "<R>",
    }
}

/// `text` with each backslash escaped (`\\`), so [`expand`] reads it as text.
fn escape_text(out: &mut String, text: &str) {
    for c in text.chars() {
        if c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Appends the markup of `span` ([`ExpandedText::to_wolf_markup`]).
// lint-complexity: allow(reason = "flat table: one arm per text code written back out")
fn write_span(out: &mut String, span: &TextSpan) {
    use std::fmt::Write as _;
    let mut code = |name: &str, arg: &dyn std::fmt::Display| {
        // Writing to a `String` cannot fail.
        let _ = write!(out, "\\{name}[{arg}]");
    };
    match span {
        TextSpan::Text(text) => escape_text(out, text),
        TextSpan::Code(layout) => match *layout {
            LayoutCode::FontSize(n) => code("f", &n),
            LayoutCode::LineSize(n) => code("m", &n),
            LayoutCode::LetterSpacing(n) => code("-", &n),
            LayoutCode::LineSpacing(n) => code("space", &n),
            LayoutCode::PenX(n) => code("ax", &n),
            LayoutCode::PenY(n) => code("ay", &n),
            LayoutCode::MoveX(n) => code("mx", &n),
            LayoutCode::MoveY(n) => code("my", &n),
            LayoutCode::IconSize(n) => code("isize", &n),
        },
        TextSpan::Image(InlineImage::Icon(id)) => code("i", id),
        TextSpan::Image(InlineImage::File(path)) => code("img", path),
        TextSpan::Control(control) => out.push_str(match control {
            DialogControl::WaitFrames(_) => "\\.",
            DialogControl::WaitConfirm => "\\!",
            DialogControl::InstantDismiss => "\\^",
        }),
        TextSpan::Format(format) => match format {
            FormatCode::Color(n) => code("c", n),
            FormatCode::RubyColor(n) => code("cR", n),
            FormatCode::RubyFontSize(n) => code("fR", n),
            FormatCode::FontSizeUp(n) => code("f+", n),
            FormatCode::Font(n) => code("font", n),
            FormatCode::Speed(n) => code("sp", n),
            FormatCode::BorderWidth(n) => code("wE", n),
            FormatCode::BorderColor(n) => code("cE", n),
            FormatCode::ShadowColor(n) => code("cS", n),
            FormatCode::LineStartX(n) => code("bx", n),
            FormatCode::Sound(file) => code("se", file),
            FormatCode::Border(on) => out.push_str(if *on { "\\E" } else { "\\N" }),
            FormatCode::Instant(on) => out.push_str(if *on { "\\>" } else { "\\<" }),
            FormatCode::AntiAlias(on) => out.push_str(if *on { "\\A+" } else { "\\A-" }),
            FormatCode::Shadow(on) => out.push_str(if *on { "\\sh+" } else { "\\sh-" }),
            FormatCode::Align(tag) => out.push_str(align_tag(*tag)),
        },
        TextSpan::Ruby { base, ruby } => {
            let _ = write!(out, "\\r[{base},{ruby}]");
        }
    }
}

/// Expands `raw`: `\r\n` is read as `\n`, value codes are replaced by
/// `value(name, arg)` where that returns a value, formatting codes are
/// removed from the text (layout codes are kept as [`TextSpan`]s), and
/// alignment tags become line alignment.
///
/// An alignment tag applies from its line on, until the next tag: Game.exe
/// keeps the alignment across line breaks (the draw sets it once per text).
pub fn expand(raw: &str, value: impl Fn(&str, &str) -> Option<String>) -> ExpandedText {
    expand_in_era(raw, value, false)
}

/// [`expand`] as a game's era shows the text: `drops_last_byte` is
/// [`crate::CompatProfile::ruby_drops_last_byte`].
pub fn expand_in_era(
    raw: &str,
    value: impl Fn(&str, &str) -> Option<String>,
    drops_last_byte: bool,
) -> ExpandedText {
    // Line breaks are read after the value codes ran: a database or string
    // variable value carries its own `\r\n`, and a lone `\r` is no glyph.
    let text = normalize_line_breaks(&expand_values(raw, value));
    let text = close_rubies(&text, drops_last_byte);
    let mut lines = Vec::new();
    let mut align = Align::Left;
    for line in marker_lines(&text) {
        let mut spans = Vec::new();
        let mut line_align = None;
        for span in parse_line(line) {
            let TextSpan::Text(text) = span else {
                match span {
                    // An alignment tag compiled to a marker.
                    TextSpan::Format(FormatCode::Align(tag)) => {
                        align_from(tag, &mut spans, (&mut line_align, &mut align));
                    }
                    code => spans.push(code),
                }
                continue;
            };
            for piece in split_alignment_tags(&text) {
                match piece {
                    Err(tag) => align_from(tag, &mut spans, (&mut line_align, &mut align)),
                    Ok(text) => push_text(&mut spans, text),
                }
            }
        }
        let text = line_text(&spans);
        lines.push(TextLine {
            text,
            align: line_align.unwrap_or(align),
            spans,
        });
    }
    ExpandedText {
        lines,
        ruby_size: 0,
    }
}

/// Writes every ruby of `text` as a whole `\r[base,ruby]` on one line, or as
/// the text it shows.
///
/// Game.exe ends a ruby's base at the first `,` and its ruby at the first `]`
/// after that, wherever in the message they are. A part that reaches the end of
/// the message stops there, and with `drops_last_byte` it stops one character
/// short when the message's last character is one byte in Shift-JIS. A base
/// that finds no comma shows as plain text, its `]` included.
fn close_rubies(text: &str, drops_last_byte: bool) -> Cow<'_, str> {
    let cut = |part: &str| {
        let mut part = part.to_owned();
        let one_byte = |c: char| c.is_ascii() || ('\u{ff61}'..='\u{ff9f}').contains(&c);
        if drops_last_byte && part.chars().next_back().is_some_and(one_byte) {
            part.pop();
        }
        part
    };
    let mut out = String::new();
    let mut rest = text;
    let mut from = 0;
    while let Some(found) = rest.get(from..).and_then(|tail| tail.find('\\')) {
        let at = from.saturating_add(found);
        let (before, code) = rest.split_at(at);
        let Some(body) = code.strip_prefix("\\r[") else {
            // Past the backslash, and past the one it escapes.
            let step = if code.starts_with("\\\\") { 2 } else { 1 };
            from = at.saturating_add(step);
            continue;
        };
        out.push_str(before);
        from = 0;
        let Some((base, after)) = body.split_once(',') else {
            out.push_str(&cut(body));
            rest = "";
            break;
        };
        // Lines of the base before its last one show as text: a ruby sits on
        // one line.
        let (lead, base) = base.split_at(base.rfind('\n').map_or(0, |i| i.saturating_add(1)));
        let (ruby, tail) = match after.split_once(']') {
            Some((ruby, tail)) => (ruby.to_owned(), tail),
            None => (cut(after), ""),
        };
        out.push_str(lead);
        out.push_str("\\r[");
        out.push_str(base);
        out.push(',');
        out.push_str(&ruby.replace('\n', ""));
        out.push(']');
        rest = tail;
    }
    if out.is_empty() && rest.len() == text.len() {
        return Cow::Borrowed(text);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// `text` with `\r\n` read as `\n` and any other `\r` removed.
///
/// A compiled marker is copied whole: the length byte of one holding 11 bytes
/// is the same byte as `\r`.
pub fn normalize_line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (piece, is_marker) in pieces(text) {
        if is_marker {
            out.push_str(piece);
        } else {
            out.extend(piece.chars().filter(|&c| c != '\r'));
        }
    }
    out
}

/// `text` cut into its compiled markers (`true`) and what lies between them.
/// A marker is `0x01`, its length less one, then that many bytes less one; a
/// `0x01` that no whole marker follows is a piece of its own.
fn pieces(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let start = rest.find(MARKER_START);
        let is_marker = start == Some(0);
        let end = if is_marker {
            rest.as_bytes()
                .get(1)
                .map(|&length| usize::from(length).saturating_add(1))
                .filter(|&end| rest.is_char_boundary(end))
                .unwrap_or(1)
        } else {
            start.unwrap_or(rest.len())
        };
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some((piece, is_marker))
    })
}

/// The lines of `text`: it is cut at each `\n` that no marker holds (the
/// length byte of one holding 8 bytes is the same byte as `\n`).
fn marker_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let (mut from, mut at) = (0_usize, 0_usize);
    for (piece, is_marker) in pieces(text) {
        if !is_marker {
            for (index, _) in piece.match_indices('\n') {
                let cut = at.saturating_add(index);
                lines.push(&text[from..cut]);
                from = cut.saturating_add(1);
            }
        }
        at = at.saturating_add(piece.len());
    }
    lines.push(&text[from..]);
    lines
}

/// Appends `text` to the spans, joining it to a text span before it.
/// An alignment tag in a line: the line's alignment (its first tag), the alignment from here on,
/// and its marker among the spans.
fn align_from(
    tag: Align,
    spans: &mut Vec<TextSpan>,
    (line_align, align): (&mut Option<Align>, &mut Align),
) {
    line_align.get_or_insert(tag);
    *align = tag;
    spans.push(TextSpan::Format(FormatCode::Align(tag)));
}

/// The text a line of `spans` shows: its text and its rubies' bases, without codes.
fn line_text(spans: &[TextSpan]) -> String {
    spans
        .iter()
        .filter_map(|span| match span {
            TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => Some(text.as_str()),
            TextSpan::Code(_) | TextSpan::Image(_) | TextSpan::Control(_) | TextSpan::Format(_) => {
                None
            }
        })
        .collect()
}

fn push_text(spans: &mut Vec<TextSpan>, text: &str) {
    if text.is_empty() {
        return;
    }
    match spans.last_mut() {
        Some(TextSpan::Text(last)) => last.push_str(text),
        _ => spans.push(TextSpan::Text(text.to_owned())),
    }
}

/// `text` split at its `<L>`, `<C>`, `<R>` tags, in order: the text
/// between them (`Ok`) and the tags (`Err`).
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`rest` is a suffix of `text`, so `text.len() - rest.len()` cannot underflow, and \
              the sums are byte offsets inside `text` (a tag's end lies within it)"
)]
fn split_alignment_tags(text: &str) -> Vec<Result<&str, Align>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut rest = text;
    while let Some(index) = rest.find('<') {
        let at = text.len() - rest.len() + index;
        let tail = &rest[index..];
        let tag = [
            ("<L>", Align::Left),
            ("<C>", Align::Center),
            ("<R>", Align::Right),
        ]
        .into_iter()
        .find(|(tag, _)| tail.starts_with(tag));
        rest = match tag {
            Some((tag, tag_align)) => {
                pieces.push(Ok(&text[start..at]));
                pieces.push(Err(tag_align));
                start = at + tag.len();
                &tail[tag.len()..]
            }
            None => &tail[1..],
        };
    }
    pieces.push(Ok(&text[start..]));
    pieces
}

/// The compiled marker of an escaped backslash (`\\`): `0x01`, a length byte of 2, the tag.
const BACKSLASH_MARKER: &str = "\u{1}\u{2}\u{1}";

/// `text` as command 122's "Remove Special Characters" keeps it: the formatting, color, icon,
/// image, control and alignment codes, compiled or written out, are dropped; a ruby keeps its
/// base text and loses its reading; line breaks stay as they are (`\r` and `\n` are text here).
/// Each backslash left in the text becomes the compiled escaped-backslash marker again, so a
/// later value expansion does not read `\self[0]` as a value code.
pub fn strip_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for span in parse_line(text) {
        let kept = match &span {
            TextSpan::Text(text) => text.as_str(),
            TextSpan::Ruby { base, .. } => base.as_str(),
            TextSpan::Format(_) | TextSpan::Control(_) | TextSpan::Code(_) | TextSpan::Image(_) => {
                continue;
            }
        };
        for piece in split_alignment_tags(kept).into_iter().flatten() {
            out.push_str(&piece.replace('\\', BACKSLASH_MARKER));
        }
    }
    out
}

/// `text` with every compiled marker taken out, the escaped backslash's too; all else
/// stays as written.
pub(crate) fn without_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(MARKER_START) {
        let (before, code) = rest.split_at(index);
        out.push_str(before);
        rest = if let Some((_, len)) = decode_marker(code) {
            code.get(len..).unwrap_or_default()
        } else {
            out.push(MARKER_START);
            code.get(MARKER_START.len_utf8()..).unwrap_or_default()
        };
    }
    out.push_str(rest);
    out
}

/// `raw` with its value codes replaced by `value(name, arg)` where that
/// returns a value; formatting codes, tags and `\\` stay as written.
///
/// Command 122 stores a literal string this way: Game.exe expands its value codes before assigning
/// it, so Sample Game CE 179 can build `C[7]` from `"..\f[\cself[17]]\cself[7]"` (the name already
/// in `C[7]`) and show it as the text picture `"\cself[7]"`.
pub fn expand_values(raw: &str, value: impl Fn(&str, &str) -> Option<String>) -> String {
    let mut text = raw.to_owned();
    for _ in 0..MAX_VALUE_PASSES {
        match substitute_values(&text, &value) {
            Some(next) => text = next,
            None => break,
        }
    }
    text
}

/// A regular expression pattern with its embedded values filled in, as command 112's operator 6
/// reads its right side: each `<<inner>>` (`inner` holding no `<` or `>`, found left to right as
/// the regular expression `<<([^<>]+)>>` does) is replaced by `inner` run through
/// [`expand_values`], without the brackets. Everything else stays as written, so the pattern's own
/// escapes (`\d`, `\\`) are not read as text codes.
pub fn expand_regex_values(pattern: &str, value: impl Fn(&str, &str) -> Option<String>) -> String {
    #[allow(
        clippy::expect_used,
        reason = "the pattern is a constant literal that is a valid regular expression"
    )]
    static EMBEDDED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("<<([^<>]+)>>").expect("a valid pattern"));
    EMBEDDED
        .replace_all(pattern, |caps: &Captures<'_>| {
            expand_values(&caps[1], &value)
        })
        .into_owned()
}

mod stored;
pub(crate) use self::stored::stored_markers;

/// The byte every compiled marker starts with.
const MARKER_START: char = '\u{1}';
/// A marker's digits are 6-bit values biased by 14, so each lies in `0x0e..=0x4d`.
const DIGIT_BIAS: u8 = 14;
/// Digits in a number: 18 bits, `0..=262_143`.
const DIGIT_COUNT: usize = 3;
/// The largest number a marker holds.
const MAX_MARKER_NUMBER: u32 = 0x3_ffff;
/// A signed argument is stored biased by this (the pen codes' own range).
const SIGNED_BIAS: i32 = 5000;
/// The bias of a `\space` argument in a marker the WOLF RPG runtime compiled.
const NATIVE_LINE_SPACING_BIAS: i32 = 1000;
/// The highest `\font` number the runtime's one-digit marker selects.
const MAX_NATIVE_FONT: i32 = 3;
/// The largest value of a `0..=9999` argument.
const SMALL_LIMIT: i32 = 9999;
/// A marker's length byte stays a single-byte character.
const MAX_MARKER_LENGTH_BYTE: usize = 0x7f;

/// The tag byte of each compiled marker (the third byte, after `0x01` and the
/// length).
mod marker_tag {
    pub(super) const BACKSLASH: u8 = 0x01;
    pub(super) const COLOR: u8 = 0x02;
    pub(super) const FONT_SIZE: u8 = 0x03;
    pub(super) const LINE_SIZE: u8 = 0x04;
    pub(super) const BORDER_ON: u8 = 0x05;
    pub(super) const BORDER_OFF: u8 = 0x06;
    pub(super) const LETTER_SPACING: u8 = 0x07;
    pub(super) const INSTANT_OFF: u8 = 0x0b;
    pub(super) const SPEED: u8 = 0x0c;
    pub(super) const WAIT: u8 = 0x0e;
    pub(super) const CONFIRM: u8 = 0x0f;
    pub(super) const DISMISS: u8 = 0x10;
    pub(super) const FONT: u8 = 0x11;
    pub(super) const LINE_SPACING: u8 = 0x12;
    pub(super) const CENTER: u8 = 0x13;
    pub(super) const RIGHT: u8 = 0x14;
    pub(super) const LEFT: u8 = 0x15;
    pub(super) const ICON: u8 = 0x16;
    pub(super) const IMAGE: u8 = 0x17;
    pub(super) const MOVE_X: u8 = 0x18;
    pub(super) const MOVE_Y: u8 = 0x19;
    pub(super) const ANTI_ALIAS_ON: u8 = 0x1a;
    pub(super) const ANTI_ALIAS_OFF: u8 = 0x1b;
    pub(super) const PEN_X: u8 = 0x1d;
    pub(super) const PEN_Y: u8 = 0x1e;
    pub(super) const ICON_S: u8 = 0x1f;
    pub(super) const INSTANT_ON: u8 = 0x20;
    pub(super) const BORDER_COLOR: u8 = 0x21;
    pub(super) const IMAGE_S: u8 = 0x22;
    pub(super) const BORDER_WIDTH: u8 = 0x23;
    pub(super) const SHADOW_COLOR: u8 = 0x24;
    pub(super) const ICON_SIZE: u8 = 0x25;
    pub(super) const LINE_START: u8 = 0x26;
    pub(super) const FONT_UP: u8 = 0x27;
    pub(super) const SHADOW_ON: u8 = 0x28;
    pub(super) const SHADOW_OFF: u8 = 0x29;
}

/// The escapes without an argument, written after the backslash, and their
/// marker tags.
const BARE_MARKERS: [(&str, u8); 14] = [
    ("\\", marker_tag::BACKSLASH),
    ("E", marker_tag::BORDER_ON),
    ("N", marker_tag::BORDER_OFF),
    ("<", marker_tag::INSTANT_OFF),
    (">", marker_tag::INSTANT_ON),
    (".", marker_tag::WAIT),
    ("!", marker_tag::CONFIRM),
    ("^", marker_tag::DISMISS),
    ("A+", marker_tag::ANTI_ALIAS_ON),
    ("A-", marker_tag::ANTI_ALIAS_OFF),
    ("sp+", marker_tag::SHADOW_ON),
    ("sp-", marker_tag::SHADOW_OFF),
    ("sh+", marker_tag::SHADOW_ON),
    ("sh-", marker_tag::SHADOW_OFF),
];
/// The alignment tags and their marker tags.
const ALIGN_MARKERS: [(&str, u8); 3] = [
    ("<C>", marker_tag::CENTER),
    ("<R>", marker_tag::RIGHT),
    ("<L>", marker_tag::LEFT),
];

/// How a numbered code's argument is held in its marker.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    /// `-5000..` stored biased by 5000.
    Signed,
    /// The same, within ±5000 like the pen codes.
    Pen,
    /// The same, within ±100 like the letter spacing.
    Spacing,
    /// `0..=9999`; `trailer` is the byte `0x01` after the digits.
    Small { trailer: bool },
}

/// The codes `\name[arg]` that compile to a number, with their marker tags.
const NUMBERED_MARKERS: [(&str, u8, Number); 19] = [
    ("f", marker_tag::FONT_SIZE, Number::Signed),
    ("m", marker_tag::LINE_SIZE, Number::Signed),
    ("-", marker_tag::LETTER_SPACING, Number::Spacing),
    ("font", marker_tag::FONT, Number::Signed),
    ("space", marker_tag::LINE_SPACING, Number::Signed),
    ("mx", marker_tag::MOVE_X, Number::Pen),
    ("my", marker_tag::MOVE_Y, Number::Pen),
    ("ax", marker_tag::PEN_X, Number::Pen),
    ("ay", marker_tag::PEN_Y, Number::Pen),
    ("isize", marker_tag::ICON_SIZE, Number::Signed),
    ("bx", marker_tag::LINE_START, Number::Signed),
    ("wE", marker_tag::BORDER_WIDTH, Number::Signed),
    ("cE", marker_tag::BORDER_COLOR, Number::Signed),
    ("cS", marker_tag::SHADOW_COLOR, Number::Signed),
    ("fS", marker_tag::FONT_UP, Number::Signed),
    ("i", marker_tag::ICON, Number::Small { trailer: false }),
    ("iS", marker_tag::ICON_S, Number::Small { trailer: false }),
    ("c", marker_tag::COLOR, Number::Small { trailer: true }),
    ("s", marker_tag::SPEED, Number::Small { trailer: true }),
];

/// `raw` as Command 122 and 112 keep a string: its value codes replaced by `value(name, arg)`
/// ([`expand_values`]), then each text code compiled to the marker Game.exe makes of it.
///
/// A marker is `0x01`, its length less one, a tag, and the argument:
/// the bare codes (`\\`, `\E`, `\N`, `\<`, `\>`, `\.`, `\!`, `\^`, `\A+`,
/// `\A-`, `\sp+`, `\sp-` and `\sh+`, `\sh-`, `<L>`, `<C>`, `<R>`) have none; `\i`, `\iS`,
/// `\c` and `\s` hold `0..=9999` and the other numbered codes (`\f`, `\m`,
/// `\font`, `\space`, `\mx`, `\my`, `\ax`, `\ay`, `\isize`, `\bx`, `\wE`, `\cE`,
/// `\cS`, `\f+`, `\fS`, `\-`) a number in three digits, each digit a 6-bit value
/// plus 14 (`\-` is held within ±100); `\img` and `\imgS` hold their path. Every byte of a marker
/// but a path's is below `0x80`, so the string stays text.
///
/// What no marker holds stays as written: the codes not listed (`\w[20]`,
/// `\cR[n]`, `\se[file]`, `\r[base,ruby]`), and a number out of the
/// range its marker holds (an icon past 9999) or a path too long for one.
/// [`expand`] reads both the same.
///
/// Every carriage return (`\r`) of the text is dropped, whether written in
/// `raw` or brought in by a value, so `"\r\n"` becomes `"\n"`. A marker a
/// value brings in is kept whole.
pub fn encode_markers(raw: &str, value: impl Fn(&str, &str) -> Option<String>) -> String {
    compile_markers(&normalize_line_breaks(&expand_values(raw, value)))
}

/// `text` with its text codes compiled to markers ([`encode_markers`] after
/// the values are in).
fn compile_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(['\\', '<']) {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        match compile_at(tail) {
            Some((marker, len)) => {
                out.push_str(&marker);
                rest = &tail[len..];
            }
            None => {
                // The backslash or `<` stays, one byte.
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The marker for the code at the start of `tail` (a backslash or `<`) and
/// the bytes of `tail` it takes.
fn compile_at(tail: &str) -> Option<(String, usize)> {
    let Some(after) = tail.strip_prefix('\\') else {
        return ALIGN_MARKERS
            .iter()
            .find(|(tag, _)| tail.starts_with(tag))
            .and_then(|(text, tag)| Some((marker(*tag, "")?, text.len())));
    };
    let (marker, used) = compile_escape(after)?;
    Some((marker, used.saturating_add(1)))
}

/// The marker for the escape at the start of `after` (the text after a
/// backslash) and the bytes of `after` it takes.
fn compile_escape(after: &str) -> Option<(String, usize)> {
    if let Some((escape, tag)) = BARE_MARKERS
        .iter()
        .find(|(escape, _)| after.starts_with(escape))
    {
        return Some((marker(*tag, "")?, escape.len()));
    }
    let (name, arg, tail) = if after.starts_with("f+[") {
        let (arg, tail) = bracketed_arg(&after[2..])?;
        ("fS", arg, tail)
    } else {
        bracketed(after)?
    };
    let used = after.len().saturating_sub(tail.len());
    if let "img" | "imgS" = name {
        let tag = if name == "img" {
            marker_tag::IMAGE
        } else {
            marker_tag::IMAGE_S
        };
        let plain = !arg.is_empty() && !arg.contains(['\n', '\r', MARKER_START]);
        return plain.then(|| marker(tag, arg)).flatten().zip(Some(used));
    }
    let &(_, tag, number) = NUMBERED_MARKERS.iter().find(|(code, ..)| *code == name)?;
    let digits = number_digits(number, atoi(arg))?;
    let trailer = matches!(number, Number::Small { trailer: true });
    let mut payload = digits.iter().map(|&d| char::from(d)).collect::<String>();
    if trailer {
        payload.push(MARKER_START);
    }
    Some((marker(tag, &payload)?, used))
}

/// The three digits of argument `n` of a code held as `number`; `None` when
/// the marker cannot hold it.
fn number_digits(number: Number, n: i32) -> Option<[u8; DIGIT_COUNT]> {
    let stored = match number {
        Number::Small { .. } => (0..=SMALL_LIMIT).contains(&n).then_some(n)?,
        Number::Pen => n
            .clamp(-SIGNED_BIAS, SIGNED_BIAS)
            .saturating_add(SIGNED_BIAS),
        Number::Spacing => n
            .clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING)
            .saturating_add(SIGNED_BIAS),
        Number::Signed => n.checked_add(SIGNED_BIAS)?,
    };
    let stored = u32::try_from(stored)
        .ok()
        .filter(|&v| v <= MAX_MARKER_NUMBER)?;
    let digit = |shift: u32| {
        u8::try_from((stored >> shift) & 0x3f)
            .unwrap_or(0)
            .saturating_add(DIGIT_BIAS)
    };
    Some([digit(12), digit(6), digit(0)])
}

/// A marker of tag `tag` holding `payload`: `0x01`, the length less one, the
/// tag, the payload. `None` when the length byte would not be a single-byte
/// character.
fn marker(tag: u8, payload: &str) -> Option<String> {
    let length = payload.len().saturating_add(2);
    let length_byte = u8::try_from(length)
        .ok()
        .filter(|_| length <= MAX_MARKER_LENGTH_BYTE)?;
    let mut text = String::with_capacity(payload.len().saturating_add(3));
    text.push(MARKER_START);
    text.push(char::from(length_byte));
    text.push(char::from(tag));
    text.push_str(payload);
    Some(text)
}

/// One pass replacing every innermost value code (one whose argument holds
/// no escape) that `value` resolves; `None` when nothing changed.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`index` is the offset of a one-byte backslash in `rest`, so `index + 1` is at \
              most `rest.len()`"
)]
fn substitute_values(text: &str, value: &dyn Fn(&str, &str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut rest = text;
    while let Some(index) = rest.find('\\') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        if let Some(tail) = after.strip_prefix('\\') {
            // An escaped backslash is never a code.
            out.push_str("\\\\");
            rest = tail;
            continue;
        }
        let resolved = bracketed(after)
            .filter(|(name, arg, _)| VALUE_CODES.contains(name) && !arg.contains('\\'))
            .and_then(|(name, arg, tail)| Some((value(name, arg)?, tail)));
        match resolved {
            Some((text, tail)) => {
                out.push_str(&text);
                changed = true;
                rest = tail;
            }
            None => {
                out.push('\\');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// One line's text, layout codes and images; other formatting codes are
/// dropped.
fn parse_line(line: &str) -> Vec<TextSpan> {
    let mut line_spans = LineSpans {
        spans: Vec::new(),
        out: String::with_capacity(line.len()),
    };
    let mut rest = line;
    while let Some(index) = rest.find(['\\', MARKER_START]) {
        let (text, code) = rest.split_at(index);
        line_spans.out.push_str(text);
        rest = if code.starts_with(MARKER_START) {
            line_spans.marker(code)
        } else {
            // `code` starts with the one-byte backslash.
            line_spans.escape(code.get(1..).unwrap_or_default())
        };
    }
    line_spans.out.push_str(rest);
    push_text(&mut line_spans.spans, &line_spans.out);
    line_spans.spans
}

/// The spans of a line being parsed ([`parse_line`]) and the text since the last one.
struct LineSpans {
    spans: Vec<TextSpan>,
    out: String,
}

impl LineSpans {
    /// Ends the text so far and adds `span`.
    fn span(&mut self, span: TextSpan) {
        push_text(&mut self.spans, &self.out);
        self.out.clear();
        self.spans.push(span);
    }

    /// The compiled marker `code` starts with; returns the text after it. Bytes that are
    /// not a whole marker stay text.
    fn marker<'t>(&mut self, code: &'t str) -> &'t str {
        match decode_marker(code) {
            Some((marker, len)) => {
                match marker {
                    Marker::Backslash => self.out.push('\\'),
                    Marker::Span(span) => self.span(span),
                    Marker::Ignored => {}
                }
                code.get(len..).unwrap_or_default()
            }
            None => {
                self.out.push(MARKER_START);
                code.get(MARKER_START.len_utf8()..).unwrap_or_default()
            }
        }
    }

    /// The escape after a backslash (`after` is the text after it); returns the text
    /// after the escape. An escape the parser does not know keeps its backslash.
    fn escape<'t>(&mut self, after: &'t str) -> &'t str {
        match (after.chars().next(), FormatCode::bare(after)) {
            (Some('\\'), _) => {
                self.out.push('\\');
                after.get(1..).unwrap_or_default()
            }
            (_, Some((code, len))) => {
                self.span(TextSpan::Format(code));
                after.get(len..).unwrap_or_default()
            }
            (Some(c), _) if DialogControl::from_escape(c).is_some() => {
                push_text(&mut self.spans, &self.out);
                self.out.clear();
                self.spans
                    .extend(DialogControl::from_escape(c).map(TextSpan::Control));
                after.get(c.len_utf8()..).unwrap_or_default()
            }
            _ if after.starts_with("f+[") || after.starts_with("fS[") => {
                match after.get(2..).and_then(bracketed_arg) {
                    Some((arg, tail)) => {
                        self.span(TextSpan::Format(FormatCode::FontSizeUp(atoi(arg))));
                        tail
                    }
                    None => {
                        self.out.push('\\');
                        after
                    }
                }
            }
            _ if after.starts_with("r[") => self.ruby(after),
            _ => self.bracketed(after),
        }
    }

    /// A ruby as [`close_rubies`] writes it (`after` starts `r[`): the base to
    /// the first `,`, the ruby to the first `]` after it.
    fn ruby<'t>(&mut self, after: &'t str) -> &'t str {
        let parts = after
            .get(2..)
            .and_then(|body| body.split_once(','))
            .and_then(|(base, rest)| Some((base, rest.split_once(']')?)));
        let Some((base, (ruby, tail))) = parts else {
            self.out.push('\\');
            return after;
        };
        self.span(TextSpan::Ruby {
            base: base.to_owned(),
            ruby: ruby.to_owned(),
        });
        tail
    }

    /// A bracketed code (`name[arg]`) after a backslash: a layout code, an image or a
    /// format code of [`BRACKETED_FORMATTING`].
    fn bracketed<'t>(&mut self, after: &'t str) -> &'t str {
        match bracketed(after) {
            Some((name, arg, tail)) if BRACKETED_FORMATTING.contains(&name) => {
                let span = LayoutCode::parse(name, arg)
                    .map(TextSpan::Code)
                    .or_else(|| TextSpan::image(name, arg))
                    .or_else(|| FormatCode::parse(name, arg).map(TextSpan::Format));
                if let Some(span) = span {
                    self.span(span);
                }
                tail
            }
            _ => {
                self.out.push('\\');
                after
            }
        }
    }
}

/// What a compiled marker stands for ([`decode_marker`]).
enum Marker {
    /// `\\`: a backslash in the text.
    Backslash,
    /// A code or an image, kept in its place.
    Span(TextSpan),
    /// A marker that shows nothing and sets nothing the layout reads.
    Ignored,
}

/// Reads the marker at the start of `text` (which starts with the marker byte)
/// and the bytes it takes: `0x01`, its length less one, a tag, its payload. `None` when
/// the bytes after are not a whole marker, which stays text.
///
/// An `\img` or `\imgS` marker with no payload is followed by its path and `]`
/// in the text (a string Game.exe compiled), which it takes. A letter spacing
/// marker holds three digits, or the one biased byte of a string the WOLF RPG
/// runtime compiled. The other numbers are read by the runtime's forms as well as
/// [`encode_markers`]'s ([`marker_argument`]).
// lint-complexity: allow(reason = "flat table: one arm per compiled text-code marker tag")
fn decode_marker(text: &str) -> Option<(Marker, usize)> {
    let bytes = text.as_bytes();
    let length_byte = *bytes.get(1)?;
    let total = usize::from(length_byte).saturating_add(1);
    if length_byte >= 0x80 || total < 3 {
        return None;
    }
    let tag = *bytes.get(2)?;
    let payload = text.get(3..total)?;
    let number = || -> Option<i32> {
        let digits = payload.as_bytes().get(..DIGIT_COUNT)?;
        marker_digits(digits)
    };
    let signed = || marker_argument(tag, payload);
    let layout =
        |code: fn(i32) -> LayoutCode| signed().map(|n| Marker::Span(TextSpan::Code(code(n))));
    let format =
        |code: fn(i32) -> FormatCode| signed().map(|n| Marker::Span(TextSpan::Format(code(n))));
    let fixed = |span: TextSpan| Some(Marker::Span(span));
    let marker = match tag {
        marker_tag::BACKSLASH => Some(Marker::Backslash),
        marker_tag::BORDER_ON => fixed(TextSpan::Format(FormatCode::Border(true))),
        marker_tag::BORDER_OFF => fixed(TextSpan::Format(FormatCode::Border(false))),
        marker_tag::INSTANT_ON => fixed(TextSpan::Format(FormatCode::Instant(true))),
        marker_tag::INSTANT_OFF => fixed(TextSpan::Format(FormatCode::Instant(false))),
        marker_tag::ANTI_ALIAS_ON => fixed(TextSpan::Format(FormatCode::AntiAlias(true))),
        marker_tag::ANTI_ALIAS_OFF => fixed(TextSpan::Format(FormatCode::AntiAlias(false))),
        marker_tag::SHADOW_ON => fixed(TextSpan::Format(FormatCode::Shadow(true))),
        marker_tag::SHADOW_OFF => fixed(TextSpan::Format(FormatCode::Shadow(false))),
        marker_tag::WAIT => fixed(TextSpan::Control(DialogControl::WaitFrames(
            DOT_WAIT_FRAMES,
        ))),
        marker_tag::CONFIRM => fixed(TextSpan::Control(DialogControl::WaitConfirm)),
        marker_tag::DISMISS => fixed(TextSpan::Control(DialogControl::InstantDismiss)),
        marker_tag::CENTER => fixed(TextSpan::Format(FormatCode::Align(Align::Center))),
        marker_tag::RIGHT => fixed(TextSpan::Format(FormatCode::Align(Align::Right))),
        marker_tag::LEFT => fixed(TextSpan::Format(FormatCode::Align(Align::Left))),
        marker_tag::COLOR => number().map(|n| Marker::Span(TextSpan::Format(FormatCode::Color(n)))),
        marker_tag::SPEED => number().map(|n| Marker::Span(TextSpan::Format(FormatCode::Speed(n)))),
        marker_tag::ICON | marker_tag::ICON_S => number()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&id| id <= MAX_ICON_ID)
            .map(|id| Marker::Span(TextSpan::Image(InlineImage::Icon(id)))),
        marker_tag::FONT_SIZE => layout(LayoutCode::FontSize),
        marker_tag::LINE_SIZE => layout(LayoutCode::LineSize),
        marker_tag::LETTER_SPACING => match payload.as_bytes() {
            &[byte] => Some(i32::from(byte).saturating_sub(NATIVE_SPACING_BIAS)),
            _ => signed(),
        }
        .map(|n| Marker::Span(TextSpan::Code(LayoutCode::LetterSpacing(n)))),
        marker_tag::LINE_SPACING => layout(LayoutCode::LineSpacing),
        marker_tag::MOVE_X => layout(LayoutCode::MoveX),
        marker_tag::MOVE_Y => layout(LayoutCode::MoveY),
        marker_tag::PEN_X => layout(LayoutCode::PenX),
        marker_tag::PEN_Y => layout(LayoutCode::PenY),
        marker_tag::ICON_SIZE => layout(LayoutCode::IconSize),
        marker_tag::FONT => format(FormatCode::Font),
        marker_tag::LINE_START => format(FormatCode::LineStartX),
        marker_tag::BORDER_WIDTH => format(FormatCode::BorderWidth),
        marker_tag::BORDER_COLOR => format(FormatCode::BorderColor),
        marker_tag::SHADOW_COLOR => format(FormatCode::ShadowColor),
        marker_tag::FONT_UP => format(FormatCode::FontSizeUp),
        marker_tag::IMAGE | marker_tag::IMAGE_S => {
            return decode_image(text, payload, total);
        }
        _ => None,
    };
    Some((marker.unwrap_or(Marker::Ignored), total))
}

/// The value of a marker's base-64 digits, the first the most significant; `None` when a
/// byte is below the digit bias.
fn marker_digits(digits: &[u8]) -> Option<i32> {
    let mut value = 0u32;
    for &digit in digits {
        value = value
            .saturating_mul(64)
            .saturating_add(u32::from(digit.checked_sub(DIGIT_BIAS)?));
    }
    i32::try_from(value).ok()
}

/// The argument of the marker `tag` holding `payload`, which its digit count and a
/// trailing `0x01` tell apart. Three digits and no trailer is what [`encode_markers`]
/// writes, biased by [`SIGNED_BIAS`]. The other forms are the WOLF RPG runtime's: as few
/// digits as the code needs, each code with its own bias.
fn marker_argument(tag: u8, payload: &str) -> Option<i32> {
    use marker_tag as t;
    let (digits, trailer) = match payload.strip_suffix(MARKER_START) {
        Some(digits) => (digits, true),
        None => (payload, false),
    };
    let value = marker_digits(digits.as_bytes())?;
    let less = |bias: i32| Some(value.saturating_sub(bias));
    match (digits.len(), trailer, tag) {
        (DIGIT_COUNT, false, _) => less(SIGNED_BIAS),
        (DIGIT_COUNT, true, t::ICON_SIZE) => Some(value),
        (DIGIT_COUNT, true, t::BORDER_COLOR | t::SHADOW_COLOR) => less(1),
        (1, true, t::FONT_SIZE) => Some(value),
        (1, true, t::FONT) => Some(value.min(MAX_NATIVE_FONT)),
        (2, true, t::FONT_SIZE | t::LINE_SIZE | t::BORDER_WIDTH) => Some(value),
        (2, true, t::MOVE_X | t::MOVE_Y | t::PEN_X | t::PEN_Y | t::LINE_START | t::FONT_UP) => {
            less(SIGNED_BIAS)
        }
        (2, false, t::LINE_SPACING) => less(NATIVE_LINE_SPACING_BIAS),
        _ => None,
    }
}

/// The image marker whose payload is `payload`, `total` bytes long; with no
/// payload the path follows in `text`, up to its `]`.
fn decode_image(text: &str, payload: &str, total: usize) -> Option<(Marker, usize)> {
    let (path, used) = if payload.is_empty() {
        let following = text.get(total..)?;
        let end = following.find(']')?;
        (
            following.get(..end)?,
            total.saturating_add(end).saturating_add(1),
        )
    } else {
        (payload, total)
    };
    let marker = if path.is_empty() {
        Marker::Ignored
    } else {
        Marker::Span(TextSpan::Image(InlineImage::File(path.to_owned())))
    };
    Some((marker, used))
}

/// C `atoi`: optional blanks and sign, then digits; 0 without digits.
/// Saturates instead of overflowing.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the fold is capped at `i32::MAX`, so `n * 10 + digit` fits an i64, `d - b'0'` is on \
              an ASCII digit, and the negation is of a value at most `i32::MAX`"
)]
fn atoi(text: &str) -> i32 {
    let text = text.trim_start();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| {
            (n * 10 + i64::from(d - b'0')).min(i64::from(i32::MAX))
        });
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Splits `name[arg]tail` (an ASCII-letter name, or `-`) into its parts.
/// The argument ends at the `]` matching its `[`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`letters + 1` only counts the digit that was just seen after the letters"
)]
fn bracketed(text: &str) -> Option<(&str, &str, &str)> {
    let name_len = if text.starts_with('-') {
        1
    } else {
        let letters = text.bytes().take_while(u8::is_ascii_alphabetic).count();
        // `\v1[n]`..`\v9[n]` (and `\v0[n]`) read a spare variable: the digit
        // belongs to the name.
        let spare = &text[letters..];
        if &text[..letters] == "v" && spare.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            letters + 1
        } else {
            letters
        }
    };
    let (name, after) = text.split_at(name_len);
    if name.is_empty() {
        return None;
    }
    let (arg, tail) = bracketed_arg(after)?;
    Some((name, arg, tail))
}

/// Splits `[arg]tail` into its parts. The argument ends at the `]`
/// matching its `[`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`depth` counts the brackets opened in `inner` and is only decremented when it is not \
              0; `index` is the offset of a one-byte `]`, so `index + 1` is within `inner`"
)]
fn bracketed_arg(text: &str) -> Option<(&str, &str)> {
    let inner = text.strip_prefix('[')?;
    let mut depth = 0usize;
    for (index, c) in inner.char_indices() {
        match c {
            '[' => depth += 1,
            ']' if depth == 0 => return Some((&inner[..index], &inner[index + 1..])),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Sample values: `\cself[n]` is `C<n>`, except 18 and 19 (font sizes)
    /// which are `12`; `\v[n]` is `V<n>`; `\cdb[18:15:0]` is `DB`.
    fn values(name: &str, arg: &str) -> Option<String> {
        Some(match (name, arg) {
            ("cself", "18" | "19") => "12".to_owned(),
            ("cself", n) => format!("C{n}"),
            ("v", n) => format!("V{n}"),
            ("v1", n) => format!("S1V{n}"),
            ("sys", n) => format!("Sys{n}"),
            ("cdb", "18:15:0") => "DB".to_owned(),
            _ => return None,
        })
    }

    #[test]
    fn crlf_inside_an_expanded_value_is_a_line_break_not_a_glyph() {
        // A database or string variable holds Windows line breaks; they come
        // out of the value code after the raw text was read.
        let text = expand("\\s[0]", |name, arg| {
            (name == "s" && arg == "0").then(|| "line1\r\nline2\r\nline3".to_owned())
        });
        let lines: Vec<&str> = text.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["line1", "line2", "line3"]);
    }

    #[test]
    fn strip_markers_drops_codes_alignment_and_ruby_readings() {
        // Written-out codes, tags and a ruby: only the text and the base stay.
        assert_eq!(
            strip_markers("\\c[2]Red\\c[0] \\i[5]<C>mid<R>\\r[base,reading]!\\.\\f[20]x"),
            "Red midbase!x"
        );
        // The same, compiled to markers.
        let compiled = encode_markers("\\c[2]Red\\c[0] \\i[5]<C>mid\\!<R>end", |_, _| None);
        assert!(compiled.contains(MARKER_START));
        assert_eq!(strip_markers(&compiled), "Red midend");
    }

    /// The WOLF RPG runtime writes each number in as few digits as its code needs, with its own
    /// bias, unlike the three digits [`encode_markers`] writes.
    #[test]
    fn markers_the_runtime_compiled_decode_by_their_length() {
        let spans = |text: &str| expand(text, |_, _| None).lines[0].spans.clone();
        let layout = |code| TextSpan::Code(code);
        let format = |code| TextSpan::Format(code);
        for (marker, span) in [
            (
                "\u{1}\u{5}\u{3}\u{e}\u{26}\u{1}",
                layout(LayoutCode::FontSize(24)),
            ),
            (
                "\u{1}\u{4}\u{3}\u{18}\u{1}",
                layout(LayoutCode::FontSize(10)),
            ),
            (
                "\u{1}\u{5}\u{4}\u{e}\u{22}\u{1}",
                layout(LayoutCode::LineSize(20)),
            ),
            ("\u{1}\u{4}\u{11}\u{f}\u{1}", format(FormatCode::Font(1))),
            ("\u{1}\u{4}\u{11}\u{17}\u{1}", format(FormatCode::Font(3))),
            (
                "\u{1}\u{4}\u{12}\u{1d}\u{43}",
                layout(LayoutCode::LineSpacing(13)),
            ),
            (
                "\u{1}\u{5}\u{16}\u{e}\u{f}\u{29}",
                TextSpan::Image(InlineImage::Icon(91)),
            ),
            (
                "\u{1}\u{5}\u{23}\u{e}\u{10}\u{1}",
                format(FormatCode::BorderWidth(2)),
            ),
            (
                "\u{1}\u{6}\u{21}\u{e}\u{e}\u{10}\u{1}",
                format(FormatCode::BorderColor(1)),
            ),
            (
                "\u{1}\u{6}\u{24}\u{e}\u{e}\u{10}\u{1}",
                format(FormatCode::ShadowColor(1)),
            ),
            (
                "\u{1}\u{6}\u{25}\u{e}\u{e}\u{2e}\u{1}",
                layout(LayoutCode::IconSize(32)),
            ),
            (
                "\u{1}\u{5}\u{1d}\u{5d}\u{26}\u{1}",
                layout(LayoutCode::PenX(80)),
            ),
            (
                "\u{1}\u{5}\u{1e}\u{5c}\u{1b}\u{1}",
                layout(LayoutCode::PenY(5)),
            ),
            (
                "\u{1}\u{5}\u{18}\u{5b}\u{42}\u{1}",
                layout(LayoutCode::MoveX(-20)),
            ),
            (
                "\u{1}\u{5}\u{19}\u{5c}\u{1b}\u{1}",
                layout(LayoutCode::MoveY(5)),
            ),
            (
                "\u{1}\u{5}\u{26}\u{5c}\u{1b}\u{1}",
                format(FormatCode::LineStartX(5)),
            ),
            (
                "\u{1}\u{5}\u{27}\u{5c}\u{1b}\u{1}",
                format(FormatCode::FontSizeUp(5)),
            ),
        ] {
            assert_eq!(spans(marker), [span], "{marker:?}");
            assert_eq!(strip_markers(&format!("a{marker}b")), "ab", "{marker:?}");
        }
    }

    #[test]
    fn letter_spacing_compiles_to_a_marker_without_a_bracket() {
        let compiled = encode_markers("\\-[-20][S/x]", |_, _| None);
        let (marker, rest) = compiled.split_at(compiled.find('[').expect("the tag"));
        assert!(marker.starts_with("\u{1}\u{5}\u{7}"), "{marker:?}");
        assert!(!marker.contains(']') && marker.is_ascii(), "{marker:?}");
        assert_eq!(rest, "[S/x]");
        assert_eq!(strip_markers(&compiled), "[S/x]");
        let spaced = |n| TextSpan::Code(LayoutCode::LetterSpacing(n));
        let spans = |text: &str| expand(text, |_, _| None).lines[0].spans.clone();
        assert_eq!(
            spans(&compiled),
            [spaced(-20), TextSpan::Text("[S/x]".into())]
        );
        // Out of range values are held at the limits, compiled or written out.
        for (raw, held) in [("\\-[-200]", -100), ("\\-[200]", 100)] {
            assert_eq!(spans(&encode_markers(raw, |_, _| None)), [spaced(held)]);
            assert_eq!(spans(raw), [spaced(held)]);
        }
        // The one-byte form of a string the WOLF RPG runtime compiled.
        assert_eq!(spans("\u{1}\u{3}\u{7}\u{64}"), [spaced(-20)]);
        assert_eq!(strip_markers("a\u{1}\u{3}\u{7}\u{64}b"), "ab");
    }

    #[test]
    fn strip_markers_keeps_line_breaks_verbatim() {
        assert_eq!(
            strip_markers("a\\c[1]b\r\nc\rd\ne"),
            "ab\r\nc\rd\ne",
            "`\\r` and `\\n` are text, not line breaks to normalise"
        );
    }

    #[test]
    fn a_border_width_code_can_be_written_back_as_its_text() {
        // The builds before `\wE[n]` show its characters (`CompatProfile::border_width_code`).
        let text = expand("x\\wE[3]a\\Eb\\wE[05]\nplain", |_, _| None).with_border_width_as_text();
        assert_eq!(text.plain(), "x\\wE[3]ab\\wE[5]\nplain");
        assert_eq!(
            text.lines[0].spans,
            [
                TextSpan::Text("x\\wE[3]a".into()),
                TextSpan::Format(FormatCode::Border(true)),
                TextSpan::Text("b\\wE[5]".into()),
            ]
        );
        // Text without the code is left as it is.
        let plain = expand("\\Eab", |_, _| None);
        assert_eq!(plain.clone().with_border_width_as_text(), plain);
    }

    #[test]
    fn strip_markers_encodes_a_literal_backslash_as_the_compiled_marker() {
        // Written `\\` and the compiled marker both come out as the marker.
        assert_eq!(strip_markers("a\\\\self[0]"), "a\u{1}\u{2}\u{1}self[0]");
        assert_eq!(strip_markers("a\u{1}\u{2}\u{1}b"), "a\u{1}\u{2}\u{1}b");
        // The result is not read as a value code when it is expanded again.
        let expanded = expand_values(&strip_markers("\\\\self[0]"), |_, _| Some("X".to_owned()));
        assert!(!expanded.contains('X'));
        assert_eq!(strip_markers(""), "");
    }

    #[test]
    fn stray_carriage_returns_are_never_kept_in_the_text() {
        let text = expand("a\rb\r\nc", |_, _| None);
        let lines: Vec<&str> = text.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["ab", "c"]);
    }

    #[test]
    fn wolf_markup_writes_every_code_back_and_reads_back_the_same() {
        let raw = "<C>\\f[12]\\m[20]\\-[1]\\space[4]\\ax[-30]\\ay[2]\\mx[3]\\my[-4]\\isize[50]\
                   \\c[3]\\cR[13]\\fR[8]\\f+[2]\\font[1]\\sp[30]\\wE[2]\\cE[4]\\cS[5]\\bx[6]\
                   \\se[Sound/Hit.ogg]\\E\\N\\>\\<\\A+\\A-\\sh+\\sh-HP\\\\x \\i[7]\\img[<DIV/X2/Y2/3>Pic/A.png]\
                   \\.\\!\\^\\r[base,ruby]\n<R>right\nstill right<L>left";
        let shown = expand(raw, |_, _| None);
        let markup = shown.to_wolf_markup();
        // Every code is in the markup, the backslash of the text escaped.
        for code in [
            "<C>",
            "\\f[12]",
            "\\m[20]",
            "\\-[1]",
            "\\space[4]",
            "\\ax[-30]",
            "\\ay[2]",
            "\\mx[3]",
            "\\my[-4]",
            "\\isize[50]",
            "\\c[3]",
            "\\cR[13]",
            "\\fR[8]",
            "\\f+[2]",
            "\\font[1]",
            "\\sp[30]",
            "\\wE[2]",
            "\\cE[4]",
            "\\cS[5]",
            "\\bx[6]",
            "\\se[Sound/Hit.ogg]",
            "\\E",
            "\\N",
            "\\>",
            "\\<",
            "\\A+",
            "\\A-",
            "\\sh+",
            "\\sh-",
            "HP\\\\x",
            "\\i[7]",
            "\\img[<DIV/X2/Y2/3>Pic/A.png]",
            "\\.",
            "\\!",
            "\\^",
            "\\r[base,ruby]",
            "<R>",
            "<L>",
        ] {
            assert!(markup.contains(code), "{code} missing from {markup:?}");
        }
        assert_eq!(expand(&markup, |_, _| None), shown);
        // Not the bare text it used to be.
        assert_ne!(markup, shown.plain());
    }

    #[test]
    fn wolf_markup_of_plain_text_is_the_text() {
        let shown = expand("Stage 4\nline two", |_, _| None);
        assert_eq!(shown.to_wolf_markup(), "Stage 4\nline two");
        assert_eq!(ExpandedText::default().to_wolf_markup(), "");
    }

    #[test]
    fn wolf_markup_tags_a_line_aligned_without_a_tag() {
        // Lines built by hand, with no alignment tag among their spans.
        let shown = ExpandedText {
            lines: vec![
                TextLine::plain("a", Align::Center),
                TextLine::plain("b", Align::Center),
                TextLine::plain("c", Align::Left),
            ],
            ruby_size: 0,
        };
        let markup = shown.to_wolf_markup();
        assert_eq!(markup, "<C>a\nb\n<L>c");
        let back = expand(&markup, |_, _| None);
        let aligns: Vec<Align> = back.lines.iter().map(|line| line.align).collect();
        assert_eq!(aligns, [Align::Center, Align::Center, Align::Left]);
        assert_eq!(back.plain(), "a\nb\nc");
    }

    #[test]
    fn wolf_markup_keeps_an_unresolved_value_code_as_text() {
        // An unresolved `\v[3]` is text with its backslash: it is escaped, so a later load does
        // not resolve it.
        let shown = expand("gold \\v[3]", |_, _| None);
        let markup = shown.to_wolf_markup();
        assert_eq!(markup, "gold \\\\v[3]");
        assert_eq!(expand(&markup, |_, _| Some("9".to_owned())), shown);
    }

    #[test]
    fn message_controls_and_ruby_are_kept_in_order() {
        // SampleMapA "Professor": `\.` between the letters, `\^` last.
        let text = expand("Pro\\.fes\\!sor\\^ \\r[jinsei,life]!", |_, _| None);
        let line = &text.lines[0];
        assert_eq!(line.text, "Professor jinsei!");
        assert_eq!(
            line.spans,
            [
                TextSpan::Text("Pro".to_owned()),
                TextSpan::Control(DialogControl::WaitFrames(DOT_WAIT_FRAMES)),
                TextSpan::Text("fes".to_owned()),
                TextSpan::Control(DialogControl::WaitConfirm),
                TextSpan::Text("sor".to_owned()),
                TextSpan::Control(DialogControl::InstantDismiss),
                TextSpan::Text(" ".to_owned()),
                TextSpan::Ruby {
                    base: "jinsei".to_owned(),
                    ruby: "life".to_owned()
                },
                TextSpan::Text("!".to_owned()),
            ]
        );
    }

    /// The plain lines of `raw` as a game shows them.
    fn ruby_lines(raw: &str, drops_last: bool) -> Vec<String> {
        let shown = expand_in_era(raw, |_, _| None, drops_last);
        shown.lines.iter().map(|line| line.text.clone()).collect()
    }

    #[test]
    fn a_ruby_without_a_comma_is_the_rest_of_the_message() {
        // Only a comma ends the base: the `]` is a character like any other.
        for drops_last in [false, true] {
            assert_eq!(ruby_lines("\\r[kanji] x!", false), ["kanji] x!"]);
            assert_eq!(ruby_lines("a \\r[b\nc", drops_last).len(), 2);
        }
        // The older engines stop before the message's last character when it
        // is one byte in Shift-JIS.
        assert_eq!(ruby_lines("to \\r[Pandemonium.", true), ["to Pandemonium"]);
        assert_eq!(
            ruby_lines("to \\r[Pandemonium.", false),
            ["to Pandemonium."]
        );
        assert_eq!(ruby_lines("\\r[ab\ncd.", true), ["ab", "cd"]);
        assert_eq!(ruby_lines("\\r[あい", true), ["あい"]);
        assert_eq!(ruby_lines("\\r[aｱ", true), ["a"]);
        assert_eq!(ruby_lines("\\r[", true), [""]);
        // An escaped backslash starts no ruby.
        assert_eq!(ruby_lines("\\\\r[x.", true), ["\\r[x."]);
    }

    #[test]
    fn a_ruby_runs_to_the_first_comma_and_bracket() {
        let spans = |raw: &str, drops_last| expand_in_era(raw, |_, _| None, drops_last).lines;
        let ruby = |base: &str, ruby: &str| TextSpan::Ruby {
            base: base.to_owned(),
            ruby: ruby.to_owned(),
        };
        let text = |text: &str| TextSpan::Text(text.to_owned());
        assert_eq!(
            spans("\\r[a]b,c]d]", true)[0].spans,
            [ruby("a]b", "c"), text("d]")]
        );
        assert_eq!(spans("\\r[a,b]", true)[0].spans, [ruby("a", "b")]);
        // Without its `]` the ruby takes the rest of the message, which shows
        // nowhere else.
        let lines = spans("\\r[a,def\ngh", true);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans, [ruby("a", "defg")]);
        assert_eq!(spans("\\r[a,de", false)[0].spans, [ruby("a", "de")]);
        // A comma on a later line leaves the lines before it as text.
        let lines = spans("\\r[ab\ncd,e]", true);
        assert_eq!(lines[0].spans, [text("ab")]);
        assert_eq!(lines[1].spans, [ruby("cd", "e")]);
    }

    #[test]
    fn xy_array_codes_are_value_codes() {
        // `\xy[A:X:Y]` and `\xyN[Name:X:Y]` are handed to the caller whole,
        // `\xyN` not mistaken for `\xy`.
        let seen = std::cell::RefCell::new(Vec::new());
        let text = expand_values(r"a\xy[1:2:3]b\xyN[Path:0]c", |name, arg| {
            seen.borrow_mut().push((name.to_owned(), arg.to_owned()));
            Some("#".to_owned())
        });
        assert_eq!(text, "a#b#c");
        assert_eq!(
            seen.into_inner(),
            [
                ("xy".to_owned(), "1:2:3".to_owned()),
                ("xyN".to_owned(), "Path:0".to_owned())
            ]
        );
        // Nested in another code, the inner one resolves first.
        let nested = expand_values(r"\xy[\v[1]:0:0]", |name, arg| match (name, arg) {
            ("v", "1") => Some("7".to_owned()),
            ("xy", "7:0:0") => Some("hit".to_owned()),
            _ => None,
        });
        assert_eq!(nested, "hit");
    }

    #[test]
    fn regex_patterns_expand_values_inside_double_angle_brackets_only() {
        // `<<([^<>]+)>>`, the brackets dropped.
        assert_eq!(
            expand_regex_values(r"^<<\v[1]>>-\d+-<<\cself[2]>>$", values),
            r"^V1-\d+-C2$"
        );
        // Outside the brackets nothing is a text code.
        assert_eq!(expand_regex_values(r"\v[1]\\", values), r"\v[1]\\");
        // A `<` or `>` inside breaks the pair; unresolved codes stay.
        assert_eq!(expand_regex_values("<<a<b>>", values), "<<a<b>>");
        assert_eq!(expand_regex_values("<<a<<b>>", values), "<<ab");
        assert_eq!(expand_regex_values(r"<<\q[0]>>", values), r"\q[0]");
        assert_eq!(expand_regex_values("<<>>", values), "<<>>");
    }

    fn plain(raw: &str) -> String {
        expand(raw, values).plain()
    }

    #[test]
    fn expands_sample_game_picture_strings() {
        // CE 39 "Switch Pixel Movement" debug picture.
        assert_eq!(
            plain("\\E\\f[12]Speed X \\cself[11] Y \\cself[12]"),
            "Speed X C11 Y C12"
        );
        // CE 64 "Draw Universal Window": nested references, centered text.
        let text = expand("\\f[\\cself[18]]\\space[0]<C>\\cself[5]", values);
        assert_eq!(
            text.lines,
            [TextLine {
                text: "C5".to_owned(),
                align: Align::Center,
                spans: vec![
                    TextSpan::Code(LayoutCode::FontSize(12)),
                    TextSpan::Code(LayoutCode::LineSpacing(0)),
                    TextSpan::Format(FormatCode::Align(Align::Center)),
                    TextSpan::Text("C5".to_owned()),
                ],
            }]
        );
        let text = expand(
            "\\f[\\cself[19]]\\cself[7]\n\\ax[\\cself[12]]\n<R>\\ay[0]\\cself[6]",
            values,
        );
        let lines: Vec<(&str, Align)> = text
            .lines
            .iter()
            .map(|l| (l.text.as_str(), l.align))
            .collect();
        assert_eq!(
            lines,
            [("C7", Align::Left), ("", Align::Left), ("C6", Align::Right)]
        );
        assert_eq!(
            plain("\\space[0]\\f[\\cself[17]]\\-[1]\\E\\c[2]\\cself[9]"),
            "C9"
        );
        assert_eq!(plain("\\space[0]\\A-\\E\\cself[7]"), "C7");
        assert_eq!(plain("\\my[-2]\\ay[0]\\cself[92]\\my[2]"), "C92");
        assert_eq!(plain("Bonus \\cdb[18:15:0]"), "Bonus DB");
        assert_eq!(plain("\\sys[100] %  >>"), "Sys100 %  >>");
        assert_eq!(plain("\\m[18]\\c[3]Koya\\c[0]\n\\i[31]Book"), "Koya\nBook");
        assert_eq!(
            plain("<C>Sound Position|\u{25cf}"),
            "Sound Position|\u{25cf}"
        );
    }

    #[test]
    fn formatting_codes_are_kept_as_formats() {
        use FormatCode::*;
        let codes = |raw: &str| -> Vec<TextSpan> { expand(raw, values).lines[0].spans.clone() };
        // The editor's "Special Character List" forms.
        assert_eq!(
            codes("\\cR[3]\\fR[10]\\f+[2]\\wE[1]\\cE[4]\\cS[5]\\bx[16]\\sp[60]\\se[Bell]\\E\\N"),
            [
                RubyColor(3),
                RubyFontSize(10),
                FontSizeUp(2),
                BorderWidth(1),
                BorderColor(4),
                ShadowColor(5),
                LineStartX(16),
                Speed(60),
                Sound("Bell".to_owned()),
                Border(true),
                Border(false),
            ]
            .map(TextSpan::Format)
        );
        assert_eq!(
            codes("\\>\\<\\A+\\A-\\sh+\\sh-<L>"),
            [
                Instant(true),
                Instant(false),
                AntiAlias(true),
                AntiAlias(false),
                Shadow(true),
                Shadow(false),
                Align(super::Align::Left),
            ]
            .map(TextSpan::Format)
        );
        // Tags split the text where they stand; the line takes the first,
        // the next lines the last.
        let text = expand("a<C>b<R>c\nd", values);
        assert_eq!(
            text.lines[0].spans,
            [
                TextSpan::Text("a".to_owned()),
                TextSpan::Format(Align(super::Align::Center)),
                TextSpan::Text("b".to_owned()),
                TextSpan::Format(Align(super::Align::Right)),
                TextSpan::Text("c".to_owned()),
            ]
        );
        assert_eq!(text.lines[0].text, "abc");
        assert_eq!(
            [text.lines[0].align, text.lines[1].align],
            [super::Align::Center, super::Align::Right]
        );
        // Malformed forms stay as written.
        assert_eq!(plain("\\f+2 \\sh"), "\\f+2 \\sh");
    }

    #[test]
    fn alignment_carries_to_later_lines() {
        let text = expand("<C>a\nb\n<L>c", values);
        let aligns: Vec<Align> = text.lines.iter().map(|l| l.align).collect();
        assert_eq!(aligns, [Align::Center, Align::Center, Align::Left]);
        // Not a tag.
        assert_eq!(plain("a < b <X>"), "a < b <X>");
    }

    #[test]
    fn keeps_escapes_and_unknown_codes() {
        assert_eq!(plain("\\\\i[31]Book"), "\\i[31]Book");
        assert_eq!(plain("\\\\cself[3]"), "\\cself[3]");
        assert_eq!(plain("\\self[2] \\zz[1]"), "\\self[2] \\zz[1]");
        assert_eq!(plain("\\f[10 x \\"), "\\f[10 x \\");
        assert_eq!(plain("\\r[jinsei,life] x\\."), "jinsei x");
        assert_eq!(plain("a\r\nb"), "a\nb");
    }

    #[test]
    fn keeps_layout_codes_in_order() {
        use LayoutCode::*;
        // CE 178 "Ally Box: Draw One" line 318, the HP row: the label, a
        // pen move to the gauge width, then the value right-aligned on the
        // label's row.
        let text = expand(
            "\\f[6]\\EHP\\ax[42]\n<R>\\-[1]\\f[8]\\ay[0]\\my[-2]0\\my[2]",
            values,
        );
        let text_span = |s: &str| TextSpan::Text(s.to_owned());
        assert_eq!(
            text.lines,
            [
                TextLine {
                    text: "HP".to_owned(),
                    align: Align::Left,
                    spans: vec![
                        TextSpan::Code(FontSize(6)),
                        TextSpan::Format(FormatCode::Border(true)),
                        text_span("HP"),
                        TextSpan::Code(PenX(42))
                    ],
                },
                TextLine {
                    text: "0".to_owned(),
                    align: Align::Right,
                    spans: [TextSpan::Format(FormatCode::Align(Align::Right))]
                        .into_iter()
                        .chain(
                            [LetterSpacing(1), FontSize(8), PenY(0), MoveY(-2)].map(TextSpan::Code),
                        )
                        .chain([text_span("0"), TextSpan::Code(MoveY(2))])
                        .collect(),
                },
            ]
        );
        // The other formatting codes are kept in their places too.
        let line = &expand("a\\c[2]b\\mx[3]\\font[1]c", values).lines[0];
        assert_eq!(
            line.spans,
            [
                text_span("a"),
                TextSpan::Format(FormatCode::Color(2)),
                text_span("b"),
                TextSpan::Code(MoveX(3)),
                TextSpan::Format(FormatCode::Font(1)),
                text_span("c")
            ]
        );
        // Arguments read like atoi, pen moves within ±5000.
        let codes = |raw: &str| -> Vec<TextSpan> { expand(raw, values).lines[0].spans.clone() };
        assert_eq!(codes("\\ax[ 12px]"), [TextSpan::Code(PenX(12))]);
        assert_eq!(codes("\\ax[x]"), [TextSpan::Code(PenX(0))]);
        assert_eq!(codes("\\my[-9000]"), [TextSpan::Code(MoveY(-5000))]);
        assert_eq!(codes("\\f[+20]"), [TextSpan::Code(FontSize(20))]);
        assert_eq!(
            codes("\\m[99999999999]"),
            [TextSpan::Code(LineSize(i32::MAX))]
        );
        assert_eq!(TextLine::plain("", Align::Left).spans, []);
    }

    #[test]
    fn the_typography_codes_of_the_editor_help_are_kept_in_their_places() {
        // `\font`, `\A+` / `\A-`, `\bx`, `\sp`, `\space`, `\cR`, `\wE`
        // (the editor's 06specialword page).
        let spans = |raw: &str| expand(raw, values).lines[0].spans.clone();
        let format = |code| TextSpan::Format(code);
        assert_eq!(
            spans("\\font[2]\\A-\\A+\\bx[24]\\sp[30]\\cR[5]\\wE[3]\\font[0]"),
            [
                format(FormatCode::Font(2)),
                format(FormatCode::AntiAlias(false)),
                format(FormatCode::AntiAlias(true)),
                format(FormatCode::LineStartX(24)),
                format(FormatCode::Speed(30)),
                format(FormatCode::RubyColor(5)),
                format(FormatCode::BorderWidth(3)),
                format(FormatCode::Font(0)),
            ]
        );
        assert_eq!(
            spans("\\space[6]"),
            [TextSpan::Code(LayoutCode::LineSpacing(6))]
        );
        // Their arguments nest like any, and none shows text.
        let line = &expand("a\\sp[\\v[1]]b", |_: &str, _: &str| Some("9".to_owned())).lines[0];
        assert_eq!(line.text, "ab");
        assert_eq!(line.spans[1], format(FormatCode::Speed(9)));
    }

    #[test]
    fn icons_are_kept_among_the_spans() {
        let text_span = |s: &str| TextSpan::Text(s.to_owned());
        // SampleMapA's Professor: "\i[2]" before the book's name; the text
        // leaves the icon out.
        let line = &expand("A \\i[2]Book and \\iS[31]\\isize[50]\\i[\\v[1]]", values).lines[0];
        assert_eq!(line.text, "A Book and ");
        assert_eq!(
            line.spans,
            [
                text_span("A "),
                icon(2),
                text_span("Book and "),
                icon(31),
                TextSpan::Code(LayoutCode::IconSize(50)),
                // `\v[1]` is "V1": atoi reads 0.
                icon(0),
            ]
        );
        // Numbers Game.exe does not draw display nothing.
        let spans = |raw: &str| expand(raw, values).lines[0].spans.clone();
        assert_eq!(spans("a\\i[10000]\\i[-1]b"), [text_span("ab")]);
        assert_eq!(spans("\\i[9999]"), [icon(MAX_ICON_ID)]);
        assert_eq!(icon_file(2), "BasicData/icon002.png");
        assert_eq!(icon_file(1234), "BasicData/icon1234.png");
        assert_eq!(InlineImage::Icon(7).file(), "BasicData/icon007.png");
    }

    fn icon(id: u32) -> TextSpan {
        TextSpan::Image(InlineImage::Icon(id))
    }

    #[test]
    fn images_are_kept_among_the_spans_with_their_path() {
        let file = |path: &str| TextSpan::Image(InlineImage::File(path.to_owned()));
        let line = &expand(
            "a\\img[Picture/x.png]\\isize[200]\\imgS[\\v[3].png]b",
            values,
        )
        .lines[0];
        assert_eq!(line.text, "ab");
        assert_eq!(
            line.spans,
            [
                TextSpan::Text("a".to_owned()),
                file("Picture/x.png"),
                TextSpan::Code(LayoutCode::IconSize(200)),
                file("V3.png"),
                TextSpan::Text("b".to_owned()),
            ]
        );
        assert_eq!(
            InlineImage::File("Picture/x.png".into()).file(),
            "Picture/x.png"
        );
    }

    #[test]
    fn image_tags_select_a_cell_or_a_cut_and_leave_the_file() {
        let file = |path: &str| InlineImage::File(path.to_owned());
        let div = file("<DIV/X3/Y8/2>CharaChip/cc021Smithy1.png");
        assert_eq!(div.file(), "CharaChip/cc021Smithy1.png");
        assert_eq!(
            div.crop(),
            Some(ImageCrop::Div {
                cols: 3,
                rows: 8,
                pattern: 2
            })
        );
        let cut = file("<CUT/X8-40/Y16-48>Picture/x.png");
        assert_eq!(cut.file(), "Picture/x.png");
        assert_eq!(
            cut.crop(),
            Some(ImageCrop::Cut {
                x0: 8,
                x1: 40,
                y0: 16,
                y1: 48
            })
        );
        // No tag, an unknown or a malformed one: the path as written.
        for path in [
            "Picture/x.png",
            "<FOO/X1>a.png",
            "<DIV/X3>a.png",
            "<CUT/X1-2>a",
        ] {
            assert_eq!(file(path).file(), path);
            assert_eq!(file(path).crop(), None);
        }
        assert_eq!(InlineImage::Icon(3).crop(), None);
        // The tag survives the expansion of the text.
        let line = &expand("\\img[<DIV/X3/Y8/2>a.png]", values).lines[0];
        assert_eq!(line.spans, [TextSpan::Image(file("<DIV/X3/Y8/2>a.png"))]);
    }

    #[test]
    fn a_division_numbers_its_cells_row_by_row_from_one() {
        let div = |cols, rows, pattern| ImageCrop::Div {
            cols,
            rows,
            pattern,
        };
        // 3 by 8 cells of a 96 by 256 image: 32 by 32.
        assert_eq!(div(3, 8, 1).rect(96, 256), Some((0, 0, 32, 32)));
        assert_eq!(div(3, 8, 2).rect(96, 256), Some((32, 0, 32, 32)));
        assert_eq!(div(3, 8, 4).rect(96, 256), Some((0, 32, 32, 32)));
        assert_eq!(div(3, 8, 24).rect(96, 256), Some((64, 224, 32, 32)));
        // Past the last cell, or a cell of no pixel: nothing.
        assert_eq!(div(3, 8, 25).rect(96, 256), None);
        assert_eq!(div(3, 8, 1).rect(2, 256), None);
        // Counts below 1 are 1 (a parsed tag already holds that).
        assert_eq!(div(0, 0, 0).rect(10, 20), Some((0, 0, 10, 20)));
    }

    #[test]
    fn a_cut_is_clamped_to_the_image() {
        let cut = |x0, x1, y0, y1| ImageCrop::Cut { x0, x1, y0, y1 };
        assert_eq!(cut(8, 40, 16, 48).rect(64, 64), Some((8, 16, 32, 32)));
        assert_eq!(cut(-5, 100, 0, 10).rect(64, 64), Some((0, 0, 64, 10)));
        assert_eq!(cut(70, 90, 0, 10).rect(64, 64), None);
        assert_eq!(cut(10, 10, 0, 10).rect(64, 64), None);
        assert_eq!(cut(40, 8, 0, 10).rect(64, 64), None);
    }

    #[test]
    fn values_containing_codes_are_expanded() {
        let value = |name: &str, _: &str| (name == "s").then(|| "\\c[2]red".to_owned());
        assert_eq!(expand("\\s[0]!", value).plain(), "red!");
    }

    #[test]
    fn spare_variable_codes_carry_their_digit() {
        assert_eq!(expand("\\v1[5]|\\v[5]", values).plain(), "S1V5|V5");
        // A digit after another letter is not a spare slot.
        assert_eq!(expand("\\s1[5]", values).plain(), "\\s1[5]");
    }

    /// The marker of tag `tag` holding the digits of `stored`: `0x01`, 5, the tag,
    /// three digits plus 14.
    fn numbered(tag: u8, stored: u32) -> String {
        let digit = |shift: u32| char::from(u8::try_from((stored >> shift) & 0x3f).unwrap() + 14);
        format!(
            "\u{1}\u{5}{}{}{}{}",
            char::from(tag),
            digit(12),
            digit(6),
            digit(0)
        )
    }

    fn encode(raw: &str) -> String {
        encode_markers(raw, values)
    }

    #[test]
    fn icons_and_colors_compile_to_the_markers_game_exe_makes() {
        // `\i[708]`: `01 05 16` and the digits 0, 11, 4 plus 14.
        assert_eq!(
            encode(r"\\i[708]"),
            "\u{1}\u{2}\u{1}i[708]",
            "an escaped backslash is not a code"
        );
        assert_eq!(encode(r"\i[708]"), "\u{1}\u{5}\u{16}\u{e}\u{19}\u{12}");
        assert_eq!(encode(r"\i[0]"), "\u{1}\u{5}\u{16}\u{e}\u{e}\u{e}");
        assert_eq!(encode(r"\iS[31]"), "\u{1}\u{5}\u{1f}\u{e}\u{e}\u{2d}");
        // `\c` and `\s` carry a trailing `01` (7 bytes).
        assert_eq!(encode(r"\c[11]"), "\u{1}\u{6}\u{2}\u{e}\u{e}\u{19}\u{1}");
        assert_eq!(encode(r"\s[3]"), "\u{1}\u{6}\u{c}\u{e}\u{e}\u{11}\u{1}");
        // The other numbered codes hold their argument plus 5000.
        assert_eq!(encode(r"\f[16]"), numbered(0x03, 5016));
        assert_eq!(encode(r"\m[-2]"), numbered(0x04, 4998));
        assert_eq!(encode(r"\ax[5000]"), numbered(0x1d, 10_000));
        assert_eq!(
            encode(r"\my[-9000]"),
            numbered(0x19, 0),
            "pen moves stay within 5000"
        );
        assert_eq!(encode(r"\f+[2]"), numbered(0x27, 5002));
        assert_eq!(encode(r"\fS[2]"), numbered(0x27, 5002));
        for (code, tag) in [
            ("font", 0x11),
            ("space", 0x12),
            ("mx", 0x18),
            ("ay", 0x1e),
            ("cE", 0x21),
            ("wE", 0x23),
            ("cS", 0x24),
            ("isize", 0x25),
            ("bx", 0x26),
        ] {
            assert_eq!(
                encode(&format!(r"\{code}[7]")),
                numbered(tag, 5007),
                "{code}"
            );
        }
    }

    #[test]
    fn bare_codes_compile_to_three_byte_markers() {
        for (raw, tag) in [
            (r"\\", 0x01),
            (r"\E", 0x05),
            (r"\N", 0x06),
            (r"\<", 0x0b),
            (r"\.", 0x0e),
            (r"\!", 0x0f),
            (r"\^", 0x10),
            ("<C>", 0x13),
            ("<R>", 0x14),
            ("<L>", 0x15),
            (r"\A+", 0x1a),
            (r"\A-", 0x1b),
            (r"\>", 0x20),
            (r"\sp+", 0x28),
            (r"\sp-", 0x29),
            (r"\sh+", 0x28),
            (r"\sh-", 0x29),
        ] {
            assert_eq!(
                encode(raw),
                format!("\u{1}\u{2}{}", char::from(tag)),
                "{raw}"
            );
        }
    }

    #[test]
    fn unknown_and_unrepresentable_codes_stay_as_written() {
        // Game.exe reads `\wE[` but never `\w[`.
        for raw in [
            r"\w[20]",
            r"\cR[3]",
            r"\fR[3]",
            r"\se[Bell]",
            r"\r[base,ruby]",
            r"\self[3]",
            r"\f[x",
            r"a < b <X> \",
            // Past what the marker holds.
            r"\i[10000]",
            r"\i[-1]",
            r"\c[10000]",
            r"\f[300000]",
            r"\img[]",
        ] {
            assert_eq!(encode(raw), raw);
        }
        // A path the length byte cannot count.
        let long = format!(r"\img[{}]", "a".repeat(200));
        assert_eq!(encode(&long), long);
    }

    #[test]
    fn markers_keep_their_invariants() {
        let all = r"\i[708]\iS[1]\c[2]\s[3]\f[16]\m[1]\font[1]\space[2]\mx[3]\my[4]\ax[5]\ay[6]\isize[7]\bx[8]\wE[9]\cE[1]\cS[2]\f+[3]\fS[4]\-[-5]\E\N\<\>\.\!\^\A+\A-\sp+\sp-<L><C><R>\\\img[Picture/a.png]\imgS[b.png]";
        let compiled = encode(all);
        assert!(compiled.is_ascii());
        assert!(!compiled.contains(['\\', '\n', '\r', '\0']));
        // Walk it marker by marker: `01`, the length less one, the rest.
        let bytes = compiled.as_bytes();
        let mut at = 0;
        let mut count = 0;
        while at < bytes.len() {
            assert_eq!(bytes[at], 1, "a marker starts at {at}");
            at += usize::from(bytes[at + 1]) + 1;
            count += 1;
        }
        assert_eq!(at, bytes.len());
        assert_eq!(count, 37);
        // A path marker: `01`, 2 + length, the tag, the path.
        assert_eq!(
            encode(r"\img[Picture/a.png]"),
            "\u{1}\u{f}\u{17}Picture/a.png"
        );
        assert_eq!(encode(r"\imgS[b.png]"), "\u{1}\u{7}\u{22}b.png");
    }

    #[test]
    fn a_stored_marker_keeps_its_length_byte_when_stored_again() {
        // An 11-byte path gives the length byte 13, the same byte as `\r`.
        for path in ["Icon/R1.png", "Icon/RB.png", "ab/c.png", "abc/d.png"] {
            let stored = encode(&format!(r"\img[{path}]"));
            let value = |name: &str, _: &str| (name == "cself").then(|| stored.clone());
            assert_eq!(
                encode_markers("\\cself[5] \\c[1]\r\n\\cself[5]\r", value),
                format!("{stored} {}\n{stored}", encode(r"\c[1]")),
                "{path}"
            );
            assert_eq!(
                expand(&stored, values),
                expand("\\cself[5]", value),
                "{path}"
            );
            assert_eq!(expand(&stored, values).plain(), "", "{path}");
        }
    }

    fn numbered_icon(id: u32) -> String {
        let digit = |shift: u32| char::from(u8::try_from((id >> shift) & 0x3f).unwrap() + 14);
        format!("\u{1}\u{5}\u{16}{}{}{}", digit(12), digit(6), digit(0))
    }

    #[test]
    fn value_codes_resolve_before_the_codes_compile() {
        // `\i[\v[8]]` with `\v[8]` = "708".
        let value = |name: &str, arg: &str| (name == "v").then(|| format!("70{arg}"));
        assert_eq!(encode_markers(r"\i[\v[8]]", value), numbered_icon(708));
        // A value holding a code is compiled: `\s[0]` is "\c[2]red".
        let value = |name: &str, _: &str| (name == "s").then(|| r"\c[2]red".to_owned());
        assert_eq!(
            encode_markers(r"\s[0]!", value),
            "\u{1}\u{6}\u{2}\u{e}\u{e}\u{10}\u{1}red!"
        );
        // A marker is no code for the next expansion.
        let marker = encode(r"\\i[31]");
        assert_eq!(marker, "\u{1}\u{2}\u{1}i[31]");
        assert_eq!(expand_values(&marker, values), marker);
        assert_eq!(expand(&marker, values).plain(), r"\i[31]");
    }

    #[test]
    fn a_compiled_string_shows_like_the_text_it_came_from() {
        // Every code `encode_markers` compiles, once through it and once not.
        for raw in [
            r"\i[708]",
            r"\i[0]x",
            r"A \iS[31]\isize[50]b",
            r"\f[16]\c[11]Title\c[0]",
            r"Pro\.fes\!sor\^",
            "<C>a<R>b<L>c\n<R>d",
            r"\\i[31]Book \\",
            r"\ax[-5]\ay[7]\mx[3]\my[-4]\m[20]\space[2]\font[1]",
            r"\E\f+[2]\fS[3]\wE[1]\cE[4]\cS[5]\bx[16]\N",
            r"\>\<\A+\A-\sp+\sp-\sh+\sh-",
            r"a\img[Picture/x.png]\isize[200]\imgS[Picture/y.png]b",
            r"\img[画像.png]x",
            r"\w[20] \r[jinsei,life] \se[Bell] \-[1]\i[10000]",
        ] {
            assert_eq!(
                expand(&encode(raw), values),
                expand(raw, values),
                "{raw:?} compiled: {:?}",
                encode(raw)
            );
        }
    }

    #[test]
    fn markers_decode_into_the_spans_of_their_codes() {
        let line = |raw: &str| expand(&encode(raw), values).lines[0].clone();
        let first = line(r"\f[16]\c[11]\i[708]<C>x\!\\");
        assert_eq!(
            first.spans,
            [
                TextSpan::Code(LayoutCode::FontSize(16)),
                TextSpan::Format(FormatCode::Color(11)),
                icon(708),
                TextSpan::Format(FormatCode::Align(Align::Center)),
                TextSpan::Text("x".to_owned()),
                TextSpan::Control(DialogControl::WaitConfirm),
                TextSpan::Text("\\".to_owned()),
            ]
        );
        // An alignment marker aligns its line and the lines after it.
        assert_eq!(first.align, Align::Center);
        let text = expand(&encode("<R>a\nb\n<L>c"), values);
        let aligns: Vec<Align> = text.lines.iter().map(|l| l.align).collect();
        assert_eq!(aligns, [Align::Right, Align::Right, Align::Left]);
        // The speed `\s[n]` stands for (no value resolved it).
        assert_eq!(
            line(r"\s[3]").spans,
            [TextSpan::Format(FormatCode::Speed(3))]
        );
    }

    #[test]
    fn markers_cut_short_or_unknown_are_handled_safely() {
        // A marker the text ends inside, or with a length below 2, is text.
        for text in ["a\u{1}", "\u{1}\u{5}\u{16}", "\u{1}\u{1}x", "\u{1}\u{0}"] {
            assert_eq!(expand(text, values).lines[0].text, text, "{text:?}");
        }
        // An unknown tag is read and shows nothing; a bad digit too.
        let text = expand("a\u{1}\u{2}\u{63}b\u{1}\u{5}\u{16}\u{1}\u{1}\u{1}c", values);
        assert_eq!(text.lines[0].text, "abc");
        // A length byte that is not ASCII is not a marker.
        assert_eq!(expand("\u{1}\u{e9}", values).lines[0].text, "\u{1}\u{e9}");
    }

    #[test]
    fn a_marker_without_a_payload_takes_the_path_after_it() {
        // A native string holds `\img[path]` as the tag, then the path and `]`.
        let text = "a\u{1}\u{2}\u{17}Picture/x.png]b\u{1}\u{2}\u{22}y.png]";
        let line = &expand(text, values).lines[0];
        assert_eq!(
            line.spans,
            [
                TextSpan::Text("a".to_owned()),
                TextSpan::Image(InlineImage::File("Picture/x.png".to_owned())),
                TextSpan::Text("b".to_owned()),
                TextSpan::Image(InlineImage::File("y.png".to_owned())),
            ]
        );
        // No `]`: text.
        assert_eq!(
            expand("\u{1}\u{2}\u{17}nope", values).lines[0].text,
            "\u{1}\u{2}\u{17}nope"
        );
    }

    #[test]
    fn the_raw_forms_of_the_compiled_only_codes_are_read_too() {
        // `\fS[n]` is `\f+[n]`; `\sp+` / `\sp-` are `\sh+` / `\sh-`.
        let spans = |raw: &str| expand(raw, values).lines[0].spans.clone();
        assert_eq!(
            spans(r"\fS[3]\f+[4]\sp+\sp-"),
            [
                TextSpan::Format(FormatCode::FontSizeUp(3)),
                TextSpan::Format(FormatCode::FontSizeUp(4)),
                TextSpan::Format(FormatCode::Shadow(true)),
                TextSpan::Format(FormatCode::Shadow(false)),
            ]
        );
    }

    #[test]
    fn a_save_holds_each_code_as_the_original_s_marker() {
        // The typed code, and the marker a save holds for it.
        let cases: [(&str, &str); 31] = [
            (r"\\", "\x01\x02\x01"),
            (r"\c[2]", "\x01\x06\x02\x0e\x0e\x10\x01"),
            (r"\f[9]", "\x01\x05\x03\x0e\x17\x01"),
            (r"\f[100]", "\x01\x05\x03\x0f\x32\x01"),
            (r"\m[30]", "\x01\x05\x04\x0e\x2c\x01"),
            (r"\E", "\x01\x02\x05"),
            (r"\N", "\x01\x02\x06"),
            (r"\-[-2]", "\x01\x03\x07\x76"),
            (r"\sp[25]", "\x01\x06\x0c\x0e\x0e\x27\x01"),
            (r"\font[1]", "\x01\x04\x11\x0f\x01"),
            (r"\space[0]", "\x01\x04\x12\x1d\x36"),
            (r"\i[1]", "\x01\x05\x16\x0e\x0e\x0f"),
            (r"\iS[91]", "\x01\x05\x1f\x0e\x0f\x29"),
            (r"\mx[30]", "\x01\x05\x18\x5c\x34\x01"),
            (r"\my[-15]", "\x01\x05\x19\x5b\x47\x01"),
            (r"\ax[280]", "\x01\x05\x1d\x60\x2e\x01"),
            (r"\ay[0]", "\x01\x05\x1e\x5c\x16\x01"),
            (r"\cE[0]", "\x01\x06\x21\x0e\x0e\x0f\x01"),
            (r"\wE[2]", "\x01\x05\x23\x0e\x10\x01"),
            (r"\cS[3]", "\x01\x06\x24\x0e\x0e\x12\x01"),
            (r"\isize[24]", "\x01\x06\x25\x0e\x0e\x26\x01"),
            (r"\bx[-4]", "\x01\x05\x26\x5c\x12\x01"),
            (r"\f+[-4]", "\x01\x05\x27\x5c\x12\x01"),
            (r"\>", "\x01\x02\x20"),
            (r"\<", "\x01\x02\x0b"),
            (r"\.", "\x01\x02\x0e"),
            (r"\!", "\x01\x02\x0f"),
            (r"\^", "\x01\x02\x10"),
            (r"\A-", "\x01\x02\x1b"),
            (r"\sh+", "\x01\x02\x28"),
            ("<C>", "\x01\x02\x13"),
        ];
        for (typed, stored) in cases {
            assert_eq!(stored_markers(typed, true, false), stored, "{typed}");
            // The original's marker stays as it is, and reads as the typed code does.
            assert_eq!(stored_markers(stored, true, false), stored, "{typed}");
            let text = format!("{typed}a");
            assert_eq!(
                expand(&format!("{stored}a"), values),
                expand(&text, values),
                "{typed}"
            );
            // What `encode_markers` compiles is written again in the same form.
            if !typed.starts_with(r"\sp[") {
                let compiled = encode_markers(typed, values);
                assert_eq!(stored_markers(&compiled, false, false), stored, "{typed}");
            }
        }
    }

    #[test]
    fn a_small_font_size_takes_one_digit_in_a_v2_0x_save() {
        assert_eq!(stored_markers(r"\f[9]", true, true), "\x01\x04\x03\x17\x01");
        assert_eq!(
            stored_markers(r"\f[64]", true, true),
            "\x01\x05\x03\x0f\x0e\x01"
        );
        let wide = "\x01\x05\x03\x0e\x17\x01";
        assert_eq!(stored_markers(wide, true, true), wide);
    }

    #[test]
    fn a_code_without_a_marker_is_saved_as_typed() {
        for typed in [
            r"\cdb[0:1:2]",
            r"\w[20]",
            r"\r[base,ruby]",
            r"\img[a.png]",
            r"\cR[2]",
            // A letter spacing whose byte text cannot hold.
            r"\-[8]",
            r"\c[-1]",
            "a<b",
        ] {
            assert_eq!(stored_markers(typed, true, false), typed);
        }
        // A string keeps its typed codes: only picture text has them compiled.
        assert_eq!(stored_markers(r"\c[2]", false, false), r"\c[2]");
    }
}
