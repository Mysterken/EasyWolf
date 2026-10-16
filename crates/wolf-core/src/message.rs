//! Message (command 101) text: the face line and text codes.
//!
//! The Base System opens a message with an `@<number>` line naming a face
//! graphic; the rest goes through the shared text-code expander
//! ([`crate::text_codes`]), which resolves value codes through the caller
//! ([`display_text_with`]) and removes formatting codes. The window draws
//! the expanded lines ([`display_lines_with`]), icons included.

use crate::text_codes::{ExpandedText, expand};

/// The message as plain display text: `\r\n` read as `\n`, a leading
/// `@<digits>` face line removed, and formatting escapes stripped (ruby text
/// keeps its base). Substitutions and unknown escapes are kept as written.
pub fn display_text(raw: &str) -> String {
    display_text_with(raw, |_, _| None)
}

/// Like [`display_text`], with each value code `\name[arg]` replaced by
/// `substitute(name, arg)` when that returns a value.
pub fn display_text_with(raw: &str, substitute: impl Fn(&str, &str) -> Option<String>) -> String {
    display_lines_with(raw, substitute).plain()
}

/// Like [`display_text_with`], as expanded lines: the text with its layout
/// codes and icons ([`crate::text_codes::TextSpan`]).
pub fn display_lines_with(
    raw: &str,
    substitute: impl Fn(&str, &str) -> Option<String>,
) -> ExpandedText {
    let text = raw.replace("\r\n", "\n");
    let body = match text.split_once('\n') {
        Some((first, rest)) if is_face_line(first) => rest,
        None if is_face_line(&text) => "",
        _ => text.as_str(),
    };
    expand(body, substitute)
}

/// A message as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShownMessage {
    /// The plain text ([`display_text_with`]).
    pub text: String,
    /// The expanded lines ([`display_lines_with`]), for the window.
    pub lines: ExpandedText,
}

impl ShownMessage {
    /// `raw` as shown, its value codes resolved by `substitute`.
    pub fn new(raw: &str, substitute: impl Fn(&str, &str) -> Option<String>) -> Self {
        let lines = display_lines_with(raw, substitute);
        Self {
            text: lines.plain(),
            lines,
        }
    }
}

/// `@` followed by one or more ASCII digits and nothing else.
fn is_face_line(line: &str) -> bool {
    line.strip_prefix('@')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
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
