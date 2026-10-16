//! Message (command 101) text: the face line and text codes.
//!
//! The Base System opens a message with an `@<number>` line naming a face
//! graphic; the rest goes through the shared text-code expander
//! ([`crate::text_codes`]), which resolves value codes through the caller
//! ([`display_text_with`]) and removes formatting codes. The window draws
//! the expanded lines ([`display_lines_with`]), icons included.

use wolf_parsers::{WolfEncoding, encoded_len};

use crate::system_info::DEFAULT_MESSAGE_SPEED;
use crate::text_codes::{DialogControl, ExpandedText, InlineImage, TextSpan, expand};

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

/// How the message window's typewriter runs: system variable 9
/// "Message Speed (X chars/s)" as the window opened (read), and the encoding of the game's text, whose bytes it counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typewriter {
    pub speed: i32,
    pub encoding: WolfEncoding,
}

impl Default for Typewriter {
    /// System variable 9's start value, Shift-JIS.
    fn default() -> Self {
        Self {
            speed: DEFAULT_MESSAGE_SPEED,
            encoding: WolfEncoding::ShiftJis,
        }
    }
}

/// What the typewriter shows of a message: the first `chars` characters
/// (of its text and ruby bases, in order) and the first `images` icons and
/// images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reveal {
    pub chars: usize,
    pub images: usize,
}

/// The typewriter's cap on its position.
const MAX_POSITION: f64 = 50_000_000.0;
/// The frame step Game.exe multiplies the speed by (1 without
/// frame skipping).
const FRAME_STEP: f64 = 1.0;
/// Bytes of a marker without arguments: `0x01`, its length byte, its code
/// (`\.`, `\!`, `\^`, `\r`: `01 02 0e`, `01 02 0f`, `01 02 10`, `01 02 09`
/// in the table at `0xc2e000`).
const MARKER_BYTES: u32 = 3;
/// Bytes of a layout code or icon marker, provisional: the table's numeric
/// codes are `01 05 <code>` and three argument bytes (6 in all), but which
/// code each escape compiles to is not confirmed.
const NUMERIC_MARKER_BYTES: u32 = 6;

/// One piece of the compiled text, as the draw pass walks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// A character, `bytes` long in the game's encoding; a line break is a
    /// one-byte character drawing nothing.
    Char { bytes: u32, glyph: bool },
    /// A marker (`0x01 <length> <code> <arguments>`): a layout code, an
    /// image, a ruby's start or a message control.
    Marker {
        bytes: u32,
        image: bool,
        control: Option<DialogControl>,
    },
}

impl Piece {
    fn bytes(self) -> u32 {
        match self {
            Self::Char { bytes, .. } | Self::Marker { bytes, .. } => bytes,
        }
    }

    /// The typewriter units this piece takes, and the position it needs to
    /// be drawn, after `units` taken by the pieces before it.
    ///
    /// A character of `n` bytes is drawn once the position reaches its end
    /// less what the draw adds back for it, `max(0, n - 2)`: it takes `min(n, 2)` units. A marker's `0x01` is a
    /// one-byte character, then its code adds all its bytes back (`add, 3`, and each code its arguments'): it
    /// needs one unit more than the pieces before it and takes none.
    fn units(self, units: u64) -> (u64, u64) {
        match self {
            Self::Char { bytes, .. } => {
                let taken = u64::from(bytes.min(2));
                (units + taken, units + taken)
            }
            Self::Marker { .. } => (units + 1, units),
        }
    }

    /// The bytes the draw adds back when it reaches this piece.
    fn compensated(self) -> u32 {
        match self {
            Self::Char { bytes, .. } => bytes.saturating_sub(2),
            Self::Marker { bytes, .. } => bytes,
        }
    }
}

/// The pieces of `lines` in order.
fn pieces(lines: &ExpandedText, encoding: WolfEncoding) -> Vec<Piece> {
    let char_piece = |c: char| Piece::Char {
        bytes: u32::try_from(encoded_len(c, encoding)).unwrap_or(2),
        glyph: true,
    };
    let marker = |bytes: u32, image: bool, control: Option<DialogControl>| Piece::Marker {
        bytes,
        image,
        control,
    };
    let mut pieces = Vec::new();
    for (index, line) in lines.lines.iter().enumerate() {
        if index > 0 {
            pieces.push(Piece::Char {
                bytes: 1,
                glyph: false,
            });
        }
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => pieces.extend(text.chars().map(char_piece)),
                // Provisional: the ruby's start is a marker and its base
                // goes on as text; the ruby's own text takes nothing.
                TextSpan::Ruby { base, .. } => {
                    pieces.push(marker(MARKER_BYTES, false, None));
                    pieces.extend(base.chars().map(char_piece));
                }
                TextSpan::Code(_) => pieces.push(marker(NUMERIC_MARKER_BYTES, false, None)),
                TextSpan::Image(InlineImage::Icon(_)) => {
                    pieces.push(marker(NUMERIC_MARKER_BYTES, true, None));
                }
                TextSpan::Image(InlineImage::File(path)) => {
                    let path = path
                        .chars()
                        .map(|c| encoded_len(c, encoding))
                        .sum::<usize>();
                    let bytes = MARKER_BYTES.saturating_add(u32::try_from(path).unwrap_or(0));
                    pieces.push(marker(bytes, true, None));
                }
                TextSpan::Control(control) => {
                    pieces.push(marker(MARKER_BYTES, false, Some(*control)));
                }
            }
        }
    }
    pieces
}

/// A message as the window shows it (Game.exe's message window: update, draw, codes ).
///
/// Each frame the update moves the typewriter's position on by `speed ×
/// step / 30` (at most 50,000,000), unless a `\!` or a `\.`
/// holds it; then the draw shows the pieces the position has reached
/// ([`Piece::units`]: two units for a double-byte character, one for a
/// single-byte one, none for a code). The draw runs a control once when it
/// reaches it: `\.` holds the text after it for 16 frames, counted down
/// after the check (17 frames), `\!` until the
/// confirm or cancel key, and `\^` closes the window without
/// a key once all is shown.
///
/// The text is all shown when the position and the bytes the last draw
/// added back reach the compiled text's size, so a
/// fast message counts as shown while a `\.` still holds the end of it.
/// The confirm or cancel key then closes it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShownMessage {
    /// The plain text ([`display_text_with`]).
    pub text: String,
    /// The expanded lines ([`display_lines_with`]), for the window.
    pub lines: ExpandedText,
    pieces: Vec<Piece>,
    /// The compiled text's size in bytes.
    size: u64,
    /// `speed / 30`.
    step: f64,
    /// The typewriter's position.
    position: f64,
    /// The bytes the last draw added back.
    compensated: u64,
    /// What the last draw showed.
    reveal: Reveal,
    /// `\.`'s frames left and the piece of the last one run.
    wait: i32,
    waited_at: Option<usize>,
    /// `\!` holds the text; the piece of the last one run.
    confirm: bool,
    confirmed_at: Option<usize>,
    /// `\^` was reached.
    dismiss: bool,
    /// The continue icon shows: from a `\!` or from when all
    /// is shown, until the window closes.
    icon: bool,
}

impl ShownMessage {
    /// `raw` as shown, its value codes resolved by `substitute`, before
    /// its first frame: nothing shows yet.
    pub fn new(
        raw: &str,
        substitute: impl Fn(&str, &str) -> Option<String>,
        typewriter: Typewriter,
    ) -> Self {
        let lines = display_lines_with(raw, substitute);
        let pieces = pieces(&lines, typewriter.encoding);
        let size = pieces.iter().map(|piece| u64::from(piece.bytes())).sum();
        let mut message = Self {
            text: lines.plain(),
            lines,
            pieces,
            size,
            step: f64::from(typewriter.speed) * FRAME_STEP / 30.0,
            ..Self::default()
        };
        message.draw();
        message
    }

    /// One frame of the window: its update, `pressed` the
    /// confirm or cancel key, then its draw. True when the window closes.
    pub fn update(&mut self, pressed: bool) -> bool {
        if !self.confirm && self.wait <= 0 {
            self.position = (self.position + self.step).min(MAX_POSITION);
        }
        if self.wait >= 1 {
            self.wait -= 1;
        }
        if self.confirm {
            self.icon = true;
            if pressed {
                self.confirm = false;
            }
        } else if self.is_complete() {
            self.icon = true;
            if pressed || self.dismiss {
                return true;
            }
        }
        self.draw();
        false
    }

    /// The draw pass: what the position has reached, up to a held control,
    /// running the controls it reaches.
    fn draw(&mut self) {
        #[allow(clippy::cast_possible_truncation)]
        let position = self.position.trunc() as i64;
        let mut units = 0;
        let mut compensated = 0;
        let mut reveal = Reveal::default();
        for (index, &piece) in self.pieces.iter().enumerate() {
            // a `\.` holds what follows it;: so
            // does a `\!`.
            let held = |at: Option<usize>| at.is_some_and(|at| index > at);
            if self.wait > 0 && held(self.waited_at) {
                break;
            }
            let (needed, after) = piece.units(units);
            if i64::try_from(needed).unwrap_or(i64::MAX) > position {
                break;
            }
            if self.confirm && held(self.confirmed_at) {
                break;
            }
            units = after;
            compensated += u64::from(piece.compensated());
            match piece {
                Piece::Char { glyph, .. } => reveal.chars += usize::from(glyph),
                Piece::Marker { image, control, .. } => {
                    reveal.images += usize::from(image);
                    match control {
                        Some(DialogControl::WaitFrames(frames))
                            if self.waited_at.is_none_or(|at| index > at) =>
                        {
                            self.wait = i32::try_from(frames).unwrap_or(i32::MAX);
                            self.waited_at = Some(index);
                        }
                        Some(DialogControl::WaitConfirm)
                            if self.confirmed_at.is_none_or(|at| index > at) =>
                        {
                            self.confirm = true;
                            self.confirmed_at = Some(index);
                        }
                        Some(DialogControl::InstantDismiss) => self.dismiss = true,
                        _ => {}
                    }
                }
            }
        }
        self.compensated = compensated;
        self.reveal = reveal;
    }

    /// Everything is shown: the position and the bytes the last draw added
    /// back reach the text's size.
    pub fn is_complete(&self) -> bool {
        #[allow(clippy::cast_possible_truncation)]
        let position = self.position.trunc() as i64;
        let size = i64::try_from(self.size).unwrap_or(i64::MAX);
        let compensated = i64::try_from(self.compensated).unwrap_or(i64::MAX);
        position.saturating_add(compensated) >= size
    }

    /// The continue icon shows.
    pub fn shows_continue_icon(&self) -> bool {
        self.icon
    }

    /// What the window shows of the text.
    pub fn reveal(&self) -> Reveal {
        self.reveal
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

    /// The Sample Game's message speed (system variable 9, set by its Base
    /// System) and its UTF-8 text.
    const SAMPLE: Typewriter = Typewriter {
        speed: 500,
        encoding: WolfEncoding::Utf8,
    };

    fn shown(raw: &str, typewriter: Typewriter) -> ShownMessage {
        ShownMessage::new(raw, |_, _| None, typewriter)
    }

    /// The characters shown after each frame of `message` without input,
    /// until it closes (at most `limit` frames); the frame it closed on.
    fn chars_per_frame(message: &mut ShownMessage, limit: usize) -> (Vec<usize>, Option<usize>) {
        let mut chars = vec![message.reveal().chars];
        for frame in 1..=limit {
            if message.update(false) {
                return (chars, Some(frame));
            }
            chars.push(message.reveal().chars);
        }
        (chars, None)
    }

    #[test]
    fn the_typewriter_counts_bytes_at_the_message_speed() {
        // 120 / 30 = 4 bytes a frame: "Hello" takes two frames.
        let mut hello = shown("Hello", Typewriter::default());
        assert_eq!(hello.reveal(), Reveal::default(), "nothing before a frame");
        let (chars, closed) = chars_per_frame(&mut hello, 3);
        assert_eq!((chars, closed), (vec![0, 4, 5, 5], None));
        assert!(hello.is_complete() && hello.shows_continue_icon());
        // Double-byte characters take two units: three a frame at speed
        // 180; a UTF-8 three-byte character takes two too.
        let fast = Typewriter {
            speed: 180,
            ..Typewriter::default()
        };
        let (chars, _) = chars_per_frame(&mut shown("あいう", fast), 2);
        assert_eq!(chars, [0, 3, 3]);
        let utf8 = Typewriter {
            speed: 120,
            encoding: WolfEncoding::Utf8,
        };
        let mut kana = shown("あいう", utf8);
        let (chars, _) = chars_per_frame(&mut kana, 2);
        assert_eq!(chars, [0, 2, 3]);
        // A line break takes one unit; codes and icons take none.
        let (chars, _) = chars_per_frame(&mut shown("ab\ncd", Typewriter::default()), 2);
        assert_eq!(chars, [0, 3, 4]);
        // A code is reached one unit after what comes before it; it takes
        // none itself.
        let reveal = |raw: &str| {
            let mut message = shown(raw, Typewriter::default());
            message.update(false);
            message.reveal()
        };
        assert_eq!(
            reveal("\\f[9]abc\\i[1]d"),
            Reveal {
                chars: 4,
                images: 1
            }
        );
        assert_eq!(
            reveal("abcd\\i[1]"),
            Reveal {
                chars: 4,
                images: 0
            }
        );
    }

    #[test]
    fn dots_hold_the_text_and_carets_close_without_a_key() {
        // SampleMapA "Professor" (event 7 lines 52..55) at the Sample
        // Game's speed, 16.7 units a frame.
        let mut message = shown("\\f[20]Pro\\.fes\\.sor\\. Rocks!\\.\\.\\^", SAMPLE);
        assert_eq!(message.text, "Professor Rocks!");
        let (chars, closed) = chars_per_frame(&mut message, 200);
        let first = |n: usize| chars.iter().position(|&c| c == n);
        // Each `\\.` holds what follows for 16 more frames.
        assert_eq!(
            [first(3), first(6), first(9), first(16)],
            [Some(1), Some(17), Some(33), Some(49)]
        );
        // Frame 50 moves the position on: with the bytes the draws added
        // back, it reaches the text's size, and all counts as shown though
        // two `\\.` are left to run; `\\^` closes the window on frame 83.
        assert_eq!(closed, Some(83));
        let mut message = shown("\\f[20]Pro\\.fes\\.sor\\. Rocks!\\.\\.\\^", SAMPLE);
        for _ in 0..49 {
            message.update(false);
        }
        assert!(!message.shows_continue_icon());
        message.update(false);
        assert!(message.is_complete() && message.shows_continue_icon());
        assert!(message.update(true), "a key closes it already");
    }

    #[test]
    fn bangs_wait_for_confirm_or_cancel() {
        let mut message = shown("Wait\\!for it", Typewriter::default());
        assert!(!message.update(false));
        assert_eq!(message.reveal().chars, 4);
        assert!(!message.update(false), "the `\\!` is reached");
        for _ in 0..30 {
            assert!(!message.update(false));
        }
        assert_eq!(message.reveal().chars, 4, "held");
        assert!(message.shows_continue_icon());
        // The press goes on with the text (from where the position was),
        // and is spent on it; the icon stays until the window closes.
        assert!(!message.update(true));
        assert_eq!(message.reveal().chars, 8);
        assert!(!message.update(false));
        assert_eq!(message.reveal().chars, 10);
        assert!(message.is_complete() && message.shows_continue_icon());
        assert!(message.update(true), "the next press closes it");
        // An empty message is complete on its first frame.
        let mut empty = shown("", Typewriter::default());
        assert!(!empty.update(false));
        assert!(empty.update(true));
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
