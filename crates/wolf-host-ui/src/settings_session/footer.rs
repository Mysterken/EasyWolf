//! What the modal's header says and what its bottom-left button does.

use super::SettingsContext;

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
                "EASYWOLF SYSTEM",
                "System Settings",
                "Global defaults applied to all games",
            ),
            Self::Game { title, .. } => ("GAME OVERRIDE", "Game Settings", title),
        }
    }
}

impl Footer {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::ReturnToLauncher => "Return to Launcher",
            Self::QuitGame => "Quit Game",
            Self::ResetToDefaults => "Reset to Defaults",
        }
    }
}
