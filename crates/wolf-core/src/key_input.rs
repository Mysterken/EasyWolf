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
//! - bits 8..12: the device (Game.exe ): `0` the basic
//!   keys above, `1` the keyboard, `2` a pad; the basic keys are not read
//!   for another device, whose reader gives the code;
//! - bit 12: one key, whose code is `int_args[2]` (resolved once), for the keyboard or pad device;
//! - bits 16..20: what of a key is read; `0` and `1` (held) only, for the
//!   keyboard and the pad (read both alike).
//!
//! A poll stores the code of a held key, or 0 when none is ("key input is 0"
//! when neither confirm nor cancel is held). Directions use numpad codes;
//! keyboard keys are `100 +` their `DirectInput` code and pad buttons
//! `300 +` their number.
//!
//! Not supported (the command is skipped and its variable reads 0): the
//! mouse, stick and touch devices (3 and up), a wait for a keyboard or pad
//! key, a single basic key, and the other reads of bits 16..20 (just
//! pressed, just released, frames held). The Sample Game uses none.

use crate::direction::Direction;
use crate::input::InputSnapshot;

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
/// The bits [`KeyInput::decode`] reads: the low byte, the device (8..12),
/// [`SINGLE_KEY_FLAG`] and the read (16..20).
const KNOWN_FLAGS: i32 = 0xF_1FFF;

/// Keyboard keys are `100 +` their `DirectInput` code.
const KEYBOARD_CODE_BASE: i32 = 100;
/// The keys a keyboard read of any key passes over:
/// Escape, Backspace, Enter, the Shifts, Space, Caps Lock and Kana.
const KEYBOARD_SKIPPED: [u8; 8] = [0x01, 0x0E, 0x1C, 0x2A, 0x36, 0x39, 0x3A, 0x70];
/// The `DirectInput` codes a keyboard read of any key goes through, in order.
const KEYBOARD_SCANNED: std::ops::RangeInclusive<u8> = 0x02..=0x92;
/// Pad button 1's code; button `n` is `300 + n` (its table: codes 301..315 for the pad bits `0x10..0x40000`, buttons 1
/// to 15).
const PAD_CODE_FIRST: i32 = 301;
const PAD_BUTTONS: i32 = 15;

/// The device a command reads (bits 8..12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDevice {
    /// The basic keys: directions, confirm, cancel, sub.
    Basic,
    /// Any keyboard key, or the one `key` names (`100 +` its code).
    Keyboard { key: Option<i32> },
    /// Any pad button, or the one `key` names (`300 +` its number).
    Pad { key: Option<i32> },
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

    /// The numpad code of the direction `keys` hold that this mode reads.
    ///
    /// Provisional (not confirmed in Game.exe): a 4-direction read of a held
    /// diagonal reports its vertical part, and each single-axis mode reports
    /// the matching part of a diagonal.
    fn code(self, keys: &InputSnapshot) -> Option<i32> {
        let held = keys.direction()?;
        let (horizontal, vertical) = match held.components() {
            Some(parts) => (Some(parts.0), Some(parts.1)),
            None if matches!(held, Direction::Left | Direction::Right) => (Some(held), None),
            None => (None, Some(held)),
        };
        let pick = match self {
            Self::None => None,
            Self::Eight => Some(held),
            Self::Four => vertical.or(horizontal),
            Self::UpDown => vertical,
            Self::LeftRight => horizontal,
            Self::Up => vertical.filter(|&d| d == Direction::Up),
            Self::Down => vertical.filter(|&d| d == Direction::Down),
            Self::Left => horizontal.filter(|&d| d == Direction::Left),
            Self::Right => horizontal.filter(|&d| d == Direction::Right),
        };
        pick.map(|d| i32::from(d as u8))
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
        let read = (flags >> 16) & 0x0F;
        // The original reads the key only with at least three arguments.
        let key = int_args
            .get(2)
            .filter(|_| flags & SINGLE_KEY_FLAG != 0)
            .map(|&raw| resolve(raw));
        let device = match (flags >> 8) & 0x0F {
            0 if key.is_none() && read == 0 => KeyDevice::Basic,
            1 if !wait && read <= 1 => KeyDevice::Keyboard { key },
            2 if !wait && read <= 1 => KeyDevice::Pad { key },
            _ => return None,
        };
        Some(Self {
            dest,
            directions: DirectionKeys::from_code(flags & 0x0F)?,
            confirm: flags & CONFIRM_FLAG != 0,
            cancel: flags & CANCEL_FLAG != 0,
            sub: flags & SUB_FLAG != 0,
            wait,
            device,
        })
    }

    /// The code of the key this command reads in `keys`, or 0 when none.
    ///
    /// Provisional (not confirmed in Game.exe): with several basic keys,
    /// confirm wins over cancel, cancel over sub, and sub over a direction.
    pub fn code(&self, keys: &InputSnapshot) -> i32 {
        match self.device {
            KeyDevice::Basic => self.basic_code(keys),
            KeyDevice::Keyboard { key } => keyboard_code(keys, key),
            KeyDevice::Pad { key } => pad_code(keys, key),
        }
    }

    fn basic_code(&self, keys: &InputSnapshot) -> i32 {
        let buttons = [
            (self.confirm && keys.action, KEY_CONFIRM),
            (self.cancel && keys.cancel, KEY_CANCEL),
            (self.sub && keys.sub, KEY_SUB),
        ];
        buttons
            .iter()
            .find_map(|&(held, code)| held.then_some(code))
            .or_else(|| self.directions.code(keys))
            .unwrap_or(0)
    }
}

/// A keyboard read (held): a key code from 100 to 355 is that
/// key alone, its code if held; any other reads the first key held of
/// [`KEYBOARD_SCANNED`], less [`KEYBOARD_SKIPPED`].
fn keyboard_code(keys: &InputSnapshot, key: Option<i32>) -> i32 {
    let single = key
        .and_then(|key| u8::try_from(key.wrapping_sub(KEYBOARD_CODE_BASE)).ok())
        .map(|code| (code, keys.keys.is_held(code)));
    match single {
        Some((code, true)) => KEYBOARD_CODE_BASE + i32::from(code),
        Some((_, false)) => 0,
        None => KEYBOARD_SCANNED
            .filter(|code| !KEYBOARD_SKIPPED.contains(code))
            .find(|&code| keys.keys.is_held(code))
            .map_or(0, |code| KEYBOARD_CODE_BASE + i32::from(code)),
    }
}

/// A pad read (held): a code from 301 to 320 is that button
/// alone (316..320 name none and read 0), its code if held; any other reads
/// the first button held, from button 1.
fn pad_code(keys: &InputSnapshot, key: Option<i32>) -> i32 {
    let held = |code: i32| {
        (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS).contains(&code)
            && keys.pad_buttons & (1 << (code - PAD_CODE_FIRST)) != 0
    };
    match key.filter(|key| (PAD_CODE_FIRST..=320).contains(key)) {
        Some(code) => {
            if held(code) {
                code
            } else {
                0
            }
        }
        None => (PAD_CODE_FIRST..PAD_CODE_FIRST + PAD_BUTTONS)
            .find(|&code| held(code))
            .unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Decodes with variable references reading as themselves.
    fn decode(int_args: &[i32]) -> Option<KeyInput> {
        KeyInput::decode(int_args, |raw| raw)
    }

    fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
        let mut keys = InputSnapshot::default();
        f(&mut keys);
        keys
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
        // Not supported: mouse, a wait on the keyboard, a single basic key,
        // "just pressed", unknown bits; bad directions; too few arguments.
        for args in [
            &[1, 0x300][..],
            &[1, 0x180],
            &[1, 0x1000, 10],
            &[1, 0x2_0100],
            &[1, 0x2000],
            &[1, 9],
            &[1],
        ] {
            assert_eq!(decode(args), None, "{args:?}");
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
        assert_eq!(read(1, down_right), 2, "4 directions: the vertical part");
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
}
