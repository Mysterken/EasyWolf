//! Message (command 101) text: the face line and text codes.
//!
//! The Base System opens a message with an `@<number>` line naming a face
//! graphic; the rest goes through the shared text-code expander
//! ([`crate::text_codes`]), which resolves value codes through the caller
//! ([`display_text_with`]) and removes formatting codes. The window draws
//! the expanded lines ([`display_lines_with`]), icons included.

use crate::text_codes::{DialogControl, ExpandedText, TextSpan, expand};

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
///
/// Its display stops at the message controls (Game.exe's message window
/// update and code dispatcher ): at `\.` for
/// 16 frames, at `\!` until the confirm key, which the press is spent on;
/// `\^` closes the window without a key once everything is shown. The
/// text between them is shown at once: Game.exe's typewriter (system
/// variable 9 "Message Speed (X chars/s)", `speed × step / 30` added to the
/// position each frame) is not modelled, as its unit was not
/// confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShownMessage {
    /// The plain text ([`display_text_with`]).
    pub text: String,
    /// The expanded lines ([`display_lines_with`]), for the window.
    pub lines: ExpandedText,
    /// The message controls of `lines`, in order.
    controls: Vec<DialogControl>,
    /// Controls the display has gone past: it shows the text before
    /// control `passed` (all of it once past the last).
    passed: usize,
    /// The display holds at control `passed` (`\.` or `\!`).
    holding: bool,
    /// `\.`'s frames left.
    wait: u32,
    /// `\!` waits for the key.
    confirm: bool,
    /// `\^` was shown.
    dismiss: bool,
}

impl ShownMessage {
    /// `raw` as shown, its value codes resolved by `substitute`; the display
    /// runs to its first wait.
    pub fn new(raw: &str, substitute: impl Fn(&str, &str) -> Option<String>) -> Self {
        let lines = display_lines_with(raw, substitute);
        let controls = lines
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .filter_map(|span| match span {
                TextSpan::Control(control) => Some(*control),
                _ => None,
            })
            .collect();
        let mut message = Self {
            text: lines.plain(),
            lines,
            controls,
            ..Self::default()
        };
        message.show_on();
        message
    }

    /// The display goes on unless held: past the control it held at, then
    /// through the text and `\^`s to the next wait.
    fn show_on(&mut self) {
        if self.holding {
            if self.wait > 0 || self.confirm {
                return;
            }
            self.holding = false;
            self.passed += 1;
        }
        while let Some(&control) = self.controls.get(self.passed) {
            match control {
                DialogControl::InstantDismiss => {
                    self.dismiss = true;
                    self.passed += 1;
                }
                DialogControl::WaitFrames(frames) => {
                    self.wait = frames;
                    self.holding = true;
                    return;
                }
                DialogControl::WaitConfirm => {
                    self.confirm = true;
                    self.holding = true;
                    return;
                }
            }
        }
    }

    /// One frame of the window, `pressed` the confirm key.
    /// True when the window closes: the confirm key once everything is
    /// shown, or after a `\^` without it.
    ///
    /// As in Game.exe, a wait is checked before it counts down (
    /// then), and the draw after the update sets it, so `\.` holds the text after it for 17 frames; `\^` is
    /// seen by that draw too, so it closes the window on the
    /// frame after it is reached.
    pub fn update(&mut self, pressed: bool) -> bool {
        let dismiss = self.dismiss;
        let waiting = self.wait > 0;
        self.wait = self.wait.saturating_sub(1);
        if !waiting {
            self.show_on();
        }
        if self.confirm {
            if pressed {
                self.confirm = false;
            }
            return false;
        }
        self.is_complete() && (pressed || dismiss)
    }

    /// Everything is shown.
    pub fn is_complete(&self) -> bool {
        !self.holding && self.passed >= self.controls.len()
    }

    /// The window waits for the confirm key, at a `\!` or at the end: the
    /// continue icon shows.
    pub fn waits_for_key(&self) -> bool {
        self.confirm || self.is_complete()
    }

    /// How many message controls of `lines` the window shows the text
    /// past (the text before control `n` shows), or `None` for all of it.
    pub fn shown_controls(&self) -> Option<usize> {
        (!self.is_complete()).then_some(self.passed)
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

    /// Frames of `message` until it closes without input (at most
    /// `limit`), with the controls shown past each frame.
    fn shown_per_frame(message: &mut ShownMessage, limit: usize) -> Vec<Option<usize>> {
        let mut frames = vec![message.shown_controls()];
        for _ in 0..limit {
            if message.update(false) {
                break;
            }
            frames.push(message.shown_controls());
        }
        frames
    }

    #[test]
    fn dots_wait_sixteen_frames_and_carets_close_without_a_key() {
        // SampleMapA "Professor" (event 7 lines 52..55).
        let mut message =
            ShownMessage::new("\\f[20]Pro\\.fes\\.sor\\. Rocks!\\.\\.\\^", |_, _| None);
        assert_eq!(message.text, "Professor Rocks!");
        assert_eq!(message.shown_controls(), Some(0), "\"Pro\" first");
        assert!(!message.waits_for_key());
        let frames = shown_per_frame(&mut message, 200);
        // Five waits of 17 frames, then `\^` closes the window the frame
        // after it is reached, with no key.
        let at = |n: usize| frames.iter().position(|&f| f == Some(n));
        assert_eq!(
            [at(1), at(2), at(3), at(4)],
            [Some(17), Some(34), Some(51), Some(68)]
        );
        assert_eq!(frames.len(), 86);
        assert_eq!(frames.last(), Some(&None), "all shown");
    }

    #[test]
    fn bangs_wait_for_the_confirm_key() {
        let mut message = ShownMessage::new("Wait\\!for it", |_, _| None);
        assert_eq!(message.shown_controls(), Some(0));
        assert!(message.waits_for_key(), "the continue icon shows");
        for _ in 0..30 {
            assert!(!message.update(false));
        }
        assert_eq!(message.shown_controls(), Some(0), "held");
        // The press goes on with the text, and is spent on it.
        assert!(!message.update(true));
        assert!(!message.update(false));
        assert_eq!(message.shown_controls(), None);
        assert!(message.waits_for_key());
        assert!(message.update(true), "the next press closes it");
        // Without controls the window is complete at once.
        let mut plain = ShownMessage::new("Hello", |_, _| None);
        assert_eq!(plain.shown_controls(), None);
        assert!(!plain.update(false));
        assert!(plain.update(true));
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
