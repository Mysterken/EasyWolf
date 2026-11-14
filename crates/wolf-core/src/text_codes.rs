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
//! - formatting codes, which display no text: `\f[n]` font size, `\m[n]`
//!   line size, `\c[n]` color, `\font[n]`, `\-[n]` letter spacing, `\mx[n]`,
//!   `\my[n]` shifts, `\ax[n]`, `\ay[n]` positions, `\sp[n]` speed,
//!   `\space[n]` line height, `\isize[n]` icon size, `\E` / `\N` borders,
//!   `\A+` / `\A-` anti-aliasing, and the display controls `\>`, `\<`;
//!   also, from the editor's help and Game.exe's marker table, `\cR[n]` ruby color, `\fR[n]` ruby size, `\f+[n]`, `\wE[n]`,
//!   `\cE[n]`, `\cS[n]`, `\bx[n]`, `\sh+` / `\sh-` and `\se[file]`;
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
const BARE_FORMATTING: [(&str, FormatCode); 8] = [
    ("E", FormatCode::Border(true)),
    ("N", FormatCode::Border(false)),
    (">", FormatCode::Instant(true)),
    ("<", FormatCode::Instant(false)),
    ("A+", FormatCode::AntiAlias(true)),
    ("A-", FormatCode::AntiAlias(false)),
    ("sh+", FormatCode::Shadow(true)),
    ("sh-", FormatCode::Shadow(false)),
];
/// `\.`'s wait.
pub const DOT_WAIT_FRAMES: u32 = 16;
/// Passes resolving nested value codes, innermost first.
const MAX_VALUE_PASSES: usize = 16;
/// Game.exe stores pen positions and moves biased by 5000 in `0..=10000`
/// (in the code encoder), so they reach ±5000.
const MAX_PEN_OFFSET: i32 = 5000;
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

/// A formatting code that sizes or places the text after it. Arguments are
/// read like Game.exe's encoder reads them (`atoi`, so a non-number is 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutCode {
    /// `\f[n]`: font size of the following text.
    FontSize(i32),
    /// `\m[n]`: the line's height, as if a font of size `n` were on it.
    LineSize(i32),
    /// `\-[n]`: each following letter advances `n` pixels less.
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
            "-" => Self::LetterSpacing(value),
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
    /// `\img[path]` / `\imgS[path]`: the image `path` under `Data`.
    /// Game.exe also reads cut and division tags in
    /// the path (`"<CUT/X"`, `"<DIV/X"`), not confirmed: a path
    /// with them names no file here.
    File(String),
}

impl InlineImage {
    /// The image's file, relative to `Data`.
    pub fn file(&self) -> String {
        match self {
            Self::Icon(id) => icon_file(*id),
            Self::File(path) => path.clone(),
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

/// What a message control does when the message's display reaches it
/// (Game.exe's code dispatcher).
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
    /// The marker the control compiles to in Game.exe's text (`0x01`, its length, its code).
    fn marker(self) -> &'static str {
        match self {
            Self::WaitFrames(_) => "\u{1}\u{2}\u{e}",
            Self::WaitConfirm => "\u{1}\u{2}\u{f}",
            Self::InstantDismiss => "\u{1}\u{2}\u{10}",
        }
    }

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
    /// The lines joined with `\n`, alignment dropped.
    pub fn plain(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
        lines.join("\n")
    }

    /// The text as Game.exe compiles it, which a game's own message window reads from
    /// system string 25: the lines joined with `\n`, each message control as its marker
    /// (`\.`, `\!`, `\^`: `01 02 0e`, `01 02 0f`, `01 02 10`) where the text reaches it. The
    /// other codes' markers are not written.
    pub fn compiled(&self) -> String {
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|line| {
                let mut text = String::new();
                for span in &line.spans {
                    match span {
                        TextSpan::Text(part) => text.push_str(part),
                        TextSpan::Ruby { base, .. } => text.push_str(base),
                        TextSpan::Control(control) => text.push_str(control.marker()),
                        _ => {}
                    }
                }
                text
            })
            .collect();
        lines.join("\n")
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
    let text = expand_values(&raw.replace("\r\n", "\n"), value);
    let mut lines = Vec::new();
    let mut align = Align::Left;
    for line in text.split('\n') {
        let mut spans = Vec::new();
        let mut line_align = None;
        for span in parse_line(line) {
            match span {
                TextSpan::Text(text) => {
                    for piece in split_alignment_tags(&text) {
                        match piece {
                            Err(tag) => {
                                line_align.get_or_insert(tag);
                                align = tag;
                                spans.push(TextSpan::Format(FormatCode::Align(tag)));
                            }
                            Ok(text) => push_text(&mut spans, text),
                        }
                    }
                }
                code => spans.push(code),
            }
        }
        let text = spans
            .iter()
            .filter_map(|span| match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => Some(text.as_str()),
                TextSpan::Code(_)
                | TextSpan::Image(_)
                | TextSpan::Control(_)
                | TextSpan::Format(_) => None,
            })
            .collect();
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

/// Appends `text` to the spans, joining it to a text span before it.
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

/// `raw` with its value codes replaced by `value(name, arg)` where that
/// returns a value; formatting codes, tags and `\\` stay as written.
///
/// Command 122 stores a literal string this way: Game.exe's handler
/// runs it through the value-code expander before
/// assigning it, so Sample Game CE 179 can build `C[7]` from
/// `"..\f[\cself[17]]\cself[7]"` (the name already in `C[7]`) and show it
/// as the text picture `"\cself[7]"`.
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

/// A regular expression pattern with its embedded values filled in, as
/// command 112's operator 6 reads its right side:
/// each `<<inner>>` (`inner` holding no `<` or `>`, found left to right
/// with Game.exe's own `std::regex` `<<([^<>]+)>>`) is replaced by `inner`
/// run through [`expand_values`], without the brackets.
/// Everything else stays as written, so the pattern's own escapes (`\d`,
/// `\\`) are not read as text codes.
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
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`index` is the offset of a one-byte backslash in `rest`, so `index + 1` is at \
              most `rest.len()`"
)]
fn parse_line(line: &str) -> Vec<TextSpan> {
    let mut spans = Vec::new();
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(index) = rest.find('\\') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        rest = match (after.chars().next(), FormatCode::bare(after)) {
            (Some('\\'), _) => {
                out.push('\\');
                &after[1..]
            }
            (_, Some((code, len))) => {
                push_text(&mut spans, &out);
                out.clear();
                spans.push(TextSpan::Format(code));
                &after[len..]
            }
            (Some(c), _) if DialogControl::from_escape(c).is_some() => {
                push_text(&mut spans, &out);
                out.clear();
                spans.extend(DialogControl::from_escape(c).map(TextSpan::Control));
                &after[c.len_utf8()..]
            }
            _ if after.starts_with("f+[") => match bracketed_arg(&after[2..]) {
                Some((arg, tail)) => {
                    push_text(&mut spans, &out);
                    out.clear();
                    spans.push(TextSpan::Format(FormatCode::FontSizeUp(atoi(arg))));
                    tail
                }
                None => {
                    out.push('\\');
                    after
                }
            },
            _ => match bracketed(after) {
                Some((name, arg, tail)) if BRACKETED_FORMATTING.contains(&name) => {
                    let span = LayoutCode::parse(name, arg)
                        .map(TextSpan::Code)
                        .or_else(|| TextSpan::image(name, arg))
                        .or_else(|| FormatCode::parse(name, arg).map(TextSpan::Format));
                    if let Some(span) = span {
                        push_text(&mut spans, &out);
                        out.clear();
                        spans.push(span);
                    }
                    tail
                }
                Some(("r", arg, tail)) => {
                    match arg.split_once(',') {
                        Some((base, ruby)) => {
                            push_text(&mut spans, &out);
                            out.clear();
                            spans.push(TextSpan::Ruby {
                                base: base.to_owned(),
                                ruby: ruby.to_owned(),
                            });
                        }
                        None => out.push_str(arg),
                    }
                    tail
                }
                _ => {
                    out.push('\\');
                    after
                }
            },
        };
    }
    out.push_str(rest);
    push_text(&mut spans, &out);
    spans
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
    fn compiled_text_holds_the_message_controls_as_markers() {
        let text = expand("Pro\\.fes\\!sor\\^\nnext \\r[jinsei,life]", |_, _| None);
        assert_eq!(
            text.compiled(),
            "Pro\u{1}\u{2}\u{e}fes\u{1}\u{2}\u{f}sor\u{1}\u{2}\u{10}\nnext jinsei"
        );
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
        // A ruby code without its ruby is its text; `\\.` stays text.
        let text = expand("\\r[kanji] \\\\.", |_, _| None);
        assert_eq!(
            text.lines[0].spans,
            [TextSpan::Text("kanji \\.".to_owned())]
        );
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
}
