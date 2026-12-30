//! Settings that come from outside the modal.

use wolf_host::PlayerSettings;

use super::SettingsSession;

impl SettingsSession {
    /// Takes `settings` as the ones the open modal shows, for a change made behind its back (the
    /// overrides were dropped): the modal shows them at once, and nothing is reported for saving.
    /// The policy's locks are written over them.
    pub fn apply_defaults(&mut self, settings: PlayerSettings) {
        self.settings = settings;
        wolf_text::set_chosen_language(self.settings.menu_language.language());
        self.enforce_locks();
        self.revision += 1;
        self.unsaved = false;
        self.show_settings();
    }

    /// Takes `settings` as the player's, for a change the modal did not make (the SoundFont
    /// that finished copying). Reported for saving like any edit. The policy's locks are written
    /// over them.
    pub fn replace_settings(&mut self, mut settings: PlayerSettings) {
        self.policy.apply_locks(&mut settings);
        if self.settings != settings {
            self.settings = settings;
            wolf_text::set_chosen_language(self.settings.menu_language.language());
            self.edited();
        }
    }

    /// Takes `settings` as the player's when they changed somewhere that has already kept them
    /// (a setting screen outside the game, a job that wrote the file): applied like an edit,
    /// but not reported for saving. The policy's locks are written over them.
    pub fn adopt(&mut self, mut settings: PlayerSettings) {
        self.policy.apply_locks(&mut settings);
        if self.settings != settings {
            self.settings = settings;
            wolf_text::set_chosen_language(self.settings.menu_language.language());
            self.revision += 1;
        }
    }
}
