//! The message history: what the player was told since the game was opened. It is kept in
//! memory only, outside the game's state, so going back to a moment or to the title leaves it.

use wolf_text::tr;
use std::collections::VecDeque;

use wolf_core::Said;

/// How many entries are kept.
pub const HISTORY_ENTRIES: usize = 500;

/// How many bytes of text are kept.
pub const HISTORY_BYTES: usize = 256 * 1024;

/// The longest first line, in characters, taken for the name of who speaks.
const NAME_CHARS: usize = 20;

/// What ends a sentence or a clause: a line with one of these is not a name.
const PUNCTUATION: [char; 12] = [
    '.', ',', '!', '?', '…', '。', '、', '．', '，', '！', '？', ':',
];

/// What begins the lines under a name: an indent or an opening quote.
const SPOKEN: [char; 9] = [' ', '\u{3000}', '「', '『', '（', '(', '"', '“', '«'];

/// One entry of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEntry {
    /// A message, with the name of who speaks when its first line is one.
    Message {
        /// Who speaks.
        speaker: Option<String>,
        /// The text, its lines as the game broke them.
        text: String,
    },
    /// The option the player picked.
    Choice(String),
    /// The player went back to a saved moment.
    WentBack,
    /// The game returned to its title.
    Title,
}

impl HistoryEntry {
    /// The entry of the message `text`; `None` for a blank one.
    fn message(text: &str) -> Option<Self> {
        let text = text.trim_end();
        if text.is_empty() {
            return None;
        }
        let named = text.split_once('\n').filter(|(first, rest)| {
            let first = first.trim();
            !first.is_empty()
                && first.chars().count() <= NAME_CHARS
                && !first.starts_with(SPOKEN)
                && !first.contains(PUNCTUATION)
                && rest.lines().all(|line| line.starts_with(SPOKEN))
        });
        Some(match named {
            Some((first, rest)) => Self::Message {
                speaker: Some(first.trim().to_owned()),
                text: rest.to_owned(),
            },
            None => Self::Message {
                speaker: None,
                text: text.to_owned(),
            },
        })
    }

    /// The entry of the picked `option`, without the alignment tag its window places it by.
    fn choice(option: &str) -> Self {
        let text = ["<L>", "<C>", "<R>"]
            .iter()
            .find_map(|tag| option.strip_prefix(tag))
            .unwrap_or(option);
        Self::Choice(text.trim().to_owned())
    }

    /// The words the panel shows, without the speaker's name.
    pub fn line(&self) -> String {
        match self {
            Self::Message { text, .. } => text.clone(),
            Self::Choice(option) => tr::messages_you_chose_option(&option),
            Self::WentBack => tr::messages_went_back_to_an_earlier().to_owned(),
            Self::Title => tr::messages_returned_to_the_title().to_owned(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Message { speaker, text } => text.len() + speaker.as_ref().map_or(0, String::len),
            Self::Choice(option) => option.len(),
            Self::WentBack | Self::Title => 0,
        }
    }
}

/// The history, the oldest entry first.
#[derive(Debug, Clone, Default)]
pub struct MessageHistory {
    entries: VecDeque<HistoryEntry>,
    bytes: usize,
}

impl MessageHistory {
    /// The entries, the oldest first.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> + ExactSizeIterator {
        self.entries.iter()
    }

    /// Adds what the game said.
    pub fn record(&mut self, said: Said) {
        match said {
            Said::Message(text) => {
                if let Some(entry) = HistoryEntry::message(&text) {
                    self.push(entry);
                }
            }
            Said::Choice(option) => self.push(HistoryEntry::choice(&option)),
        }
    }

    /// Adds `entry`, unless it repeats the newest; the oldest entries go past the limits.
    pub fn push(&mut self, entry: HistoryEntry) {
        if self.entries.back() == Some(&entry) {
            return;
        }
        self.bytes += entry.bytes();
        self.entries.push_back(entry);
        while self.entries.len() > HISTORY_ENTRIES || self.bytes > HISTORY_BYTES {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.bytes();
        }
    }
}

#[cfg(test)]
mod tests;
