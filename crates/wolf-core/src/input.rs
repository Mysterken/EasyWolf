//! Platform-agnostic input snapshot.
//!
//! Hosts (desktop, web, Android) translate their own events into an
//! [`InputSnapshot`] each tick; the core never sees platform input types.

use std::cmp::Ordering;

use crate::direction::Direction;
use crate::key_input::DirectionKeys;
use crate::system_info::{
    DEFAULT_KEY_REPEAT_FIRST, DEFAULT_KEY_REPEAT_NEXT, SYSTEM_KEY_REPEAT_FIRST,
    SYSTEM_KEY_REPEAT_NEXT, SYSTEM_REPEAT_CANCEL, SYSTEM_REPEAT_CONFIRM,
};

/// Keyboard keys by `DirectInput` scan code (`DIK_*`, `dinput.h`): bit `n`
/// is key `n`. Command 123's keyboard device reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyboardKeys([u64; 4]);

impl KeyboardKeys {
    /// No key held.
    pub const NONE: Self = Self([0; 4]);

    /// True if key `code` is held.
    pub fn is_held(&self, code: u8) -> bool {
        self.0
            .get(usize::from(code / 64))
            .is_some_and(|word| word & (1 << (code % 64)) != 0)
    }

    /// Holds or releases key `code`.
    pub fn set(&mut self, code: u8, held: bool) {
        let bit = 1 << (code % 64);
        if let Some(word) = self.0.get_mut(usize::from(code / 64)) {
            if held {
                *word |= bit;
            } else {
                *word &= !bit;
            }
        }
    }

    /// The four 64-key words of the mask: bit `n` of word `w` is key `w × 64 + n`.
    pub const fn words(&self) -> [u64; 4] {
        self.0
    }

    /// The mask whose four 64-key words are `words`, as [`Self::words`] gives them.
    pub const fn from_words(words: [u64; 4]) -> Self {
        Self(words)
    }

    /// The keys held, by ascending `DirectInput` code.
    pub fn iter(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=u8::MAX).filter(|&code| self.is_held(code))
    }

    /// The keys held in `self` or in `other`.
    pub fn union(&self, other: &Self) -> Self {
        let mut words = self.0;
        for (word, held) in words.iter_mut().zip(other.0) {
            *word |= held;
        }
        Self(words)
    }

    /// The keys held in `self` that were not held in `before`.
    pub fn pressed_since(&self, before: &Self) -> Self {
        let mut words = self.0;
        for (word, held) in words.iter_mut().zip(before.0) {
            *word &= !held;
        }
        Self(words)
    }
}

/// The `DirectInput` scan code (`DIK_*`, `dinput.h`) of the key at DOM
/// `KeyboardEvent.code` `code` (the physical key, as winit's `KeyCode`
/// names it too), for [`KeyboardKeys`]; `None` for keys `DirectInput` has no
/// code for. Codes are the US layout's: the JIS keys `DirectInput` renames
/// on a Japanese layout (`DIK_CIRCUMFLEX`, `DIK_AT`, `DIK_COLON`) keep
/// their US positions' codes.
// lint-complexity: allow(reason = "flat table: one arm per DOM key code")
pub fn dik_code(code: &str) -> Option<u8> {
    const LETTERS: &[u8; 26] = &[
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    const NUMPAD_DIGITS: &[u8; 10] = &[0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49];
    let single = |rest: &str| -> Option<u8> {
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => u8::try_from(c).ok(),
            _ => None,
        }
    };
    if let Some(letter) = code.strip_prefix("Key").and_then(single) {
        return LETTERS.get(usize::from(letter.checked_sub(b'A')?)).copied();
    }
    if let Some(digit) = code.strip_prefix("Digit").and_then(single) {
        // DIK_1 (0x02) .. DIK_9 (0x0A), DIK_0 (0x0B).
        let n = digit.checked_sub(b'0').filter(|&n| n <= 9)?;
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`n` is at most 9 (filtered above), so the sum is at most 10"
        )]
        return Some(if n == 0 { 0x0B } else { 0x01 + n });
    }
    if let Some(digit) = code.strip_prefix("Numpad").and_then(single) {
        return NUMPAD_DIGITS
            .get(usize::from(digit.checked_sub(b'0')?))
            .copied();
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`n` is at most 15 in each arm, so the sums stay far below 255"
        )]
        return match n {
            1..=10 => Some(0x3A + n),
            11 | 12 => Some(0x4C + n),
            13..=15 => Some(0x57 + n),
            _ => None,
        };
    }
    Some(match code {
        "Escape" => 0x01,
        "Minus" => 0x0C,
        "Equal" => 0x0D,
        "Backspace" => 0x0E,
        "Tab" => 0x0F,
        "BracketLeft" => 0x1A,
        "BracketRight" => 0x1B,
        "Enter" => 0x1C,
        "ControlLeft" => 0x1D,
        "Semicolon" => 0x27,
        "Quote" => 0x28,
        "Backquote" => 0x29,
        "ShiftLeft" => 0x2A,
        "Backslash" => 0x2B,
        "Comma" => 0x33,
        "Period" => 0x34,
        "Slash" => 0x35,
        "ShiftRight" => 0x36,
        "NumpadMultiply" => 0x37,
        "AltLeft" => 0x38,
        "Space" => 0x39,
        "CapsLock" => 0x3A,
        "NumLock" => 0x45,
        "ScrollLock" => 0x46,
        "NumpadSubtract" => 0x4A,
        "NumpadAdd" => 0x4E,
        "NumpadDecimal" => 0x53,
        "IntlBackslash" => 0x56,
        "KanaMode" => 0x70,
        "IntlRo" => 0x73,
        "Convert" => 0x79,
        "NonConvert" => 0x7B,
        "IntlYen" => 0x7D,
        "NumpadEqual" => 0x8D,
        "NumpadEnter" => 0x9C,
        "ControlRight" => 0x9D,
        "NumpadDivide" => 0xB5,
        "PrintScreen" => 0xB7,
        "AltRight" => 0xB8,
        "Pause" => 0xC5,
        "Home" => 0xC7,
        "ArrowUp" => 0xC8,
        "PageUp" => 0xC9,
        "ArrowLeft" => 0xCB,
        "ArrowRight" => 0xCD,
        "End" => 0xCF,
        "ArrowDown" => 0xD0,
        "PageDown" => 0xD1,
        "Insert" => 0xD2,
        "Delete" => 0xD3,
        "MetaLeft" | "SuperLeft" => 0xDB,
        "MetaRight" | "SuperRight" => 0xDC,
        "ContextMenu" => 0xDD,
        _ => return None,
    })
}

/// The name of the key with `DirectInput` scan code `dik` (`DIK_*`), as the
/// system strings 1..=3 show a binding: letters and digits as themselves,
/// `"SPACE"`, `"ESC"`, `"Enter"`, `"LShift"`, and so on. `""` for a code that
/// names no key.
// lint-complexity: allow(reason = "flat table: one arm per DirectInput key name")
#[allow(
    clippy::too_many_lines,
    reason = "a flat one-arm-per-key lookup table; splitting it would only scatter the table"
)]
pub fn dik_name(dik: u8) -> &'static str {
    match dik {
        0x01 => "ESC",
        0x02 => "1",
        0x03 => "2",
        0x04 => "3",
        0x05 => "4",
        0x06 => "5",
        0x07 => "6",
        0x08 => "7",
        0x09 => "8",
        0x0A => "9",
        0x0B => "0",
        0x0C => "-",
        0x0D => "=",
        0x0E => "Back",
        0x0F => "Tab",
        0x10 => "Q",
        0x11 => "W",
        0x12 => "E",
        0x13 => "R",
        0x14 => "T",
        0x15 => "Y",
        0x16 => "U",
        0x17 => "I",
        0x18 => "O",
        0x19 => "P",
        0x1A => "[",
        0x1B => "]",
        0x1C => "Enter",
        0x1D => "LCtrl",
        0x1E => "A",
        0x1F => "S",
        0x20 => "D",
        0x21 => "F",
        0x22 => "G",
        0x23 => "H",
        0x24 => "J",
        0x25 => "K",
        0x26 => "L",
        0x27 => ";",
        0x28 => "'",
        0x29 => "`",
        0x2A => "LShift",
        0x2B => "\\",
        0x2C => "Z",
        0x2D => "X",
        0x2E => "C",
        0x2F => "V",
        0x30 => "B",
        0x31 => "N",
        0x32 => "M",
        0x33 => ",",
        0x34 => ".",
        0x35 => "/",
        0x36 => "RShift",
        0x37 => "Num*",
        0x38 => "LAlt",
        0x39 => "SPACE",
        0x3A => "CapsLock",
        0x3B => "F1",
        0x3C => "F2",
        0x3D => "F3",
        0x3E => "F4",
        0x3F => "F5",
        0x40 => "F6",
        0x41 => "F7",
        0x42 => "F8",
        0x43 => "F9",
        0x44 => "F10",
        0x45 => "NumLock",
        0x46 => "ScrollLock",
        0x47 => "Num7",
        0x48 => "Num8",
        0x49 => "Num9",
        0x4A => "Num-",
        0x4B => "Num4",
        0x4C => "Num5",
        0x4D => "Num6",
        0x4E => "Num+",
        0x4F => "Num1",
        0x50 => "Num2",
        0x51 => "Num3",
        0x52 => "Num0",
        0x53 => "Num.",
        0x56 => "<",
        0x57 => "F11",
        0x58 => "F12",
        0x64 => "F13",
        0x65 => "F14",
        0x66 => "F15",
        0x70 => "Kana",
        0x73 => "Ro",
        0x79 => "Convert",
        0x7B => "NoConvert",
        0x7D => "Yen",
        0x8D => "Num=",
        0x9C => "NumEnter",
        0x9D => "RCtrl",
        0xB5 => "Num/",
        0xB7 => "PrtSc",
        0xB8 => "RAlt",
        0xC5 => "Pause",
        0xC7 => "Home",
        0xC8 => "Up",
        0xC9 => "PgUp",
        0xCB => "Left",
        0xCD => "Right",
        0xCF => "End",
        0xD0 => "Down",
        0xD1 => "PgDn",
        0xD2 => "Insert",
        0xD3 => "Delete",
        0xDB => "LWin",
        0xDC => "RWin",
        0xDD => "Apps",
        _ => "",
    }
}

/// Held state of every logical button for a single game tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputSnapshot {
    /// The up direction key is held.
    pub up: bool,
    /// The down direction key is held.
    pub down: bool,
    /// The left direction key is held.
    pub left: bool,
    /// The right direction key is held.
    pub right: bool,
    /// Confirm / interact.
    pub action: bool,
    /// Cancel / menu.
    pub cancel: bool,
    /// Sprint. Game.exe has no sprint: the player ignores it.
    pub run: bool,
    /// The Sub key (key code 12 of command 123).
    pub sub: bool,
    /// Every keyboard key, for command 123's keyboard device.
    pub keys: KeyboardKeys,
    /// Gamepad buttons for command 123's pad device: bit `n` is pad button
    /// `n + 1` (code `301 + n`).
    pub pad_buttons: u16,
    /// The bits of `pad_buttons` 1, 2 and 3 that a key or an on-screen button sends beside
    /// Confirm, Cancel and Sub. They go to whichever button the game binds to that key; the
    /// other bits are buttons of a controller and stay as they are.
    pub keyed_pad_buttons: u16,
    /// The pointer, for command 123's mouse device and system variables 71 /
    /// 72. A touch screen reports its tap as the left button.
    pub mouse: MouseState,
}

/// The pointer and its buttons for one tick. The position is in pixels of
/// the game's screen (the logical resolution), the host's to convert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseState {
    /// Horizontal pointer position in pixels of the game's screen.
    pub x: i32,
    /// Vertical pointer position in pixels of the game's screen.
    pub y: i32,
    /// The left button is down.
    pub left: bool,
    /// The right button is down.
    pub right: bool,
    /// The middle button is down.
    pub middle: bool,
    /// The wheel notches since the last frame, positive up; system variable
    /// 76 collects them.
    pub wheel: i32,
    /// How far the pointer moved since the last frame, in the same pixels
    /// (command 124's mouse X / Y delta).
    pub dx: i32,
    /// Vertical pointer movement since the last frame, in pixels.
    pub dy: i32,
    /// The pointer is over the game's window (a finger on a touch screen
    /// counts).
    pub inside: bool,
}

impl MouseState {
    /// No button down, the pointer at the corner.
    pub const NONE: Self = Self {
        x: 0,
        y: 0,
        left: false,
        right: false,
        middle: false,
        wheel: 0,
        dx: 0,
        dy: 0,
        inside: false,
    };
}

impl InputSnapshot {
    /// Nothing held.
    pub const NONE: Self = Self {
        up: false,
        down: false,
        left: false,
        right: false,
        action: false,
        cancel: false,
        run: false,
        sub: false,
        keys: KeyboardKeys::NONE,
        pad_buttons: 0,
        keyed_pad_buttons: 0,
        mouse: MouseState::NONE,
    };

    /// The buttons held in `self` that were not held in `before`.
    pub fn pressed_since(&self, before: &Self) -> Self {
        let pressed = |now: bool, was: bool| now && !was;
        Self {
            up: pressed(self.up, before.up),
            down: pressed(self.down, before.down),
            left: pressed(self.left, before.left),
            right: pressed(self.right, before.right),
            action: pressed(self.action, before.action),
            cancel: pressed(self.cancel, before.cancel),
            run: pressed(self.run, before.run),
            sub: pressed(self.sub, before.sub),
            keys: self.keys.pressed_since(&before.keys),
            pad_buttons: self.pad_buttons & !before.pad_buttons,
            keyed_pad_buttons: self.keyed_pad_buttons & !before.keyed_pad_buttons,
            // The pointer stays where it is; only the buttons are edges.
            mouse: MouseState {
                left: pressed(self.mouse.left, before.mouse.left),
                right: pressed(self.mouse.right, before.mouse.right),
                middle: pressed(self.mouse.middle, before.mouse.middle),
                ..self.mouse
            },
        }
    }

    /// True if `direction`'s key is held; for a diagonal, both of its
    /// cardinal keys.
    pub fn is_held(&self, direction: Direction) -> bool {
        let key = |delta: i32, negative: bool, positive: bool| match delta.cmp(&0) {
            Ordering::Less => negative,
            Ordering::Equal => true,
            Ordering::Greater => positive,
        };
        let (dx, dy) = direction.to_delta();
        key(dx, self.left, self.right) && key(dy, self.up, self.down)
    }

    /// The direction to move in, or `None` when idle.
    ///
    /// Each axis nets out on its own (left + right, or up + down, cancel), and
    /// the remaining horizontal and vertical parts combine: a perpendicular
    /// pair gives a diagonal. [`crate::player::Player::walk`] walks by it;
    /// the event runner's hero walks by [`DirectionCodes::hero`] instead,
    /// as Game.exe's does.
    pub fn direction(&self) -> Option<Direction> {
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "the difference of two values that are 0 or 1 is -1, 0 or 1"
        )]
        let axis = |negative: bool, positive: bool| i32::from(positive) - i32::from(negative);
        Direction::from_delta(axis(self.left, self.right), axis(self.up, self.down))
    }

    /// True if `key`'s key (up, down, left or right) is held.
    const fn holds(&self, key: Direction) -> bool {
        match key {
            Direction::Up => self.up,
            Direction::Down => self.down,
            Direction::Left => self.left,
            Direction::Right => self.right,
            _ => false,
        }
    }
}

/// The direction keys that count, as Game.exe settles them every frame from the keys held now (up,
/// down, left, right) and the frame before.
///
/// Each axis and the four directions together keep one key. The keys are
/// gone through in order, up, down, left, right; a key pressed this frame
/// takes over (so, of keys pressed on the same frame, the later one wins:
/// down over up, right over left, and for the four directions right over
/// all), a key held keeps what the frame before had, and when the key that
/// counted is let go the first held key of its fallbacks takes over (for an
/// axis the other key; for the four directions up → down, left, right;
/// down → up, left, right; left → right, up, down; right → left, up, down).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectionState {
    /// Up or down.
    vertical: Option<Direction>,
    /// Left or right.
    horizontal: Option<Direction>,
    /// One of the four.
    four: Option<Direction>,
}

impl DirectionState {
    /// No key counts, as at boot.
    pub const NONE: Self = Self {
        vertical: None,
        horizontal: None,
        four: None,
    };

    /// The state after a frame holding `now`, `before` held the frame
    /// before.
    pub const fn next(self, now: &InputSnapshot, before: &InputSnapshot) -> Self {
        use Direction::{Down, Left, Right, Up};
        let vertical = settle(self.vertical, Up, now, before, &[Down]);
        let vertical = settle(vertical, Down, now, before, &[Up]);
        let horizontal = settle(self.horizontal, Left, now, before, &[Right]);
        let horizontal = settle(horizontal, Right, now, before, &[Left]);
        let four = settle(self.four, Up, now, before, &[Down, Left, Right]);
        let four = settle(four, Down, now, before, &[Up, Left, Right]);
        let four = settle(four, Left, now, before, &[Right, Up, Down]);
        let four = settle(four, Right, now, before, &[Left, Up, Down]);
        Self {
            vertical,
            horizontal,
            four,
        }
    }

    /// The codes command 123 and the hero read this frame.
    pub const fn codes(&self) -> DirectionCodes {
        use Direction::{Down, DownLeft, DownRight, Left, Right, Up, UpLeft, UpRight};
        let eight = match (self.vertical, self.horizontal) {
            (Some(Up), Some(Left)) => Some(UpLeft),
            (Some(Up), Some(Right)) => Some(UpRight),
            (Some(Down), Some(Left)) => Some(DownLeft),
            (Some(Down), Some(Right)) => Some(DownRight),
            (Some(vertical), _) => Some(vertical),
            (None, horizontal) => horizontal,
        };
        DirectionCodes {
            eight,
            four: self.four,
            up_down: self.vertical,
            left_right: self.horizontal,
        }
    }
}

/// One key of a [`DirectionState`] after the frame's `key`: pressed it
/// takes over, held it keeps `state`, let go it gives way to the first held
/// key of `fallbacks` when it was the one that counted (or none did).
const fn settle(
    state: Option<Direction>,
    key: Direction,
    now: &InputSnapshot,
    before: &InputSnapshot,
    fallbacks: &[Direction],
) -> Option<Direction> {
    if now.holds(key) {
        return if before.holds(key) { state } else { Some(key) };
    }
    #[allow(
        clippy::as_conversions,
        reason = "`Direction` is `repr(u8)` and `PartialEq` is not usable in a `const fn`, so the discriminants are compared"
    )]
    if let Some(counted) = state
        && counted as u8 != key as u8
    {
        return state;
    }
    let mut rest = fallbacks;
    while let [fallback, tail @ ..] = rest {
        if now.holds(*fallback) {
            return Some(*fallback);
        }
        rest = tail;
    }
    None
}

/// The direction codes of a frame (`Input::update`), each 0 (`None`) when no key counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectionCodes {
    /// "8-Dir": the vertical key, turned
    /// diagonal by the horizontal one, or the horizontal key alone.
    pub eight: Option<Direction>,
    /// "4-Dir".
    pub four: Option<Direction>,
    /// "Up/Down".
    pub up_down: Option<Direction>,
    /// "Left/Right".
    pub left_right: Option<Direction>,
}

impl DirectionCodes {
    /// The codes of a frame holding `keys` after none held: every key
    /// pressed at once.
    pub const fn from_rest(keys: &InputSnapshot) -> Self {
        DirectionState::NONE
            .next(keys, &InputSnapshot::NONE)
            .codes()
    }

    /// The code the hero walks by: with settings byte
    /// 2 "Character Movement Direction" at 8 the 8-dir code
    /// (table), at 4 the 4-dir code (table); with any other
    /// value the hero does not walk.
    pub const fn hero(&self, movement_directions: u8) -> Option<Direction> {
        match movement_directions {
            8 => self.eight,
            4 => self.four,
            _ => None,
        }
    }
}

/// Game.exe's key repeat settings, from system variables 15, 16, 59 and 60
/// And its frame step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatSettings {
    /// 15 "Direction Key Repeat First Wait (frames)".
    pub first: i32,
    /// 16 "Direction Key Repeat Next Wait (frames)".
    pub next: i32,
    /// 59 "Repeat Confirm Key? (1:ON)".
    pub confirm: i32,
    /// 60 "Repeat Cancel Key? (1:ON)".
    pub cancel: i32,
    /// The frame step both waits are divided by
    /// ([`crate::system_info::frame_step`]).
    pub frame_step: u32,
}

impl RepeatSettings {
    /// Game.exe's starting values.
    pub const DEFAULT: Self = Self {
        first: DEFAULT_KEY_REPEAT_FIRST,
        next: DEFAULT_KEY_REPEAT_NEXT,
        confirm: 0,
        cancel: 0,
        frame_step: 1,
    };

    /// The settings in system variables `system_var` reads, at
    /// `frame_step`.
    pub fn from_system(system_var: impl Fn(u32) -> i32, frame_step: u32) -> Self {
        Self {
            first: system_var(SYSTEM_KEY_REPEAT_FIRST),
            next: system_var(SYSTEM_KEY_REPEAT_NEXT),
            confirm: system_var(SYSTEM_REPEAT_CONFIRM),
            cancel: system_var(SYSTEM_REPEAT_CANCEL),
            frame_step,
        }
    }

    /// True on the frames a key that has counted `frames` repeats:
    /// the first wait's, then every next wait's
    /// after it. Both waits are divided by the frame step, then kept at 1
    /// or more: at 30 frames a second the
    /// default 16 and 5 wait 8 and 2 frames.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`step`, `first` and `next` are at least 1 (the `max(1)`s), so there is no zero divisor and no `MIN / -1`, and `frames > first >= 1` makes the difference positive"
    )]
    pub fn repeats(&self, frames: i32) -> bool {
        let step = i32::try_from(self.frame_step.max(1)).unwrap_or(i32::MAX);
        let first = (self.first / step).max(1);
        let next = (self.next / step).max(1);
        frames == first || (frames > first && (frames - first) % next == 0)
    }
}

impl Default for RepeatSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The frames the 8-dir code has kept its direction, for the direction keys' repeat: incremented
/// every update, then zeroed when the code is none or differs from the frame before's (as in
/// `Game.exe`). It is 0 on the press frame, so the first repeat comes `first` frames after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectionRepeat(i32);

impl DirectionRepeat {
    /// Nothing held yet.
    pub const NONE: Self = Self(0);

    /// The count after a frame whose codes are `codes`, `previous` the
    /// frame before's (a 32-bit `inc`, so it wraps).
    pub fn next(self, codes: &DirectionCodes, previous: &DirectionCodes) -> Self {
        if codes.eight.is_none() || codes.eight != previous.eight {
            Self::NONE
        } else {
            Self(self.0.wrapping_add(1))
        }
    }

    /// The frames counted.
    pub const fn frames(self) -> i32 {
        self.0
    }
}

/// What command 123's waits read of a frame's keys (read 0 / 1), as `Input::update` sets it every frame.
/// On a frame the keys repeat
/// ([`Self::repeated`]), the four direction codes are the frame's
/// [`DirectionCodes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WaitCodes {
    /// "4-Dir": of up, down, left and right, the last pressed
    /// this frame (is zeroed first,
    /// so a frame with no press reads none).
    pub four: Option<Direction>,
    /// "8-Dir": the 8-dir code when it differs from the frame
    /// before's.
    pub eight: Option<Direction>,
    /// "Up/Down": the up/down code when its key was pressed
    /// this frame.
    pub up_down: Option<Direction>,
    /// "Left/Right": the left/right code when its key was
    /// pressed this frame.
    pub left_right: Option<Direction>,
    /// Confirm repeats this frame and
    /// system variable 59 is 1: a wait for confirm takes it
    /// as a press.
    pub confirm: bool,
    /// Cancel repeats and system variable 60 is 1.
    pub cancel: bool,
    /// System variable 59 is odd: while confirm is held, a wait that reads
    /// confirm reads no direction (`test dl, bh`).
    pub confirm_holds: bool,
    /// System variable 60 is odd, the same for cancel.
    pub cancel_holds: bool,
}

impl WaitCodes {
    /// Nothing to read.
    pub const NONE: Self = Self {
        four: None,
        eight: None,
        up_down: None,
        left_right: None,
        confirm: false,
        cancel: false,
        confirm_holds: false,
        cancel_holds: false,
    };

    /// The codes of a frame holding `now` after `before`, whose direction
    /// codes are `codes` after `previous`, before any repeat.
    pub const fn pressed(
        now: &InputSnapshot,
        before: &InputSnapshot,
        codes: &DirectionCodes,
        previous: &DirectionCodes,
    ) -> Self {
        use Direction::{Down, Left, Right, Up};
        const fn fresh(now: &InputSnapshot, before: &InputSnapshot, key: Direction) -> bool {
            now.holds(key) && !before.holds(key)
        }
        let mut four = None;
        let mut rest: &[Direction] = &[Up, Down, Left, Right];
        while let [key, tail @ ..] = rest {
            if fresh(now, before, *key) {
                four = Some(*key);
            }
            rest = tail;
        }
        #[allow(
            clippy::as_conversions,
            reason = "`Direction` is `repr(u8)` and `PartialEq` is not usable in a `const fn`, so the discriminants are compared"
        )]
        let same = match (codes.eight, previous.eight) {
            (Some(a), Some(b)) => a as u8 == b as u8,
            (None, None) => true,
            _ => false,
        };
        let up_down = match codes.up_down {
            Some(Up) if fresh(now, before, Up) => Some(Up),
            Some(Down) if fresh(now, before, Down) => Some(Down),
            _ => None,
        };
        let left_right = match codes.left_right {
            Some(Left) if fresh(now, before, Left) => Some(Left),
            Some(Right) if fresh(now, before, Right) => Some(Right),
            _ => None,
        };
        Self {
            four,
            eight: if same { None } else { codes.eight },
            up_down,
            left_right,
            ..Self::NONE
        }
    }

    /// The codes after the key repeat of `settings`: on a frame the
    /// direction keys repeat (`repeat`) the four
    /// codes become `codes`'; confirm and cancel repeat by their own held
    /// frames in `frames` (counted like
    /// [`HeldFrames`]).
    pub fn repeated(
        self,
        codes: &DirectionCodes,
        repeat: DirectionRepeat,
        frames: &HeldFrames,
        settings: &RepeatSettings,
    ) -> Self {
        let directions = if settings.repeats(repeat.frames()) {
            Self {
                four: codes.four,
                eight: codes.eight,
                up_down: codes.up_down,
                left_right: codes.left_right,
                ..self
            }
        } else {
            self
        };
        Self {
            confirm: settings.confirm == 1 && settings.repeats(frames.confirm),
            cancel: settings.cancel == 1 && settings.repeats(frames.cancel),
            confirm_holds: settings.confirm & 1 != 0,
            cancel_holds: settings.cancel & 1 != 0,
            ..directions
        }
    }
}

/// Pad buttons Game.exe counts (16 dwords).
const COUNTED_PAD_BUTTONS: usize = 16;

/// How many frames each key has been held, as Game.exe counts them every
/// frame in `Input::update` for
/// command 123's read 4: 1 on the first frame a key is held, one more on
/// each frame after (a 32-bit `inc` with no cap,
/// It wraps past `i32::MAX`), 0 on the first frame it is not.
///
/// The eight direction counters are one per direction mode of command 123
/// (read through the mode's table), each going on its own: "4-Dir", "8-Dir", "Up/Down" and
/// "Left/Right" count while that mode reads a direction
/// ([`DirectionKeys::is_held`]), the
/// single keys while their key is held, whatever
/// else is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFrames {
    /// Confirm, cancel and sub.
    pub confirm: i32,
    /// Frames the cancel key has been held.
    pub cancel: i32,
    /// Frames the sub key has been held.
    pub sub: i32,
    /// Each direction mode, in [`DirectionKeys::COUNTED`]'s order.
    directions: [i32; 8],
    /// Each keyboard key by `DirectInput` code.
    keys: [i32; 256],
    /// Pad buttons 1 to 16.
    pad_buttons: [i32; COUNTED_PAD_BUTTONS],
}

impl HeldFrames {
    /// Nothing held yet.
    pub const NONE: Self = Self {
        confirm: 0,
        cancel: 0,
        sub: 0,
        directions: [0; 8],
        keys: [0; 256],
        pad_buttons: [0; COUNTED_PAD_BUTTONS],
    };

    /// Counts one frame holding `keys`, whose direction codes are `codes`.
    pub fn update(&mut self, keys: &InputSnapshot, codes: &DirectionCodes) {
        fn count(frames: &mut i32, held: bool) {
            *frames = if held { frames.wrapping_add(1) } else { 0 };
        }
        count(&mut self.confirm, keys.action);
        count(&mut self.cancel, keys.cancel);
        count(&mut self.sub, keys.sub);
        for (frames, mode) in self.directions.iter_mut().zip(DirectionKeys::COUNTED) {
            count(frames, mode.is_held(codes, keys));
        }
        // 64 keys per word of the held mask: a word with no key held clears its 64 counters in
        // one fill (they read 0 on the first frame a key is not held), without testing each bit.
        for (counters, word) in self
            .keys
            .as_chunks_mut::<64>()
            .0
            .iter_mut()
            .zip(keys.keys.words())
        {
            if word == 0 {
                counters.fill(0);
            } else {
                for (frames, bit) in counters.iter_mut().zip(0_u32..) {
                    count(frames, word.checked_shr(bit).is_some_and(|w| w & 1 != 0));
                }
            }
        }
        for (index, frames) in self.pad_buttons.iter_mut().enumerate() {
            count(frames, keys.pad_buttons & (1 << index) != 0);
        }
    }

    /// Frames direction mode `mode` has read a direction; 0 for
    /// [`DirectionKeys::None`].
    pub fn directions(&self, mode: DirectionKeys) -> i32 {
        DirectionKeys::COUNTED
            .iter()
            .position(|&counted| counted == mode)
            .and_then(|index| self.directions.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// Frames keyboard key `code` (`DirectInput`) has been held.
    pub fn key(&self, code: u8) -> i32 {
        self.keys.get(usize::from(code)).copied().unwrap_or(0)
    }

    /// Frames pad button `button` (1 to 16) has been held; 0 for any other.
    pub fn pad_button(&self, button: usize) -> i32 {
        button
            .checked_sub(1)
            .and_then(|index| self.pad_buttons.get(index))
            .copied()
            .unwrap_or(0)
    }
}

impl Default for HeldFrames {
    fn default() -> Self {
        Self::NONE
    }
}

crate::savestate::codec::persist_tuple!(KeyboardKeys(words));
crate::savestate::codec::persist_struct!(HeldFrames {
    confirm,
    cancel,
    sub,
    directions,
    keys,
    pad_buttons
});
crate::savestate::codec::persist_struct!(DirectionState {
    vertical,
    horizontal,
    four
});
crate::savestate::codec::persist_tuple!(DirectionRepeat(frames));

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Counts frames like `EventRunner::tick`: the codes settle first.
    struct Counter {
        frames: HeldFrames,
        state: DirectionState,
        before: InputSnapshot,
    }

    impl Counter {
        fn update(&mut self, keys: &InputSnapshot) {
            self.state = self.state.next(keys, &self.before);
            self.before = *keys;
            self.frames.update(keys, &self.state.codes());
        }
    }

    #[test]
    fn held_frames_count_every_key_word_and_reset_released_words() {
        let mut frames = HeldFrames::NONE;
        let codes = DirectionCodes::from_rest(&InputSnapshot::NONE);
        let mut keys = InputSnapshot::NONE;
        // One key at each end of every 64-key word.
        let held = [0x00, 0x3F, 0x40, 0x7F, 0x80, 0xBF, 0xC0, 0xFF];
        for code in held {
            keys.keys.set(code, true);
        }
        for _ in 0..3 {
            frames.update(&keys, &codes);
        }
        for code in 0..=u8::MAX {
            let expected = if held.contains(&code) { 3 } else { 0 };
            assert_eq!(frames.key(code), expected, "key {code:#04x}");
        }
        // Words 1 and 3 let go entirely, words 0 and 2 keep one key each.
        for code in [0x3F, 0x40, 0x7F, 0xBF, 0xC0, 0xFF] {
            keys.keys.set(code, false);
        }
        frames.update(&keys, &codes);
        for code in 0..=u8::MAX {
            let expected = if matches!(code, 0x00 | 0x80) { 4 } else { 0 };
            assert_eq!(frames.key(code), expected, "key {code:#04x}");
        }
        frames.update(&InputSnapshot::NONE, &codes);
        assert_eq!(frames, HeldFrames::NONE);
    }

    #[test]
    fn held_frames_start_at_one_and_reset_on_release() {
        let mut counter = Counter {
            frames: HeldFrames::NONE,
            state: DirectionState::NONE,
            before: InputSnapshot::NONE,
        };
        let mut keys = InputSnapshot {
            action: true,
            down: true,
            right: true,
            pad_buttons: 1 << 15,
            ..InputSnapshot::NONE
        };
        keys.keys.set(0x2C, true);
        counter.update(&keys);
        let frames = &counter.frames;
        assert_eq!(
            (
                frames.confirm,
                frames.cancel,
                frames.key(0x2C),
                frames.key(0x2D)
            ),
            (1, 0, 1, 0)
        );
        assert_eq!((frames.pad_button(16), frames.pad_button(1)), (1, 0));
        assert_eq!(frames.pad_button(0), 0);
        assert_eq!(frames.pad_button(17), 0);
        for _ in 0..4 {
            counter.update(&keys);
        }
        let frames = &counter.frames;
        assert_eq!((frames.confirm, frames.key(0x2C)), (5, 5));
        // Holding down and right: every mode reading it counts,
        // the single keys on their own.
        let modes =
            |frames: &HeldFrames| DirectionKeys::COUNTED.map(|mode| frames.directions(mode));
        // 4-Dir, 8-Dir, Up, Down, Left, Right, Up/Down, Left/Right.
        assert_eq!(modes(frames), [5, 5, 0, 5, 0, 5, 5, 5]);
        assert_eq!(frames.directions(DirectionKeys::None), 0);
        // Letting go of right: its counters start over, the others go on
        // (4-Dir falls back on down).
        keys.right = false;
        keys.action = false;
        counter.update(&keys);
        assert_eq!(counter.frames.confirm, 0, "released: 0 at once");
        assert_eq!(modes(&counter.frames), [6, 6, 0, 6, 0, 0, 6, 0]);
        // Left and right pressed together: right counts, so
        // Left/Right reads a direction and starts counting too.
        keys.left = true;
        keys.right = true;
        counter.update(&keys);
        assert_eq!(modes(&counter.frames), [7, 7, 0, 7, 1, 1, 7, 1]);
        // The count has no cap: a 32-bit `inc`.
        counter.frames.confirm = 2_000_000_000;
        keys.action = true;
        counter.update(&keys);
        assert_eq!(counter.frames.confirm, 2_000_000_001);
        counter.frames.confirm = i32::MAX;
        counter.update(&keys);
        assert_eq!(counter.frames.confirm, i32::MIN);
    }

    fn held(directions: &[Direction]) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        for d in directions {
            let (dx, dy) = d.to_delta();
            input.left |= dx < 0;
            input.right |= dx > 0;
            input.up |= dy < 0;
            input.down |= dy > 0;
        }
        input
    }

    #[test]
    fn idle_is_none() {
        assert_eq!(InputSnapshot::default().direction(), None);
        // Non-directional buttons do not move.
        let buttons = InputSnapshot {
            action: true,
            cancel: true,
            run: true,
            ..InputSnapshot::default()
        };
        assert_eq!(buttons.direction(), None);
    }

    #[test]
    fn single_directions() {
        // Every direction, diagonals included, reads back from its own keys.
        for d in Direction::ALL {
            assert_eq!(held(&[d]).direction(), Some(d));
        }
    }

    #[test]
    fn opposing_directions_cancel() {
        use Direction::*;
        assert_eq!(held(&[Up, Down]).direction(), None);
        assert_eq!(held(&[Left, Right]).direction(), None);
        assert_eq!(held(&[Up, Down, Left, Right]).direction(), None);
        // A cancelled axis leaves the other one in charge.
        assert_eq!(held(&[Up, Down, Right]).direction(), Some(Right));
        assert_eq!(held(&[Left, Right, Up]).direction(), Some(Up));
        assert_eq!(held(&[UpLeft, DownLeft]).direction(), Some(Left));
    }

    #[test]
    fn perpendicular_keys_move_diagonally() {
        use Direction::*;
        assert_eq!(held(&[Down, Left]).direction(), Some(DownLeft));
        assert_eq!(held(&[Down, Right]).direction(), Some(DownRight));
        assert_eq!(held(&[Left, Up]).direction(), Some(UpLeft));
        assert_eq!(held(&[Right, Up]).direction(), Some(UpRight));
    }

    #[test]
    fn keyboard_keys_take_their_directinput_codes() {
        let codes: Vec<Option<u8>> = [
            "KeyZ",
            "KeyA",
            "Digit1",
            "Digit0",
            "ControlLeft",
            "ArrowUp",
            "Numpad7",
            "F1",
            "F12",
            "SuperLeft",
            "Fn",
            "Key",
            "F16",
        ]
        .into_iter()
        .map(dik_code)
        .collect();
        assert_eq!(
            codes,
            [
                Some(0x2C),
                Some(0x1E),
                Some(0x02),
                Some(0x0B),
                Some(0x1D),
                Some(0xC8),
                Some(0x47),
                Some(0x3B),
                Some(0x58),
                Some(0xDB),
                None,
                None,
                None
            ]
        );
        let mut keys = KeyboardKeys::NONE;
        keys.set(0x1D, true);
        keys.set(0xC8, true);
        assert!(keys.is_held(0x1D) && keys.is_held(0xC8) && !keys.is_held(0x2C));
        let mut before = KeyboardKeys::NONE;
        before.set(0x1D, true);
        let pressed = keys.pressed_since(&before);
        assert!(!pressed.is_held(0x1D) && pressed.is_held(0xC8));
        keys.set(0x1D, false);
        assert_eq!(keys.union(&before), {
            let mut both = before;
            both.set(0xC8, true);
            both
        });
    }

    #[test]
    fn diagonals_are_held_through_both_keys() {
        use Direction::*;
        let input = held(&[Down, Right]);
        assert!(input.is_held(DownRight) && input.is_held(Down) && input.is_held(Right));
        assert!(!input.is_held(DownLeft) && !input.is_held(UpRight) && !input.is_held(Up));
        assert!(!held(&[Down]).is_held(DownRight));
    }

    /// The keys named in `held`: `U`, `D`, `L`, `R`, and `Z` for confirm,
    /// `X` for cancel.
    fn arrows(held: &str) -> InputSnapshot {
        InputSnapshot {
            up: held.contains('U'),
            down: held.contains('D'),
            left: held.contains('L'),
            right: held.contains('R'),
            action: held.contains('Z'),
            cancel: held.contains('X'),
            ..InputSnapshot::NONE
        }
    }

    /// The codes of each frame holding `frames` in turn, from rest.
    fn codes(frames: &[&str]) -> Vec<DirectionCodes> {
        let mut state = DirectionState::NONE;
        let mut before = InputSnapshot::NONE;
        frames
            .iter()
            .map(|held| {
                let now = arrows(held);
                state = state.next(&now, &before);
                before = now;
                state.codes()
            })
            .collect()
    }

    /// One code of each frame, as numpad codes (0 for none).
    fn numpad(frames: &[&str], code: fn(&DirectionCodes) -> Option<Direction>) -> Vec<u8> {
        codes(frames)
            .iter()
            .map(|c| code(c).map_or(0, |d| d as u8))
            .collect()
    }

    #[test]
    fn the_last_key_pressed_wins_an_axis() {
        // down pressed while up is held
        // takes over, up takes back when down is let go; and the other
        // way round.
        let up_down = |c: &DirectionCodes| c.up_down;
        assert_eq!(
            numpad(&["U", "UD", "UD", "U", ""], up_down),
            [8, 2, 2, 8, 0]
        );
        assert_eq!(numpad(&["D", "UD", "D", "UD"], up_down), [2, 8, 2, 8]);
        let left_right = |c: &DirectionCodes| c.left_right;
        assert_eq!(
            numpad(&["L", "LR", "L", "", "R", "LR", "R"], left_right),
            [4, 6, 4, 0, 6, 4, 6]
        );
        // Pressed on the same frame, the key gone through later wins: down
        // over up, right over left.
        assert_eq!(numpad(&["UD", "U"], up_down), [2, 8]);
        assert_eq!(numpad(&["LR", "L"], left_right), [6, 4]);
        // An axis keeps its key whatever the other axis does.
        assert_eq!(numpad(&["U", "UL", "UDL", "DL"], up_down), [8, 8, 2, 2]);
    }

    #[test]
    fn eight_dir_turns_the_vertical_key_diagonal() {
        // up 7 / 8 / 9, down 1 / 2 / 3, else 4 / 6 / 0.
        let eight = |c: &DirectionCodes| c.eight;
        let from_rest = |held: &str| DirectionCodes::from_rest(&arrows(held)).eight;
        let table: Vec<_> = ["", "U", "D", "L", "R", "UL", "UR", "DL", "DR"]
            .iter()
            .map(|held| from_rest(held).map_or(0, |d| d as u8))
            .collect();
        assert_eq!(table, [0, 8, 2, 4, 6, 7, 9, 1, 3]);
        // Opposite keys are settled first: up held, then down and left.
        assert_eq!(numpad(&["U", "UDL", "UL", "L"], eight), [8, 1, 7, 4]);
    }

    #[test]
    fn four_dir_takes_the_last_key_pressed() {
        let four = |c: &DirectionCodes| c.four;
        // a key pressed takes over, even across
        // axes; let go, the key it took over from comes back.
        assert_eq!(numpad(&["U", "UL", "UL", "U"], four), [8, 4, 4, 8]);
        assert_eq!(numpad(&["L", "UL", "UL", "L"], four), [4, 8, 8, 4]);
        // Pressed together from rest, the later key in the order up, down,
        // left, right wins: the horizontal one.
        assert_eq!(numpad(&["UL"], four), [4]);
        assert_eq!(numpad(&["DR"], four), [6]);
        assert_eq!(numpad(&["UDLR"], four), [6]);
        // Fallbacks when the key that counts is let go: right → left, up,
        // down; up → down, left, right.
        assert_eq!(numpad(&["UL", "ULR", "UL"], four), [4, 6, 4]);
        assert_eq!(numpad(&["LR", "ULR", "LR"], four), [6, 8, 4]);
        assert_eq!(numpad(&["DR", "D", ""], four), [6, 2, 0]);
    }

    /// The wait codes of each frame holding `frames` in turn, from rest,
    /// as `EventRunner::tick` makes them.
    fn waits(frames: &[&str], settings: &RepeatSettings) -> Vec<WaitCodes> {
        let mut state = DirectionState::NONE;
        let mut before = InputSnapshot::NONE;
        let mut repeat = DirectionRepeat::NONE;
        let mut held = HeldFrames::NONE;
        frames
            .iter()
            .map(|keys| {
                let now = arrows(keys);
                let previous = state.codes();
                state = state.next(&now, &before);
                let codes = state.codes();
                repeat = repeat.next(&codes, &previous);
                held.update(&now, &codes);
                let wait = WaitCodes::pressed(&now, &before, &codes, &previous)
                    .repeated(&codes, repeat, &held, settings);
                before = now;
                wait
            })
            .collect()
    }

    /// One wait code of each frame, as numpad codes (0 for none), with
    /// the default repeat.
    fn wait_numpad(frames: &[&str], code: fn(&WaitCodes) -> Option<Direction>) -> Vec<u8> {
        waits(frames, &RepeatSettings::DEFAULT)
            .iter()
            .map(|w| code(w).map_or(0, |d| d as u8))
            .collect()
    }

    #[test]
    fn four_dir_wait_takes_this_frames_press() {
        // The held state is zeroed every frame, so only a
        // press answers, and a key held on reads none.
        let four = |w: &WaitCodes| w.four;
        assert_eq!(
            wait_numpad(&["U", "U", "UL", "UL", ""], four),
            [8, 0, 4, 0, 0]
        );
        // Pressed together, the later of up, down, left, right.
        assert_eq!(wait_numpad(&["UL"], four), [4]);
        assert_eq!(wait_numpad(&["UDLR"], four), [6]);
        // Letting go changes the 4-dir code back to up, but presses nothing.
        assert_eq!(wait_numpad(&["U", "UL", "U"], four), [8, 4, 0]);
    }

    #[test]
    fn eight_dir_wait_takes_a_changed_code() {
        // a diagonal held on reads none; letting go
        // of one half changes the code, which answers.
        let eight = |w: &WaitCodes| w.eight;
        assert_eq!(
            wait_numpad(&["UL", "UL", "U", "U", ""], eight),
            [7, 0, 8, 0, 0]
        );
        assert_eq!(wait_numpad(&["U", "UR"], eight), [8, 9]);
    }

    #[test]
    fn axis_waits_take_their_keys_presses() {
        // the axis code, when its own key was pressed
        // this frame.
        let up_down = |w: &WaitCodes| w.up_down;
        assert_eq!(
            wait_numpad(&["U", "U", "UD", "UD", "U"], up_down),
            [8, 0, 2, 0, 0]
        );
        assert_eq!(wait_numpad(&["U", "UL"], up_down), [8, 0]);
        let left_right = |w: &WaitCodes| w.left_right;
        assert_eq!(
            wait_numpad(&["L", "LR", "R", "LR"], left_right),
            [4, 6, 0, 4]
        );
    }

    #[test]
    fn held_directions_repeat_after_the_first_wait_then_every_next() {
        // the count is 0 on the frame
        // the 8-dir code changes; it repeats at the first wait, then every
        // next wait, with all four codes.
        let settings = RepeatSettings {
            first: 3,
            next: 2,
            ..RepeatSettings::DEFAULT
        };
        let held = waits(&["D"; 9], &settings);
        let four: Vec<u8> = held.iter().map(|w| w.four.map_or(0, |d| d as u8)).collect();
        assert_eq!(four, [2, 0, 0, 2, 0, 2, 0, 2, 0]);
        let repeated = &held[3];
        assert_eq!(
            (repeated.eight, repeated.up_down, repeated.left_right),
            (Some(Direction::Down), Some(Direction::Down), None)
        );
        // A change of the 8-dir code starts the count over.
        let turned = waits(&["D", "D", "D", "DR", "DR", "DR", "DR"], &settings);
        let eight: Vec<u8> = turned
            .iter()
            .map(|w| w.eight.map_or(0, |d| d as u8))
            .collect();
        assert_eq!(eight, [2, 0, 0, 3, 0, 0, 3]);
        // Game.exe's defaults (16 / 5): the 17th frame held, then every 5.
        let four = |w: &WaitCodes| w.four;
        let defaults = wait_numpad(&["L"; 27], four);
        let answered: Vec<usize> = (0..defaults.len()).filter(|&i| defaults[i] != 0).collect();
        assert_eq!(answered, [0, 16, 21, 26]);
    }

    #[test]
    fn repeat_waits_are_one_frame_or_more() {
        // `cmovl` to 1.
        let settings = RepeatSettings {
            first: 0,
            next: -5,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(
            [0, 1, 2, 3].map(|frames| settings.repeats(frames)),
            [false, true, true, true]
        );
        let defaults = RepeatSettings::DEFAULT;
        assert_eq!(
            [15, 16, 17, 20, 21].map(|frames| defaults.repeats(frames)),
            [false, true, false, false, true]
        );
        assert!(!defaults.repeats(i32::MIN));
        // Read from system variables 15, 16, 59 and 60.
        let read = RepeatSettings::from_system(
            |n| match n {
                15 => 8,
                16 => 3,
                59 => 1,
                60 => 2,
                _ => 0,
            },
            2,
        );
        assert_eq!(
            read,
            RepeatSettings {
                first: 8,
                next: 3,
                confirm: 1,
                cancel: 2,
                frame_step: 2,
            }
        );
    }

    #[test]
    fn the_frame_step_divides_both_waits() {
        // 16 and 5 at a step of 2 (30 frames a
        // second) wait 8 then every 2; at 4, 4 then every 1 (5 / 4).
        let at = |frame_step| RepeatSettings {
            frame_step,
            ..RepeatSettings::DEFAULT
        };
        let repeating = |settings: RepeatSettings| -> Vec<i32> {
            (0..15).filter(|&f| settings.repeats(f)).collect()
        };
        assert_eq!(repeating(at(2)), [8, 10, 12, 14]);
        assert_eq!(repeating(at(4)), [4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        // Kept at 1 or more: 1 / 2 is 0.
        let short = RepeatSettings {
            first: 1,
            next: 1,
            frame_step: 2,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(repeating(short), (1..15).collect::<Vec<_>>());
    }

    #[test]
    fn confirm_and_cancel_repeat_when_their_variable_is_one() {
        // Read when system variable 59 / 60 is 1;
        // odd, holding the key stops the
        // directions.
        let frames = ["ZX"; 21];
        let repeats = |settings: RepeatSettings| -> Vec<(usize, bool, bool)> {
            waits(&frames, &settings)
                .iter()
                .enumerate()
                .filter(|(_, w)| w.confirm || w.cancel)
                .map(|(i, w)| (i, w.confirm, w.cancel))
                .collect()
        };
        let on = RepeatSettings {
            confirm: 1,
            cancel: 1,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(repeats(on), [(15, true, true), (20, true, true)]);
        let confirm_only = RepeatSettings {
            confirm: 1,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(
            repeats(confirm_only),
            [(15, true, false), (20, true, false)]
        );
        let three = RepeatSettings {
            confirm: 3,
            ..RepeatSettings::DEFAULT
        };
        assert_eq!(repeats(three), []);
        let wait = waits(&["Z"], &three)[0];
        assert!(wait.confirm_holds && !wait.cancel_holds);
        assert!(!waits(&["Z"], &RepeatSettings::DEFAULT)[0].confirm_holds);
    }

    #[test]
    fn the_hero_reads_the_code_of_its_mode() {
        // settings byte 2 at 8 reads the 8-dir code, at 4 the
        // 4-dir code; anything else does not walk.
        let codes = DirectionCodes::from_rest(&arrows("UL"));
        assert_eq!(codes.hero(8), Some(Direction::UpLeft));
        assert_eq!(codes.hero(4), Some(Direction::Left));
        assert_eq!(codes.hero(0), None);
        assert_eq!(codes.hero(2), None);
    }

    #[test]
    fn codes_are_none_at_rest() {
        assert_eq!(
            codes(&["", "U", ""]).last(),
            Some(&DirectionCodes::default())
        );
        assert_eq!(
            DirectionCodes::from_rest(&InputSnapshot::NONE),
            DirectionCodes::default()
        );
    }

    #[test]
    fn dik_names_cover_the_keys_a_binding_can_hold() {
        assert_eq!(dik_name(0x2C), "Z");
        assert_eq!(dik_name(0x2D), "X");
        assert_eq!(dik_name(0x2E), "C");
        assert_eq!(dik_name(0x1E), "A");
        assert_eq!(dik_name(0x01), "ESC");
        assert_eq!(dik_name(0x39), "SPACE");
        assert_eq!(dik_name(0x1C), "Enter");
        assert_eq!(dik_name(0x02), "1");
        assert_eq!(dik_name(0x0B), "0");
        assert_eq!(dik_name(0x2A), "LShift");
        assert_eq!(dik_name(0x36), "RShift");
        assert_eq!(dik_name(0x1D), "LCtrl");
        assert_eq!(dik_name(0xC8), "Up");
        assert_eq!(dik_name(0x3B), "F1");
        assert_eq!(dik_name(0x00), "");
    }

    /// Every DOM `KeyboardEvent.code` [`dik_code`] maps.
    fn every_dom_code() -> Vec<String> {
        let mut doms: Vec<String> = Vec::new();
        doms.extend((b'A'..=b'Z').map(|c| format!("Key{}", char::from(c))));
        doms.extend((0..=9).map(|n| format!("Digit{n}")));
        doms.extend((0..=9).map(|n| format!("Numpad{n}")));
        doms.extend((1..=15).map(|n| format!("F{n}")));
        doms.extend(
            [
                "Escape",
                "Minus",
                "Equal",
                "Backspace",
                "Tab",
                "BracketLeft",
                "BracketRight",
                "Enter",
                "ControlLeft",
                "Semicolon",
                "Quote",
                "Backquote",
                "ShiftLeft",
                "Backslash",
                "Comma",
                "Period",
                "Slash",
                "ShiftRight",
                "NumpadMultiply",
                "AltLeft",
                "Space",
                "CapsLock",
                "NumLock",
                "ScrollLock",
                "NumpadSubtract",
                "NumpadAdd",
                "NumpadDecimal",
                "IntlBackslash",
                "KanaMode",
                "IntlRo",
                "Convert",
                "NonConvert",
                "IntlYen",
                "NumpadEqual",
                "NumpadEnter",
                "ControlRight",
                "NumpadDivide",
                "PrintScreen",
                "AltRight",
                "Pause",
                "Home",
                "ArrowUp",
                "PageUp",
                "ArrowLeft",
                "ArrowRight",
                "End",
                "ArrowDown",
                "PageDown",
                "Insert",
                "Delete",
                "MetaLeft",
                "SuperLeft",
                "MetaRight",
                "SuperRight",
                "ContextMenu",
            ]
            .map(str::to_owned),
        );
        doms
    }

    #[test]
    fn every_named_dik_name_matches_a_dom_code_of_dik_code() {
        // The two tables agree both ways: each mapped DOM key has a name, and each named
        // DirectInput code is reachable from some DOM key.
        let mut mapped = std::collections::BTreeSet::new();
        for dom in every_dom_code() {
            let code = dik_code(&dom).unwrap_or_else(|| panic!("{dom} is mapped"));
            assert_ne!(dik_name(code), "", "{dom} -> {code:#04x} has no name");
            mapped.insert(code);
        }
        let named: std::collections::BTreeSet<u8> = (0..=u8::MAX)
            .filter(|&code| !dik_name(code).is_empty())
            .collect();
        assert_eq!(mapped, named);
        // Spot checks against `dinput.h`.
        for (dom, dik, name) in [
            ("KeyA", 0x1E, "A"),
            ("KeyZ", 0x2C, "Z"),
            ("Digit5", 0x06, "5"),
            ("Numpad0", 0x52, "Num0"),
            ("F11", 0x57, "F11"),
            ("F15", 0x66, "F15"),
            ("ArrowLeft", 0xCB, "Left"),
            ("PageDown", 0xD1, "PgDn"),
            ("MetaRight", 0xDC, "RWin"),
            ("IntlYen", 0x7D, "Yen"),
        ] {
            assert_eq!(dik_code(dom), Some(dik), "{dom}");
            assert_eq!(dik_name(dik), name, "{dom}");
        }
    }

    #[test]
    fn a_keyboard_mask_releases_keys_and_round_trips_its_words() {
        let mut keys = KeyboardKeys::NONE;
        keys.set(0x1E, true);
        keys.set(0xD0, true);
        let copy = KeyboardKeys::from_words(keys.words());
        assert_eq!(copy, keys);
        assert_eq!(copy.iter().collect::<Vec<_>>(), [0x1E, 0xD0]);
        keys.set(0x1E, false);
        assert!(!keys.is_held(0x1E));
        assert!(keys.is_held(0xD0));
        // Releasing a key that is not held changes nothing.
        keys.set(0x1E, false);
        assert_eq!(keys.iter().collect::<Vec<_>>(), [0xD0]);
    }
}
