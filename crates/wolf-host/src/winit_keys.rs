//! The keys of the keyboard input box (command 122 source 3, [`crate::TextEntry`]) on the winit
//! front ends: key events from a physical, soft or hardware keyboard to [`EntryKey`] edits.

use winit::keyboard::{Key, NamedKey};

use crate::EntryKey;

/// Whether `key` is Enter, including the newline character that a soft keyboard's Enter key
/// reports instead of the named key.
pub fn is_enter(key: &Key) -> bool {
    match key {
        Key::Named(NamedKey::Enter) => true,
        Key::Character(s) => matches!(s.as_str(), "\n" | "\r" | "\r\n"),
        _ => false,
    }
}

/// The edit a pressed key makes: Enter / Escape / Back (not their repeats, so a key held from the
/// message before does not end the input), the editing keys, else the text the key types.
pub fn entry_key(logical: &Key, text: Option<&str>, repeat: bool) -> Option<EntryKey> {
    match logical {
        key if is_enter(key) => (!repeat).then_some(EntryKey::Submit),
        Key::Named(NamedKey::Escape | NamedKey::BrowserBack) => {
            (!repeat).then_some(EntryKey::Cancel)
        }
        Key::Named(NamedKey::Backspace) => Some(EntryKey::Backspace),
        Key::Named(NamedKey::Delete) => Some(EntryKey::Delete),
        Key::Named(NamedKey::ArrowLeft) => Some(EntryKey::Left),
        Key::Named(NamedKey::ArrowRight) => Some(EntryKey::Right),
        Key::Named(NamedKey::Home) => Some(EntryKey::Home),
        Key::Named(NamedKey::End) => Some(EntryKey::End),
        _ => text
            .filter(|t| t.chars().any(|c| !c.is_control()))
            .map(|t| EntryKey::Text(t.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn typed(text: &str) -> EntryKey {
        EntryKey::Text(text.to_owned())
    }

    #[test]
    fn keys_map_to_edits() {
        let named = |key| Key::Named(key);
        assert_eq!(
            entry_key(&named(NamedKey::Enter), Some("\r"), false),
            Some(EntryKey::Submit)
        );
        assert_eq!(entry_key(&named(NamedKey::Enter), Some("\r"), true), None);
        assert_eq!(
            entry_key(&named(NamedKey::Escape), None, false),
            Some(EntryKey::Cancel)
        );
        assert_eq!(
            entry_key(&named(NamedKey::Backspace), None, true),
            Some(EntryKey::Backspace)
        );
        assert_eq!(
            entry_key(&Key::Character("a".into()), Some("a"), false),
            Some(typed("a"))
        );
        assert_eq!(
            entry_key(&named(NamedKey::Space), Some(" "), false),
            Some(typed(" "))
        );
        assert_eq!(entry_key(&named(NamedKey::Shift), None, false), None);
    }

    #[test]
    fn a_soft_keyboard_enter_character_submits() {
        for newline in ["\n", "\r", "\r\n"] {
            let key = Key::Character(newline.into());
            assert_eq!(
                entry_key(&key, Some(newline), false),
                Some(EntryKey::Submit)
            );
            assert_eq!(entry_key(&key, Some(newline), true), None);
        }
    }

    #[test]
    fn the_back_button_cancels_the_input() {
        let back = Key::Named(NamedKey::BrowserBack);
        assert_eq!(entry_key(&back, None, false), Some(EntryKey::Cancel));
        assert_eq!(entry_key(&back, None, true), None);
    }
}
