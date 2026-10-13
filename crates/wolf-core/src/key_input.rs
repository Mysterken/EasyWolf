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
//! - bits 8..12: the device, `0` the basic keys (others are the keyboard and
//!   pad key-config screens, not supported);
//! - bit 12: one key code, in `int_args[2]`, only (not supported).
//!
//! A poll stores the code of a held key, or 0 when none is ("key input is 0"
//! when neither confirm nor cancel is held). Directions use numpad codes.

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
/// Bits 8 and up: another device, or a single key code.
const UNSUPPORTED_FLAGS: i32 = !0xFF;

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
}

impl KeyInput {
    /// Decodes `int_args`; `None` for the forms not supported (other
    /// devices, single key codes).
    pub fn decode(int_args: &[i32]) -> Option<Self> {
        let (&dest, &flags) = (int_args.first()?, int_args.get(1)?);
        if flags & UNSUPPORTED_FLAGS != 0 {
            return None;
        }
        Some(Self {
            dest,
            directions: DirectionKeys::from_code(flags & 0x0F)?,
            confirm: flags & CONFIRM_FLAG != 0,
            cancel: flags & CANCEL_FLAG != 0,
            sub: flags & SUB_FLAG != 0,
            wait: flags & WAIT_FLAG != 0,
        })
    }

    /// The code of the key this command reads in `keys`, or 0 when none.
    ///
    /// Provisional (not confirmed in Game.exe): with several keys, confirm
    /// wins over cancel, cancel over sub, and sub over a direction.
    pub fn code(&self, keys: &InputSnapshot) -> i32 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
        let mut keys = InputSnapshot::default();
        f(&mut keys);
        keys
    }

    #[test]
    fn decodes_the_sample_game_forms() {
        // "Pausing Message": wait for confirm or cancel.
        let pause = KeyInput::decode(&[1_600_010, 176]).unwrap();
        assert_eq!(
            pause,
            KeyInput {
                dest: 1_600_010,
                directions: DirectionKeys::None,
                confirm: true,
                cancel: true,
                sub: false,
                wait: true,
            }
        );
        // "Check the up and down keys" / "the left and right keys".
        let up_down = KeyInput::decode(&[1_600_020, 7]).unwrap();
        assert_eq!(
            (up_down.directions, up_down.wait),
            (DirectionKeys::UpDown, false)
        );
        let left_right = KeyInput::decode(&[1_600_021, 8]).unwrap();
        assert_eq!(left_right.directions, DirectionKeys::LeftRight);
        // U-Window "End with Sub Key": 4 directions and all three buttons.
        let select = KeyInput::decode(&[1_600_020, 241]).unwrap();
        assert!(select.confirm && select.cancel && select.sub && select.wait);
        assert_eq!(select.directions, DirectionKeys::Four);
        // Key-config screens: keyboard, pad and single-key forms.
        for args in [
            &[1, 257, 100][..],
            &[1, 512, 100],
            &[1, 4352, 129],
            &[1, 9],
            &[1],
        ] {
            assert_eq!(KeyInput::decode(args), None, "{args:?}");
        }
    }

    #[test]
    fn idle_keys_read_zero() {
        for flags in [1, 2, 7, 8, 16, 48, 176, 241] {
            let input = KeyInput::decode(&[0, flags]).unwrap();
            assert_eq!(input.code(&InputSnapshot::default()), 0, "{flags}");
        }
    }

    #[test]
    fn each_key_reads_its_code() {
        let all = KeyInput::decode(&[0, 0x72]).unwrap(); // 8 directions + buttons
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
        let town_exit = KeyInput::decode(&[0, 48]).unwrap();
        assert_eq!(town_exit.code(&keys(|k| k.sub = true)), 0);
        assert_eq!(town_exit.code(&keys(|k| k.up = true)), 0);
        assert!(town_exit.code(&keys(|k| k.cancel = true)) >= 10);
    }

    #[test]
    fn direction_modes_filter_axes() {
        let read = |flags: i32, f: fn(&mut InputSnapshot)| {
            KeyInput::decode(&[0, flags]).unwrap().code(&keys(f))
        };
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
