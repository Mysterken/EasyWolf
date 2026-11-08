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
//! Not supported (the command is skipped and its variable reads 0): the
//! stick and touch devices (4 and up) and a single basic key. The Sample
//! Game uses neither.

use crate::direction::Direction;
use crate::input::{DirectionCodes, HeldFrames, InputSnapshot, WaitCodes};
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
    Keyboard { key: Option<i32> },
    /// Any pad button, or the one `key` names (`300 +` its number).
    Pad { key: Option<i32> },
    /// The mouse (device 3), read as `mode` says.
    Mouse { mode: MouseReadMode },
}

/// What a mouse read gives, from the low nibble of the flags (the jump
/// table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseReadMode {
    /// Mode 0: the buttons named by bits 4, 5 and 6 (codes 20, 21, 22).
    Buttons {
        left: bool,
        right: bool,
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
    None,
    /// 2, 4, 6, 8.
    Four,
    /// 1 to 9.
    Eight,
    Up,
    Down,
    Left,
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
    /// while it reads a direction in `codes` and `keys` ([`Self::code`]).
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
        read.map(|d| i32::from(d as u8))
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
        read.map(|d| i32::from(d as u8))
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
                && held.pad_buttons & (1u16 << (code - PAD_CODE_FIRST)) != 0;
            keyboard || pad
        }
    }
}

/// A decoded command 123.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    /// Where the key code is stored (a variable reference).
    pub dest: i32,
    pub directions: DirectionKeys,
    pub confirm: bool,
    pub cancel: bool,
    pub sub: bool,
    /// Wait until one of the keys is pressed, instead of reading them once.
    pub wait: bool,
    pub read: KeyRead,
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
            _ => return None,
        };
        // The mouse reads the low nibble as its mode, not as directions.
        let mouse = matches!(device, KeyDevice::Mouse { .. });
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
            KeyDevice::Mouse { .. } => 0,
            KeyDevice::Pad { key } => {
                let count = |code: i32| {
                    usize::try_from(code - PAD_CODE_FIRST + 1).map_or(0, |b| frames.pad_button(b))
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
        return if matches(code) {
            KEYBOARD_CODE_BASE + i32::from(code)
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
        .map_or(0, |code| KEYBOARD_CODE_BASE + i32::from(code))
}

/// A mouse read: the position of the pointer, or for the
/// buttons the code of the first one read that matches (left 20, right 21,
/// middle 22), which a pressed or released read judges from the frame before
/// as a key's does. The wheel is not kept: it reads 0.
fn mouse_code(input: &ControlInput, mode: MouseReadMode, read: KeyRead, wait: bool) -> i32 {
    match mode {
        MouseReadMode::PositionX => input.held.mouse.x,
        MouseReadMode::PositionY => input.held.mouse.y,
        MouseReadMode::Wheel => 0,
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
    let bit = |code: i32| 1u16 << (code - PAD_CODE_FIRST);
    let matches = |code: i32| {
        (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS).contains(&code) && {
            let now = input.held.pad_buttons & bit(code) != 0;
            let before = input.previous.pad_buttons & bit(code) != 0;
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
                .find(|&code| matches(code) && noted & bit(code) == 0)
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
}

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
            1 => self.keyboard = true,
            2 => self.observe_pad_key(key),
            // The low bits of a mouse read are its buttons and mode, not the basic keys.
            3 => self.mouse = true,
            _ => {}
        }
    }

    /// A pad read of the button `key` names (`300 +` its number); none names any button, which
    /// asks for no one in particular.
    fn observe_pad_key(&mut self, key: Option<i32>) {
        let Some(code) = key else {
            return;
        };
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
        }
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
mod tests {
    use super::*;
    use crate::input::{DirectionRepeat, DirectionState, HeldFrames, RepeatSettings};
    use pretty_assertions::assert_eq;

    /// Decodes with variable references reading as themselves.
    fn decode(int_args: &[i32]) -> Option<KeyInput> {
        KeyInput::decode(int_args, |raw| raw)
    }

    impl KeyInput {
        /// A poll of `keys`, held since the frame before.
        fn code(&self, keys: &InputSnapshot) -> i32 {
            self.poll(&ControlInput::between(keys, keys))
        }
    }

    fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
        let mut keys = InputSnapshot::default();
        f(&mut keys);
        keys
    }

    #[test]
    fn only_device_0_reads_the_basic_keys() {
        let reads = |flags| decode(&[1_600_010, flags]).unwrap().reads_basic_keys();
        assert!(reads(0x01));
        assert!(reads(0xB0));
        assert!(!reads(0x101), "keyboard");
        assert!(!reads(0x201), "pad");
        assert!(!reads(0x20310), "mouse");
    }

    #[test]
    fn a_wait_is_kept_over_a_poll_of_the_same_tick() {
        let mut reads = BasicKeyReads::default();
        reads.record(false, BasicKeyRead::Polled);
        reads.record(false, BasicKeyRead::Waiting);
        reads.record(false, BasicKeyRead::Polled);
        reads.record(true, BasicKeyRead::Polled);
        assert_eq!(
            reads,
            BasicKeyReads {
                main: Some(BasicKeyRead::Waiting),
                parallel: Some(BasicKeyRead::Polled),
            }
        );
    }

    #[test]
    fn decodes_the_sample_game_forms() {
        // "Pausing Message": wait for confirm or cancel.
        let pause = decode(&[1_600_010, 176]).unwrap();
        assert_eq!(
            pause,
            KeyInput {
                dest: 1_600_010,
                directions: DirectionKeys::None,
                confirm: true,
                cancel: true,
                sub: false,
                wait: true,
                read: KeyRead::Held,
                device: KeyDevice::Basic,
            }
        );
        // "Check the up and down keys" / "the left and right keys".
        let up_down = decode(&[1_600_020, 7]).unwrap();
        assert_eq!(
            (up_down.directions, up_down.wait),
            (DirectionKeys::UpDown, false)
        );
        let left_right = decode(&[1_600_021, 8]).unwrap();
        assert_eq!(left_right.directions, DirectionKeys::LeftRight);
        // U-Window "End with Sub Key": 4 directions and all three buttons.
        let select = decode(&[1_600_020, 241]).unwrap();
        assert!(select.confirm && select.cancel && select.sub && select.wait);
        assert_eq!(select.directions, DirectionKeys::Four);
        // The key-config screens (CE 132 lines 432 and 508): any keyboard
        // key, any pad button; the basic keys' bits are not read.
        let keyboard = decode(&[1_600_021, 257, 100]).unwrap();
        assert_eq!(keyboard.device, KeyDevice::Keyboard { key: None });
        let pad = decode(&[1_600_021, 512, 100]).unwrap();
        assert_eq!(pad.device, KeyDevice::Pad { key: None });
        // CE 131 line 31: is Left Ctrl (100 + DIK_LCONTROL) held? The code
        // is a variable reference, resolved once.
        let ctrl = KeyInput::decode(&[1_600_004, 4352, 1_600_001], |_| 129).unwrap();
        assert_eq!(ctrl.device, KeyDevice::Keyboard { key: Some(129) });
        // Read 4 counts frames.
        assert_eq!(
            decode(&[1, 0x4_0100]).map(|input| input.read),
            Some(KeyRead::FramesHeld)
        );
        // A wait with read 4.
        assert_eq!(
            decode(&[1, 0x4_0090]).map(|key| (key.wait, key.read)),
            Some((true, KeyRead::FramesHeld))
        );
        // Not supported: the stick device, a single basic key, the reads
        // past 4, unknown bits; bad directions; too few arguments.
        for args in [
            &[1, 0x400][..],
            &[1, 0x1000, 10],
            &[1, 0x5_0010],
            &[1, 0x2000],
            &[1, 9],
            &[1],
        ] {
            assert_eq!(decode(args), None, "{args:?}");
        }
    }

    #[test]
    fn decodes_mouse_left_click_pressed() {
        // Woditor v3 common event 40: 0x20310, the left button, pressed.
        let click = decode(&[1_600_010, 131_856]).unwrap();
        assert_eq!(
            (click.device, click.read),
            (
                KeyDevice::Mouse {
                    mode: MouseReadMode::Buttons {
                        left: true,
                        right: false,
                        middle: false,
                    },
                },
                KeyRead::Pressed
            )
        );
        // Without mouse telemetry nothing is clicked.
        assert_eq!(click.code(&InputSnapshot::default()), 0);
    }

    #[test]
    fn the_mouse_buttons_read_20_21_and_22_when_pressed() {
        use crate::input::MouseState;
        let mouse = |left, right, middle| InputSnapshot {
            mouse: MouseState {
                x: 40,
                y: 50,
                left,
                right,
                middle,
                wheel: 0,
                ..MouseState::NONE
            },
            ..InputSnapshot::default()
        };
        // The frame a button goes down (nothing was held before).
        let press = |input: &KeyInput, now: InputSnapshot| input.poll(&ControlInput::press(now));
        // CE 40's `0x20310`: the left button, read 2 (pressed this frame).
        let left = decode(&[1_600_010, 131_856]).unwrap();
        assert_eq!(press(&left, mouse(true, false, false)), 20);
        assert_eq!(press(&left, mouse(false, true, true)), 0, "other buttons");
        // The right (`0x20320`) and the middle (`0x20340`) button.
        let right = decode(&[1_600_010, 0x2_0320]).unwrap();
        let middle = decode(&[1_600_010, 0x2_0340]).unwrap();
        assert_eq!(press(&right, mouse(false, true, false)), 21);
        assert_eq!(press(&middle, mouse(false, false, true)), 22);
        // A button read together answers with the first one down.
        let any = decode(&[1_600_010, 0x2_0370]).unwrap();
        assert_eq!(press(&any, mouse(false, true, true)), 21);
        assert_eq!(press(&any, mouse(true, true, true)), 20);
    }

    #[test]
    fn a_held_button_is_pressed_once_and_released_once() {
        use crate::input::MouseState;
        let down = InputSnapshot {
            mouse: MouseState {
                left: true,
                ..MouseState::default()
            },
            ..InputSnapshot::default()
        };
        let up = InputSnapshot::default();
        let step = |before: InputSnapshot, now: InputSnapshot| ControlInput {
            held: now,
            previous: before,
            pressed: now.pressed_since(&before),
            ..ControlInput::press(now)
        };
        let pressed = decode(&[0, 0x2_0310]).unwrap();
        let held = decode(&[0, 0x1_0310]).unwrap();
        let released = decode(&[0, 0x3_0310]).unwrap();
        assert_eq!(pressed.poll(&step(up, down)), 20, "the frame it goes down");
        assert_eq!(pressed.poll(&step(down, down)), 0, "not again while held");
        assert_eq!(held.poll(&step(down, down)), 20);
        assert_eq!(released.poll(&step(down, up)), 20);
        assert_eq!(released.poll(&step(up, up)), 0);
    }

    #[test]
    fn the_mouse_position_reads_the_pointer_and_the_wheel_nothing() {
        use crate::input::MouseState;
        let at = InputSnapshot {
            mouse: MouseState {
                x: 123,
                y: -4,
                ..MouseState::default()
            },
            ..InputSnapshot::default()
        };
        assert_eq!(decode(&[0, 0x301]).unwrap().code(&at), 123);
        assert_eq!(decode(&[0, 0x302]).unwrap().code(&at), -4);
        assert_eq!(decode(&[0, 0x303]).unwrap().code(&at), 0);
    }

    #[test]
    fn decodes_the_mouse_position_and_wheel_modes() {
        let mode = |flags| match decode(&[1_600_010, flags]).unwrap().device {
            KeyDevice::Mouse { mode } => mode,
            device => panic!("not the mouse: {device:?}"),
        };
        assert_eq!(mode(0x301), MouseReadMode::PositionX);
        assert_eq!(mode(0x302), MouseReadMode::PositionY);
        assert_eq!(mode(0x303), MouseReadMode::Wheel);
        assert_eq!(decode(&[1_600_010, 0x304]), None);
        // Every read of the mouse gives 0 without telemetry, a wait included.
        for flags in [0x301, 0x302, 0x303, 0x370, 0x4_0370, 0x3_0350] {
            let input = decode(&[1_600_010, flags]).unwrap();
            assert_eq!(input.code(&InputSnapshot::default()), 0, "{flags:#x}");
        }
    }

    #[test]
    fn keyboard_reads_give_100_plus_the_key_code() {
        let held = |codes: &[u8]| {
            keys(|k| {
                for &code in codes {
                    k.keys.set(code, true);
                }
            })
        };
        let any = decode(&[0, 0x101, 100]).unwrap();
        assert_eq!(any.code(&held(&[])), 0);
        assert_eq!(any.code(&held(&[0x2C])), 144, "Z");
        assert_eq!(any.code(&held(&[0x2D, 0x2C])), 144, "the lowest code");
        // Escape, Enter, Shift, Space... are passed over, and codes past
        // 0x92 (the arrows, right Ctrl) are not read.
        assert_eq!(any.code(&held(&[0x01, 0x1C, 0x2A, 0x39, 0xC8, 0x9D])), 0);
        assert_eq!(any.code(&held(&[0x92])), 246);
        // One key: its code when held, else 0, whatever else is held.
        let ctrl = decode(&[0, 0x1100, 129]).unwrap();
        assert_eq!(ctrl.code(&held(&[0x1D])), 129);
        assert_eq!(ctrl.code(&held(&[0x2C])), 0);
        let up = decode(&[0, 0x1100, 100 + 0xC8]).unwrap();
        assert_eq!(up.code(&held(&[0xC8])), 300, "single keys reach every code");
        // A code outside 100..=355 reads any key.
        let outside = decode(&[0, 0x1100, 99]).unwrap();
        assert_eq!(outside.code(&held(&[0x2C])), 144);
        // Read 1 is read 0.
        let read_one = decode(&[0, 0x1_1100, 129]).unwrap();
        assert_eq!(read_one.code(&held(&[0x1D])), 129);
    }

    #[test]
    fn pad_reads_give_300_plus_the_button() {
        let buttons = |bits: u16| keys(|k| k.pad_buttons = bits);
        let any = decode(&[0, 0x200, 100]).unwrap();
        assert_eq!(any.code(&buttons(0)), 0);
        assert_eq!(any.code(&buttons(0b1)), 301);
        assert_eq!(any.code(&buttons(0b110)), 302, "the lowest button");
        assert_eq!(any.code(&buttons(1 << 14)), 315);
        assert_eq!(any.code(&buttons(1 << 15)), 0, "no button 16");
        let third = decode(&[0, 0x1200, 303]).unwrap();
        assert_eq!(third.code(&buttons(0b100)), 303);
        assert_eq!(third.code(&buttons(0b1)), 0);
        let none = decode(&[0, 0x1200, 318]).unwrap();
        assert_eq!(none.code(&buttons(u16::MAX)), 0);
    }

    #[test]
    fn idle_keys_read_zero() {
        for flags in [1, 2, 7, 8, 16, 48, 176, 241] {
            let input = decode(&[0, flags]).unwrap();
            assert_eq!(input.code(&InputSnapshot::default()), 0, "{flags}");
        }
    }

    #[test]
    fn each_key_reads_its_code() {
        let all = decode(&[0, 0x72]).unwrap(); // 8 directions + buttons
        assert_eq!(all.code(&keys(|k| k.action = true)), KEY_CONFIRM);
        assert_eq!(all.code(&keys(|k| k.cancel = true)), KEY_CANCEL);
        assert_eq!(all.code(&keys(|k| k.sub = true)), KEY_SUB);
        assert_eq!(all.code(&keys(|k| k.up = true)), 8);
        assert_eq!(all.code(&keys(|k| k.down = true)), 2);
        assert_eq!(all.code(&keys(|k| k.left = true)), 4);
        assert_eq!(all.code(&keys(|k| k.right = true)), 6);
        assert_eq!(
            all.code(&keys(|k| (k.down, k.right) = (true, true))),
            3,
            "8 directions read diagonals"
        );
        // Keys outside the mask read 0: Town Exit's confirm/cancel poll.
        let town_exit = decode(&[0, 48]).unwrap();
        assert_eq!(town_exit.code(&keys(|k| k.sub = true)), 0);
        assert_eq!(town_exit.code(&keys(|k| k.up = true)), 0);
        assert!(town_exit.code(&keys(|k| k.cancel = true)) >= 10);
    }

    #[test]
    fn direction_modes_filter_axes() {
        let read =
            |flags: i32, f: fn(&mut InputSnapshot)| decode(&[0, flags]).unwrap().code(&keys(f));
        let down_right = |k: &mut InputSnapshot| (k.down, k.right) = (true, true);
        // Down and right pressed together: right, gone through later,
        // counts for 4 directions.
        assert_eq!(read(1, down_right), 6);
        assert_eq!(read(7, down_right), 2);
        assert_eq!(read(8, down_right), 6);
        assert_eq!(read(7, |k| k.left = true), 0, "up/down ignores left");
        assert_eq!(read(8, |k| k.up = true), 0);
        assert_eq!(read(3, |k| k.up = true), 8);
        assert_eq!(read(3, |k| k.down = true), 0);
        assert_eq!(read(4, |k| k.down = true), 2);
        assert_eq!(read(5, |k| k.left = true), 4);
        assert_eq!(read(6, |k| k.right = true), 6);
        assert_eq!(read(6, |k| k.left = true), 0);
        // Buttons come before directions.
        assert_eq!(read(0x31, |k| (k.up, k.action) = (true, true)), KEY_CONFIRM);
    }

    /// The frame holding `now` after one holding `before`.
    fn frame(before: InputSnapshot, now: InputSnapshot) -> ControlInput {
        ControlInput::between(&now, &before)
    }

    /// The direction codes of each frame holding `frames` in turn, from
    /// rest.
    fn settle(frames: &[InputSnapshot]) -> Vec<DirectionCodes> {
        let mut state = DirectionState::NONE;
        let mut before = InputSnapshot::NONE;
        frames
            .iter()
            .map(|now| {
                state = state.next(now, &before);
                before = *now;
                state.codes()
            })
            .collect()
    }

    /// The last frame of `frames` held in turn from rest, as the event
    /// runner hands it to command 123.
    fn last_frame(frames: &[InputSnapshot]) -> ControlInput {
        let codes = settle(frames);
        let at = |index: Option<usize>| index.and_then(|i| frames.get(i)).copied();
        let last = frames.len().checked_sub(1);
        let now = at(last).unwrap_or_default();
        let before = at(last.and_then(|i| i.checked_sub(1))).unwrap_or_default();
        ControlInput {
            directions: codes.last().copied().unwrap_or_default(),
            previous_directions: codes.iter().rev().nth(1).copied().unwrap_or_default(),
            ..ControlInput::between(&now, &before)
        }
    }

    /// The last frame of `frames` held in turn from rest, with its wait
    /// codes and frames counted, as the event runner makes it with the
    /// key repeat `settings`.
    fn wait_frame(frames: &[InputSnapshot], settings: &RepeatSettings) -> ControlInput {
        let mut state = DirectionState::NONE;
        let mut repeat = DirectionRepeat::NONE;
        let mut held = HeldFrames::NONE;
        let mut before = InputSnapshot::NONE;
        let mut control = ControlInput::NONE;
        for now in frames {
            let previous = state.codes();
            state = state.next(now, &before);
            let codes = state.codes();
            repeat = repeat.next(&codes, &previous);
            held.update(now, &codes);
            control = ControlInput {
                held_frames: held,
                directions: codes,
                previous_directions: previous,
                wait: WaitCodes::pressed(now, &before, &codes, &previous)
                    .repeated(&codes, repeat, &held, settings),
                ..ControlInput::between(now, &before)
            };
            before = *now;
        }
        control
    }

    #[test]
    fn direction_waits_read_the_wait_codes() {
        // The held read of a wait.
        let up = keys(|k| k.up = true);
        let down = keys(|k| k.down = true);
        let up_down = keys(|k| (k.up, k.down) = (true, true));
        let up_left = keys(|k| (k.up, k.left) = (true, true));
        let wait = |mode: i32, frames: &[InputSnapshot]| {
            decode(&[0, 0x80 | mode])
                .unwrap()
                .wait_code(&wait_frame(frames, &RepeatSettings::DEFAULT), false)
        };
        // 4-Dir: this frame's press; a key held on does not answer.
        assert_eq!(wait(1, &[up]), 8);
        assert_eq!(wait(1, &[up, up]), 0);
        assert_eq!(wait(1, &[up, up_left]), 4);
        assert_eq!(wait(1, &[up_left, up]), 0, "a release presses nothing");
        // 8-Dir: a changed code; a diagonal held on does not answer.
        assert_eq!(wait(2, &[up_left, up_left]), 0);
        assert_eq!(wait(2, &[up, up_left]), 7);
        assert_eq!(wait(2, &[up_left, up]), 8);
        // Up/Down: the axis code when its key was pressed.
        assert_eq!(wait(7, &[up, up_down]), 2);
        assert_eq!(wait(7, &[up, up_down, up]), 0);
        assert_eq!(wait(7, &[up, up_left]), 0);
        // Up Only: its press, or held on a frame 4-Dir's wait code reads one.
        assert_eq!(wait(3, &[up]), 8);
        assert_eq!(wait(3, &[up, up]), 0);
        assert_eq!(wait(3, &[up, up_left]), 8);
        assert_eq!(wait(3, &[down, up_down]), 8);
        assert_eq!(wait(4, &[up, up_left]), 0);
        // Held, the direction repeats on the 17th frame (system variables
        // 15 / 16 at 16 / 5), and every 5th after.
        assert_eq!(wait(1, &[down; 16]), 0);
        assert_eq!(wait(1, &[down; 17]), 2);
        assert_eq!(wait(1, &[down; 22]), 2);
        assert_eq!(
            wait(4, &[down; 17]),
            2,
            "single keys repeat through 4-Dir's"
        );
        assert_eq!(wait(3, &[up_left; 17]), 8);
        assert_eq!(wait(2, &[up_left; 17]), 7);
    }

    #[test]
    fn repeating_confirm_and_cancel_answer_and_hold_the_directions() {
        // System variable 59 at 1: confirm held answers a wait on its
        // repeat frames.
        let confirm = keys(|k| k.action = true);
        let confirm_down = keys(|k| (k.action, k.down) = (true, true));
        let cancel = keys(|k| k.cancel = true);
        let cancel_down = keys(|k| (k.cancel, k.down) = (true, true));
        let on = RepeatSettings {
            confirm: 1,
            cancel: 1,
            ..RepeatSettings::DEFAULT
        };
        let wait = |flags: i32, frames: &[InputSnapshot], settings: &RepeatSettings| {
            decode(&[0, 0x80 | flags])
                .unwrap()
                .wait_code(&wait_frame(frames, settings), false)
        };
        assert_eq!(wait(0x10, &[confirm; 15], &on), 0);
        assert_eq!(wait(0x10, &[confirm; 16], &on), KEY_CONFIRM);
        assert_eq!(wait(0x10, &[confirm; 16], &RepeatSettings::DEFAULT), 0);
        // Held with the variable odd, confirm keeps a wait that reads it
        // from the directions (`edx`)...
        assert_eq!(wait(0x11, &[confirm, confirm_down], &on), 0);
        assert_eq!(
            wait(0x11, &[confirm, confirm_down], &RepeatSettings::DEFAULT),
            2
        );
        // ... but not a wait that does not read confirm, and not a single
        // key's press.
        assert_eq!(wait(0x21, &[confirm, confirm_down], &on), 2);
        assert_eq!(wait(0x14, &[confirm, confirm_down], &on), 2);
        // 3 is odd: the directions are held, but confirm does not repeat.
        let three = RepeatSettings {
            confirm: 3,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(wait(0x11, &[confirm, confirm_down], &three), 0);
        assert_eq!(wait(0x10, &[confirm; 16], &three), 0);
        // Cancel alike.
        assert_eq!(wait(0x21, &[cancel, cancel_down], &on), 0);
        assert_eq!(
            wait(0x21, &[cancel, cancel_down], &RepeatSettings::DEFAULT),
            2
        );
    }

    #[test]
    fn opposite_keys_read_the_last_one_pressed() {
        // The multi-key modes read the frame's settled codes.
        let up = keys(|k| k.up = true);
        let down = keys(|k| k.down = true);
        let both = keys(|k| (k.up, k.down) = (true, true));
        let up_left = keys(|k| (k.up, k.left) = (true, true));
        let poll = |flags: i32, frames: &[InputSnapshot]| {
            decode(&[0, flags]).unwrap().poll(&last_frame(frames))
        };
        // Up/Down: down pressed while up is held reads 2; let go, 8 again.
        assert_eq!(poll(7, &[up, both]), 2);
        assert_eq!(poll(7, &[up, both, up]), 8);
        assert_eq!(poll(7, &[down, both]), 8);
        // 8 directions: the axes settled first, then combined.
        let all = keys(|k| (k.up, k.down, k.left) = (true, true, true));
        assert_eq!(poll(2, &[up, all]), 1);
        // 4 directions: left pressed while up is held takes over; let go,
        // up comes back; the other way round.
        assert_eq!(poll(1, &[up, up_left]), 4);
        assert_eq!(poll(1, &[up, up_left, up]), 8);
        assert_eq!(poll(1, &[keys(|k| k.left = true), up_left]), 8);
        // "Up Only" reads its own key whatever else is held.
        assert_eq!(poll(3, &[down, both]), 8);
        assert_eq!(poll(4, &[up, both]), 2);
        // Read 2: the code when it changed, here from 8 to 2.
        assert_eq!(poll(0x2_0007, &[up, both]), 2);
        assert_eq!(poll(0x2_0007, &[up, both, both]), 0);
        // Read 3: the code let go when none counts any more.
        assert_eq!(poll(0x3_0007, &[up, both, InputSnapshot::NONE]), 2);
    }

    #[test]
    fn reads_two_and_three_take_presses_and_releases() {
        // confirm pressed, then released.
        let up = keys(|k| k.up = true);
        let confirm = keys(|k| k.action = true);
        let none = InputSnapshot::NONE;
        let pressed = decode(&[0, 0x2_0010]).unwrap();
        let released = decode(&[0, 0x3_0010]).unwrap();
        assert_eq!(pressed.read, KeyRead::Pressed);
        assert_eq!(pressed.poll(&frame(none, confirm)), KEY_CONFIRM);
        assert_eq!(pressed.poll(&frame(confirm, confirm)), 0, "held on");
        assert_eq!(released.poll(&frame(confirm, confirm)), 0);
        assert_eq!(released.poll(&frame(confirm, none)), KEY_CONFIRM);
        // Four directions read their code when it changes, and
        // the code let go when none is held.
        let right = keys(|k| k.right = true);
        let four_pressed = decode(&[0, 0x2_0001]).unwrap();
        assert_eq!(four_pressed.poll(&frame(none, up)), 8);
        assert_eq!(four_pressed.poll(&frame(up, up)), 0);
        assert_eq!(four_pressed.poll(&frame(up, right)), 6, "changed");
        let four_released = decode(&[0, 0x3_0001]).unwrap();
        assert_eq!(four_released.poll(&frame(up, none)), 8);
        assert_eq!(four_released.poll(&frame(up, right)), 0, "one still held");
        // A single direction reads its own key's press or release.
        let up_only = decode(&[0, 0x3_0003]).unwrap();
        assert_eq!(up_only.poll(&frame(up, none)), 8);
        assert_eq!(up_only.poll(&frame(right, none)), 0);
        // Keyboard and pad reads alike.
        let z = keys(|k| k.keys.set(0x2C, true));
        let any_key_pressed = decode(&[0, 0x2_0100]).unwrap();
        assert_eq!(any_key_pressed.poll(&frame(none, z)), 144);
        assert_eq!(any_key_pressed.poll(&frame(z, z)), 0);
        let ctrl_released = decode(&[0, 0x3_1100, 129]).unwrap();
        let ctrl = keys(|k| k.keys.set(0x1D, true));
        assert_eq!(ctrl_released.poll(&frame(ctrl, none)), 129);
        assert_eq!(ctrl_released.poll(&frame(none, ctrl)), 0);
        let button = keys(|k| k.pad_buttons = 0b10);
        let any_button_released = decode(&[0, 0x3_0200]).unwrap();
        assert_eq!(any_button_released.poll(&frame(button, none)), 302);
        assert_eq!(any_button_released.poll(&frame(none, button)), 0);
    }

    #[test]
    fn read_four_gives_the_frames_held() {
        let input = |counted: &[InputSnapshot]| {
            let mut frames = HeldFrames::NONE;
            for (keys, codes) in counted.iter().zip(settle(counted)) {
                frames.update(keys, &codes);
            }
            let now = counted.last().copied().unwrap_or_default();
            ControlInput {
                held_frames: frames,
                ..ControlInput::between(&now, &now)
            }
        };
        let read =
            |args: &[i32], counted: &[InputSnapshot]| decode(args).unwrap().poll(&input(counted));
        let confirm = keys(|k| k.action = true);
        let cancel_up = keys(|k| (k.cancel, k.up) = (true, true));
        let none = InputSnapshot::NONE;
        // Confirm held 3 frames; let go, 0.
        assert_eq!(read(&[0, 0x4_0010], &[confirm; 3]), 3);
        assert_eq!(read(&[0, 0x4_0010], &[confirm, confirm, none]), 0);
        // The most frames of the keys read: cancel 2, up 3 (directions
        // count even though a button is held).
        let up = keys(|k| k.up = true);
        assert_eq!(read(&[0, 0x4_0021], &[up, cancel_up, cancel_up]), 3);
        assert_eq!(read(&[0, 0x4_0020], &[up, cancel_up, cancel_up]), 2);
        assert_eq!(read(&[0, 0x4_0010], &[up, cancel_up, cancel_up]), 0);
        // The direction mode's own counter: "Up Only" 3, "Left
        // Only" 0, "Up/Down" 3, "Left/Right" 0.
        for (mode, frames) in [(3, 3), (5, 0), (7, 3), (8, 0)] {
            assert_eq!(read(&[0, 0x4_0000 | mode], &[up; 3]), frames, "{mode}");
        }
        // A keyboard key, and any key: the most frames of the scan
        // (`cmovg`), X (3) though Z (2) comes first.
        let z = keys(|k| k.keys.set(0x2C, true));
        let x = keys(|k| k.keys.set(0x2D, true));
        let zx = keys(|k| {
            k.keys.set(0x2C, true);
            k.keys.set(0x2D, true);
        });
        assert_eq!(read(&[0, 0x4_1100, 144], &[z, z]), 2);
        assert_eq!(read(&[0, 0x4_1100, 145], &[z, zx]), 1);
        assert_eq!(read(&[0, 0x4_0100], &[z, zx, zx]), 3);
        assert_eq!(read(&[0, 0x4_0100], &[x, zx, zx]), 3);
        // A pad button, and any button: the most frames, button 3 (4)
        // though button 1 (2) comes first.
        let button = keys(|k| k.pad_buttons = 0b100);
        let buttons = keys(|k| k.pad_buttons = 0b101);
        assert_eq!(read(&[0, 0x4_1200, 303], &[button; 4]), 4);
        assert_eq!(read(&[0, 0x4_0200], &[button; 4]), 4);
        assert_eq!(read(&[0, 0x4_1200, 301], &[button; 4]), 0);
        assert_eq!(read(&[0, 0x4_0200], &[button, button, buttons, buttons]), 4);
        // Counter base: pad button 1 is the first counter.
        let first = keys(|k| k.pad_buttons = 0b1);
        assert_eq!(read(&[0, 0x4_1200, 301], &[first; 2]), 2);
        // A count of exactly 2,000,000,000 is stored as 0.
        let mut long = input(&[confirm]);
        long.held_frames.confirm = 2_000_000_000;
        assert_eq!(decode(&[0, 0x4_0010]).unwrap().poll(&long), 0);
        long.held_frames.confirm = 2_000_000_001;
        assert_eq!(decode(&[0, 0x4_0010]).unwrap().poll(&long), 2_000_000_001);
        // A wait with read 4 answers on the first frame a key read has a
        // count, with that count.
        let wait = decode(&[0, 0x4_0090]).unwrap();
        assert_eq!(wait.wait_code(&input(&[none]), true), 0);
        assert_eq!(wait.wait_code(&input(&[z]), false), 0, "Z is not confirm");
        assert_eq!(wait.wait_code(&input(&[none, confirm]), false), 1);
        let any_key = decode(&[0, 0x4_0180]).unwrap();
        assert_eq!(any_key.wait_code(&input(&[z, z]), true), 2);
    }

    #[test]
    fn keyboard_and_pad_waits_take_a_new_press() {
        let z = keys(|k| k.keys.set(0x2C, true));
        let zx = keys(|k| {
            k.keys.set(0x2C, true);
            k.keys.set(0x2D, true);
        });
        let none = InputSnapshot::NONE;
        let any_key = decode(&[0, 0x180]).unwrap();
        assert!(any_key.wait);
        // The first key pressed on the command's own frame is noted and
        // passed over; one pressed with it answers.
        assert_eq!(any_key.wait_code(&frame(none, z), true), 0);
        assert_eq!(any_key.wait_code(&frame(none, zx), true), 145, "X");
        // Later, a key held from before does not answer; a new one does.
        assert_eq!(any_key.wait_code(&frame(z, z), false), 0);
        assert_eq!(any_key.wait_code(&frame(none, z), false), 144);
        // A release never answers a wait for any key.
        let any_released = decode(&[0, 0x3_0180]).unwrap();
        assert_eq!(any_released.wait_code(&frame(z, none), false), 0);
        // One key answers its own press, even on the command's frame.
        let ctrl = keys(|k| k.keys.set(0x1D, true));
        let ctrl_wait = decode(&[0, 0x1180, 129]).unwrap();
        assert_eq!(ctrl_wait.wait_code(&frame(none, ctrl), true), 129);
        assert_eq!(ctrl_wait.wait_code(&frame(ctrl, ctrl), false), 0);
        // Pad: the buttons down on the command's frame are passed over.
        let button = keys(|k| k.pad_buttons = 0b1);
        let any_button = decode(&[0, 0x280]).unwrap();
        assert_eq!(any_button.wait_code(&frame(none, button), true), 0);
        assert_eq!(any_button.wait_code(&frame(button, button), false), 0);
        assert_eq!(any_button.wait_code(&frame(none, button), false), 301);
    }

    fn command(opcode: u32, int_args: &[i32]) -> wolf_parsers::EventCommand {
        wolf_parsers::EventCommand {
            command_type: opcode,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    fn scan(commands: &[wolf_parsers::EventCommand]) -> KeyRequirements {
        scan_key_requirements(commands)
    }

    #[test]
    fn a_game_without_key_input_commands_reads_nothing() {
        let commands = [command(101, &[0, 0]), command(122, &[1, 2, 3])];
        assert_eq!(scan(&commands), KeyRequirements::NONE);
        assert_eq!(scan(&[]), KeyRequirements::NONE);
    }

    #[test]
    fn the_basic_keys_a_command_names_are_the_controls_it_reads() {
        // Confirm and cancel only: a visual novel's.
        let novel = scan(&[command(123, &[0, 0x31])]);
        assert!(novel.confirm && novel.cancel && !novel.sub && !novel.button_4);
        // Sub too.
        let rpg = scan(&[command(123, &[0, 0x71])]);
        assert!(rpg.confirm && rpg.cancel && rpg.sub && !rpg.button_4);
        // A command that reads the directions alone asks for no button.
        let walk = scan(&[command(123, &[0, 0x01])]);
        assert_eq!(walk, KeyRequirements::NONE);
        // A short command or another command is passed over.
        assert_eq!(scan(&[command(123, &[0])]), KeyRequirements::NONE);
        assert_eq!(scan(&[command(111, &[0, 0x71])]), KeyRequirements::NONE);
    }

    #[test]
    fn a_pad_button_the_command_names_is_the_button_the_game_needs() {
        let pad = |code: i32| scan(&[command(123, &[0, 0x1200, code])]);
        assert!(pad(301).confirm && !pad(301).sub);
        assert!(pad(302).cancel);
        assert!(pad(303).sub);
        let fourth = pad(304);
        assert!(fourth.button_4 && !fourth.extended_buttons);
        for code in 305..=315 {
            assert!(pad(code).extended_buttons, "{code}");
            assert!(!pad(code).button_4, "{code}");
        }
        // Beyond the 15 buttons nothing is read; a code in a variable could be any.
        assert_eq!(pad(316), KeyRequirements::NONE);
        let unknown = pad(1_600_000);
        assert!(unknown.sub && unknown.button_4);
        // The pad read of any button names no button.
        assert_eq!(scan(&[command(123, &[0, 0x0200])]), KeyRequirements::NONE);
    }

    #[test]
    fn the_keyboard_and_the_mouse_are_their_own_requirements() {
        // The bits 4 to 6 of a mouse read are its buttons, not confirm, cancel and sub.
        let mouse = scan(&[command(123, &[0, 0x0370])]);
        assert!(mouse.mouse && !mouse.confirm && !mouse.cancel && !mouse.sub);
        let keyboard = scan(&[command(123, &[0, 0x1100, 129])]);
        assert!(keyboard.keyboard && !keyboard.sub);
    }

    #[test]
    fn the_commands_of_a_game_add_up() {
        let a = scan(&[command(123, &[0, 0x31])]);
        let b = scan(&[command(123, &[0, 0x1200, 304])]);
        let both = a.union(b);
        assert!(both.confirm && both.cancel && both.button_4 && !both.sub);
        assert_eq!(
            KeyRequirements::NONE.union(KeyRequirements::NONE),
            KeyRequirements::NONE
        );
    }

    #[test]
    fn an_unscanned_game_is_assumed_to_need_the_three_basic_buttons() {
        let assumed = KeyRequirements::default();
        assert!(assumed.confirm && assumed.cancel && assumed.sub);
        assert!(!assumed.button_4 && !assumed.mouse);
    }

    #[test]
    fn the_summary_lists_the_controls_in_words() {
        assert_eq!(
            KeyRequirements::NONE.summary(),
            "D-Pad \u{2022} Confirm \u{2022} Cancel"
        );
        let all = KeyRequirements {
            sub: true,
            button_4: true,
            mouse: true,
            ..KeyRequirements::NONE
        };
        assert_eq!(
            all.summary(),
            "D-Pad \u{2022} Confirm \u{2022} Cancel \u{2022} Sub \u{2022} Button 4 \u{2022} Mouse"
        );
    }
}
