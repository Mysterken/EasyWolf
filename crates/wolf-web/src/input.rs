// crates/wolf-web/src/input.rs
//! Browser keyboard events to [`InputSnapshot`] and input box edits.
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
//! The input box (command 122 source 3) reads `KeyboardEvent.key`, the
//! character the layout types.

use wolf_core::InputSnapshot;
use wolf_host::EntryKey;

/// Tracks held game keys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    pub snapshot: InputSnapshot,
}

impl KeyMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a press or release of the key at DOM `code`; true when the
    /// key is bound (the page then keeps the browser from scrolling with it).
    pub fn handle(&mut self, code: &str, pressed: bool) -> bool {
        let s = &mut self.snapshot;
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

    /// Releases every key, e.g. when the page loses focus and further
    /// release events would not arrive.
    pub fn release_all(&mut self) {
        self.snapshot = InputSnapshot::default();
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
        map.snapshot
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
            assert_eq!(map.snapshot, InputSnapshot::default(), "{arrow} released");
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
        assert_eq!(map.snapshot, InputSnapshot::default());
    }

    #[test]
    fn release_all_clears_held_keys() {
        let mut map = KeyMap::new();
        for code in ["ArrowUp", "ShiftRight", "Space"] {
            map.handle(code, true);
        }
        map.release_all();
        assert_eq!(map.snapshot, InputSnapshot::default());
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
