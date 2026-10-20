// crates/wolf-android/src/text_entry.rs
//! The keys of the keyboard input box (command 122 source 3,
//! [`wolf_host::TextEntry`]) on Android: winit key events from the soft or a
//! hardware keyboard to [`EntryKey`] edits.

use winit::keyboard::{Key, NamedKey};
use wolf_host::EntryKey;

/// The edit a pressed key makes: Enter / Escape / Back (not their repeats,
/// so a key held from the message before does not end the input), the
/// editing keys, else the text the key types.
pub fn entry_key(logical: &Key, text: Option<&str>, repeat: bool) -> Option<EntryKey> {
    match logical {
        Key::Named(NamedKey::Enter) => (!repeat).then_some(EntryKey::Submit),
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
    fn the_back_button_cancels_the_input() {
        let back = Key::Named(NamedKey::BrowserBack);
        assert_eq!(entry_key(&back, None, false), Some(EntryKey::Cancel));
        assert_eq!(entry_key(&back, None, true), None);
    }
}
