//! Which basic keys the game lets through: command 126 "Enable/Disable
//! Input".
//!
//! Game.exe keeps two tables of the basic keys (confirm, cancel, sub and
//! the four directions), all enabled at boot:
//! - "Movement": the hero's walking
//!   (per direction; a disabled one neither steps nor turns,
//!   and a diagonal falls back on its enabled part) and its action key
//!   (confirm);
//! - "Key Input": the choice window (directions, confirm and cancel).
//!
//! Neither gates command 123's key reads. Both are saved and loaded with
//! the game; the engine's own save format does not
//! hold them yet.

use crate::direction::Direction;
use crate::input::InputSnapshot;
use crate::interpreter::ControlInput;

/// `int_args[0]` bits 0..8 of command 126 mode 0: the keys it changes.
const KEY_CONFIRM: i32 = 0x01;
const KEY_CANCEL: i32 = 0x02;
const KEY_SUB: i32 = 0x04;
const KEY_DOWN: i32 = 0x10;
const KEY_LEFT: i32 = 0x20;
const KEY_RIGHT: i32 = 0x40;
const KEY_UP: i32 = 0x80;
/// Bit 8: disable the keys for movement (bit 9 too).
const DISABLE_MOVEMENT: i32 = 0x100;
/// Bit 9: disable them for movement and key input.
const DISABLE_KEY_INPUT: i32 = 0x200;

/// One table of the basic keys: `true` lets the key through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMask {
    pub confirm: bool,
    pub cancel: bool,
    pub sub: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    /// The mouse's buttons, which the choice window reads from version 3.63
    /// with its mouse enabled. Command 126 has no bit for it here yet (its
    /// mouse mode is not emulated), so it stays as the host or a test set
    /// it.
    pub mouse: bool,
}

impl Default for KeyMask {
    fn default() -> Self {
        Self::ALL
    }
}

impl KeyMask {
    /// Every key enabled, as at boot.
    pub const ALL: Self = Self {
        confirm: true,
        cancel: true,
        sub: true,
        down: true,
        left: true,
        right: true,
        up: true,
        mouse: true,
    };

    /// The part of `direction` the hero may walk: a cardinal when enabled; a diagonal less its disabled
    /// halves (down-left with left disabled walks down), none when neither
    /// half is enabled.
    pub fn walkable(&self, direction: Direction) -> Option<Direction> {
        let enabled = |delta: i32, negative: bool, positive: bool| match delta.signum() {
            -1 if !negative => 0,
            1 if !positive => 0,
            _ => delta,
        };
        let (dx, dy) = direction.to_delta();
        Direction::from_delta(
            enabled(dx, self.left, self.right),
            enabled(dy, self.up, self.down),
        )
    }

    /// `input` with the disabled keys released. The run key, the keyboard
    /// and the pad buttons are not basic keys and stay as they are.
    pub fn filter(&self, input: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            up: input.up && self.up,
            down: input.down && self.down,
            left: input.left && self.left,
            right: input.right && self.right,
            action: input.action && self.confirm,
            cancel: input.cancel && self.cancel,
            sub: input.sub && self.sub,
            ..input
        }
    }

    /// True if `direction`'s key is enabled; a diagonal needs both.
    fn allows(&self, direction: Direction) -> bool {
        self.walkable(direction) == Some(direction)
    }

    /// [`Self::filter`] on the held, pressed and previous keys, and the
    /// 4-dir wait code ([`crate::input::WaitCodes::four`]) dropped when its
    /// key is disabled: the choice window checks the permission of the
    /// direction the code reads.
    pub fn filter_control(&self, control: ControlInput) -> ControlInput {
        let mut wait = control.wait;
        wait.four = wait.four.filter(|&direction| self.allows(direction));
        ControlInput {
            held: self.filter(control.held),
            pressed: self.filter(control.pressed),
            previous: self.filter(control.previous),
            wait,
            ..control
        }
    }

    /// Sets the keys of `keys` (command 126 bits 0..8) to `enabled`.
    fn set(&mut self, keys: i32, enabled: bool) {
        let flags = [
            (KEY_CONFIRM, &mut self.confirm),
            (KEY_CANCEL, &mut self.cancel),
            (KEY_SUB, &mut self.sub),
            (KEY_DOWN, &mut self.down),
            (KEY_LEFT, &mut self.left),
            (KEY_RIGHT, &mut self.right),
            (KEY_UP, &mut self.up),
        ];
        for (bit, flag) in flags {
            if keys & bit != 0 {
                *flag = enabled;
            }
        }
    }
}

/// The two tables command 126 sets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyPermissions {
    /// The hero's walking and action key ("Movement").
    pub movement: KeyMask,
    /// The choice window ("Key Input").
    pub key_input: KeyMask,
}

impl KeyPermissions {
    /// Command 126 with `int_args[0]` = `raw`, read as it is (not as a
    /// reference). Mode 0 (bits 28..32) sets the basic keys of bits 0..8:
    /// for movement enabled when bits 8 and 9 are both clear, for key
    /// input enabled when bit 9 is clear. The editor's choices: enable
    /// (0x000), disable movement (0x100), disable movement and key input
    /// (0x200). The Sample Game's CE 39 and CE 126 use `[496]` (0x1F0,
    /// directions off for movement) and `[240]` (back on).
    ///
    /// False for the other modes (bits 28..32 = 1: keyboard keys
    /// by `int_args[1]`, mouse, pads, all devices), which are
    /// not emulated.
    pub fn apply(&mut self, raw: i32) -> bool {
        if raw >> 28 != 0 {
            return false;
        }
        let keys = raw & 0xFF;
        self.movement
            .set(keys, raw & (DISABLE_MOVEMENT | DISABLE_KEY_INPUT) == 0);
        self.key_input.set(keys, raw & DISABLE_KEY_INPUT == 0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const DIRECTIONS_OFF: KeyMask = KeyMask {
        down: false,
        left: false,
        right: false,
        up: false,
        ..KeyMask::ALL
    };

    #[test]
    fn sample_game_values_switch_the_movement_directions() {
        let mut keys = KeyPermissions::default();
        assert!(keys.apply(496));
        assert_eq!(keys.movement, DIRECTIONS_OFF);
        assert_eq!(keys.key_input, KeyMask::ALL, "bit 9 clear: enabled");
        assert!(keys.apply(240));
        assert_eq!(keys, KeyPermissions::default());
    }

    #[test]
    fn bits_name_the_keys_in_numpad_order() {
        // 0x10 down (numpad 2), 0x20 left (4), 0x40 right (6), 0x80 up (8),
        // as the hero's input tables them.
        let mut keys = KeyPermissions::default();
        keys.apply(0x100 | KEY_DOWN | KEY_CONFIRM);
        let held = InputSnapshot {
            down: true,
            left: true,
            action: true,
            run: true,
            ..InputSnapshot::NONE
        };
        let filtered = keys.movement.filter(held);
        assert_eq!(
            (filtered.down, filtered.left, filtered.action, filtered.run),
            (false, true, false, true)
        );
        // Bit 9 disables both tables; enabling sets both back.
        keys.apply(0x200 | KEY_UP | KEY_CANCEL);
        assert!(!keys.movement.up && !keys.key_input.up && !keys.key_input.cancel);
        assert!(keys.key_input.down, "untouched");
        keys.apply(0xFF);
        assert_eq!(keys, KeyPermissions::default());
    }

    #[test]
    fn other_modes_are_not_emulated() {
        let mut keys = KeyPermissions::default();
        assert!(!keys.apply(0x1000_0100));
        assert_eq!(keys, KeyPermissions::default());
    }
}
