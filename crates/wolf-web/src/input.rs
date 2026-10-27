// crates/wolf-web/src/input.rs
//! Browser keyboard events, the page's touch gamepad and connected
//! gamepads to [`InputSnapshot`], and keys to input box edits.
//!
//! Game keys are matched on the DOM `KeyboardEvent.code` (the physical key,
//! so AZERTY and QWERTY play alike), with the desktop's bindings:
//!
//! | `code`                       | Field    |
//! | ---------------------------- | -------- |
//! | `ArrowUp` / `KeyW`           | `up`     |
//! | `ArrowDown` / `KeyS`         | `down`   |
//! | `ArrowLeft` / `KeyA`         | `left`   |
//! | `ArrowRight` / `KeyD`        | `right`  |
//! | `KeyZ` / `Enter` / `Space`   | `action` |
//! | `KeyX` / `Escape`            | `cancel` |
//! | `KeyC` / `ShiftLeft` / `ShiftRight` | `sub` |
//!
//! The touch gamepad (`index.html`) names its buttons: `up`, `down`,
//! `left`, `right`, `confirm` (Z), `cancel` (X), `sub` (C) and `dash`
//! (Shift).
//!
//! Gamepads with the W3C "standard" mapping are polled each frame
//! ([`gamepad_snapshot`]):
//!
//! | Standard button / axis                  | Field    |
//! | --------------------------------------- | -------- |
//! | 12 / 13 / 14 / 15 (D-pad), left stick   | `up` / `down` / `left` / `right` |
//! | 0 (A, Cross)                            | `action` |
//! | 1 (B, Circle)                           | `cancel` |
//! | 2 (X, Square), 4 / 6 (L1 / L2)          | `sub`    |
//!
//! The left stick (axes 0 and 1) holds a direction past
//! [`STICK_DEAD_ZONE`]. A game key is held while a key, a touch button or
//! a gamepad holds it.
//!
//! Command 123's keyboard reads see every key with a `DirectInput` code
//! ([`wolf_core::dik_code`]); its pad reads see standard buttons 0..=11 as
//! pad buttons 1..=12 (provisional: how Game.exe (`DxLib`) numbers a pad's
//! buttons is not confirmed).
//!
//! The input box (command 122 source 3) reads `KeyboardEvent.key`, the
//! character the layout types.

use wolf_core::InputSnapshot;
use wolf_host::EntryKey;

/// How far the left stick must lean (of 1.0) to hold a direction.
pub const STICK_DEAD_ZONE: f64 = 0.3;

/// Standard-mapping buttons ("standard" `Gamepad.mapping`).
const PAD_A: usize = 0;
const PAD_B: usize = 1;
const PAD_X: usize = 2;
const PAD_L1: usize = 4;
const PAD_L2: usize = 6;
const PAD_UP: usize = 12;
const PAD_DOWN: usize = 13;
const PAD_LEFT: usize = 14;
const PAD_RIGHT: usize = 15;
/// The standard buttons command 123 reads as pad buttons 1 and up: all but
/// the D-pad (12..=15) and the home button (16).
const PAD_NUMBERED: usize = 12;

/// The game keys a standard-mapping gamepad holds: `buttons` are the
/// `pressed` flags of `Gamepad.buttons`, `axes` its `axes` (left stick x,
/// y first, -1 left / up). Missing buttons and axes are released.
pub fn gamepad_snapshot(buttons: &[bool], axes: &[f64]) -> InputSnapshot {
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
        keys: wolf_core::KeyboardKeys::NONE,
        pad_buttons: (0..PAD_NUMBERED)
            .filter(|&index| button(index))
            .fold(0, |bits, index| bits | 1 << index),
        mouse: wolf_core::MouseState::NONE,
    }
}

/// The game keys held in `a` or in `b`.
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
        mouse: if b.mouse == wolf_core::MouseState::NONE {
            a.mouse
        } else {
            b.mouse
        },
    }
}

/// Tracks held game keys, from the keyboard, the touch gamepad and the
/// connected gamepads.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    keys: InputSnapshot,
    touch: InputSnapshot,
    pad: InputSnapshot,
}

impl KeyMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// The game keys held by the keyboard, the touch gamepad or a gamepad.
    pub fn snapshot(&self) -> InputSnapshot {
        either(either(self.keys, self.touch), self.pad)
    }

    /// Records a press or release of the key at DOM `code`; true when the
    /// key is bound (the page then keeps the browser from scrolling with it).
    pub fn handle(&mut self, code: &str, pressed: bool) -> bool {
        let s = &mut self.keys;
        if let Some(dik) = wolf_core::dik_code(code) {
            s.keys.set(dik, pressed);
        }
        let field = match code {
            "ArrowUp" | "KeyW" => &mut s.up,
            "ArrowDown" | "KeyS" => &mut s.down,
            "ArrowLeft" | "KeyA" => &mut s.left,
            "ArrowRight" | "KeyD" => &mut s.right,
            "KeyZ" | "Enter" | "NumpadEnter" | "Space" => &mut s.action,
            "KeyX" | "Escape" => &mut s.cancel,
            "KeyC" | "ShiftLeft" | "ShiftRight" => &mut s.sub,
            _ => return false,
        };
        *field = pressed;
        true
    }

    /// Records a press or release of the touch gamepad's `button`; false
    /// for a name it does not have.
    pub fn touch(&mut self, button: &str, pressed: bool) -> bool {
        let t = &mut self.touch;
        let field = match button {
            "up" => &mut t.up,
            "down" => &mut t.down,
            "left" => &mut t.left,
            "right" => &mut t.right,
            "confirm" => &mut t.action,
            "cancel" => &mut t.cancel,
            "sub" => &mut t.sub,
            "dash" => &mut t.sub,
            _ => return false,
        };
        *field = pressed;
        true
    }

    /// Sets the keys the connected gamepads hold, as last polled; it
    /// replaces the previous poll and leaves keyboard and touch holds alone.
    pub fn set_gamepad(&mut self, held: InputSnapshot) {
        self.pad = held;
    }

    /// Releases every key and button, e.g. when the page loses focus and
    /// further release events would not arrive.
    pub fn release_all(&mut self) {
        *self = Self::default();
    }
}

/// The edit a pressed key (DOM `KeyboardEvent.key`) makes to the input
/// box: Enter / Escape (not their repeats, so a key held from the message
/// before does not end the input), the editing keys, else the one character
/// the key types. Named keys (`Shift`, `F1`, ...) make none.
pub fn entry_key(key: &str, repeat: bool) -> Option<EntryKey> {
    match key {
        "Enter" => (!repeat).then_some(EntryKey::Submit),
        "Escape" => (!repeat).then_some(EntryKey::Cancel),
        "Backspace" => Some(EntryKey::Backspace),
        "Delete" => Some(EntryKey::Delete),
        "ArrowLeft" => Some(EntryKey::Left),
        "ArrowRight" => Some(EntryKey::Right),
        "Home" => Some(EntryKey::Home),
        "End" => Some(EntryKey::End),
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => Some(EntryKey::Text(key.to_owned())),
                _ => None,
            }
        }
    }
}

/// The edit a DOM `input` event (`inputType`, `data`) makes to the input
/// box: what a mobile soft keyboard sends instead of key presses. None while
/// an IME composition is in flight (its text arrives at `compositionend`,
/// see [`composition_end_edit`]) and for input types the box has no edit for.
pub fn input_event_edit(
    input_type: &str,
    data: Option<&str>,
    is_composing: bool,
) -> Option<EntryKey> {
    if is_composing {
        return None;
    }
    match input_type {
        "insertText" => data
            .filter(|text| !text.is_empty())
            .map(|text| EntryKey::Text(text.to_owned())),
        "deleteContentBackward" => Some(EntryKey::Backspace),
        "deleteContentForward" => Some(EntryKey::Delete),
        "insertLineBreak" | "insertParagraph" => Some(EntryKey::Submit),
        _ => None,
    }
}

/// The edit a DOM `compositionend` event makes: the text the IME committed,
/// if any.
pub fn composition_end_edit(data: Option<&str>) -> Option<EntryKey> {
    data.filter(|text| !text.is_empty())
        .map(|text| EntryKey::Text(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::Direction;

    /// `snapshot`'s game keys alone, without the keyboard keys and pad
    /// buttons command 123 reads.
    fn buttons(snapshot: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            keys: wolf_core::KeyboardKeys::NONE,
            pad_buttons: 0,
            ..snapshot
        }
    }

    /// The game key `code` holds.
    fn field_for(code: &str) -> InputSnapshot {
        let mut map = KeyMap::new();
        assert!(map.handle(code, true), "{code} is bound");
        buttons(map.snapshot())
    }

    #[test]
    fn maps_arrow_and_wasd_codes() {
        let cases = [
            ("ArrowUp", "KeyW", Direction::Up),
            ("ArrowDown", "KeyS", Direction::Down),
            ("ArrowLeft", "KeyA", Direction::Left),
            ("ArrowRight", "KeyD", Direction::Right),
        ];
        for (arrow, letter, direction) in cases {
            assert_eq!(field_for(arrow).direction(), Some(direction), "{arrow}");
            assert_eq!(field_for(letter), field_for(arrow), "{letter}");
            let mut map = KeyMap::new();
            map.handle(arrow, true);
            map.handle(arrow, false);
            assert_eq!(map.snapshot(), InputSnapshot::default(), "{arrow} released");
        }
    }

    #[test]
    fn maps_action_cancel_and_sub() {
        for code in ["KeyZ", "Enter", "NumpadEnter", "Space"] {
            let s = field_for(code);
            assert_eq!(
                InputSnapshot { action: false, ..s },
                InputSnapshot::default()
            );
            assert!(s.action, "{code}");
        }
        for code in ["KeyX", "Escape"] {
            let s = field_for(code);
            assert_eq!(
                InputSnapshot { cancel: false, ..s },
                InputSnapshot::default()
            );
            assert!(s.cancel, "{code}");
        }
        for code in ["KeyC", "ShiftLeft", "ShiftRight"] {
            let s = field_for(code);
            assert_eq!(InputSnapshot { sub: false, ..s }, InputSnapshot::default());
            assert!(s.sub, "{code}");
        }
    }

    #[test]
    fn unbound_codes_are_left_to_the_browser() {
        let mut map = KeyMap::new();
        for code in ["KeyQ", "F5", "Tab", "ControlLeft", ""] {
            assert!(!map.handle(code, true), "{code}");
        }
        assert_eq!(buttons(map.snapshot()), InputSnapshot::default());
        // Command 123 still sees them: Left Ctrl is DIK_LCONTROL.
        assert!(map.snapshot().keys.is_held(0x1D));
        map.handle("ControlLeft", false);
        assert!(!map.snapshot().keys.is_held(0x1D));
    }

    #[test]
    fn release_all_clears_held_keys() {
        let mut map = KeyMap::new();
        for code in ["ArrowUp", "ShiftRight", "Space"] {
            map.handle(code, true);
        }
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn touch_buttons_map_like_their_keys() {
        for (button, code) in [
            ("up", "ArrowUp"),
            ("down", "ArrowDown"),
            ("left", "ArrowLeft"),
            ("right", "ArrowRight"),
            ("confirm", "KeyZ"),
            ("cancel", "KeyX"),
            ("sub", "KeyC"),
            ("dash", "ShiftLeft"),
        ] {
            let mut map = KeyMap::new();
            assert!(map.touch(button, true), "{button}");
            assert_eq!(map.snapshot(), field_for(code), "{button}");
            map.touch(button, false);
            assert_eq!(map.snapshot(), InputSnapshot::default(), "{button}");
        }
        let mut map = KeyMap::new();
        for unknown in ["Up", "z", "start", ""] {
            assert!(!map.touch(unknown, true), "{unknown:?}");
        }
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn keys_and_buttons_hold_a_game_key_independently() {
        let mut map = KeyMap::new();
        map.handle("KeyZ", true);
        map.touch("confirm", true);
        map.touch("confirm", false);
        assert!(map.snapshot().action, "the key still holds it");
        map.touch("confirm", true);
        map.handle("KeyZ", false);
        assert!(map.snapshot().action, "the button still holds it");
        map.touch("left", true);
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    fn pad(pressed: &[usize]) -> Vec<bool> {
        (0..17).map(|i| pressed.contains(&i)).collect()
    }

    #[test]
    fn gamepad_buttons_map_like_their_keys() {
        for (button, code) in [
            (12, "ArrowUp"),
            (13, "ArrowDown"),
            (14, "ArrowLeft"),
            (15, "ArrowRight"),
            (0, "KeyZ"),
            (1, "KeyX"),
            (2, "KeyC"),
            (4, "ShiftLeft"),
            (6, "ShiftLeft"),
        ] {
            assert_eq!(
                buttons(gamepad_snapshot(&pad(&[button]), &[0.0; 4])),
                field_for(code),
                "button {button}"
            );
        }
        for unbound in [3, 5, 7, 8, 9, 10, 11, 16] {
            assert_eq!(
                buttons(gamepad_snapshot(&pad(&[unbound]), &[])),
                InputSnapshot::default(),
                "button {unbound}"
            );
        }
        assert_eq!(gamepad_snapshot(&[], &[]), InputSnapshot::default());
    }

    #[test]
    fn gamepad_buttons_are_numbered_for_command_123() {
        let numbered = |pressed: &[usize]| gamepad_snapshot(&pad(pressed), &[]).pad_buttons;
        assert_eq!(numbered(&[0]), 0b1, "A is button 1");
        assert_eq!(numbered(&[3, 11]), 1 << 3 | 1 << 11);
        assert_eq!(numbered(&[12, 13, 14, 15, 16]), 0, "D-pad and home");
        let mut map = KeyMap::new();
        map.set_gamepad(gamepad_snapshot(&pad(&[2]), &[]));
        map.set_gamepad(either(
            gamepad_snapshot(&pad(&[2]), &[]),
            gamepad_snapshot(&pad(&[5]), &[]),
        ));
        assert_eq!(map.snapshot().pad_buttons, 1 << 2 | 1 << 5, "pads merge");
    }

    #[test]
    fn the_left_stick_leans_past_the_dead_zone() {
        let stick = |x: f64, y: f64| gamepad_snapshot(&[], &[x, y, 0.0, 0.0]);
        assert_eq!(stick(-1.0, 0.0), field_for("ArrowLeft"));
        assert_eq!(stick(0.31, 0.0), field_for("ArrowRight"));
        assert_eq!(stick(0.0, -0.5), field_for("ArrowUp"));
        assert_eq!(stick(0.0, 0.9), field_for("ArrowDown"));
        for rest in [(0.3, 0.0), (-0.3, 0.3), (0.29, -0.29), (f64::NAN, 0.0)] {
            assert_eq!(stick(rest.0, rest.1), InputSnapshot::default(), "{rest:?}");
        }
        let diagonal = stick(0.7, 0.7);
        assert!(diagonal.right && diagonal.down && !diagonal.up && !diagonal.left);
        // The right stick (axes 2, 3) holds nothing.
        let right_stick = gamepad_snapshot(&[], &[0.0, 0.0, 1.0, 1.0]);
        assert_eq!(right_stick, InputSnapshot::default());
    }

    #[test]
    fn gamepad_holds_merge_with_keys_and_touch() {
        let mut map = KeyMap::new();
        map.set_gamepad(gamepad_snapshot(&pad(&[0, 14]), &[]));
        map.handle("KeyZ", true);
        map.touch("left", true);
        map.handle("KeyZ", false);
        map.touch("left", false);
        let held = map.snapshot();
        assert!(held.action && held.left, "the gamepad still holds them");
        map.handle("KeyX", true);
        map.set_gamepad(InputSnapshot::default());
        assert_eq!(
            buttons(map.snapshot()),
            field_for("KeyX"),
            "the key still holds it"
        );
        map.set_gamepad(gamepad_snapshot(&pad(&[1]), &[]));
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn keys_map_to_edits() {
        let typed = |text: &str| Some(EntryKey::Text(text.to_owned()));
        assert_eq!(entry_key("Enter", false), Some(EntryKey::Submit));
        assert_eq!(entry_key("Enter", true), None);
        assert_eq!(entry_key("Escape", false), Some(EntryKey::Cancel));
        assert_eq!(entry_key("Escape", true), None);
        assert_eq!(entry_key("Backspace", true), Some(EntryKey::Backspace));
        assert_eq!(entry_key("Delete", false), Some(EntryKey::Delete));
        assert_eq!(entry_key("ArrowLeft", false), Some(EntryKey::Left));
        assert_eq!(entry_key("ArrowRight", false), Some(EntryKey::Right));
        assert_eq!(entry_key("Home", false), Some(EntryKey::Home));
        assert_eq!(entry_key("End", false), Some(EntryKey::End));
        assert_eq!(entry_key("a", false), typed("a"));
        assert_eq!(entry_key(" ", false), typed(" "));
        assert_eq!(entry_key("あ", false), typed("あ"));
        for named in ["Shift", "F1", "Tab", "Dead", "Unidentified", ""] {
            assert_eq!(entry_key(named, false), None, "{named}");
        }
    }

    #[test]
    fn input_event_edit_handles_text_backspace_and_submit() {
        let typed = |text: &str| Some(EntryKey::Text(text.to_owned()));
        assert_eq!(
            input_event_edit("insertText", Some("Taro"), false),
            typed("Taro")
        );
        assert_eq!(input_event_edit("insertText", Some(""), false), None);
        assert_eq!(input_event_edit("insertText", None, false), None);
        assert_eq!(
            input_event_edit("deleteContentBackward", None, false),
            Some(EntryKey::Backspace)
        );
        assert_eq!(
            input_event_edit("deleteContentForward", None, false),
            Some(EntryKey::Delete)
        );
        for submit in ["insertLineBreak", "insertParagraph"] {
            assert_eq!(
                input_event_edit(submit, None, false),
                Some(EntryKey::Submit),
                "{submit}"
            );
        }
        assert_eq!(input_event_edit("historyUndo", None, false), None);
    }

    #[test]
    fn input_events_wait_for_the_composition_to_end() {
        for (input_type, data) in [
            ("insertText", Some("a")),
            ("insertCompositionText", Some("あ")),
            ("deleteContentBackward", None),
            ("deleteContentForward", None),
            ("insertLineBreak", None),
            ("insertParagraph", None),
        ] {
            assert_eq!(
                input_event_edit(input_type, data, true),
                None,
                "{input_type}"
            );
        }
    }

    #[test]
    fn composition_end_edit_commits_text() {
        assert_eq!(
            composition_end_edit(Some("勇者")),
            Some(EntryKey::Text("勇者".to_owned()))
        );
        assert_eq!(composition_end_edit(Some("")), None);
        assert_eq!(composition_end_edit(None), None);
    }
}
