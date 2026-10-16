//! Text codes: the `\name[arg]` escapes and `<C>`-style tags in message,
//! choice and text-picture strings.
//!
//! The editor's "Special Character List" (`Editor.Lang.dll`) documents them;
//! every one the Sample Game uses is handled here:
//!
//! - value codes, replaced by what they name (resolved by the caller, see
//!   [`expand`]): `\v[n]`, `\s[n]`, `\sys[n]`, `\sysS[n]`, `\self[n]`,
//!   `\cself[n]`, `\udb[a:b:c]`, `\cdb[a:b:c]`, `\sdb[a:b:c]`. They nest:
//!   `\f[\cself[18]]` resolves `\cself[18]` first;
//! - formatting codes, which display no text: `\f[n]` font size, `\m[n]`
//!   line size, `\c[n]` color, `\font[n]`, `\-[n]` letter spacing, `\mx[n]`,
//!   `\my[n]` shifts, `\ax[n]`, `\ay[n]` positions, `\sp[n]` speed,
//!   `\space[n]` line height, `\isize[n]` icon size, `\E` / `\N` borders,
//!   `\A+` / `\A-` anti-aliasing, and the display controls `\>`, `\<`;
//! - the message controls `\.` (wait 16 frames), `\!` (wait for a key) and
//!   `\^` (close without one), kept as [`TextSpan::Control`];
//! - `\i[n]` / `\iS[n]` show icon `n` and `\img[path]` / `\imgS[path]` the
//!   image `path` (kept as [`TextSpan::Image`]);
//! - `\r[base,ruby]` shows its base, kept with its ruby as
//!   [`TextSpan::Ruby`] (the ruby is not drawn yet); `\\` is a backslash;
//! - `<L>`, `<C>`, `<R>` align the text after them (kept as
//!   [`ExpandedText`] line alignment).
//!
//! The codes that place text, `\f`, `\m`, `\-`, `\space`, `\ax`, `\ay`,
//! `\mx`, `\my` and `\isize`, are also kept in order among each line's
//! [`TextSpan`]s for the renderer's layout, with the icons and images.
//!
//! Escapes not in the list, and value codes the caller cannot resolve, stay
//! as written.

use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Value codes, resolved by the caller.
const VALUE_CODES: [&str; 9] = [
    "v", "s", "sys", "sysS", "self", "cself", "udb", "cdb", "sdb",
];
/// Escapes that take a bracketed argument and display nothing.
const BRACKETED_FORMATTING: [&str; 16] = [
    "f", "m", "c", "font", "-", "mx", "my", "ax", "ay", "sp", "space", "i", "iS", "isize", "img",
    "imgS",
];
/// Single-character escapes that display nothing.
const BARE_FORMATTING: [char; 4] = ['>', '<', 'E', 'N'];
/// `\.`'s wait.
pub const DOT_WAIT_FRAMES: u32 = 16;
/// Passes resolving nested value codes, innermost first.
const MAX_VALUE_PASSES: usize = 16;
/// Game.exe stores pen positions and moves biased by 5000 in `0..=10000`
/// (encoder), so they reach ±5000.
const MAX_PEN_OFFSET: i32 = 5000;
/// The largest icon number Game.exe draws (the editor's list
/// gives `0` to `9999`).
pub const MAX_ICON_ID: u32 = 9999;

/// Horizontal alignment of a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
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
    /// `\img[path]` / `\imgS[path]`: the image `path` under `Data`. Game.exe also reads cut and division tags in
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
    Text(String),
    Code(LayoutCode),
    Image(InlineImage),
    /// A message control: no text, no width.
    Control(DialogControl),
    /// `\r[base,ruby]`: `base`, with `ruby` over it.
    Ruby {
        base: String,
        ruby: String,
    },
}

/// What a message control does when the message's display reaches it
/// (Game.exe's code dispatcher ).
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
    pub lines: Vec<TextLine>,
}

impl ExpandedText {
    /// The lines joined with `\n`, alignment dropped.
    pub fn plain(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|l| l.text.as_str()).collect();
        lines.join("\n")
    }
}

/// Expands `raw`: `\r\n` is read as `\n`, value codes are replaced by
/// `value(name, arg)` where that returns a value, formatting codes are
/// removed from the text (layout codes are kept as [`TextSpan`]s), and
/// alignment tags become line alignment.
///
/// An alignment tag applies from its line on, until the next tag: Game.exe
/// keeps the alignment across line breaks (sets it once per text).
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
                    let (text, tag) = take_alignment_tags(&text);
                    if let Some(tag) = tag {
                        line_align.get_or_insert(tag.0);
                        align = tag.1;
                    }
                    push_text(&mut spans, &text);
                }
                code => spans.push(code),
            }
        }
        let text = spans
            .iter()
            .filter_map(|span| match span {
                TextSpan::Text(text) | TextSpan::Ruby { base: text, .. } => Some(text.as_str()),
                TextSpan::Code(_) | TextSpan::Image(_) | TextSpan::Control(_) => None,
            })
            .collect();
        lines.push(TextLine {
            text,
            align: line_align.unwrap_or(align),
            spans,
        });
    }
    ExpandedText { lines }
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

/// `text` without its `<L>`, `<C>`, `<R>` tags, with the first and the last
/// tag found.
fn take_alignment_tags(text: &str) -> (String, Option<(Align, Align)>) {
    let mut out = String::with_capacity(text.len());
    let mut found: Option<(Align, Align)> = None;
    let mut rest = text;
    while let Some(index) = rest.find('<') {
        out.push_str(&rest[..index]);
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
                let first = found.map_or(tag_align, |(first, _)| first);
                found = Some((first, tag_align));
                &tail[tag.len()..]
            }
            None => {
                out.push('<');
                &tail[1..]
            }
        };
    }
    out.push_str(rest);
    (out, found)
}

/// `raw` with its value codes replaced by `value(name, arg)` where that
/// returns a value; formatting codes, tags and `\\` stay as written.
///
/// Command 122 stores a literal string this way: Game.exe's handler runs it through the value-code expander before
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
    let mut spans = Vec::new();
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(index) = rest.find('\\') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        rest = match after.chars().next() {
            Some('\\') => {
                out.push('\\');
                &after[1..]
            }
            Some(c) if BARE_FORMATTING.contains(&c) => &after[c.len_utf8()..],
            Some(c) if DialogControl::from_escape(c).is_some() => {
                push_text(&mut spans, &out);
                out.clear();
                spans.extend(DialogControl::from_escape(c).map(TextSpan::Control));
                &after[c.len_utf8()..]
            }
            Some('A') if after[1..].starts_with(['+', '-']) => &after[2..],
            _ => match bracketed(after) {
                Some((name, arg, tail)) if BRACKETED_FORMATTING.contains(&name) => {
                    let span = LayoutCode::parse(name, arg)
                        .map(TextSpan::Code)
                        .or_else(|| TextSpan::image(name, arg));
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
fn bracketed(text: &str) -> Option<(&str, &str, &str)> {
    let name_len = if text.starts_with('-') {
        1
    } else {
        text.bytes().take_while(u8::is_ascii_alphabetic).count()
    };
    let (name, after) = text.split_at(name_len);
    let inner = after.strip_prefix('[')?;
    let mut depth = 0usize;
    for (index, c) in inner.char_indices() {
        match c {
            '[' => depth += 1,
            ']' if depth == 0 => {
                return (!name.is_empty()).then(|| (name, &inner[..index], &inner[index + 1..]));
            }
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
            ("sys", n) => format!("Sys{n}"),
            ("cdb", "18:15:0") => "DB".to_owned(),
            _ => return None,
        })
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
                        text_span("HP"),
                        TextSpan::Code(PenX(42))
                    ],
                },
                TextLine {
                    text: "0".to_owned(),
                    align: Align::Right,
                    spans: [LetterSpacing(1), FontSize(8), PenY(0), MoveY(-2)]
                        .map(TextSpan::Code)
                        .into_iter()
                        .chain([text_span("0"), TextSpan::Code(MoveY(2))])
                        .collect(),
                },
            ]
        );
        // Other formatting codes drop out without splitting the text.
        let line = &expand("a\\c[2]b\\mx[3]\\font[1]c", values).lines[0];
        assert_eq!(
            line.spans,
            [text_span("ab"), TextSpan::Code(MoveX(3)), text_span("c")]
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
}
