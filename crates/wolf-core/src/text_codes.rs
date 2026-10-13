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
//! - formatting codes, which display nothing: `\f[n]` font size, `\m[n]` line
//!   size, `\c[n]` color, `\font[n]`, `\-[n]` letter spacing, `\mx[n]`,
//!   `\my[n]` shifts, `\ax[n]`, `\ay[n]` positions, `\sp[n]` speed,
//!   `\space[n]` line height, `\i[n]` / `\iS[n]` icons, `\img[..]` /
//!   `\imgS[..]` images, `\E` / `\N` borders, `\A+` / `\A-` anti-aliasing,
//!   and the display controls `\!`, `\.`, `\^`, `\>`, `\<`;
//! - `\r[base,ruby]` shows its base; `\\` is a backslash;
//! - `<L>`, `<C>`, `<R>` align the text after them (kept as
//!   [`ExpandedText`] line alignment).
//!
//! Escapes not in the list, and value codes the caller cannot resolve, stay
//! as written.

/// Value codes, resolved by the caller.
const VALUE_CODES: [&str; 9] = [
    "v", "s", "sys", "sysS", "self", "cself", "udb", "cdb", "sdb",
];
/// Escapes that take a bracketed argument and display nothing.
const BRACKETED_FORMATTING: [&str; 15] = [
    "f", "m", "c", "font", "-", "mx", "my", "ax", "ay", "sp", "space", "i", "iS", "img", "imgS",
];
/// Single-character escapes that display nothing.
const BARE_FORMATTING: [char; 7] = ['.', '!', '^', '>', '<', 'E', 'N'];
/// Passes resolving nested value codes, innermost first.
const MAX_VALUE_PASSES: usize = 16;

/// Horizontal alignment of a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// One line of expanded text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLine {
    pub text: String,
    pub align: Align,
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
/// removed, and alignment tags become line alignment.
///
/// An alignment tag applies from its line on, until the next tag
/// (provisional: the Sample Game puts each tag at the start of the line it
/// aligns).
pub fn expand(raw: &str, value: impl Fn(&str, &str) -> Option<String>) -> ExpandedText {
    let text = expand_values(&raw.replace("\r\n", "\n"), value);
    let mut lines = Vec::new();
    let mut align = Align::Left;
    for line in strip_formatting(&text).split('\n') {
        let mut out = String::with_capacity(line.len());
        let mut line_align = None;
        let mut rest = line;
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
                    line_align.get_or_insert(tag_align);
                    align = tag_align;
                    &tail[tag.len()..]
                }
                None => {
                    out.push('<');
                    &tail[1..]
                }
            };
        }
        out.push_str(rest);
        lines.push(TextLine {
            text: out,
            align: line_align.unwrap_or(align),
        });
    }
    ExpandedText { lines }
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

fn strip_formatting(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('\\') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        rest = match after.chars().next() {
            Some('\\') => {
                out.push('\\');
                &after[1..]
            }
            Some(c) if BARE_FORMATTING.contains(&c) => &after[c.len_utf8()..],
            Some('A') if after[1..].starts_with(['+', '-']) => &after[2..],
            _ => match bracketed(after) {
                Some((name, _, tail)) if BRACKETED_FORMATTING.contains(&name) => tail,
                Some(("r", arg, tail)) => {
                    out.push_str(arg.split_once(',').map_or(arg, |(base, _)| base));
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
    out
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
                align: Align::Center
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
    fn values_containing_codes_are_expanded() {
        let value = |name: &str, _: &str| (name == "s").then(|| "\\c[2]red".to_owned());
        assert_eq!(expand("\\s[0]!", value).plain(), "red!");
    }
}
