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
//! Neither gates command 123's key reads or the message window, except in
//! a game whose data is below version 2.30 (`EventWorld::basic_keys_follow_key_input`):
//! there the "Key Input" table releases its disabled confirm, cancel and
//! sub keys at the source, for every reader of the basic keys. Both are
//! saved and loaded with the game; the engine's own save format does not
//! hold them yet.

use crate::direction::Direction;
use crate::input::InputSnapshot;
use crate::interpreter::ControlInput;

/// Keyboard keys in the permission table (`DirectInput` scan codes `0..256`).
pub const DIK_COUNT: usize = 256;
/// Mode 1's key codes are the scan code plus this.
const KEY_CODE_BASE: i32 = 100;
/// Mode 1's `int_args[1]` that addresses every keyboard key.
const ALL_KEYS: i32 = -1;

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
    /// Lets the confirm key through.
    pub confirm: bool,
    /// Lets the cancel key through.
    pub cancel: bool,
    /// Lets the sub key through.
    pub sub: bool,
    /// Lets the down key through.
    pub down: bool,
    /// Lets the left key through.
    pub left: bool,
    /// Lets the right key through.
    pub right: bool,
    /// Lets the up key through.
    pub up: bool,
    /// The mouse's buttons, which the choice window reads from version 3.63
    /// with its mouse enabled. Command 126 mode 1 (submodes 1 and 3) sets
    /// it; otherwise it stays as the host or a test set it.
    pub mouse: bool,
    /// The pads' buttons, as command 126 mode 1 (submodes 2 and 3) sets
    /// them. Stored only: no read gates on it yet.
    pub pad: bool,
    /// The keyboard keys by `DirectInput` scan code, as command 126 mode 1
    /// (submodes 0 and 3) sets them. Stored only: command 123's key reads
    /// are not gated on it.
    pub dik: [bool; DIK_COUNT],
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
        pad: true,
        dik: [true; DIK_COUNT],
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

    /// `input` with the disabled confirm, cancel and sub keys released; the
    /// directions and everything else stay as they are.
    pub fn filter_buttons(&self, input: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            action: input.action && self.confirm,
            cancel: input.cancel && self.cancel,
            sub: input.sub && self.sub,
            ..input
        }
    }

    /// True when all four direction keys are enabled: the hero may step any way.
    pub fn walks_every_direction(&self) -> bool {
        self.down && self.left && self.right && self.up
    }

    /// True if `direction`'s key is enabled; a diagonal needs both.
    fn allows(&self, direction: Direction) -> bool {
        self.walkable(direction) == Some(direction)
    }

    /// [`Self::filter`] on the held, pressed and previous keys, and the
    /// 4-dir wait code ([`crate::input::WaitCodes::four`]) dropped when its
    /// key is disabled: the choice window checks the permission of the
    /// direction the code reads.
    pub fn filter_control(&self, control: &ControlInput) -> ControlInput {
        let mut wait = control.wait;
        wait.four = wait.four.filter(|&direction| self.allows(direction));
        ControlInput {
            held: self.filter(control.held),
            pressed: self.filter(control.pressed),
            previous: self.filter(control.previous),
            wait,
            ..*control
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
    /// False for the modes [`Self::apply_with`] does not know.
    pub fn apply(&mut self, raw: i32) -> bool {
        self.apply_with(&[raw], |value| value)
    }

    /// Command 126 with `int_args`; `resolve` turns a reference argument
    /// into its value. Mode 0 (bits 28..32 clear) is [`Self::apply`]'s.
    /// Mode 1 (bits 28..32 equal to one) is the legacy device permission,
    /// written to the key input table only: bit 8 set disables and clear
    /// enables, and the low nibble picks the device. Submode 0 is one
    /// keyboard key (`int_args[1]` resolved, scan code plus 100, or -1 for
    /// every key), submode 1 the mouse, submode 2 the pads and submode 3
    /// all three.
    ///
    /// False (nothing changed) for any other mode, a mode 1 key without its
    /// `int_args[1]`, or an unknown submode.
    pub fn apply_with(&mut self, int_args: &[i32], mut resolve: impl FnMut(i32) -> i32) -> bool {
        let Some(&raw) = int_args.first() else {
            return false;
        };
        match raw.cast_unsigned() >> 28 {
            0 => {
                let keys = raw & 0xFF;
                self.movement
                    .set(keys, raw & (DISABLE_MOVEMENT | DISABLE_KEY_INPUT) == 0);
                self.key_input.set(keys, raw & DISABLE_KEY_INPUT == 0);
                true
            }
            1 => {
                let enabled = raw & DISABLE_MOVEMENT == 0;
                let mask = &mut self.key_input;
                match raw & 0xF {
                    0 => {
                        let Some(&code) = int_args.get(1) else {
                            return false;
                        };
                        let key = (code != ALL_KEYS).then(|| resolve(code));
                        set_keys(&mut mask.dik, key, enabled);
                    }
                    1 => mask.mouse = enabled,
                    2 => mask.pad = enabled,
                    3 => {
                        mask.dik = [enabled; DIK_COUNT];
                        mask.mouse = enabled;
                        mask.pad = enabled;
                    }
                    _ => return false,
                }
                true
            }
            _ => false,
        }
    }
}

/// Enables or disables the key code `key` (`100 + DIK`, resolved) of `dik`, or every key for
/// `None` (the "all keys" code). A code past the table names its last key.
fn set_keys(dik: &mut [bool; DIK_COUNT], key: Option<i32>, enabled: bool) {
    let Some(code) = key else {
        *dik = [enabled; DIK_COUNT];
        return;
    };
    let index = usize::try_from(code.saturating_sub(KEY_CODE_BASE))
        .unwrap_or(0)
        .min(DIK_COUNT - 1);
    if let Some(key) = dik.get_mut(index) {
        *key = enabled;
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
    fn unknown_modes_change_nothing() {
        let mut keys = KeyPermissions::default();
        assert!(!keys.apply(0x2000_0000));
        assert!(!keys.apply(-1));
        assert!(!keys.apply_with(&[], |v| v));
        assert!(!keys.apply_with(&[0x1000_0004], |v| v), "unknown submode");
        assert!(
            !keys.apply_with(&[0x1000_0100], |v| v),
            "key without a code"
        );
        assert_eq!(keys, KeyPermissions::default());
    }

    #[test]
    fn mode_one_switches_one_keyboard_key() {
        // A start map's [0x1000_0100, 165] and [.., 167] disable
        // DIK 65 (F7) and 67 (F9).
        let mut keys = KeyPermissions::default();
        assert!(keys.apply_with(&[0x1000_0100, 165], |v| v));
        assert!(keys.apply_with(&[0x1000_0100, 167], |v| v));
        assert!(!keys.key_input.dik[65] && !keys.key_input.dik[67]);
        assert_eq!(keys.key_input.dik.iter().filter(|&&on| !on).count(), 2);
        assert_eq!(
            keys.movement,
            KeyMask::ALL,
            "the movement table is untouched"
        );
        assert!(keys.apply_with(&[0x1000_0000, 165], |v| v));
        assert!(keys.key_input.dik[65] && !keys.key_input.dik[67]);
    }

    #[test]
    fn mode_one_key_code_is_resolved_and_clamped() {
        let mut keys = KeyPermissions::default();
        assert!(keys.apply_with(&[0x1000_0100, 2_000_005], |arg| {
            assert_eq!(arg, 2_000_005);
            120
        }));
        assert!(!keys.key_input.dik[20]);
        // Out of the table: clamped to its edges rather than a panic.
        assert!(keys.apply_with(&[0x1000_0100, 5], |v| v));
        assert!(!keys.key_input.dik[0]);
        assert!(keys.apply_with(&[0x1000_0100, 9_999], |v| v));
        assert!(!keys.key_input.dik[255]);
    }

    #[test]
    fn mode_one_all_keys_mouse_pad_and_all_devices() {
        let mut keys = KeyPermissions::default();
        assert!(keys.apply_with(&[0x1000_0100, -1], |v| v));
        assert!(keys.key_input.dik.iter().all(|&on| !on));
        assert!(keys.key_input.mouse && keys.key_input.pad);
        assert!(keys.apply_with(&[0x1000_0000, -1], |v| v));
        assert_eq!(keys, KeyPermissions::default());

        assert!(keys.apply_with(&[0x1000_0101], |v| v));
        assert!(!keys.key_input.mouse && keys.key_input.pad);
        assert!(keys.apply_with(&[0x1000_0102], |v| v));
        assert!(!keys.key_input.pad);
        assert!(keys.apply_with(&[0x1000_0003], |v| v));
        assert_eq!(keys, KeyPermissions::default(), "submode 3 enables all");
        assert!(keys.apply_with(&[0x1000_0103], |v| v));
        assert!(!keys.key_input.mouse && !keys.key_input.pad);
        assert!(keys.key_input.dik.iter().all(|&on| !on));
    }
}
