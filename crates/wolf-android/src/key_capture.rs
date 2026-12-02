// crates/wolf-android/src/key_capture.rs
//! The `DirectInput` scan code of a key the player presses on a keyboard, for the pickers that
//! take a key by pressing it (the touch editor's and the Gamepad Remapping `+ Add Key`).
//!
//! Android hands the app the key's logical value (`Key`), not the physical position, so a letter is
//! read by its character (US layout positions, as [`dik_code`] numbers them).

use winit::keyboard::{Key, NamedKey};
use wolf_core::dik_code;

/// The `DOM` code of the key a typed character is on a US keyboard.
fn character_code(c: char) -> Option<String> {
    let symbol = match c {
        ' ' => "Space",
        '-' => "Minus",
        '=' => "Equal",
        '[' => "BracketLeft",
        ']' => "BracketRight",
        ';' => "Semicolon",
        '\'' => "Quote",
        '`' => "Backquote",
        '\\' => "Backslash",
        ',' => "Comma",
        '.' => "Period",
        '/' => "Slash",
        _ => "",
    };
    if !symbol.is_empty() {
        return Some(symbol.to_owned());
    }
    match c {
        'a'..='z' | 'A'..='Z' => Some(format!("Key{}", c.to_ascii_uppercase())),
        '0'..='9' => Some(format!("Digit{c}")),
        _ => None,
    }
}

/// The `DOM` code of a named key, for the ones `DirectInput` has a code for.
// lint-complexity: allow(reason = "flat table: one arm per named key")
fn named_code(key: NamedKey) -> Option<&'static str> {
    Some(match key {
        NamedKey::Enter => "Enter",
        NamedKey::Escape => "Escape",
        NamedKey::Tab => "Tab",
        NamedKey::Space => "Space",
        NamedKey::Backspace => "Backspace",
        NamedKey::Delete => "Delete",
        NamedKey::Insert => "Insert",
        NamedKey::Home => "Home",
        NamedKey::End => "End",
        NamedKey::PageUp => "PageUp",
        NamedKey::PageDown => "PageDown",
        NamedKey::ArrowUp => "ArrowUp",
        NamedKey::ArrowDown => "ArrowDown",
        NamedKey::ArrowLeft => "ArrowLeft",
        NamedKey::ArrowRight => "ArrowRight",
        NamedKey::Shift => "ShiftLeft",
        NamedKey::Control => "ControlLeft",
        NamedKey::Alt => "AltLeft",
        NamedKey::CapsLock => "CapsLock",
        NamedKey::F1 => "F1",
        NamedKey::F2 => "F2",
        NamedKey::F3 => "F3",
        NamedKey::F4 => "F4",
        NamedKey::F5 => "F5",
        NamedKey::F6 => "F6",
        NamedKey::F7 => "F7",
        NamedKey::F8 => "F8",
        NamedKey::F9 => "F9",
        NamedKey::F10 => "F10",
        NamedKey::F11 => "F11",
        NamedKey::F12 => "F12",
        _ => return None,
    })
}

/// The `DirectInput` code of the key `key` is, `None` for one `DirectInput` has no code for (a
/// media key, the Android Back button, an accented letter).
pub fn key_dik(key: &Key) -> Option<u8> {
    let code = match key {
        Key::Named(named) => named_code(*named)?.to_owned(),
        Key::Character(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => character_code(c)?,
                _ => return None,
            }
        }
        _ => return None,
    };
    dik_code(&code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dik(name: &str) -> Option<u8> {
        dik_code(name)
    }

    #[test]
    fn letters_and_digits_are_read_by_their_character() {
        assert_eq!(key_dik(&Key::Character("m".into())), Some(0x32));
        assert_eq!(key_dik(&Key::Character("M".into())), Some(0x32));
        assert_eq!(key_dik(&Key::Character("1".into())), Some(0x02));
        assert_eq!(key_dik(&Key::Character("0".into())), Some(0x0B));
        assert_eq!(key_dik(&Key::Character(";".into())), dik("Semicolon"));
    }

    #[test]
    fn named_keys_have_their_codes() {
        assert_eq!(key_dik(&Key::Named(NamedKey::Tab)), Some(0x0F));
        assert_eq!(key_dik(&Key::Named(NamedKey::Space)), Some(0x39));
        assert_eq!(key_dik(&Key::Named(NamedKey::Enter)), Some(0x1C));
        assert_eq!(key_dik(&Key::Named(NamedKey::Control)), Some(0x1D));
        assert_eq!(key_dik(&Key::Named(NamedKey::Shift)), Some(0x2A));
        assert_eq!(key_dik(&Key::Named(NamedKey::Alt)), Some(0x38));
        assert_eq!(key_dik(&Key::Named(NamedKey::F5)), Some(0x3F));
        assert_eq!(key_dik(&Key::Named(NamedKey::F12)), Some(0x58));
        assert_eq!(key_dik(&Key::Named(NamedKey::ArrowUp)), Some(0xC8));
    }

    #[test]
    fn keys_without_a_code_are_none() {
        assert_eq!(key_dik(&Key::Named(NamedKey::BrowserBack)), None);
        assert_eq!(key_dik(&Key::Named(NamedKey::AudioVolumeUp)), None);
        assert_eq!(key_dik(&Key::Character("é".into())), None);
        assert_eq!(key_dik(&Key::Character("ab".into())), None);
    }
}
