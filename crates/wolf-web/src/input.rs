// crates/wolf-web/src/input.rs
//! Browser keyboard events and the page's touch gamepad to
//! [`InputSnapshot`], and keys to input box edits.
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
//! | `ShiftLeft` / `ShiftRight`   | `run`    |
//! | `KeyC`                       | `sub`    |
//!
//! The touch gamepad (`index.html`) names its buttons: `up`, `down`,
//! `left`, `right`, `confirm` (Z), `cancel` (X), `sub` (C) and `dash`
//! (Shift). A game key is held while a key or a button holds it.
//!
//! The input box (command 122 source 3) reads `KeyboardEvent.key`, the
//! character the layout types.

use wolf_core::InputSnapshot;
use wolf_host::EntryKey;

/// Tracks held game keys, from the keyboard and the touch gamepad.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    keys: InputSnapshot,
    touch: InputSnapshot,
}

impl KeyMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// The game keys held by either the keyboard or the touch gamepad.
    pub fn snapshot(&self) -> InputSnapshot {
        let (k, t) = (self.keys, self.touch);
        InputSnapshot {
            up: k.up || t.up,
            down: k.down || t.down,
            left: k.left || t.left,
            right: k.right || t.right,
            action: k.action || t.action,
            cancel: k.cancel || t.cancel,
            run: k.run || t.run,
            sub: k.sub || t.sub,
        }
    }

    /// Records a press or release of the key at DOM `code`; true when the
    /// key is bound (the page then keeps the browser from scrolling with it).
    pub fn handle(&mut self, code: &str, pressed: bool) -> bool {
        let s = &mut self.keys;
        let field = match code {
            "ArrowUp" | "KeyW" => &mut s.up,
            "ArrowDown" | "KeyS" => &mut s.down,
            "ArrowLeft" | "KeyA" => &mut s.left,
            "ArrowRight" | "KeyD" => &mut s.right,
            "KeyZ" | "Enter" | "NumpadEnter" | "Space" => &mut s.action,
            "KeyX" | "Escape" => &mut s.cancel,
            "ShiftLeft" | "ShiftRight" => &mut s.run,
            "KeyC" => &mut s.sub,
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
            "dash" => &mut t.run,
            _ => return false,
        };
        *field = pressed;
        true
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::Direction;

    fn field_for(code: &str) -> InputSnapshot {
        let mut map = KeyMap::new();
        assert!(map.handle(code, true), "{code} is bound");
        map.snapshot()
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
    fn maps_action_cancel_run_and_sub() {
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
        for code in ["ShiftLeft", "ShiftRight"] {
            let s = field_for(code);
            assert_eq!(InputSnapshot { run: false, ..s }, InputSnapshot::default());
            assert!(s.run, "{code}");
        }
        let s = field_for("KeyC");
        assert_eq!(InputSnapshot { sub: false, ..s }, InputSnapshot::default());
        assert!(s.sub);
    }

    #[test]
    fn unbound_codes_are_left_to_the_browser() {
        let mut map = KeyMap::new();
        for code in ["KeyQ", "F5", "Tab", "ControlLeft", ""] {
            assert!(!map.handle(code, true), "{code}");
        }
        assert_eq!(map.snapshot(), InputSnapshot::default());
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
}
