//! The keyboard input box for command 122 source 3: the
//! text being typed, its cursor, and the edits keys make to it. Each host
//! maps its own key events to [`EntryKey`].
//!
//! Game.exe hands the input to `DxLib` and only
//! reads it back: the text each frame into system string 68,
//! the end when the input finishes or, for a cancellable
//! input, on the cancel key. The box, its
//! keys and the cursor here are the host's own.

use wolf_core::{TextInputAnswer, TextInputRequest};

/// Game.exe clamps the input's size to 4..=5000 bytes.
const MIN_BYTES: usize = 4;
const MAX_BYTES: usize = 5000;

/// An edit made to the box by one key or a typed text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKey {
    /// Text typed or committed by the input method.
    Text(String),
    /// Backspace: removes the character before the cursor.
    Backspace,
    /// Delete: removes the character at the cursor.
    Delete,
    /// Moves the cursor one character left.
    Left,
    /// Moves the cursor one character right.
    Right,
    /// Moves the cursor to the start.
    Home,
    /// Moves the cursor to the end.
    End,
    /// Enter: the input ends with the text.
    Submit,
    /// Escape: the input ends cancelled, when the command allows it.
    Cancel,
}

/// Text the input method is composing (a window's `Ime::Preedit`): shown at the cursor but not
/// yet part of the answer, until the input method commits it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Composition {
    /// The text being composed.
    pub text: String,
    /// The part of `text` being converted, as byte offsets into it.
    pub selected: Option<(usize, usize)>,
}

/// The input box while command 122 waits on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntry {
    text: String,
    /// The cursor, in characters from the start.
    cursor: usize,
    max_bytes: usize,
    cancellable: bool,
    composition: Composition,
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
            composition: Composition::default(),
        };
        if let Some(initial) = &request.initial {
            entry.insert(initial);
        }
        entry
    }

    /// Returns the text typed so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The cursor, in characters from the start.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Returns whether Escape ends the input.
    pub fn is_cancellable(&self) -> bool {
        self.cancellable
    }

    /// What the input method is composing; empty when nothing is.
    pub fn composition(&self) -> &Composition {
        &self.composition
    }

    /// The input method is composing `text` (empty: it stopped); `selected` is the part being
    /// converted. The composition is display only: it joins the text on
    /// [`EntryKey::Text`], not before.
    pub fn compose(&mut self, text: String, selected: Option<(usize, usize)>) {
        self.composition = Composition { text, selected };
    }

    /// Applies `key`; returns the answer when it ends the input.
    pub fn apply(&mut self, key: EntryKey) -> Option<TextInputAnswer> {
        match key {
            EntryKey::Text(text) => {
                // A commit ends the composition it came from.
                self.composition = Composition::default();
                self.insert(&text);
            }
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
    fn an_ime_commit_assembles_japanese_text() {
        let mut entry = TextEntry::new(&request(30, None, true));
        // The input method composes kana, converts, and commits the kanji.
        entry.compose("ゆうしゃ".to_owned(), Some((0, 12)));
        assert_eq!(entry.text(), "", "a composition is not text yet");
        entry.compose("勇者".to_owned(), None);
        assert_eq!(entry.apply(typed("勇者")), None);
        assert_eq!(entry.composition(), &Composition::default());
        entry.apply(typed("アル"));
        assert_eq!((entry.text(), entry.cursor()), ("勇者アル", 4));
        // A commit lands at the cursor, mid-text too.
        entry.apply(EntryKey::Left);
        entry.apply(typed("・"));
        assert_eq!(entry.text(), "勇者ア・ル");
        assert_eq!(
            entry.apply(EntryKey::Submit),
            Some(TextInputAnswer::Entered("勇者ア・ル".to_owned()))
        );
    }

    #[test]
    fn a_composition_is_dropped_by_an_empty_preedit() {
        let mut entry = TextEntry::new(&request(30, Some("Al"), true));
        entry.compose("か".to_owned(), None);
        assert_eq!(entry.composition().text, "か");
        entry.compose(String::new(), None);
        assert_eq!(entry.composition(), &Composition::default());
        assert_eq!(entry.text(), "Al");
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
