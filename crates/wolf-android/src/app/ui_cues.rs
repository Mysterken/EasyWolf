//! The sounds and buzzes of the library's and the settings modal's cues: what
//! [`SlintLauncher`](wolf_host_ui::SlintLauncher) and the modal raised in a frame is played as a UI
//! sound ([`UiAudio`](crate::audio::UiAudio)) and felt as one buzz ([`crate::haptics`]), under the
//! player's volume and haptics settings.

use super::*;

impl MobileApp {
    /// Plays and feels what the library and the modal raised since the last call at `now`, and
    /// lets the UI output close after it has been idle. A frame that raised nothing opens nothing.
    pub(super) fn feel_ui_cues(&mut self, now: Instant) {
        let mut cues = match &mut self.mode {
            Mode::Launcher(scene) => scene.take_ui_cues(),
            Mode::Game => Vec::new(),
        };
        cues.extend(self.session.take_ui_cues());
        let settings = self.session.settings();
        self.ui_audio.play(&cues, settings, now);
        if let Some(cue) = crate::haptics::cue_to_buzz(&cues, settings.haptics)
            && let Some(feel) = &self.ui_haptics
        {
            feel(cue);
        }
        self.ui_audio.close_if_idle(now);
    }
}
