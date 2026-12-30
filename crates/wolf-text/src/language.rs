//! The language the menus are in. One for the whole program: the host says what the system, the
//! player want when it starts and when the player changes the setting.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

/// A language there is a table for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// English.
    #[default]
    English,
    /// Japanese.
    Japanese,
}

impl Language {
    /// The language of a system whose own is `tag` (`ja`, `ja-JP`, `ja_JP.UTF-8`): Japanese for
    /// a Japanese one, English for every other.
    #[must_use]
    pub fn of_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_', '.', '@']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("ja") {
            Self::Japanese
        } else {
            Self::English
        }
    }
}

/// The language of the system and of the player's setting, each as [`code`] writes it. The
/// setting comes before the system.
static SYSTEM: AtomicU8 = AtomicU8::new(0);
static CHOICE: AtomicU8 = AtomicU8::new(0);

const fn code(language: Option<Language>) -> u8 {
    match language {
        None => 0,
        Some(Language::English) => 1,
        Some(Language::Japanese) => 2,
    }
}

const fn of_code(code: u8) -> Option<Language> {
    match code {
        1 => Some(Language::English),
        2 => Some(Language::Japanese),
        _ => None,
    }
}

thread_local! {
    static THIS_THREAD: Cell<Option<Language>> = const { Cell::new(None) };
}

/// Takes the system's language tag, which the menus follow while nothing else picks one.
pub fn set_system_language(tag: &str) {
    SYSTEM.store(code(Some(Language::of_tag(tag))), Ordering::Relaxed);
}

/// The language of the system, English until [`set_system_language`] gave one.
#[must_use]
pub fn system_language() -> Language {
    of_code(SYSTEM.load(Ordering::Relaxed)).unwrap_or_default()
}

/// Puts the menus in the language the player picked; `None` follows the system.
pub fn set_chosen_language(language: Option<Language>) {
    CHOICE.store(code(language), Ordering::Relaxed);
}

/// Puts what this thread reads in `language`, whatever the program's is; `None` ends that. For
/// tests, which share a process.
pub fn set_language_on_this_thread(language: Option<Language>) {
    THIS_THREAD.set(language);
}

/// The language the menus are in.
#[must_use]
pub fn language() -> Language {
    THIS_THREAD
        .get()
        .or_else(|| of_code(CHOICE.load(Ordering::Relaxed)))
        .unwrap_or_else(system_language)
}

/// Whether the menus are in Japanese.
#[must_use]
pub fn is_japanese() -> bool {
    language() == Language::Japanese
}
