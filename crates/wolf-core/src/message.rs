//! Message (command 101) text: header and control-code cleanup for display.
//!
//! WOLF message strings carry formatting escapes; the Sample Game's own
//! messages document them (`\f[n]` font size, `\font[n]` font, `\i[n]` icon,
//! `\r[base,ruby]` ruby text, `\c[n]` color, `\.` quarter-second wait, `\!`
//! wait for input, `\^` close without input, `\\` a literal backslash). Its
//! Base System also opens a message with an `@<number>` line naming a face
//! graphic. Value substitutions (`\v[n]`, `\self[n]`, `\s[n]`, ...) are
//! resolved by the caller ([`display_text_with`]).

/// The message as plain display text: `\r\n` read as `\n`, a leading
/// `@<digits>` face line removed, and formatting escapes stripped (ruby text
/// keeps its base). Substitutions and unknown escapes are kept as written.
pub fn display_text(raw: &str) -> String {
    display_text_with(raw, |_, _| None)
}

/// Like [`display_text`], with each other `\name[arg]` escape replaced by
/// `substitute(name, arg)` when that returns a value.
pub fn display_text_with(raw: &str, substitute: impl Fn(&str, &str) -> Option<String>) -> String {
    let text = raw.replace("\r\n", "\n");
    let body = match text.split_once('\n') {
        Some((first, rest)) if is_face_line(first) => rest,
        None if is_face_line(&text) => "",
        _ => text.as_str(),
    };
    strip_escapes(body, &substitute)
}

/// `@` followed by one or more ASCII digits and nothing else.
fn is_face_line(line: &str) -> bool {
    line.strip_prefix('@')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Escapes that take a bracketed argument and display nothing.
const BRACKETED_FORMATTING: [&str; 4] = ["font", "f", "i", "c"];
/// Single-character escapes that display nothing.
const BARE_FORMATTING: [char; 3] = ['.', '!', '^'];

fn strip_escapes(text: &str, substitute: &dyn Fn(&str, &str) -> Option<String>) -> String {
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
            _ => match bracketed(after) {
                Some((name, _, tail)) if BRACKETED_FORMATTING.contains(&name) => tail,
                Some(("r", arg, tail)) => {
                    out.push_str(arg.split_once(',').map_or(arg, |(base, _)| base));
                    tail
                }
                Some((name, arg, tail)) => match substitute(name, arg) {
                    Some(value) => {
                        out.push_str(&value);
                        tail
                    }
                    None => {
                        out.push('\\');
                        after
                    }
                },
                None => {
                    out.push('\\');
                    after
                }
            },
        };
    }
    out.push_str(rest);
    out
}

/// Splits `name[arg]tail` (ASCII-letter name) into its parts.
fn bracketed(text: &str) -> Option<(&str, &str, &str)> {
    let name_len = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (name, after) = text.split_at(name_len);
    let inner = after.strip_prefix('[')?;
    let (arg, tail) = inner.split_once(']')?;
    (!name.is_empty()).then_some((name, arg, tail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn strips_the_face_line() {
        // Sample Game, SampleMapA "Yuichi".
        assert_eq!(
            display_text("@3\nYuichi\n  Hey there, I am Yuichi!"),
            "Yuichi\n  Hey there, I am Yuichi!"
        );
        assert_eq!(display_text("@12"), "");
        // Not a face line: kept.
        for raw in ["@\nx", "@3a\nx", "Mail @3\nx"] {
            assert_eq!(display_text(raw), raw);
        }
        assert_eq!(display_text("Welcome!\r\nHi"), "Welcome!\nHi");
    }

    #[test]
    fn strips_formatting_escapes() {
        // Sample Game, SampleMapA "Goal Lady" and "Professor".
        assert_eq!(
            display_text("menu!\n\n\\f[10]* The Cancel button"),
            "menu!\n\n* The Cancel button"
        );
        assert_eq!(
            display_text("\\f[20]Pro\\.fes\\.sor\\. Rocks!\\.\\.\\^"),
            "Professor Rocks!"
        );
        assert_eq!(display_text("\\i[31]Book \\c[2]red"), "Book red");
        assert_eq!(display_text("Segoe UI → \\font[0]abc"), "Segoe UI → abc");
        assert_eq!(display_text("\\r[jinsei,life] x"), "jinsei x");
        assert_eq!(display_text("stop\\!here"), "stophere");
    }

    #[test]
    fn substitutes_values() {
        let lookup = |name: &str, arg: &str| match (name, arg) {
            ("self", "1") => Some("12".to_owned()),
            ("s", "0") => Some(String::new()),
            ("v", _) => Some(format!("V{arg}")),
            _ => None,
        };
        assert_eq!(
            display_text_with("@4\nAt Level \\self[1].", lookup),
            "At Level 12."
        );
        assert_eq!(display_text_with("[\\s[0]] \\v[7]", lookup), "[] V7");
        // Unresolved names stay; escaped backslashes are not substitutions.
        assert_eq!(
            display_text_with("\\self[2] \\\\v[1]", lookup),
            "\\self[2] \\v[1]"
        );
    }

    #[test]
    fn keeps_escaped_backslashes_and_substitutions() {
        assert_eq!(
            display_text("inserting \"\\\\i[31]Book\""),
            "inserting \"\\i[31]Book\""
        );
        assert_eq!(
            display_text("You entered \"\\s[0]\"!"),
            "You entered \"\\s[0]\"!"
        );
        assert_eq!(display_text("Level \\self[1]."), "Level \\self[1].");
        // Malformed escapes stay as written, including a trailing backslash.
        assert_eq!(display_text("\\f[10 x \\"), "\\f[10 x \\");
    }
}
