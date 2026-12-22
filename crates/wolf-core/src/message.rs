//! Message (command 101) text: the face line and text codes.
//!
//! The Base System opens a message with an `@<number>` line naming a face
//! graphic; the rest goes through the shared text-code expander
//! ([`crate::text_codes`]), which resolves value codes through the caller
//! ([`display_text_with`]) and removes formatting codes. The window draws
//! the expanded lines ([`display_lines_with`]), icons included.

use std::collections::BTreeMap;

use wolf_parsers::{WolfEncoding, encoded_len};

use crate::audio::{SoundEffect, message_sound};
use crate::compat::InlineSpeedOvershoot;
use crate::system_info::DEFAULT_MESSAGE_SPEED;
use crate::text_codes::{
    DialogControl, ExpandedText, FormatCode, InlineImage, LayoutCode, TextSpan, expand,
};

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
    expand(&message_body(raw), substitute)
}

/// `raw` with `\r\n` read as `\n` and a leading `@<digits>` face line
/// removed: the text Game.exe wraps in the message prefix and suffix (system
/// strings 26 and 27) before it compiles the text codes.
pub fn message_body(raw: &str) -> String {
    let text = raw.replace("\r\n", "\n");
    match text.split_once('\n') {
        Some((first, rest)) if is_face_line(first) => rest.to_owned(),
        None if is_face_line(&text) => String::new(),
        _ => text,
    }
}

/// How the message window's typewriter runs: system variable 9
/// "Message Speed (X chars/s)" as the window opened,
/// and the encoding of the game's text, whose bytes it counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typewriter {
    /// Characters per second the typewriter shows (system variable 9).
    pub speed: i32,
    /// The encoding of the game's text, whose bytes the typewriter counts.
    pub encoding: WolfEncoding,
    /// Game.exe's frame step (`60 / fps`, 1 at 60 frames a
    /// second): the position advances `step × speed / 30` a frame and a
    /// `\.` counts down by it.
    pub frame_step: u32,
    /// Frames the window waits after it opens before it types: system variable 10 "Message
    /// Wait" as the window opened. A v2.01 `Game.exe` copies it into the window's
    /// counter when the window opens, and while the counter is above 0 the update
    /// only counts it down (no typing, no key read). It is the time a game has to place a window
    /// of its own (a v2.01 game draws one as pictures and sets 7).
    pub open_delay: u32,
}

impl Default for Typewriter {
    /// System variable 9's start value, Shift-JIS.
    fn default() -> Self {
        Self {
            speed: DEFAULT_MESSAGE_SPEED,
            encoding: WolfEncoding::ShiftJis,
            frame_step: 1,
            open_delay: 0,
        }
    }
}

/// What the typewriter shows of a message: the first `chars` characters
/// (of its text and ruby bases, in order) and the first `images` icons and
/// images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reveal {
    /// Number of characters (of the text and ruby bases) shown.
    pub chars: usize,
    /// Number of icons and inline images shown.
    pub images: usize,
}

/// The typewriter's cap on its position.
const MAX_POSITION: f64 = 50_000_000.0;
/// Bytes of a marker without arguments: `0x01`, its length byte, its code
/// (`\.`, `\!`, `\^`, `\r[`: `01 02 0e`, `01 02 0f`, `01 02 10`, `01 02 09`
/// in Game.exe's marker table).
const MARKER_BYTES: u32 = 3;
/// Bytes of a marker with three argument bytes (`01 05 <code>`, 6 in all):
/// `\f`, `\m`, `\i`, `\iS`, `\mx`, `\my`, `\ax`, `\ay`, ....
const NUMERIC_MARKER_BYTES: u32 = 6;
/// `\c` and `\sp`, with four argument bytes (`01 06 02`,
/// `01 06 0c`; the decoder replaces 7 bytes).
const WIDE_MARKER_BYTES: u32 = 7;
/// `\-` (`01 03 07`, one argument byte).
const SPACING_MARKER_BYTES: u32 = 4;
/// `\font` and `\space` (`01 04 11`, `01 04 12`, two argument bytes).
const SHORT_MARKER_BYTES: u32 = 5;
/// What `\se[`, `\img[` and `\imgS[` add to their text's bytes: the 3-byte
/// prefix (`01 02 2a`, `01 02 17`, `01 02 22`) and the
/// closing `]`.
const TEXT_MARKER_BYTES: u32 = 4;

/// The bytes of the marker a layout code compiles to.
fn layout_marker_bytes(code: LayoutCode) -> u32 {
    match code {
        LayoutCode::LetterSpacing(_) => SPACING_MARKER_BYTES,
        LayoutCode::LineSpacing(_) => SHORT_MARKER_BYTES,
        LayoutCode::FontSize(_)
        | LayoutCode::LineSize(_)
        | LayoutCode::PenX(_)
        | LayoutCode::PenY(_)
        | LayoutCode::MoveX(_)
        | LayoutCode::MoveY(_)
        | LayoutCode::IconSize(_) => NUMERIC_MARKER_BYTES,
    }
}

/// The bytes of the marker a formatting code compiles to;
/// `\se`'s are its file's and [`TEXT_MARKER_BYTES`] (Game.exe adds each
/// byte up to the `]`).
fn format_marker_bytes(code: &FormatCode, text_bytes: impl Fn(&str) -> u32) -> u32 {
    match code {
        FormatCode::Border(_)
        | FormatCode::Instant(_)
        | FormatCode::AntiAlias(_)
        | FormatCode::Shadow(_)
        | FormatCode::Align(_) => MARKER_BYTES,
        FormatCode::Font(_) => SHORT_MARKER_BYTES,
        FormatCode::Sound(file) => TEXT_MARKER_BYTES.saturating_add(text_bytes(file)),
        FormatCode::Color(_) | FormatCode::Speed(_) => WIDE_MARKER_BYTES,
        FormatCode::RubyColor(_)
        | FormatCode::RubyFontSize(_)
        | FormatCode::FontSizeUp(_)
        | FormatCode::BorderWidth(_)
        | FormatCode::BorderColor(_)
        | FormatCode::ShadowColor(_)
        | FormatCode::LineStartX(_) => NUMERIC_MARKER_BYTES,
    }
}

/// One piece of the compiled text, as the draw pass walks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// A character, `bytes` long in the game's encoding; a line break is a
    /// one-byte character drawing nothing.
    Char { bytes: u32, glyph: bool },
    /// A marker (`0x01 <length> <code> <arguments>`): a layout code, an
    /// image, a sound (its index in [`ShownMessage`]'s sounds), a ruby's
    /// start or a message control.
    Marker {
        bytes: u32,
        image: bool,
        sound: Option<usize>,
        control: Option<DialogControl>,
        /// `\>` (`Some(true)`) or `\<` (`Some(false)`): the draw shows
        /// the pieces after it at once, or goes back to the typewriter.
        instant: Option<bool>,
        /// `\sp[n]`: the typewriter runs at `n` characters a second from
        /// here.
        speed: Option<i32>,
    },
    /// A ruby's `,ruby]`, after its base: plain text in the compiled
    /// string, drawn at once over the base.
    RubyText { bytes: u32 },
}

impl Piece {
    fn bytes(self) -> u32 {
        match self {
            Self::Char { bytes, .. } | Self::Marker { bytes, .. } | Self::RubyText { bytes } => {
                bytes
            }
        }
    }

    /// The typewriter units this piece takes, and the position it needs to
    /// be drawn, after `units` taken by the pieces before it.
    ///
    /// A character of `n` bytes is drawn once the position reaches its end
    /// less what the draw adds back for it, `max(0, n - 2)`:
    /// it takes `min(n, 2)` units. A marker's `0x01` is a
    /// one-byte character, then its code adds all its bytes back (a counter
    /// of three, and each code its arguments'): it
    /// needs one unit more than the pieces before it and takes none.
    ///
    /// A ruby's text shows with the last character of its base and takes
    /// nothing: the draw runs no typewriter test over `,ruby]` and adds its
    /// bytes back.
    fn units(self, units: u64) -> (u64, u64) {
        match self {
            Self::Char { bytes, .. } => {
                let taken = u64::from(bytes.min(2));
                (units.saturating_add(taken), units.saturating_add(taken))
            }
            Self::Marker { .. } => (units.saturating_add(1), units),
            Self::RubyText { .. } => (units, units),
        }
    }

    /// The bytes the draw adds back when it reaches this piece.
    fn compensated(self) -> u32 {
        match self {
            Self::Char { bytes, .. } => bytes.saturating_sub(2),
            Self::Marker { bytes, .. } | Self::RubyText { bytes } => bytes,
        }
    }
}

/// The pieces of `lines` in order, and the sounds their `\se` markers play.
fn pieces(lines: &ExpandedText, encoding: WolfEncoding) -> (Vec<Piece>, Vec<Option<SoundEffect>>) {
    let char_piece = |c: char| Piece::Char {
        bytes: u32::try_from(encoded_len(c, encoding)).unwrap_or(2),
        glyph: true,
    };
    let text_bytes = |text: &str| {
        let bytes = text
            .chars()
            .map(|c| encoded_len(c, encoding))
            .sum::<usize>();
        u32::try_from(bytes).unwrap_or(u32::MAX)
    };
    let marker = |bytes: u32, image: bool, control: Option<DialogControl>| Piece::Marker {
        bytes,
        image,
        sound: None,
        control,
        instant: None,
        speed: None,
    };
    let mut pieces = Vec::new();
    let mut sounds = Vec::new();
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
                // `\r[` is a marker, its base text typed out; then `,`,
                // the ruby and `]`.
                TextSpan::Ruby { base, ruby } => {
                    pieces.push(marker(MARKER_BYTES, false, None));
                    pieces.extend(base.chars().map(char_piece));
                    let bytes = text_bytes(ruby).saturating_add(2);
                    pieces.push(Piece::RubyText { bytes });
                }
                TextSpan::Code(code) => {
                    pieces.push(marker(layout_marker_bytes(*code), false, None))
                }
                TextSpan::Format(code) => {
                    let bytes = format_marker_bytes(code, text_bytes);
                    let sound = match code {
                        FormatCode::Sound(file) => {
                            let index = sounds.len();
                            sounds.push(message_sound(file));
                            Some(index)
                        }
                        _ => None,
                    };
                    let instant = match code {
                        FormatCode::Instant(on) => Some(*on),
                        _ => None,
                    };
                    let speed = match code {
                        FormatCode::Speed(speed) => Some(*speed),
                        _ => None,
                    };
                    pieces.push(Piece::Marker {
                        bytes,
                        image: false,
                        sound,
                        control: None,
                        instant,
                        speed,
                    });
                }
                TextSpan::Image(InlineImage::Icon(_)) => {
                    pieces.push(marker(NUMERIC_MARKER_BYTES, true, None));
                }
                TextSpan::Image(InlineImage::File(path)) => {
                    let bytes = TEXT_MARKER_BYTES.saturating_add(text_bytes(path));
                    pieces.push(marker(bytes, true, None));
                }
                TextSpan::Control(control) => {
                    pieces.push(marker(MARKER_BYTES, false, Some(*control)));
                }
            }
        }
    }
    (pieces, sounds)
}

/// The byte offset of the first `\sp` in the compiled text.
fn first_speed_code(pieces: &[Piece]) -> Option<u64> {
    let mut at = 0_u64;
    for piece in pieces {
        if matches!(piece, Piece::Marker { speed: Some(_), .. }) {
            return Some(at);
        }
        at = at.saturating_add(u64::from(piece.bytes()));
    }
    None
}

/// A message as the window shows it (Game.exe's message window).
///
/// Each frame the update moves the typewriter's position on by `speed ×
/// step / 30` (at most 50,000,000), unless a `\!` or a `\.`
/// holds it; then the draw shows the pieces the position has reached
/// (`Piece::units`: two units for a double-byte character, one for a
/// single-byte one, none for a code). The draw runs a control once when it
/// reaches it: `\.` holds the text after it for 16 frames, counted down
/// after the check (17 frames), `\!` until the
/// confirm or cancel key, and `\^` closes the window without
/// a key once all is shown.
///
/// A `\se[file]` plays its sound once, on the first draw that reaches it
/// The window keeps the markers it played (by
/// position), and the measuring pass (the draw with its flag off)
/// only preloads the file.
///
/// A `\sp[n]` sets the typewriter to `n` characters a second (0 or 65535:
/// system variable 11, the text picture speed) once the draw reaches it.
/// The first frame types no further than the first such code; what the
/// position had run past a code is handled by era ([`InlineSpeedOvershoot`]).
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
    /// What each `\se` plays, and whether it has played.
    sounds: Vec<Option<SoundEffect>>,
    played: Vec<bool>,
    /// Sounds played and not yet taken ([`Self::take_sounds`]).
    playing: Vec<SoundEffect>,
    /// The compiled text's size in bytes.
    size: u64,
    /// `frame_step × speed / 30`.
    step: f64,
    /// The frames `\.`'s wait drops by a frame.
    frame_step: u32,
    /// The typewriter's position.
    position: f64,
    /// The bytes the last draw added back.
    compensated: u64,
    /// The typewriter's speed in characters a second.
    speed: f64,
    /// What a `\sp[0]` goes back to: system variable 11.
    default_speed: i32,
    overshoot_mode: InlineSpeedOvershoot,
    /// The overshoot each `\sp` took off the position when the draw first
    /// reached it (0 or less), by piece ([`InlineSpeedOvershoot::SavedPosMap`]).
    overshoots: BTreeMap<usize, i64>,
    /// What the codes the last draw passed took off the position.
    overshoot: i64,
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
    /// Frames left of the open delay ([`Typewriter::open_delay`]).
    delay: u32,
    /// Command 105 asked the window to close. Kept in its own savestate
    /// section ([`crate::savestate::tags::MESSAGE_CLOSE`]).
    close_requested: bool,
}

impl ShownMessage {
    /// `raw` as shown, its value codes resolved by `substitute`, before
    /// its first frame: nothing shows yet.
    pub fn new(
        raw: &str,
        substitute: impl Fn(&str, &str) -> Option<String>,
        typewriter: Typewriter,
    ) -> Self {
        Self::from_body(&message_body(raw), substitute, typewriter)
    }

    /// Like [`Self::new`] for text whose face line is already dropped
    /// ([`message_body`]) and that may carry the message prefix and suffix:
    /// no second face line is looked for.
    pub fn from_body(
        body: &str,
        substitute: impl Fn(&str, &str) -> Option<String>,
        typewriter: Typewriter,
    ) -> Self {
        Self::from_expanded(expand(body, substitute), typewriter)
    }

    /// Like [`Self::from_body`] for text already expanded, such as a text picture's: nothing
    /// shows before its first frame.
    pub fn from_expanded(lines: ExpandedText, typewriter: Typewriter) -> Self {
        let (pieces, sounds) = pieces(&lines, typewriter.encoding);
        let size = pieces.iter().map(|piece| u64::from(piece.bytes())).sum();
        let frame_step = typewriter.frame_step.max(1);
        let mut speed = f64::from(typewriter.speed);
        if let Some(at) = first_speed_code(&pieces) {
            // No further than the code on the first frame.
            #[allow(
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "a text's byte offset is far below the 2^53 an f64 holds exactly"
            )]
            let limit = at.saturating_add(1) as f64 * 30.0 / f64::from(frame_step);
            speed = speed.min(limit).max(1.0);
        }
        let mut message = Self {
            text: lines.plain(),
            lines,
            pieces,
            played: vec![false; sounds.len()],
            sounds,
            size,
            step: speed * f64::from(frame_step) / 30.0,
            frame_step,
            speed,
            default_speed: typewriter.speed,
            delay: typewriter.open_delay,
            ..Self::default()
        };
        message.draw();
        message
    }

    /// Sets the speed a `\sp[0]` or `\sp[65535]` goes back to (system
    /// variable 11) where it is not the speed the text started at, as in the
    /// message window.
    pub(crate) fn set_inline_default_speed(&mut self, speed: i32) {
        self.default_speed = speed;
    }

    /// Sets the era's handling of a `\sp`'s overshoot.
    pub(crate) fn set_inline_overshoot(&mut self, mode: InlineSpeedOvershoot) {
        self.overshoot_mode = mode;
    }

    /// Command 105: the window closes at its next update past the open delay.
    pub(crate) fn request_close(&mut self) {
        self.close_requested = true;
    }

    /// True while a request of command 105 waits for the window's update.
    pub(crate) fn close_requested(&self) -> bool {
        self.close_requested
    }

    /// One frame of the window: its update, `pressed` the
    /// confirm or cancel key, then its draw. True when the window closes.
    pub fn update(&mut self, pressed: bool) -> bool {
        // The open delay holds the whole update, keys included.
        if self.delay > 0 {
            self.delay = self.delay.saturating_sub(1);
            return false;
        }
        // Command 105's request closes the window as a key press would.
        if self.close_requested {
            return true;
        }
        if !self.confirm && self.wait <= 0 {
            self.position = (self.position + self.step).min(MAX_POSITION);
        }
        if self.wait >= 1 {
            let step = i32::try_from(self.frame_step.max(1)).unwrap_or(i32::MAX);
            self.wait = self.wait.saturating_sub(step).max(0);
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

    /// Shows the text at once, as a headless bot that does not wait for the
    /// typewriter wants it: the position jumps to the end of the text, every
    /// `\.` wait is skipped, and the draw stops at the next `\!` (a held
    /// message stays held until its key) or at the end of the text. Sounds
    /// and the `\^` close the draws reach still run, so the next
    /// [`Self::update`] closes a finished message exactly as it would after
    /// the typewriter had got there.
    pub fn finish_reveal(&mut self) {
        self.delay = 0;
        if self.confirm {
            return;
        }
        // Each pass runs at most one more `\.`; a `\!` or the end of the
        // text ends the loop.
        for _ in 0..=self.pieces.len() {
            let before = self.position;
            self.position = MAX_POSITION;
            let reached = self.draw_pass(false);
            // The typewriter itself only got as far as the draw showed.
            #[allow(
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "`reached` is a count of typewriter units, far below the 2^53 an f64 holds exactly"
            )]
            let reached = reached as f64;
            #[allow(
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "an overshoot is a count of typewriter units, far below the 2^53 an f64 holds exactly"
            )]
            let overshoot = self.overshoot as f64;
            self.position = before.max(reached - overshoot);
            if self.wait <= 0 {
                break;
            }
            self.wait = 0;
        }
    }

    /// The draw pass: what the position has reached, up to a held control,
    /// running the controls it reaches. Returns the position the last piece
    /// it showed needed.
    fn draw(&mut self) -> u64 {
        self.draw_pass(true)
    }

    /// [`Self::draw`]; `typed` is false when the position was jumped forward
    /// ([`Self::finish_reveal`]), which is no overshoot.
    fn draw_pass(&mut self, typed: bool) -> u64 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a float to integer cast saturates, and the position is a plain count of units"
        )]
        let mut position = self.position.trunc() as i64;
        let mut units = 0;
        let mut reached = 0;
        let mut compensated = 0_u64;
        let mut overshoot = 0_i64;
        let mut reveal = Reveal::default();
        // `\>` shows what follows at once, `\<` goes back to the typewriter;
        // each draw starts without it.
        let mut instant = false;
        // By index: a marker's sounds and controls change the typewriter as it goes.
        for index in 0..self.pieces.len() {
            let Some(&piece) = self.pieces.get(index) else {
                break;
            };
            // A `\.` holds what follows it, and so
            // does a `\!`.
            let held = |at: Option<usize>| at.is_some_and(|at| index > at);
            if self.wait > 0 && held(self.waited_at) {
                break;
            }
            let (needed, after) = piece.units(units);
            let needed_i = i64::try_from(needed).unwrap_or(i64::MAX);
            if needed_i > position && !instant {
                break;
            }
            if self.confirm && held(self.confirmed_at) {
                break;
            }
            units = after;
            reached = reached.max(needed);
            if instant {
                // The position catches up with what the draw showed, so the
                // text counts as shown (and the typewriter resumes from here
                // after a `\<`).
                let after_i = i64::try_from(after).unwrap_or(i64::MAX);
                position = position.max(after_i);
                #[allow(
                    clippy::cast_precision_loss,
                    clippy::as_conversions,
                    reason = "`after` is a count of typewriter units, far below the 2^53 an f64 holds exactly"
                )]
                let caught_up = after_i.saturating_sub(overshoot) as f64;
                self.position = self.position.max(caught_up).min(MAX_POSITION);
            }
            compensated = compensated.saturating_add(u64::from(piece.compensated()));
            match piece {
                Piece::Char { glyph, .. } => {
                    reveal.chars = reveal.chars.saturating_add(usize::from(glyph));
                }
                Piece::RubyText { .. } => {}
                Piece::Marker {
                    image,
                    sound,
                    control,
                    instant: switch,
                    speed,
                    ..
                } => {
                    if let Some(speed) = speed {
                        let total = self.reach_speed(
                            index,
                            speed,
                            typed.then_some(needed_i),
                            (overshoot, compensated),
                        );
                        position = position.saturating_add(total.saturating_sub(overshoot));
                        overshoot = total;
                    }
                    if let Some(on) = switch {
                        instant = on;
                    }
                    reveal.images = reveal.images.saturating_add(usize::from(image));
                    self.reach_marker(index, sound, control);
                }
            }
        }
        self.compensated = compensated;
        self.overshoot = overshoot;
        self.reveal = reveal;
        reached
    }

    /// The draw reaches the `\sp[speed]` at piece `index`, which needed the
    /// position `needed` (`None` when the position was not typed there), after
    /// the draw so far took `overshoot` off the position and added
    /// `compensated` bytes back. Returns what is taken off from here on.
    fn reach_speed(
        &mut self,
        index: usize,
        speed: i32,
        needed: Option<i64>,
        (overshoot, compensated): (i64, u64),
    ) -> i64 {
        let previous = self.speed.trunc();
        let speed = match speed {
            0 | 0xFFFF => self.default_speed,
            speed => speed,
        };
        self.speed = f64::from(speed.max(1));
        let frame_step = f64::from(self.frame_step.max(1));
        self.step = self.speed * frame_step / 30.0;
        let position = self.position;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            clippy::as_conversions,
            reason = "all are counts of typewriter units or bytes, and a float to integer cast saturates"
        )]
        match self.overshoot_mode {
            InlineSpeedOvershoot::None => overshoot,
            InlineSpeedOvershoot::DeltaClamp => needed.map_or(overshoot, |needed| {
                let past = position + overshoot as f64 - needed as f64;
                let delta = (previous - self.speed) * frame_step / 30.0;
                // Truncated with the bytes added back, as one count.
                let total = compensated as f64 + overshoot as f64 - past.min(delta);
                (total.trunc() as i64).saturating_sub(compensated as i64)
            }),
            InlineSpeedOvershoot::SavedPosMap => {
                *self.overshoots.entry(index).or_insert_with(|| {
                    needed.map_or(0, |needed| {
                        ((needed as f64 - position).trunc() as i64).min(0)
                    })
                })
            }
        }
    }

    /// The draw reaches the marker at piece `index`: its sound plays once, and its control
    /// (a `\.` wait, a `\!` confirm, a `\^` dismiss) runs the first time it is reached.
    fn reach_marker(&mut self, index: usize, sound: Option<usize>, control: Option<DialogControl>) {
        if let Some(sound) = sound
            && let Some(played) = self.played.get_mut(sound)
            && !std::mem::replace(played, true)
            && let Some(Some(effect)) = self.sounds.get(sound)
        {
            self.playing.push(effect.clone());
        }
        match control {
            Some(DialogControl::WaitFrames(frames))
                if self.waited_at.is_none_or(|at| index > at) =>
            {
                self.wait = i32::try_from(frames).unwrap_or(i32::MAX);
                self.waited_at = Some(index);
            }
            Some(DialogControl::WaitConfirm) if self.confirmed_at.is_none_or(|at| index > at) => {
                self.confirm = true;
                self.confirmed_at = Some(index);
            }
            Some(DialogControl::InstantDismiss) => self.dismiss = true,
            _ => {}
        }
    }

    /// Everything is shown: the position and the bytes the last draw added
    /// back reach the text's size.
    pub fn is_complete(&self) -> bool {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a float to integer cast saturates, and the position is a plain count of units"
        )]
        let position = self.position.trunc() as i64;
        let size = i64::try_from(self.size).unwrap_or(i64::MAX);
        let compensated = i64::try_from(self.compensated).unwrap_or(i64::MAX);
        position
            .saturating_add(compensated)
            .saturating_add(self.overshoot)
            >= size
    }

    /// A `\!` holds the text until the confirm or cancel key is pressed.
    pub fn awaits_confirm(&self) -> bool {
        self.confirm
    }

    /// One frame of the window with a choice window open below it: the
    /// typewriter goes on and a `\!` takes the press, but the message never
    /// closes by itself; the choice's answer closes it.
    pub fn update_above_choices(&mut self, pressed: bool) {
        // Command 105 does nothing while a choice is open.
        self.close_requested = false;
        self.update(pressed && self.confirm);
    }

    /// The continue icon shows.
    pub fn shows_continue_icon(&self) -> bool {
        self.icon
    }

    /// What the window shows of the text.
    pub fn reveal(&self) -> Reveal {
        self.reveal
    }

    /// The sounds the draws have played since the last call, oldest first.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        std::mem::take(&mut self.playing)
    }
}

/// Most bytes a face line holds after the `@`: Game.exe takes the line only
/// when the text between the `@` and the newline is at most 9 bytes.
const MAX_FACE_BYTES: usize = 9;

/// `@` followed by at most [`MAX_FACE_BYTES`] bytes. Game.exe does not check
/// what they are: it reads the number with `atoi`, so `@-1` is a face line
/// (system variable 0 becomes -1) and so is `@` alone or `@abc` (0).
fn is_face_line(line: &str) -> bool {
    line.strip_prefix('@')
        .is_some_and(|rest| rest.len() <= MAX_FACE_BYTES)
}

/// C `atoi`: skips leading whitespace, takes an optional sign and the digits
/// after it, and stops at the first other byte (0 when there are none).
fn atoi(text: &str) -> i32 {
    let text = text.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i32, |acc, digit| {
            acc.wrapping_mul(10)
                .wrapping_add(i32::from(digit.wrapping_sub(b'0')))
        });
    if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    }
}

/// The face number of a message that starts with an `@<number>` line ended
/// by a newline: the value Game.exe writes to system variable 0 before it
/// strips the line. `None` without such a line.
pub fn face_id(raw: &str) -> Option<i32> {
    let text = raw.replace("\r\n", "\n");
    let (first, _) = text.split_once('\n')?;
    if !is_face_line(first) {
        return None;
    }
    Some(atoi(&first[1..]))
}

crate::savestate::codec::persist_enum!(Piece {
    0 => Char { bytes, glyph },
    1 => Marker { bytes, image, sound, control, instant, speed },
    2 => RubyText { bytes },
});
crate::savestate::codec::persist_struct!(ShownMessage {
    text,
    lines,
    pieces,
    sounds,
    played,
    playing,
    size,
    step,
    frame_step,
    position,
    compensated,
    speed,
    default_speed,
    overshoot_mode,
    overshoots,
    overshoot,
    reveal,
    wait,
    waited_at,
    confirm,
    confirmed_at,
    dismiss,
    icon,
    delay
} skip { close_requested });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::CompatProfile;
    use pretty_assertions::assert_eq;

    #[test]
    fn strips_the_face_line() {
        // Sample Game, SampleMapA "Yuichi".
        assert_eq!(
            display_text("@3\nYuichi\n  Hey there, I am Yuichi!"),
            "Yuichi\n  Hey there, I am Yuichi!"
        );
        assert_eq!(display_text("@12"), "");
        // Game.exe reads the number with atoi: a sign, trailing text or no
        // number at all still make a face line.
        assert_eq!(
            display_text("@-1\nPlease select a difficulty."),
            "Please select a difficulty."
        );
        for raw in ["@\nx", "@3a\nx", "@abc\nx"] {
            assert_eq!(display_text(raw), "x", "{raw:?}");
        }
        // Not a face line: kept.
        for raw in ["Mail @3\nx", "@1234567890\nx"] {
            assert_eq!(display_text(raw), raw);
        }
        assert_eq!(display_text("Welcome!\r\nHi"), "Welcome!\nHi");
    }

    #[test]
    fn face_id_needs_a_face_line_ended_by_a_newline() {
        assert_eq!(face_id("@34\nHello"), Some(34));
        assert_eq!(face_id("@0\r\nHello"), Some(0));
        assert_eq!(face_id("@999999999\nx"), Some(999_999_999));
        assert_eq!(face_id("@-1\nx"), Some(-1));
        assert_eq!(face_id("@+7\nx"), Some(7));
        assert_eq!(face_id("@ 5\nx"), Some(5));
        assert_eq!(face_id("@3a\nx"), Some(3));
        assert_eq!(face_id("@\nx"), Some(0));
        assert_eq!(face_id("@abc\nx"), Some(0));
        for raw in ["@12", "x\n@3\n", "@1234567890\nx", ""] {
            assert_eq!(face_id(raw), None, "{raw:?}");
        }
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
        frame_step: 1,
        open_delay: 0,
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
    fn a_close_request_waits_for_the_open_delay() {
        let delayed = Typewriter {
            open_delay: 3,
            ..SAMPLE
        };
        let mut message = shown("Hello", delayed);
        message.request_close();
        assert_eq!(
            [false; 4].map(|_| message.update(false)),
            [false, false, false, true]
        );
    }

    #[test]
    fn a_choice_window_drops_a_close_request() {
        let mut message = shown("Hello", SAMPLE);
        message.request_close();
        message.update_above_choices(false);
        assert!(!message.close_requested());
        for _ in 0..30 {
            assert!(!message.update(false), "no press, no request: it stays");
        }
    }

    #[test]
    fn the_open_delay_holds_the_typewriter_and_the_keys_for_its_frames() {
        // A v2.01 window waits `sys 10` frames after it opens: nothing is typed and a key
        // press is not read until the counter runs out.
        let delayed = Typewriter {
            open_delay: 3,
            ..Typewriter::default()
        };
        let mut hello = shown("Hello", delayed);
        let (chars, closed) = chars_per_frame(&mut hello, 6);
        assert_eq!(chars, [0, 0, 0, 0, 4, 5, 5]);
        assert_eq!(closed, None);
        let mut pressed = shown("Hi", delayed);
        for _ in 0..3 {
            assert!(
                !pressed.update(true),
                "a key during the delay closes nothing"
            );
        }
        assert_eq!(pressed.reveal(), Reveal::default());
        // A bot that shows the text at once skips the delay too.
        let mut at_once = shown("Hi", delayed);
        at_once.finish_reveal();
        assert_eq!(at_once.reveal().chars, 2);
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
            ..Typewriter::default()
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
    fn markers_count_their_compiled_bytes() {
        // Game.exe's marker table: `01 <n> <code>
        // <arguments>`.
        let size = |raw: &str| shown(raw, Typewriter::default()).size;
        for (raw, bytes) in [
            ("\\E", 3),
            ("\\N", 3),
            ("\\<", 3),
            ("\\>", 3),
            ("\\.", 3),
            ("\\!", 3),
            ("\\^", 3),
            ("<L>", 3),
            ("<C>", 3),
            ("<R>", 3),
            ("\\A+", 3),
            ("\\A-", 3),
            ("\\sh+", 3),
            ("\\sh-", 3),
            ("\\-[1]", 4),
            ("\\font[1]", 5),
            ("\\space[1]", 5),
            ("\\f[1]", 6),
            ("\\m[1]", 6),
            ("\\c[1]", 7),
            ("\\sp[60]", 7),
            ("\\i[1]", 6),
            ("\\iS[1]", 6),
            ("\\mx[1]", 6),
            ("\\my[1]", 6),
            ("\\ax[1]", 6),
            ("\\ay[1]", 6),
            ("\\cE[1]", 6),
            ("\\wE[1]", 6),
            ("\\cS[1]", 6),
            ("\\isize[1]", 6),
            ("\\bx[1]", 6),
            ("\\f+[1]", 6),
            ("\\cR[1]", 6),
            ("\\fR[1]", 6),
            // The text's bytes and 4.
            ("\\se[Bell]", 8),
            ("\\se[<VOL=50>SE/a.ogg]", 20),
            ("\\img[a/b.png]", 11),
            ("\\imgS[a/b.png]", 11),
            // `\r[` (3), the base, then `,ruby]` as text.
            ("\\r[あ,a]", 3 + 2 + 3),
        ] {
            assert_eq!(size(raw), bytes, "{raw}");
        }
        // Codes take no units: "a\c[1]\E\-[2]b" types like "ab".
        let (chars, _) = chars_per_frame(&mut shown("a\\c[1]\\E\\-[2]b", Typewriter::default()), 1);
        assert_eq!(chars, [0, 2]);
    }

    #[test]
    fn sounds_play_once_when_the_typewriter_reaches_them() {
        // 4 units a frame: the `\se` after "abcd" is reached on frame 2,
        // the one after "efgh" on frame 3.
        let mut message = shown(
            "abcd\\se[SE/a.ogg]efgh\\se[<VOL=50,FREQ=120>SE/b.ogg]",
            Typewriter::default(),
        );
        assert!(message.take_sounds().is_empty(), "nothing before a frame");
        message.update(false);
        assert!(message.take_sounds().is_empty());
        message.update(false);
        let files = |sounds: Vec<SoundEffect>| -> Vec<(String, f32, f32)> {
            sounds
                .into_iter()
                .map(|sound| (sound.file, sound.volume, sound.pitch))
                .collect()
        };
        assert_eq!(
            files(message.take_sounds()),
            [("SE/a.ogg".to_owned(), 1.0, 1.0)]
        );
        message.update(false);
        assert_eq!(
            files(message.take_sounds()),
            [(
                "SE/b.ogg".to_owned(),
                crate::audio::volume_gain(50, 2.0),
                1.2
            )]
        );
        // Each plays once, though every draw reaches it.
        for _ in 0..5 {
            message.update(false);
        }
        assert!(message.take_sounds().is_empty());
        // A sound with no file plays nothing; its marker still counts.
        let mut empty = shown("\\se[]a", Typewriter::default());
        assert_eq!(empty.size, 5);
        empty.update(false);
        assert!(empty.take_sounds().is_empty());
        assert_eq!(empty.reveal().chars, 1);
    }

    /// One unit a frame, so what `\>` shows at once stands out from the
    /// typewriter's pace.
    const SLOW: Typewriter = Typewriter {
        speed: 30,
        encoding: WolfEncoding::Utf8,
        frame_step: 1,
        open_delay: 0,
    };

    /// A typewriter at `speed` characters a second, Shift-JIS, 60 frames a second.
    fn at_speed(speed: i32) -> Typewriter {
        Typewriter {
            speed,
            ..Typewriter::default()
        }
    }

    #[test]
    fn inline_speed_clamps_instant_opening_speed_and_types_at_target_rate() {
        let raw = format!("\\sp[30]{}", "a".repeat(120));
        let mut message = shown(&raw, at_speed(999_999));
        message.update(false);
        assert_eq!(message.reveal().chars, 1);
        assert!(!message.is_complete());
        for _ in 1..45 {
            message.update(false);
        }
        assert_eq!(message.reveal().chars, 45);
        assert!(!message.is_complete());
        for _ in 45..120 {
            message.update(false);
        }
        assert_eq!(message.reveal().chars, 120);
        assert!(message.is_complete());
    }

    #[test]
    fn inline_speed_zero_and_65535_restore_base_picture_text_speed() {
        for raw in ["\\sp[30]ab\\sp[0]cdef", "\\sp[30]ab\\sp[65535]cdef"] {
            let (chars, _) = chars_per_frame(&mut shown(raw, at_speed(999_999)), 4);
            assert_eq!(chars, [0, 1, 2, 3, 6], "{raw}");
        }
        // A message window types at system variable 9, but the codes go back to system
        // variable 11, the text picture speed.
        let mut message = shown("\\sp[30]ab\\sp[0]cdefghij", at_speed(600));
        message.set_inline_default_speed(60);
        let (chars, _) = chars_per_frame(&mut message, 5);
        assert_eq!(chars, [0, 1, 2, 3, 5, 7]);
    }

    #[test]
    fn mid_string_inline_speed_compensates_overshoot() {
        // 600 a second is 20 units a frame: the second frame runs past the code.
        let raw = format!("{}\\sp[30]{}", "a".repeat(30), "b".repeat(30));
        let (chars, _) = chars_per_frame(&mut shown(&raw, at_speed(600)), 5);
        assert_eq!(chars, [0, 20, 31, 32, 33, 34]);
    }

    /// The characters shown frame by frame of `raw` at 600 a second (20 units a frame), in
    /// the era of `compat`.
    fn typed_in_era(raw: &str, compat: CompatProfile, frames: usize) -> Vec<usize> {
        let mut message = shown(raw, at_speed(600));
        message.set_inline_overshoot(compat.inline_speed_overshoot);
        chars_per_frame(&mut message, frames).0
    }

    #[test]
    fn legacy_inline_speed_does_not_compensate_overshoot() {
        let raw = format!("{}\\sp[30]{}", "a".repeat(30), "b".repeat(30));
        let chars = typed_in_era(&raw, CompatProfile::v224(), 4);
        assert_eq!(chars, [0, 20, 40, 41, 42]);
    }

    #[test]
    fn delta_clamp_inline_speed_caps_overshoot_at_speed_delta() {
        // 3.30: the drop is at most (600 - 450) / 30 = 5, on the frame the speed changes.
        let raw = format!("{}\\sp[450]{}", "a".repeat(30), "b".repeat(60));
        let chars = typed_in_era(&raw, CompatProfile::v330(), 3);
        assert_eq!(chars, [0, 20, 35, 55]);
    }

    #[test]
    fn latest_multiple_inline_speeds_replace_not_sum_overshoot() {
        let raw = format!(
            "{}\\sp[30]{}\\sp[30]{}",
            "a".repeat(30),
            "b".repeat(30),
            "c".repeat(30)
        );
        let chars = typed_in_era(&raw, CompatProfile::latest(), 61);
        let expected: Vec<usize> = [0, 20].into_iter().chain(31..=90).collect();
        assert_eq!(chars, expected);
    }

    #[test]
    fn finishing_the_reveal_passes_inline_speed_codes() {
        let raw = format!("{}\\sp[30]{}", "a".repeat(30), "b".repeat(30));
        for frames in [0, 2] {
            let mut message = shown(&raw, at_speed(600));
            for _ in 0..frames {
                message.update(false);
            }
            message.finish_reveal();
            assert_eq!(message.reveal().chars, 60, "after {frames} frames");
            assert!(message.is_complete());
            assert!(!message.update(false));
            assert_eq!(message.reveal().chars, 60);
        }
    }

    #[test]
    fn instant_display_shows_what_follows_in_one_frame() {
        // Without `\>` the typewriter types 4 units a frame.
        let (typed, _) = chars_per_frame(&mut shown("abcdefghij", Typewriter::default()), 3);
        assert_eq!(typed, [0, 4, 8, 10]);
        // The `\>` marker is reached one unit in; the rest comes with it, and
        // the position catches up so the message counts as shown.
        let mut message = shown("\\>abcdefghij", Typewriter::default());
        assert_eq!(message.text, "abcdefghij");
        assert_eq!(message.reveal().chars, 0, "nothing before a frame");
        let (chars, closed) = chars_per_frame(&mut message, 1);
        assert_eq!((chars, closed), (vec![0, 10], None));
        assert!(message.is_complete());
        // The continue icon comes with the next frame, which waits for a key.
        assert!(!message.update(false) && message.shows_continue_icon());
    }

    #[test]
    fn instant_off_resumes_the_typewriter_from_where_it_caught_up() {
        // One unit a frame: `\>` and "ab" come at once, the position jumps
        // to 2, and after `\<` "c", "d" and "e" type a unit a frame.
        let mut message = shown("\\>ab\\<cdefghij", SLOW);
        let (chars, _) = chars_per_frame(&mut message, 4);
        assert_eq!(chars, [0, 2, 3, 4, 5]);
        // The flag is per draw pass: it is not left on once a `\<` ends it.
        assert!(!message.is_complete());
    }

    #[test]
    fn instant_display_still_stops_at_waits_and_confirms() {
        // `\.` holds what follows for 16 frames even in instant display.
        let mut waiting = shown("\\>ab\\.cd", SLOW);
        let (chars, _) = chars_per_frame(&mut waiting, 16);
        assert_eq!(chars[1..=16], [2; 16], "held for 16 frames");
        assert!(!waiting.is_complete());
        waiting.update(false);
        assert_eq!(waiting.reveal().chars, 4, "the rest follows at once");
        assert!(waiting.is_complete());
        // `\!` holds it until the key.
        let mut confirm = shown("\\>ab\\!cd", SLOW);
        confirm.update(false);
        for _ in 0..5 {
            confirm.update(false);
            assert_eq!(confirm.reveal().chars, 2);
            assert!(confirm.awaits_confirm() && !confirm.is_complete());
        }
        confirm.update(true);
        assert_eq!(confirm.reveal().chars, 4);
        assert!(confirm.is_complete() && !confirm.awaits_confirm());
    }

    #[test]
    fn instant_display_with_a_caret_closes_on_the_next_frame() {
        let mut message = shown("\\>ab\\^", SLOW);
        assert!(!message.update(false), "the frame shows it all");
        assert!(message.is_complete());
        assert_eq!(message.reveal().chars, 2);
        assert!(message.update(false), "and the next closes it, with no key");
        // Without `\>` the same text types out at one unit a frame.
        let mut typed = shown("ab\\^", SLOW);
        assert!(!typed.update(false));
        assert!(!typed.is_complete());
    }

    #[test]
    fn ruby_bases_type_out_and_their_ruby_takes_nothing() {
        // 4 units a frame: `\r[` is reached after "a"; the base "bcde"
        // types on; its ruby comes with "e" and adds its bytes back, so
        // the message is all shown on the frame "f" shows.
        let mut message = shown("a\\r[bcde,xyz]f", Typewriter::default());
        assert_eq!(message.text, "abcdef");
        let (chars, _) = chars_per_frame(&mut message, 2);
        assert_eq!(chars, [0, 4, 6]);
        assert!(message.is_complete());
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
    fn the_frame_step_speeds_the_typewriter_and_shortens_the_pauses() {
        // at 30 frames a second a frame
        // advances twice as far and a `\.` counts down twice as fast.
        let halved = Typewriter {
            frame_step: 2,
            ..Typewriter::default()
        };
        // 4 bytes a frame become 8.
        let (chars, _) = chars_per_frame(&mut shown("Hello, world", halved), 2);
        assert_eq!(chars, [0, 8, 12]);
        let mut paused = shown(r"\f[20]Pro\.fes\.sor", SAMPLE);
        let (full, _) = chars_per_frame(&mut paused, 60);
        let first = |chars: &[usize], n: usize| chars.iter().position(|&c| c == n);
        // 16 frames of pause take 16 ticks at the full rate.
        assert_eq!([first(&full, 3), first(&full, 6)], [Some(1), Some(17)]);
        let mut paused = shown(
            r"\f[20]Pro\.fes\.sor",
            Typewriter {
                frame_step: 2,
                ..SAMPLE
            },
        );
        let (half, _) = chars_per_frame(&mut paused, 60);
        assert_eq!([first(&half, 3), first(&half, 6)], [Some(1), Some(9)]);
        // A step of 0 acts as 1.
        let (chars, _) = chars_per_frame(
            &mut shown(
                "Hello",
                Typewriter {
                    frame_step: 0,
                    ..Typewriter::default()
                },
            ),
            2,
        );
        assert_eq!(chars, [0, 4, 5]);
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
    fn finishing_the_reveal_shows_a_page_in_one_step() {
        let mut message = shown("Hello, world\nSecond line", Typewriter::default());
        assert_eq!(message.reveal(), Reveal::default());
        message.finish_reveal();
        assert!(message.is_complete(), "all shown");
        assert_eq!(message.reveal().chars, "Hello, worldSecond line".len());
        // The window then closes on its first update with a key, as it
        // does once the typewriter has got there.
        assert!(message.update(true));
        // Nothing to finish on an empty message, and it is idempotent.
        let mut empty = shown("", Typewriter::default());
        empty.finish_reveal();
        empty.finish_reveal();
        assert!(empty.is_complete());
    }

    #[test]
    fn finishing_the_reveal_skips_dot_waits_but_stops_at_bangs() {
        // Both `\.` waits are skipped; the `\!` holds the rest.
        let mut message = shown(r"ab\.cd\.ef\!gh", Typewriter::default());
        message.finish_reveal();
        assert_eq!(message.reveal().chars, 6, "up to the `\\!`");
        assert!(message.awaits_confirm());
        assert!(!message.is_complete(), "the text after the bang is held");
        // A press releases it, and finishing again shows the rest.
        assert!(!message.update(true));
        message.finish_reveal();
        assert_eq!(message.reveal().chars, 8);
        assert!(message.is_complete());
        assert!(!message.awaits_confirm());
        assert!(message.update(true), "the next press closes it");
    }

    #[test]
    fn finishing_the_reveal_leaves_a_held_bang_for_its_key() {
        let mut message = shown(r"Wait\!for it", Typewriter::default());
        message.finish_reveal();
        let held = message.reveal().chars;
        assert_eq!(held, 4);
        message.finish_reveal();
        assert_eq!(message.reveal().chars, held, "still held");
        assert!(message.awaits_confirm());
        // Frames without a key do not release it either.
        for _ in 0..10 {
            assert!(!message.update(false));
        }
        assert_eq!(message.reveal().chars, held);
    }

    #[test]
    fn finishing_the_reveal_still_plays_sounds_and_honours_the_caret() {
        let mut message = shown(r"a\se[SE/a.ogg]b\.c\^", Typewriter::default());
        message.finish_reveal();
        assert_eq!(message.take_sounds().len(), 1);
        assert!(message.is_complete());
        assert!(message.update(false), "`\\^` closes it without a key");
    }

    #[test]
    fn finishing_the_reveal_is_a_no_op_after_the_typewriter_got_there() {
        let mut typed = shown("Hello", Typewriter::default());
        let mut jumped = typed.clone();
        for _ in 0..3 {
            typed.update(false);
        }
        jumped.finish_reveal();
        assert_eq!(typed.reveal(), jumped.reveal());
        assert_eq!(typed.is_complete(), jumped.is_complete());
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
