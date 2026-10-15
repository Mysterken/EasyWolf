// crates/wolf-desktop/src/text_entry.rs
//! The desktop's keyboard input box for command 122 source 3: the text being typed, its cursor, and the keys that edit it.
//!
//! Game.exe hands the input to `DxLib` and only
//! reads it back: the text each frame into system string 68, the end when the input finishes or, for a cancellable
//! input, on the cancel key. The box, its
//! keys and the cursor here are the host's own.

use winit::keyboard::{Key, NamedKey};
use wolf_core::{TextInputAnswer, TextInputRequest};

/// Game.exe clamps the input's size to 4..=5000 bytes.
const MIN_BYTES: usize = 4;
const MAX_BYTES: usize = 5000;

/// An edit made to the box by one key or a typed text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKey {
    /// Text typed or committed by the input method.
    Text(String),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    /// Enter: the input ends with the text.
    Submit,
    /// Escape: the input ends cancelled, when the command allows it.
    Cancel,
}

/// The edit a pressed key makes: Enter / Escape (not their repeats, so a
/// key held from the message before does not end the input), the editing
/// keys, else the text the key types.
pub fn entry_key(logical: &Key, text: Option<&str>, repeat: bool) -> Option<EntryKey> {
    match logical {
        Key::Named(NamedKey::Enter) => (!repeat).then_some(EntryKey::Submit),
        Key::Named(NamedKey::Escape) => (!repeat).then_some(EntryKey::Cancel),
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

/// The input box while command 122 waits on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntry {
    text: String,
    /// The cursor, in characters from the start.
    cursor: usize,
    max_bytes: usize,
    cancellable: bool,
}

impl TextEntry {
    /// The box for `request`: its initial text (flag `0x2000`), the cursor
    /// at the end.
    pub fn new(request: &TextInputRequest) -> Self {
        let max_bytes = usize::try_from(request.max_chars)
            .unwrap_or(0)
            .clamp(MIN_BYTES, MAX_BYTES);
        let mut entry = Self {
            text: String::new(),
            cursor: 0,
            max_bytes,
            cancellable: request.cancellable,
        };
        if let Some(initial) = &request.initial {
            entry.insert(initial);
        }
        entry
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The cursor, in characters from the start.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_cancellable(&self) -> bool {
        self.cancellable
    }

    /// Applies `key`; returns the answer when it ends the input.
    pub fn apply(&mut self, key: EntryKey) -> Option<TextInputAnswer> {
        match key {
            EntryKey::Text(text) => self.insert(&text),
            EntryKey::Backspace => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.remove_at(self.cursor);
                }
            }
            EntryKey::Delete => self.remove_at(self.cursor),
            EntryKey::Left => self.cursor = self.cursor.saturating_sub(1),
            EntryKey::Right => self.cursor = (self.cursor + 1).min(self.char_count()),
            EntryKey::Home => self.cursor = 0,
            EntryKey::End => self.cursor = self.char_count(),
            EntryKey::Submit => return Some(TextInputAnswer::Entered(self.text.clone())),
            EntryKey::Cancel => return self.cancellable.then_some(TextInputAnswer::Cancelled),
        }
        None
    }

    /// Inserts the printable characters of `text` at the cursor while they
    /// fit in the byte limit (provisional: `DxLib`'s count of a UTF-8
    /// game's limit is not confirmed).
    fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.text.len() + c.len_utf8() > self.max_bytes {
                break;
            }
            let at = self.byte_index(self.cursor);
            self.text.insert(at, c);
            self.cursor += 1;
        }
    }

    fn remove_at(&mut self, cursor: usize) {
        if cursor < self.char_count() {
            let at = self.byte_index(cursor);
            self.text.remove(at);
        }
    }

    fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_index(&self, cursor: usize) -> usize {
        self.text
            .char_indices()
            .nth(cursor)
            .map_or(self.text.len(), |(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn request(max: i32, initial: Option<&str>, cancellable: bool) -> TextInputRequest {
        TextInputRequest {
            max_chars: max,
            initial: initial.map(str::to_owned),
            cancellable,
        }
    }

    fn typed(text: &str) -> EntryKey {
        EntryKey::Text(text.to_owned())
    }

    #[test]
    fn typing_edits_at_the_cursor() {
        let mut entry = TextEntry::new(&request(30, Some("Ed"), true));
        assert_eq!((entry.text(), entry.cursor()), ("Ed", 2));
        assert_eq!(entry.apply(typed("y")), None);
        entry.apply(EntryKey::Home);
        entry.apply(typed("Mr "));
        assert_eq!(entry.text(), "Mr Edy");
        entry.apply(EntryKey::End);
        entry.apply(EntryKey::Backspace);
        entry.apply(EntryKey::Left);
        entry.apply(EntryKey::Delete);
        assert_eq!((entry.text(), entry.cursor()), ("Mr E", 4));
        // Control characters (a typed Enter's "\r") are not text.
        entry.apply(typed("\r\u{1}"));
        assert_eq!(entry.text(), "Mr E");
        assert_eq!(
            entry.apply(EntryKey::Submit),
            Some(TextInputAnswer::Entered("Mr E".to_owned()))
        );
    }

    #[test]
    fn the_limit_is_in_bytes_and_at_least_four() {
        let mut entry = TextEntry::new(&request(1, None, true));
        entry.apply(typed("abcdef"));
        assert_eq!(entry.text(), "abcd");
        // "あ" takes 3 bytes in UTF-8.
        let mut wide = TextEntry::new(&request(7, None, true));
        wide.apply(typed("あいう"));
        assert_eq!(wide.text(), "あい");
        assert_eq!(wide.cursor(), 2);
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
    fn escape_cancels_only_cancellable_inputs() {
        let mut fixed = TextEntry::new(&request(8, None, false));
        assert_eq!(fixed.apply(EntryKey::Cancel), None);
        let mut open = TextEntry::new(&request(8, None, true));
        assert!(open.is_cancellable());
        assert_eq!(
            open.apply(EntryKey::Cancel),
            Some(TextInputAnswer::Cancelled)
        );
    }
}
