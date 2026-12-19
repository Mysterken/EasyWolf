//! Command 123, key input: which keys a command reads, and the code it
//! stores for them.
//!
//! `int_args` are `[dest, flags, ..]`. Decoded from the Sample Game's 58 key
//! input commands, the comments and comparisons around them, and the
//! editor's own strings (`Editor.Lang.dll`):
//!
//! - bits 0..4: the direction keys read, numbered like the editor's event
//!   list (" 4-Dir", " 8-Dir", " Up Only (8)", " Down Only (2)", " Left Only
//!   (4)", " Right Only (6)", " Up/Down (8, 2)", " Left/Right (4, 6)" for 1 to
//!   8): "Check the up and down keys" is `7` and compares with 8 and 2,
//!   "Check the left and right keys" `8` with 4 and 6;
//! - bits 4, 5, 6: confirm (code 10), cancel (11), sub (12);
//! - bit 7: wait for input ("A wait function that can be skipped by pressing
//!   a key" polls `16`; "Pausing Message" waits with `176`);
//! - bits 8..12: the device: `0` the basic
//!   keys above, `1` the keyboard, `2` a pad, `3` the mouse; the basic keys
//!   are not read for another device, whose reader gives the
//!   code;
//! - bit 12: one key, whose code is `int_args[2]` (resolved once),
//!   for the keyboard or pad device;
//! - bits 16..20: what of a key is read ([`KeyRead`]): `0` and `1`
//!   held, `2` pressed, `3` released (for the basic keys, the keyboard and
//!   the pad alike), `4` the frames it has been held ([`crate::input::HeldFrames`]): not a key code but the count.
//!   for the pad), `4` the frames it has been held ([`crate::input::HeldFrames`]): not a key code but the count.
//!
//! A poll stores the code of a held key, or 0 when none is ("key input is 0"
//! when neither confirm nor cancel is held). Directions use numpad codes;
//! keyboard keys are `100 +` their `DirectInput` code and pad buttons
//! `300 +` their number. The basic keys are read before the directions,
//! confirm before cancel before sub.
//!
//! A wait reads each frame at the event's turn
//! until a key answers, and the turn ends on that
//! frame too: the event goes on on the next ([`KeyInput::wait_code`]). Its
//! held read takes the basic keys' presses, and repeats: the direction
//! modes read [`crate::input::WaitCodes`], which repeat while a
//! direction is held (system variables 15 / 16), and confirm / cancel
//! repeat when system variable 59 / 60 is 1.
//!
//! A wait with read 4 answers on the first frame a key read has a count.
//!
//! The mouse device reads its mode from bits 0..4 ([`MouseReadMode`]):
//! the buttons (bits 4, 5, 6 of the left, right and middle one, codes 20, 21
//! and 22), the pointer's x and y, or the wheel. The input's
//! [`crate::input::MouseState`] answers them; without one the mouse is idle
//! and every read gives 0.
//!
//! The analog stick device (4) reads its mode from bits 0..4 (`1..=14`: the left stick's X, Y,
//! angle and magnitude, the right stick's four, then the triggers and further axes). The engine
//! has no analog stick: a centered stick, so every read gives 0 ([`KeyDevice::Stick`]); a mode
//! outside `1..=14` is not decoded.
//!
//! The POV hat device (5) reads its mode from bits 0..4 (`0..=15`, numbered like the basic
//! direction modes). The engine has no pad hat: a centered hat, so every read gives 0
//! ([`KeyDevice::Pov`]), and a wait on it never answers, like a wait on the stick.
//!
//! Not supported (the command is skipped and its variable reads 0): the
//! touch device (6 and up) and a single basic key. The Sample
//! Game uses neither.

use crate::direction::Direction;
use crate::input::{DirectionCodes, HeldFrames, InputSnapshot, KeyboardKeys, WaitCodes, dik_name};
use crate::interpreter::ControlInput;

/// Code stored for the confirm key.
pub const KEY_CONFIRM: i32 = 10;
/// Code stored for the cancel key.
pub const KEY_CANCEL: i32 = 11;
/// Code stored for the Sub key.
pub const KEY_SUB: i32 = 12;

const CONFIRM_FLAG: i32 = 0x10;
const CANCEL_FLAG: i32 = 0x20;
const SUB_FLAG: i32 = 0x40;
const WAIT_FLAG: i32 = 0x80;
/// Bit 12: one key, its code in `int_args[2]`.
const SINGLE_KEY_FLAG: i32 = 0x1000;
/// The bits [`KeyInput::decode`] reads: the low byte, the device (8..12,
/// the mouse's 3 included), [`SINGLE_KEY_FLAG`] and the read (16..20).
const KNOWN_FLAGS: i32 = 0xF_1FFF;
/// Read 4 (bits 16..20): the frames a key has been held.
const READ_FRAMES_HELD: i32 = 4;
/// The result every read stores as 0.
const NO_KEY_RESULT: i32 = 2_000_000_000;

/// Keyboard keys are `100 +` their `DirectInput` code.
const KEYBOARD_CODE_BASE: i32 = 100;
/// The `DirectInput` code of key code `code` (`100..=355`), if it is one.
pub fn keyboard_dik(code: i32) -> Option<u8> {
    u8::try_from(code.wrapping_sub(KEYBOARD_CODE_BASE)).ok()
}
/// The keys a keyboard read of any key passes over:
/// Escape, Backspace, Enter, the Shifts, Space, Caps Lock and Kana.
const KEYBOARD_SKIPPED: [u8; 8] = [0x01, 0x0E, 0x1C, 0x2A, 0x36, 0x39, 0x3A, 0x70];
/// The `DirectInput` codes a keyboard read of any key goes through, in order.
const KEYBOARD_SCANNED: std::ops::RangeInclusive<u8> = 0x02..=0x92;
/// Pad button 1's code; button `n` is `300 + n` (its table at
/// codes 301..315 for the pad bits `0x10..0x40000`, buttons 1
/// to 15).
const PAD_CODE_FIRST: i32 = 301;
const PAD_BUTTONS: i32 = 15;

/// What of a key a command reads (bits 16..20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRead {
    /// Reads 0 and 1: held; a wait takes a new
    /// press.
    Held,
    /// Read 2: pressed this frame. The direction
    /// modes of several keys read their code when it changed since the
    /// frame before.
    Pressed,
    /// Read 3: released this frame. The direction
    /// modes of several keys read the code released when none is held now.
    Released,
    /// Read 4: the frames a key has been held.
    FramesHeld,
}

impl KeyRead {
    fn from_code(code: i32) -> Option<Self> {
        match code {
            0 | 1 => Some(Self::Held),
            2 => Some(Self::Pressed),
            3 => Some(Self::Released),
            READ_FRAMES_HELD => Some(Self::FramesHeld),
            _ => None,
        }
    }
}

/// How a command 123 read of the basic keys (device 0) ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicKeyRead {
    /// A poll: the keys were read once and the event went on.
    Polled,
    /// A wait: the event held until a key answered (or was still holding).
    Waiting,
}

/// The reads of the basic keys the interpreters made in the last tick, by
/// where the command ran. A host can tell a script UI (the main event
/// reading the keys) from a map where only a parallel event polls them.
/// Cleared at the start of every tick by the [`crate::EventRunner`];
/// [`Self::record`] is the interpreter's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BasicKeyReads {
    /// The main event, a map or common event that holds the hero.
    pub main: Option<BasicKeyRead>,
    /// A parallel map event or common event.
    pub parallel: Option<BasicKeyRead>,
}

impl BasicKeyReads {
    /// Notes a read from a parallel interpreter or the main one; a wait is
    /// kept over a poll of the same tick.
    pub fn record(&mut self, parallel: bool, read: BasicKeyRead) {
        let slot = if parallel {
            &mut self.parallel
        } else {
            &mut self.main
        };
        if *slot != Some(BasicKeyRead::Waiting) {
            *slot = Some(read);
        }
    }
}

/// The device a command reads (bits 8..12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDevice {
    /// The basic keys: directions, confirm, cancel, sub.
    Basic,
    /// Any keyboard key, or the one `key` names (`100 +` its code).
    Keyboard {
        /// The key code to read, or `None` for any key.
        key: Option<i32>,
    },
    /// Any pad button, or the one `key` names (`300 +` its number).
    Pad {
        /// The pad button number to read, or `None` for any button.
        key: Option<i32>,
    },
    /// The mouse (device 3), read as `mode` says.
    Mouse {
        /// How the mouse is read.
        mode: MouseReadMode,
    },
    /// The analog stick (device 4), read as `mode` (`1..=14`) says. The engine models a centered
    /// stick, so every read gives 0.
    Stick {
        /// The read mode, the low nibble of the flags: `1..=4` the left stick (X, Y, angle,
        /// magnitude), `5..=8` the right stick, `9..=14` the triggers and further axes.
        mode: u8,
    },
    /// The gamepad POV hat (device 5), read as `mode` (the low nibble, `0..=15`) says. The engine
    /// models a centered hat, so every read gives 0.
    Pov {
        /// The read mode, the low nibble of the flags.
        mode: u8,
    },
}

/// What a mouse read gives, from the low nibble of the flags (the jump
/// table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseReadMode {
    /// Mode 0: the buttons named by bits 4, 5 and 6 (codes 20, 21, 22).
    Buttons {
        /// The left button is read.
        left: bool,
        /// The right button is read.
        right: bool,
        /// The middle button is read.
        middle: bool,
    },
    /// Mode 1: the pointer's x.
    PositionX,
    /// Mode 2: the pointer's y.
    PositionY,
    /// Mode 3: the wheel.
    Wheel,
}

impl MouseReadMode {
    fn from_flags(flags: i32) -> Option<Self> {
        Some(match flags & 0x0F {
            0 => Self::Buttons {
                left: flags & CONFIRM_FLAG != 0,
                right: flags & CANCEL_FLAG != 0,
                middle: flags & SUB_FLAG != 0,
            },
            1 => Self::PositionX,
            2 => Self::PositionY,
            3 => Self::Wheel,
            _ => return None,
        })
    }
}

/// Which direction keys a command reads (bits 0..4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionKeys {
    /// No direction keys are read.
    None,
    /// 2, 4, 6, 8.
    Four,
    /// 1 to 9.
    Eight,
    /// Only up.
    Up,
    /// Only down.
    Down,
    /// Only left.
    Left,
    /// Only right.
    Right,
    /// 8 and 2.
    UpDown,
    /// 4 and 6.
    LeftRight,
}

impl DirectionKeys {
    fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::None,
            1 => Self::Four,
            2 => Self::Eight,
            3 => Self::Up,
            4 => Self::Down,
            5 => Self::Left,
            6 => Self::Right,
            7 => Self::UpDown,
            8 => Self::LeftRight,
            _ => return None,
        })
    }

    /// The modes Game.exe counts read 4's frames for, in its order
    /// (the table by mode).
    pub const COUNTED: [Self; 8] = [
        Self::Four,
        Self::Eight,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::UpDown,
        Self::LeftRight,
    ];

    /// True while this mode's read 4 counter counts:
    /// while it reads a direction in `codes` and `keys` (`Self::code`).
    pub fn is_held(self, codes: &DirectionCodes, keys: &InputSnapshot) -> bool {
        self.code(codes, keys).is_some()
    }

    /// One key: up, down, left or right only.
    fn is_single_key(self) -> bool {
        matches!(self, Self::Up | Self::Down | Self::Left | Self::Right)
    }

    /// The numpad code a wait's held read takes: the modes of several keys their [`WaitCodes`] code, the
    /// single keys their key pressed this frame or
    /// held on a frame "4-Dir"'s wait code reads one,
    /// whatever else is held. `open`
    /// is Game.exe's `edx`: when false, only the single keys' presses
    /// answer.
    fn wait_code(self, wait: &WaitCodes, input: &ControlInput, open: bool) -> Option<i32> {
        let (held, pressed) = (&input.held, &input.pressed);
        let repeated = open && wait.four.is_some();
        let key = |held: bool, pressed: bool, direction: Direction| {
            (pressed || (held && repeated)).then_some(direction)
        };
        let read = match self {
            Self::None => None,
            Self::Four => wait.four.filter(|_| open),
            Self::Eight => wait.eight.filter(|_| open),
            Self::UpDown => wait.up_down.filter(|_| open),
            Self::LeftRight => wait.left_right.filter(|_| open),
            Self::Up => key(held.up, pressed.up, Direction::Up),
            Self::Down => key(held.down, pressed.down, Direction::Down),
            Self::Left => key(held.left, pressed.left, Direction::Left),
            Self::Right => key(held.right, pressed.right, Direction::Right),
        };
        read.map(numpad_code)
    }

    /// The numpad code this mode reads: the modes of several keys their
    /// code of the frame's `codes`, the single keys their own key in `keys`,
    /// whatever else is held.
    fn code(self, codes: &DirectionCodes, keys: &InputSnapshot) -> Option<i32> {
        let key = |held: bool, direction: Direction| held.then_some(direction);
        let read = match self {
            Self::None => None,
            Self::Four => codes.four,
            Self::Eight => codes.eight,
            Self::UpDown => codes.up_down,
            Self::LeftRight => codes.left_right,
            Self::Up => key(keys.up, Direction::Up),
            Self::Down => key(keys.down, Direction::Down),
            Self::Left => key(keys.left, Direction::Left),
            Self::Right => key(keys.right, Direction::Right),
        };
        read.map(numpad_code)
    }
}

/// Whether a wait that answered with `code` can be answered by the same key
/// again while it stays down. The direction codes (1 to 9) cannot: a held
/// direction repeats by system variables 15 and 16, so each repeat answers.
pub fn consumable(code: i32) -> bool {
    !(1..=9).contains(&code)
}

/// Whether the key a wait answered with `code` is still down in `input`:
/// confirm, cancel or Sub, a mouse button (20 to 22), a keyboard key
/// (`100 +` its code) or a pad button (301 to 315). The codes 301 to 355
/// name a keyboard key or a pad button, so either one down counts.
pub fn code_is_held(input: &ControlInput, code: i32) -> bool {
    let held = &input.held;
    match code {
        KEY_CONFIRM => held.action,
        KEY_CANCEL => held.cancel,
        KEY_SUB => held.sub,
        20 => held.mouse.left,
        21 => held.mouse.right,
        22 => held.mouse.middle,
        _ => {
            let keyboard = u8::try_from(code.wrapping_sub(KEYBOARD_CODE_BASE))
                .is_ok_and(|key| held.keys.is_held(key));
            let pad = (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS).contains(&code)
                && held.pad_buttons & pad_bit(code) != 0;
            keyboard || pad
        }
    }
}

/// A decoded command 123.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    /// Where the key code is stored (a variable reference).
    pub dest: i32,
    /// Which direction keys are read.
    pub directions: DirectionKeys,
    /// Whether the confirm key is read.
    pub confirm: bool,
    /// Whether the cancel key is read.
    pub cancel: bool,
    /// Whether the sub key is read.
    pub sub: bool,
    /// Wait until one of the keys is pressed, instead of reading them once.
    pub wait: bool,
    /// How the pressed key is reported.
    pub read: KeyRead,
    /// The device the command reads.
    pub device: KeyDevice,
}

impl KeyInput {
    /// Decodes `int_args`, resolving a single key's code with `resolve`
    /// (a variable reference); `None` for the forms not supported (see the
    /// module notes).
    pub fn decode(int_args: &[i32], resolve: impl FnOnce(i32) -> i32) -> Option<Self> {
        let (&dest, &flags) = (int_args.first()?, int_args.get(1)?);
        if flags & !KNOWN_FLAGS != 0 {
            return None;
        }
        let wait = flags & WAIT_FLAG != 0;
        let read = KeyRead::from_code((flags >> 16) & 0x0F)?;
        // Game.exe reads the key only with at least three arguments.
        let key = int_args
            .get(2)
            .filter(|_| flags & SINGLE_KEY_FLAG != 0)
            .map(|&raw| resolve(raw));
        let device = match (flags >> 8) & 0x0F {
            0 if key.is_none() => KeyDevice::Basic,
            1 => KeyDevice::Keyboard { key },
            2 => KeyDevice::Pad { key },
            3 => KeyDevice::Mouse {
                mode: MouseReadMode::from_flags(flags)?,
            },
            4 => KeyDevice::Stick {
                mode: u8::try_from(flags & 0x0F)
                    .ok()
                    .filter(|mode| (1..=14).contains(mode))?,
            },
            5 => KeyDevice::Pov {
                mode: u8::try_from(flags & 0x0F).ok()?,
            },
            _ => return None,
        };
        // The mouse, the stick and the hat read the low nibble as their mode, not as directions.
        let mouse = matches!(
            device,
            KeyDevice::Mouse { .. } | KeyDevice::Stick { .. } | KeyDevice::Pov { .. }
        );
        Some(Self {
            dest,
            directions: if mouse {
                DirectionKeys::None
            } else {
                DirectionKeys::from_code(flags & 0x0F)?
            },
            confirm: flags & CONFIRM_FLAG != 0,
            cancel: flags & CANCEL_FLAG != 0,
            sub: flags & SUB_FLAG != 0,
            wait,
            read,
            device,
        })
    }

    /// Whether a wait that answered with `code` consumes it ([`consumable`]): the key then reads
    /// as not pressed until it is let go. A keyboard read of one named key does not: it answers
    /// every time it is read while the key is down, which is how a game polls a held key (the
    /// dash common event waits on key A in a loop and needs it to answer on every pass).
    pub fn consumes(&self, code: i32) -> bool {
        consumable(code) && !matches!(self.device, KeyDevice::Keyboard { key: Some(_) })
    }

    /// Whether the command reads the mouse (device 3).
    pub fn reads_mouse(&self) -> bool {
        matches!(self.device, KeyDevice::Mouse { .. })
    }

    /// Whether the command reads the basic keys (device 0).
    pub fn reads_basic_keys(&self) -> bool {
        matches!(self.device, KeyDevice::Basic)
    }

    /// The code a poll (no wait) stores for `input`, or 0 when no key
    /// answers.
    pub fn poll(&self, input: &ControlInput) -> i32 {
        self.read_code(input, None)
    }

    /// The code that answers a wait in `input`, or 0 to keep waiting.
    /// `first` is the command's own frame, on which the
    /// keyboard and pad reads first note the keys already down.
    pub fn wait_code(&self, input: &ControlInput, first: bool) -> i32 {
        self.wait_code_except(input, first, None)
    }

    /// [`Self::wait_code`] with the key of code `consumed` (the one that
    /// answered the last wait, still down) read as not pressed: another key
    /// can answer, the consumed one cannot.
    pub fn wait_code_except(
        &self,
        input: &ControlInput,
        first: bool,
        consumed: Option<i32>,
    ) -> i32 {
        if self.read != KeyRead::FramesHeld && self.device == KeyDevice::Basic {
            return self.basic_code(input, true, consumed);
        }
        match self.read_code(input, Some(first)) {
            code if Some(code) == consumed => 0,
            code => code,
        }
    }

    /// The key read, `wait` being `Some(first)` for a wait.
    fn read_code(&self, input: &ControlInput, wait: Option<bool>) -> i32 {
        if self.read == KeyRead::FramesHeld {
            let frames = self.frames_held(&input.held_frames);
            return if frames == NO_KEY_RESULT { 0 } else { frames };
        }
        match self.device {
            KeyDevice::Basic => self.basic_code(input, wait.is_some(), None),
            KeyDevice::Keyboard { key } => keyboard_code(input, key, self.read, wait),
            KeyDevice::Pad { key } => pad_code(input, key, self.read, wait),
            KeyDevice::Mouse { mode } => mouse_code(input, mode, self.read, wait.is_some()),
            KeyDevice::Stick { .. } | KeyDevice::Pov { .. } => 0,
        }
    }

    /// Read 4: the frames held of the keys read, the
    /// greatest when several are (`cmovg`, counts of 0 or less passed
    /// over).
    ///
    /// The basic keys give the most frames of the buttons read and of the
    /// direction mode's counter (then the table
    /// the directions are read even when a button is held). The
    /// keyboard and pad give one key's count, or the most frames of the
    /// keys their scan of any key goes through.
    fn frames_held(&self, frames: &HeldFrames) -> i32 {
        match self.device {
            KeyDevice::Basic => {
                let buttons = [
                    (self.confirm, frames.confirm),
                    (self.cancel, frames.cancel),
                    (self.sub, frames.sub),
                ];
                buttons
                    .iter()
                    .filter_map(|&(on, count)| on.then_some(count))
                    .chain([frames.directions(self.directions)])
                    .fold(0, i32::max)
            }
            KeyDevice::Keyboard { key } => {
                match key.and_then(|key| u8::try_from(key.wrapping_sub(KEYBOARD_CODE_BASE)).ok()) {
                    Some(code) => frames.key(code),
                    None => KEYBOARD_SCANNED
                        .filter(|code| !KEYBOARD_SKIPPED.contains(code))
                        .map(|code| frames.key(code))
                        .fold(0, i32::max),
                }
            }
            KeyDevice::Mouse { .. } | KeyDevice::Stick { .. } | KeyDevice::Pov { .. } => 0,
            KeyDevice::Pad { key } => {
                let count = |code: i32| {
                    usize::try_from(code.saturating_sub(PAD_CODE_FIRST).saturating_add(1))
                        .map_or(0, |b| frames.pad_button(b))
                };
                let buttons = PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS;
                match key.filter(|key| (PAD_CODE_FIRST..=320).contains(key)) {
                    Some(code) if buttons.contains(&code) => count(code),
                    Some(_) => 0,
                    None => buttons.map(count).fold(0, i32::max),
                }
            }
        }
    }

    /// The basic keys: a held read waits for a
    /// press, or for confirm / cancel a repeat when system
    /// variable 59 / 60 is 1; the pressed
    /// and released reads are the same either way.
    fn basic_code(&self, input: &ControlInput, wait: bool, consumed: Option<i32>) -> i32 {
        let released = input.previous.pressed_since(&input.held);
        let read = |key: KeyOf, repeats: bool| match self.read {
            KeyRead::Held if wait => key(&input.pressed) || repeats,
            KeyRead::Held => key(&input.held),
            KeyRead::Pressed => key(&input.pressed),
            KeyRead::Released => key(&released),
            KeyRead::FramesHeld => false,
        };
        let buttons: [(bool, KeyOf, i32, bool); 3] = [
            (self.confirm, |k| k.action, KEY_CONFIRM, input.wait.confirm),
            (self.cancel, |k| k.cancel, KEY_CANCEL, input.wait.cancel),
            (self.sub, |k| k.sub, KEY_SUB, false),
        ];
        buttons
            .iter()
            .find_map(|&(on, key, code, repeats)| {
                (on && Some(code) != consumed && read(key, repeats)).then_some(code)
            })
            .or_else(|| self.direction_code(input, &released, wait))
            .unwrap_or(0)
    }

    /// The direction keys' code. A wait's held read takes the frame's
    /// [`WaitCodes`], unless confirm or
    /// cancel, read by the command, is held with system variable 59 / 60
    /// odd (`edx`): then only a single key's press
    /// answers.
    fn direction_code(
        &self,
        input: &ControlInput,
        released: &InputSnapshot,
        wait: bool,
    ) -> Option<i32> {
        let directions = self.directions;
        let now = || directions.code(&input.directions, &input.held);
        let before = || directions.code(&input.previous_directions, &input.previous);
        match self.read {
            KeyRead::Held if wait => {
                let wait = &input.wait;
                let open = !(self.confirm && wait.confirm_holds && input.held.action)
                    && !(self.cancel && wait.cancel_holds && input.held.cancel);
                directions.wait_code(wait, input, open)
            }
            KeyRead::Held => now(),
            KeyRead::Pressed if directions.is_single_key() => {
                directions.code(&input.directions, &input.pressed)
            }
            KeyRead::Pressed => (now() != before()).then_some(now())?,
            KeyRead::Released if directions.is_single_key() => {
                directions.code(&input.directions, released)
            }
            KeyRead::Released => match now() {
                None => before(),
                Some(_) => None,
            },
            KeyRead::FramesHeld => None,
        }
    }
}

/// Reads one key of a snapshot.
type KeyOf = fn(&InputSnapshot) -> bool;

/// Whether key `code`'s state in `now` after `before` is what `read` looks
/// for: held, pressed or released. A wait's held read takes a press
/// (a key down the frame before is passed over).
fn key_matches(read: KeyRead, now: bool, before: bool, wait: bool) -> bool {
    match read {
        KeyRead::Held if wait => now && !before,
        KeyRead::Held => now,
        KeyRead::Pressed => now && !before,
        KeyRead::Released => !now && before,
        KeyRead::FramesHeld => false,
    }
}

/// A keyboard read: a key code from 100 to 355 is that key
/// alone, its code if it matches; any other reads the first key of
/// [`KEYBOARD_SCANNED`] that matches, less [`KEYBOARD_SKIPPED`]. A wait
/// for any key also passes over a key down the frame before (so a release
/// never answers it) and, on the command's own frame, the
/// first key pressed on it, which the command noted.
fn keyboard_code(input: &ControlInput, key: Option<i32>, read: KeyRead, wait: Option<bool>) -> i32 {
    let state = |code: u8| {
        (
            input.held.keys.is_held(code),
            input.previous.keys.is_held(code),
        )
    };
    let matches = |code: u8| {
        let (now, before) = state(code);
        key_matches(read, now, before, wait.is_some())
    };
    let single = key.and_then(|key| u8::try_from(key.wrapping_sub(KEYBOARD_CODE_BASE)).ok());
    if let Some(code) = single {
        // One named key answers while it is down, a wait's too: only the scan for any key passes
        // over a key that was down the frame before.
        let (now, before) = state(code);
        return if key_matches(read, now, before, false) {
            keyboard_read(code)
        } else {
            0
        };
    }
    let mut scanned = KEYBOARD_SCANNED.filter(|code| !KEYBOARD_SKIPPED.contains(code));
    let noted = (wait == Some(true))
        .then(|| {
            scanned.clone().find(|&code| {
                let (now, before) = state(code);
                now && !before
            })
        })
        .flatten();
    scanned
        .find(|&code| matches(code) && (wait.is_none() || (!state(code).1 && Some(code) != noted)))
        .map_or(0, keyboard_read)
}

/// The code a key of the keyboard table reads as: its table index from 100.
fn keyboard_read(code: u8) -> i32 {
    KEYBOARD_CODE_BASE.saturating_add(i32::from(code))
}

/// The bit of the pad-button mask that pad `code` (301 and up) reads; 0 outside the
/// 15 buttons.
fn pad_bit(code: i32) -> u16 {
    u32::try_from(code.wrapping_sub(PAD_CODE_FIRST))
        .ok()
        .and_then(|button| 1u16.checked_shl(button))
        .unwrap_or(0)
}

/// The bit of the pad-button mask of button `n` (`1..=15`); 0 for any other number.
fn pad_button_bit(n: u8) -> u16 {
    n.checked_sub(1)
        .filter(|&bit| bit < 15)
        .and_then(|bit| 1u16.checked_shl(u32::from(bit)))
        .unwrap_or(0)
}

/// The numpad digit a direction reads as (its discriminant, `Direction::Up` 8).
fn numpad_code(direction: Direction) -> i32 {
    #[allow(
        clippy::as_conversions,
        reason = "`Direction` is `repr(u8)` and its discriminants are the numpad digits"
    )]
    let digit = direction as u8;
    i32::from(digit)
}

/// A mouse read: the position of the pointer, or for the
/// buttons the code of the first one read that matches (left 20, right 21,
/// middle 22), which a pressed or released read judges from the frame before
/// as a key's does. The wheel (mode 3) reads the signed notches the pointer's
/// snapshot holds ([`crate::input::MouseState::wheel`]): positive up, negative
/// down, 0 when it did not turn.
fn mouse_code(input: &ControlInput, mode: MouseReadMode, read: KeyRead, wait: bool) -> i32 {
    match mode {
        MouseReadMode::PositionX => input.held.mouse.x,
        MouseReadMode::PositionY => input.held.mouse.y,
        MouseReadMode::Wheel => input.held.mouse.wheel,
        MouseReadMode::Buttons {
            left,
            right,
            middle,
        } => {
            let (now, before) = (input.held.mouse, input.previous.mouse);
            [
                (left, 20, now.left, before.left),
                (right, 21, now.right, before.right),
                (middle, 22, now.middle, before.middle),
            ]
            .into_iter()
            .find(|&(asked, _, now, before)| asked && key_matches(read, now, before, wait))
            .map_or(0, |(_, code, _, _)| code)
        }
    }
}

/// A pad read: a code from 301 to 320 is that button alone
/// (316..320 name none and read 0), its code if it matches; any other
/// reads the first button that matches, from button 1. A held read's wait
/// for any button passes over the buttons down on the command's own frame
/// (noted as a mask).
fn pad_code(input: &ControlInput, key: Option<i32>, read: KeyRead, wait: Option<bool>) -> i32 {
    let matches = |code: i32| {
        (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS).contains(&code) && {
            let now = input.held.pad_buttons & pad_bit(code) != 0;
            let before = input.previous.pad_buttons & pad_bit(code) != 0;
            key_matches(read, now, before, wait.is_some())
        }
    };
    match key.filter(|key| (PAD_CODE_FIRST..=320).contains(key)) {
        Some(code) => {
            if matches(code) {
                code
            } else {
                0
            }
        }
        None => {
            let noted = match (wait, read) {
                (Some(true), KeyRead::Held) => input.held.pad_buttons,
                _ => 0,
            };
            (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS)
                .find(|&code| matches(code) && noted & pad_bit(code) == 0)
                .unwrap_or(0)
        }
    }
}

/// The first value of a command argument that is a variable reference and not a literal.
const VARIABLE_REFERENCE_FROM: i32 = 1_000_000;
/// Pad buttons 5 to 15 (`305..=315`): shoulders, triggers and the rest.
const EXTENDED_PAD_CODES: std::ops::RangeInclusive<i32> = 305..=315;

/// The controls a game reads, found by looking at its key input commands (command 123) without
/// running it: what the touch gamepad needs to show and what the library tells the player.
///
/// Only the reads a command spells out are seen. A key code held in a variable is unknown, so it
/// counts as the widest read it could be (an extra button on the screen, never a missing one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRequirements {
    /// The game reads the confirm key (the basic keys, or pad button 1).
    pub confirm: bool,
    /// The game reads the cancel key (the basic keys, or pad button 2).
    pub cancel: bool,
    /// The game reads the Sub key (the basic keys, or pad button 3); the game's dash is this key.
    pub sub: bool,
    /// The game reads pad button 4.
    pub button_4: bool,
    /// The game reads pad buttons 5 to 15.
    pub extended_buttons: bool,
    /// The game reads the mouse (device 3).
    pub mouse: bool,
    /// The game reads the keyboard (device 1), a key no touch button stands for.
    pub keyboard: bool,
    /// The keyboard keys a read of one named key spells out (`100 +` its `DirectInput` code),
    /// less the keys the basic controls already stand for (`BASIC_STAND_INS`).
    pub extra_keys: KeyboardKeys,
    /// The pad buttons a read of one named button spells out: bit `n` is button `n + 1` (code
    /// `301 + n`). A button held in a variable is unknown and sets no bit.
    pub pad_mask: u16,
}

/// The `DirectInput` keys the basic controls stand for, which a quick key never needs: the
/// arrows, Z / X / C, Enter, Space, Escape, Backspace and the Shifts.
const BASIC_STAND_INS: [u8; 13] = [
    0xC8, 0xD0, 0xCB, 0xCD, 0x2C, 0x2D, 0x2E, 0x1C, 0x39, 0x01, 0x0E, 0x2A, 0x36,
];
/// `DIK_LCONTROL` and `DIK_RCONTROL`.
const CONTROL_KEYS: [u8; 2] = [0x1D, 0x9D];
/// The most [`QuickKey`]s [`KeyRequirements::suggested_quick_keys`] gives.
pub const MAX_QUICK_KEYS: usize = 6;
/// The first pad button a quick key is offered for: the touch pad shows buttons 1 to 3 (or 4).
const QUICK_PAD_FIRST: u8 = 4;

/// One key a touch player can hold from the Quick Actions edge pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickKey {
    /// The Sub key (key code 12), with Left Shift held for the keyboard device.
    Sub,
    /// Left Ctrl (`DIK_LCONTROL`), a game's usual message skip.
    Ctrl,
    /// The keyboard key of this `DirectInput` code.
    Keyboard(u8),
    /// Pad button `n` (`1..=15`, code `300 + n`).
    PadButton(u8),
}

impl QuickKey {
    /// A short label for the key's button: `"CTRL"`, `"SUB"`, the key's name (`"A"`, `"Tab"`,
    /// `"F1"`), or `"P4"` to `"P15"` for a pad button.
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Sub => "SUB".into(),
            Self::Ctrl => "CTRL".into(),
            Self::Keyboard(dik) => match dik_name(dik) {
                "" => format!("K{dik:02X}").into(),
                name => name.into(),
            },
            Self::PadButton(n) => format!("P{n}").into(),
        }
    }

    /// Holds this key in `input`: the Sub key and Left Shift, Left Ctrl, a keyboard key, or a
    /// pad button (outside `1..=15` none).
    pub fn hold(self, input: &mut InputSnapshot) {
        match self {
            Self::Sub => {
                input.sub = true;
                input.keys.set(DIK_LSHIFT, true);
            }
            Self::Ctrl => input.keys.set(DIK_LCONTROL, true),
            Self::Keyboard(dik) => input.keys.set(dik, true),
            Self::PadButton(n) => input.pad_buttons |= pad_button_bit(n),
        }
    }
}

/// `DIK_LCONTROL`.
pub const DIK_LCONTROL: u8 = 0x1D;
/// `DIK_LSHIFT`.
pub const DIK_LSHIFT: u8 = 0x2A;

impl KeyRequirements {
    /// Nothing is read yet: where a scan starts.
    pub const NONE: Self = Self {
        confirm: false,
        cancel: false,
        sub: false,
        button_4: false,
        extended_buttons: false,
        mouse: false,
        keyboard: false,
        extra_keys: KeyboardKeys::NONE,
        pad_mask: 0,
    };

    /// Takes in command `opcode` with `int_args`; any command but 123 changes nothing.
    pub fn observe(&mut self, opcode: u32, int_args: &[i32]) {
        if opcode != crate::interpreter::OPCODE_KEY_INPUT {
            return;
        }
        let Some(&flags) = int_args.get(1) else {
            return;
        };
        let key = int_args
            .get(2)
            .copied()
            .filter(|_| flags & SINGLE_KEY_FLAG != 0);
        match (flags >> 8) & 0x0F {
            // The basic keys: bits 4, 5 and 6 name confirm, cancel and sub.
            0 if key.is_none() => {
                self.confirm |= flags & CONFIRM_FLAG != 0;
                self.cancel |= flags & CANCEL_FLAG != 0;
                self.sub |= flags & SUB_FLAG != 0;
            }
            1 => {
                self.keyboard = true;
                self.observe_keyboard_key(key);
            }
            2 => self.observe_pad_key(key),
            // The low bits of a mouse read are its buttons and mode, not the basic keys.
            3 => self.mouse = true,
            _ => {}
        }
    }

    /// A keyboard read of the key `key` names (`100 +` its `DirectInput` code); a key the basic
    /// controls stand for, or one held in a variable, is no extra key.
    fn observe_keyboard_key(&mut self, key: Option<i32>) {
        if let Some(dik) = key
            .and_then(keyboard_dik)
            .filter(|dik| !BASIC_STAND_INS.contains(dik))
        {
            self.extra_keys.set(dik, true);
        }
    }

    /// A pad read of the button `key` names (`300 +` its number); none names any button, which
    /// asks for no one in particular.
    fn observe_pad_key(&mut self, key: Option<i32>) {
        let Some(code) = key else {
            return;
        };
        if (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS).contains(&code) {
            self.pad_mask |= pad_bit(code);
        }
        match code {
            301 => self.confirm = true,
            302 => self.cancel = true,
            303 => self.sub = true,
            304 => self.button_4 = true,
            code if EXTENDED_PAD_CODES.contains(&code) => self.extended_buttons = true,
            // A code held in a variable could be any button.
            code if code >= VARIABLE_REFERENCE_FROM => {
                self.sub = true;
                self.button_4 = true;
            }
            _ => {}
        }
    }

    /// Adds what `other` reads to what this reads.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            confirm: self.confirm || other.confirm,
            cancel: self.cancel || other.cancel,
            sub: self.sub || other.sub,
            button_4: self.button_4 || other.button_4,
            extended_buttons: self.extended_buttons || other.extended_buttons,
            mouse: self.mouse || other.mouse,
            keyboard: self.keyboard || other.keyboard,
            extra_keys: self.extra_keys.union(&other.extra_keys),
            pad_mask: self.pad_mask | other.pad_mask,
        }
    }

    /// The keys worth a button on the Quick Actions edge pill, at most [`MAX_QUICK_KEYS`], each
    /// once and always in the same order: Ctrl when the game reads either Ctrl key, Sub when it
    /// reads Sub, then its other named keyboard keys by `DirectInput` code and its pad buttons 4
    /// to 15 by number.
    pub fn suggested_quick_keys(&self) -> Vec<QuickKey> {
        let ctrl = CONTROL_KEYS.iter().any(|&dik| self.extra_keys.is_held(dik));
        let keys = self
            .extra_keys
            .iter()
            .filter(|dik| !CONTROL_KEYS.contains(dik))
            .map(QuickKey::Keyboard);
        let buttons = (QUICK_PAD_FIRST..=15)
            .filter(|&n| self.pad_mask & pad_button_bit(n) != 0)
            .map(QuickKey::PadButton);
        ctrl.then_some(QuickKey::Ctrl)
            .into_iter()
            .chain(self.sub.then_some(QuickKey::Sub))
            .chain(keys)
            .chain(buttons)
            .take(MAX_QUICK_KEYS)
            .collect()
    }

    /// The controls in words, as the library's details sheet lists them:
    /// `D-Pad • Confirm • Cancel • Sub`. Every game is walked with the D-pad and answered with
    /// confirm and cancel (its messages and menus), so those come first whatever the scan saw.
    pub fn summary(&self) -> String {
        let mut parts = vec!["D-Pad", "Confirm", "Cancel"];
        for (read, name) in [
            (self.sub, "Sub"),
            (self.button_4, "Button 4"),
            (self.extended_buttons, "Buttons 5+"),
            (self.keyboard, "Keyboard"),
            (self.mouse, "Mouse"),
        ] {
            if read {
                parts.push(name);
            }
        }
        parts.join(" \u{2022} ")
    }
}

impl Default for KeyRequirements {
    /// What a game is assumed to need when it was not scanned: the three basic buttons.
    fn default() -> Self {
        Self {
            confirm: true,
            cancel: true,
            sub: true,
            ..Self::NONE
        }
    }
}

/// What the key input commands among `commands` read: a stateless pass that allocates nothing.
/// Feed it every command list of a game (the common events and the events of each map) and
/// [`KeyRequirements::union`] the results.
pub fn scan_key_requirements<'a>(
    commands: impl IntoIterator<Item = &'a wolf_parsers::EventCommand>,
) -> KeyRequirements {
    let mut found = KeyRequirements::NONE;
    for command in commands {
        found.observe(command.command_type, &command.int_args);
    }
    found
}

#[cfg(test)]
mod tests;
