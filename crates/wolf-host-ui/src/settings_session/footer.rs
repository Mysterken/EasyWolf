//! What the modal's header says and what its bottom-left button does.

use super::SettingsContext;
use wolf_text::tr;

/// What the modal's bottom-left button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Footer {
    /// Closes the modal (the system settings).
    Close,
    /// Ends the running game for the library (a game's settings, opened in the game).
    ReturnToLauncher,
    /// Ends the running game and the app with it (opened in the game, with no library to return to).
    QuitGame,
    /// Drops the game's overrides (a game's settings, opened from the library).
    ResetToDefaults,
}

impl SettingsContext {
    pub(super) fn footer(&self, in_game: bool, has_launcher: bool) -> Footer {
        match (self, in_game) {
            (_, true) if has_launcher => Footer::ReturnToLauncher,
            (_, true) => Footer::QuitGame,
            (Self::System, false) => Footer::Close,
            (Self::Game { .. }, false) => Footer::ResetToDefaults,
        }
    }

    /// The eyebrow, title and subtitle of the modal's header.
    pub(super) fn header(&self) -> (&str, &str, &str) {
        match self {
            Self::System => (
                tr::settings_easywolf_system_caps(),
                tr::settings_system_settings(),
                tr::settings_global_defaults_applied_to_all(),
            ),
            Self::Game { title, .. } => (
                tr::settings_game_override_caps(),
                tr::settings_game_settings(),
                title,
            ),
        }
    }
}

impl Footer {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Close => tr::settings_close(),
            Self::ReturnToLauncher => tr::settings_return_to_launcher(),
            Self::QuitGame => tr::settings_quit_game(),
            Self::ResetToDefaults => tr::settings_reset_to_defaults(),
        }
    }
}
