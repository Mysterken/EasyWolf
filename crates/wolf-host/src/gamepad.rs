//! Physical gamepads to game keys, the same on every front end: a pad is read as the W3C
//! "standard" gamepad layout (the browser's `Gamepad.mapping == "standard"`, and the layout the
//! desktop maps its pads to), and its buttons and left stick hold the game keys.
//!
//! | Standard button / axis                  | Field    |
//! | --------------------------------------- | -------- |
//! | 12 / 13 / 14 / 15 (D-pad), left stick   | `up` / `down` / `left` / `right` |
//! | 0 (A, Cross)                            | `action` |
//! | 1 (B, Circle)                           | `cancel` |
//! | 2 (X, Square), 4 / 6 (L1 / L2)          | `sub`    |
//!
//! The left stick (axes 0 and 1, -1 left / up) holds a direction past [`STICK_DEAD_ZONE`].
//! Command 123's pad reads see standard buttons 0..=11 as pad buttons 1..=12 (provisional: how
//! Game.exe (`DxLib`) numbers a pad's buttons is not confirmed).

use wolf_core::{InputSnapshot, KeyboardKeys, MouseState};

use crate::SettingsNav;

/// How far the left stick must lean (of 1.0) to hold a direction.
pub const STICK_DEAD_ZONE: f64 = 0.3;

/// A (Cross): confirm. The constants are the standard layout's button indices.
pub const PAD_A: usize = 0;
/// B (Circle): cancel.
pub const PAD_B: usize = 1;
/// X (Square): sub.
pub const PAD_X: usize = 2;
/// Y (Triangle).
pub const PAD_Y: usize = 3;
/// The left shoulder button.
pub const PAD_L1: usize = 4;
/// The right shoulder button.
pub const PAD_R1: usize = 5;
/// The left trigger.
pub const PAD_L2: usize = 6;
/// The right trigger.
pub const PAD_R2: usize = 7;
/// Select (Back, Share, View).
pub const PAD_SELECT: usize = 8;
/// Start (Options, Menu).
pub const PAD_START: usize = 9;
/// The left stick pressed in.
pub const PAD_L3: usize = 10;
/// The right stick pressed in.
pub const PAD_R3: usize = 11;
/// D-pad up.
pub const PAD_UP: usize = 12;
/// D-pad down.
pub const PAD_DOWN: usize = 13;
/// D-pad left.
pub const PAD_LEFT: usize = 14;
/// D-pad right.
pub const PAD_RIGHT: usize = 15;
/// The home (guide) button.
pub const PAD_HOME: usize = 16;
/// The buttons of the standard layout.
pub const PAD_BUTTONS: usize = 17;
/// The standard buttons command 123 reads as pad buttons 1 and up: all but the D-pad (12..=15)
/// and the home button (16).
pub const PAD_NUMBERED: usize = 12;

/// The game keys a standard-layout gamepad holds: `buttons` are its pressed flags by standard
/// index, `axes` its axes (left stick x, y first, -1 left / up). Missing buttons and axes are
/// released, and an axis that is not a number is centred.
pub fn standard_snapshot(buttons: &[bool], axes: &[f64]) -> InputSnapshot {
    let button = |index: usize| buttons.get(index).copied().unwrap_or(false);
    let axis = |index: usize| axes.get(index).copied().filter(|v| v.is_finite());
    let leans = |index: usize, sign: f64| axis(index).is_some_and(|v| v * sign > STICK_DEAD_ZONE);
    InputSnapshot {
        up: button(PAD_UP) || leans(1, -1.0),
        down: button(PAD_DOWN) || leans(1, 1.0),
        left: button(PAD_LEFT) || leans(0, -1.0),
        right: button(PAD_RIGHT) || leans(0, 1.0),
        action: button(PAD_A),
        cancel: button(PAD_B),
        run: false,
        sub: button(PAD_X) || button(PAD_L1) || button(PAD_L2),
        keys: KeyboardKeys::NONE,
        pad_buttons: (0..PAD_NUMBERED)
            .filter(|&index| button(index))
            .fold(0, |bits, index| bits | 1 << index),
        keyed_pad_buttons: 0,
        mouse: MouseState::NONE,
    }
}

/// [`wolf_core::EventRunner::walk_release_stops`] for a front end with on-screen controls:
/// whether the direction held last came from them (`on_screen`), not from a keyboard or a
/// gamepad (`other`), which win when both hold one. With nothing held, `before` stands.
pub fn walk_release_stops(before: bool, on_screen: &InputSnapshot, other: &InputSnapshot) -> bool {
    let steers = |held: &InputSnapshot| held.up || held.down || held.left || held.right;
    if steers(other) {
        false
    } else {
        before || steers(on_screen)
    }
}

/// The game keys held in `a` or in `b`; the pointer of `b` when it has one, else of `a`.
pub fn either(a: InputSnapshot, b: InputSnapshot) -> InputSnapshot {
    InputSnapshot {
        up: a.up || b.up,
        down: a.down || b.down,
        left: a.left || b.left,
        right: a.right || b.right,
        action: a.action || b.action,
        cancel: a.cancel || b.cancel,
        run: a.run || b.run,
        sub: a.sub || b.sub,
        keys: a.keys.union(&b.keys),
        pad_buttons: a.pad_buttons | b.pad_buttons,
        keyed_pad_buttons: (a.keyed_pad_buttons | b.keyed_pad_buttons)
            & !(a.pad_buttons & !a.keyed_pad_buttons)
            & !(b.pad_buttons & !b.keyed_pad_buttons),
        mouse: if b.mouse == MouseState::NONE {
            a.mouse
        } else {
            b.mouse
        },
    }
}

/// The settings modal's input a gamepad made between two polls: the first direction, then
/// Confirm (A), then Back (B), that went down in `now` and was not down in `before`. A held
/// button repeats nothing, and one held when the modal opened is not a press.
pub fn settings_nav(before: &InputSnapshot, now: &InputSnapshot) -> Option<SettingsNav> {
    [
        (before.up, now.up, SettingsNav::Up),
        (before.down, now.down, SettingsNav::Down),
        (before.left, now.left, SettingsNav::Left),
        (before.right, now.right, SettingsNav::Right),
        (before.action, now.action, SettingsNav::Confirm),
        (before.cancel, now.cancel, SettingsNav::Back),
    ]
    .into_iter()
    .find_map(|(was, is, nav)| (is && !was).then_some(nav))
}

/// Select's bit among the numbered pad buttons: the message history's, where a game has one.
pub const SELECT_BIT: u16 = 1 << PAD_SELECT;
/// The right stick button's bit: "Save anywhere", where a game has it.
pub const R3_BIT: u16 = 1 << PAD_R3;

/// What of the pads the game may read while the app has some of it: not the buttons the app
/// keeps for itself, and nothing after a panel or the settings were up until everything is let
/// go, so the button that closed them is not the game's too.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PadGate {
    muted: bool,
    kept: u16,
}

impl PadGate {
    /// Takes what the pads hold at this poll; `modal_up`: a panel or the settings are up.
    pub fn see(&mut self, now: &InputSnapshot, modal_up: bool) {
        self.muted = modal_up || (self.muted && *now != InputSnapshot::default());
    }

    /// The numbered buttons of `bits` are the app's from now on.
    pub fn keep(&mut self, bits: u16) {
        self.kept = bits;
    }

    /// What of `held` is the game's.
    #[must_use]
    pub fn game(&self, held: InputSnapshot) -> InputSnapshot {
        if self.muted {
            return InputSnapshot::default();
        }
        InputSnapshot {
            pad_buttons: held.pad_buttons & !self.kept,
            ..held
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_direction_from_the_screen_stops_the_walk_on_release() {
        let none = super::InputSnapshot::default();
        let left = super::InputSnapshot { left: true, ..none };
        let stops = super::walk_release_stops;
        assert!(stops(false, &left, &none), "on-screen controls");
        assert!(stops(true, &none, &none), "still so once let go");
        assert!(!stops(true, &none, &left), "a keyboard or gamepad");
        assert!(!stops(false, &left, &left), "both: the gamepad");
        assert!(!stops(false, &none, &none), "nothing yet");
    }

    use super::*;
    use pretty_assertions::assert_eq;

    fn pressed(indices: &[usize]) -> Vec<bool> {
        (0..PAD_BUTTONS)
            .map(|index| indices.contains(&index))
            .collect()
    }

    #[test]
    fn the_buttons_and_the_stick_hold_the_game_keys() {
        let held = standard_snapshot(&pressed(&[PAD_A, PAD_L2, PAD_RIGHT]), &[0.0, -0.9]);
        assert!(held.action && held.sub && held.right && held.up);
        assert!(!held.cancel && !held.down && !held.left);
        // Inside the dead zone the stick holds nothing; a broken axis is centred.
        let centred = standard_snapshot(&[], &[0.29, f64::NAN]);
        assert_eq!(centred, InputSnapshot::default());
    }

    #[test]
    fn command_123_numbers_the_face_and_shoulder_buttons_only() {
        let numbered = |indices: &[usize]| standard_snapshot(&pressed(indices), &[]).pad_buttons;
        assert_eq!(numbered(&[PAD_A]), 1);
        assert_eq!(numbered(&[PAD_R3, PAD_START]), 1 << 11 | 1 << 9);
        assert_eq!(
            numbered(&[PAD_UP, PAD_HOME]),
            0,
            "the D-pad and home are not numbered"
        );
    }

    #[test]
    fn a_new_press_steers_the_settings_once() {
        let none = InputSnapshot::default();
        let down = standard_snapshot(&pressed(&[PAD_DOWN]), &[]);
        assert_eq!(settings_nav(&none, &down), Some(SettingsNav::Down));
        assert_eq!(settings_nav(&down, &down), None, "held, not pressed again");
    }
}
#[cfg(test)]
mod gate_tests {
    use super::*;

    fn pad(indices: &[usize]) -> InputSnapshot {
        let buttons: Vec<bool> = (0..PAD_BUTTONS).map(|i| indices.contains(&i)).collect();
        standard_snapshot(&buttons, &[])
    }

    #[test]
    fn a_kept_button_and_one_held_over_a_panel_are_not_the_games() {
        let mut gate = PadGate::default();
        let held = pad(&[PAD_SELECT, PAD_B]);
        gate.keep(SELECT_BIT);
        gate.see(&held, false);
        assert_eq!(gate.game(held).pad_buttons & SELECT_BIT, 0);
        assert!(gate.game(held).cancel);
        gate.see(&held, true);
        gate.see(&held, false);
        assert_eq!(gate.game(held), InputSnapshot::default());
        gate.see(&InputSnapshot::default(), false);
        assert!(gate.game(held).cancel);
    }
}
