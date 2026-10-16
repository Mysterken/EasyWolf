//! Platform-agnostic input snapshot.
//!
//! Hosts (desktop, web, Android) translate their own events into an
//! [`InputSnapshot`] each tick; the core never sees platform input types.

use std::cmp::Ordering;

use crate::direction::Direction;
use crate::key_input::DirectionKeys;

/// Keyboard keys by `DirectInput` scan code (`DIK_*`, `dinput.h`): bit `n`
/// is key `n`. Command 123's keyboard device reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyboardKeys([u64; 4]);

impl KeyboardKeys {
    /// No key held.
    pub const NONE: Self = Self([0; 4]);

    /// True if key `code` is held.
    pub fn is_held(&self, code: u8) -> bool {
        self.0[usize::from(code / 64)] & (1 << (code % 64)) != 0
    }

    /// Holds or releases key `code`.
    pub fn set(&mut self, code: u8, held: bool) {
        let bit = 1 << (code % 64);
        let word = &mut self.0[usize::from(code / 64)];
        if held {
            *word |= bit;
        } else {
            *word &= !bit;
        }
    }

    /// The keys held in `self` or in `other`.
    pub fn union(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    /// The keys held in `self` that were not held in `before`.
    pub fn pressed_since(&self, before: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & !before.0[i]))
    }
}

/// The `DirectInput` scan code (`DIK_*`, `dinput.h`) of the key at DOM
/// `KeyboardEvent.code` `code` (the physical key, as winit's `KeyCode`
/// names it too), for [`KeyboardKeys`]; `None` for keys `DirectInput` has no
/// code for. Codes are the US layout's: the JIS keys `DirectInput` renames
/// on a Japanese layout (`DIK_CIRCUMFLEX`, `DIK_AT`, `DIK_COLON`) keep
/// their US positions' codes.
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
        return Some(if n == 0 { 0x0B } else { 0x01 + n });
    }
    if let Some(digit) = code.strip_prefix("Numpad").and_then(single) {
        return NUMPAD_DIGITS
            .get(usize::from(digit.checked_sub(b'0')?))
            .copied();
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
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

/// Held state of every logical button for a single game tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputSnapshot {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// Confirm / interact.
    pub action: bool,
    /// Cancel / menu.
    pub cancel: bool,
    /// Sprint.
    pub run: bool,
    /// The Sub key (key code 12 of command 123).
    pub sub: bool,
    /// Every keyboard key, for command 123's keyboard device.
    pub keys: KeyboardKeys,
    /// Gamepad buttons for command 123's pad device: bit `n` is pad button
    /// `n + 1` (code `301 + n`).
    pub pad_buttons: u16,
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
    /// pair gives a diagonal.
    pub fn direction(&self) -> Option<Direction> {
        let axis = |negative: bool, positive: bool| i32::from(positive) - i32::from(negative);
        Direction::from_delta(axis(self.left, self.right), axis(self.up, self.down))
    }
}

/// Pad buttons Game.exe counts (16 dwords).
const COUNTED_PAD_BUTTONS: usize = 16;

/// How many frames each key has been held, as Game.exe counts them every
/// frame in `Input::update` for
/// command 123's read 4: 1 on the first frame a key is held, one more on
/// each frame after (a 32-bit `inc` with no cap,: it wraps past `i32::MAX`), 0 on the first frame it is not.
///
/// The eight direction counters are one per direction mode of command 123
/// (read through the mode's table ), each going on its own: "4-Dir", "8-Dir", "Up/Down" and
/// "Left/Right" count while that mode reads a direction ([`DirectionKeys::is_held`]), the
/// single keys while their key is held, whatever
/// else is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFrames {
    /// Confirm, cancel and sub.
    pub confirm: i32,
    pub cancel: i32,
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

    /// Counts one frame holding `keys`.
    pub fn update(&mut self, keys: &InputSnapshot) {
        fn count(frames: &mut i32, held: bool) {
            *frames = if held { frames.wrapping_add(1) } else { 0 };
        }
        count(&mut self.confirm, keys.action);
        count(&mut self.cancel, keys.cancel);
        count(&mut self.sub, keys.sub);
        for (frames, mode) in self.directions.iter_mut().zip(DirectionKeys::COUNTED) {
            count(frames, mode.is_held(keys));
        }
        for (frames, code) in self.keys.iter_mut().zip(0..=u8::MAX) {
            count(frames, keys.keys.is_held(code));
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
        self.keys[usize::from(code)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn held_frames_start_at_one_and_reset_on_release() {
        let mut frames = HeldFrames::NONE;
        let mut keys = InputSnapshot {
            action: true,
            down: true,
            right: true,
            pad_buttons: 1 << 15,
            ..InputSnapshot::NONE
        };
        keys.keys.set(0x2C, true);
        frames.update(&keys);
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
            frames.update(&keys);
        }
        assert_eq!((frames.confirm, frames.key(0x2C)), (5, 5));
        // Holding down and right: every mode reading it counts,
        // the single keys on their own.
        let modes =
            |frames: &HeldFrames| DirectionKeys::COUNTED.map(|mode| frames.directions(mode));
        // 4-Dir, 8-Dir, Up, Down, Left, Right, Up/Down, Left/Right.
        assert_eq!(modes(&frames), [5, 5, 0, 5, 0, 5, 5, 5]);
        assert_eq!(frames.directions(DirectionKeys::None), 0);
        // Letting go of right: its counters start over, the others go on.
        keys.right = false;
        keys.action = false;
        frames.update(&keys);
        assert_eq!(frames.confirm, 0, "released: 0 at once");
        assert_eq!(modes(&frames), [6, 6, 0, 6, 0, 0, 6, 0]);
        // Left and right together read no horizontal direction: the
        // single keys count, Left/Right does not.
        keys.left = true;
        keys.right = true;
        frames.update(&keys);
        assert_eq!(modes(&frames), [7, 7, 0, 7, 1, 1, 7, 0]);
        // The count has no cap: a 32-bit `inc`.
        frames.confirm = 2_000_000_000;
        keys.action = true;
        frames.update(&keys);
        assert_eq!(frames.confirm, 2_000_000_001);
        frames.confirm = i32::MAX;
        frames.update(&keys);
        assert_eq!(frames.confirm, i32::MIN);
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
}
