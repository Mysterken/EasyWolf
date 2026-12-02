//! The sounds and rumbles of the shelf's cues: the launcher and the settings
//! modal raise [`UiCue`]s, and this plays the strongest of a frame's as a UI sound
//! ([`UiVoice::play_frame`]) and as a pulse of the pads that rumble ([`PadState::ui_cues`]).
//!
//! The shelf has no game running, so it has no [`crate::audio::DesktopAudio`] to borrow a mixer
//! from: it opens an output of its own ([`UiOutput`]) when the first cue is to be heard, and not
//! before, so a headless machine, a player who muted the UI, and every test that drives a shelf
//! never touch a device. The pads are opened the same way, by the first cue the player's haptics
//! setting lets through. A game window plays its cues through its own mixer and pads (see
//! `app::redraw`).

use std::time::Duration;
use wolf_host::native_audio::UiVoice;
use wolf_host::settings::PlayerSettings;
use wolf_host::ui_feedback::{UiCue, cue_gain};

use crate::audio::UiOutput;
use crate::gamepad::PadState;

/// Where the sounds of the shelf play.
enum Sound {
    /// Nowhere: the shelf of a test.
    Silent,
    /// On the default output device, opened by the first audible cue.
    Device {
        tried: bool,
        output: Option<UiOutput>,
    },
    /// On a voice the caller made (a test's mixer).
    #[cfg_attr(not(test), allow(dead_code))]
    Voice(UiVoice),
}

/// What the shelf makes of the cues its screens raise.
pub struct UiFeedback {
    sound: Sound,
    /// The pads that rumble, opened by the first cue felt; `None` for a shelf that never rumbles.
    pads: Option<Option<PadState>>,
    /// The cue the last frame played, which a shelf that is closing waits out ([`Self::settle`]).
    last: Option<UiCue>,
}

impl UiFeedback {
    /// A shelf that makes no sound and no rumble.
    pub const fn silent() -> Self {
        Self {
            sound: Sound::Silent,
            pads: None,
            last: None,
        }
    }

    /// A shelf that plays on the default output device and rumbles the pads, each opened when the
    /// first cue needs it.
    pub const fn on_device() -> Self {
        Self {
            sound: Sound::Device {
                tried: false,
                output: None,
            },
            pads: Some(None),
            last: None,
        }
    }

    /// A shelf that plays on `voice` and rumbles nothing.
    #[cfg(test)]
    pub const fn with_voice(voice: UiVoice) -> Self {
        Self {
            sound: Sound::Voice(voice),
            pads: None,
            last: None,
        }
    }

    /// Plays what a frame's `cues` ask for under the player's volume and `haptics` settings: the
    /// strongest cue as a sound, unless a slider muted it, and as a pulse, unless haptics are off.
    pub fn play(&mut self, cues: &[UiCue], settings: &PlayerSettings) {
        if cues.is_empty() {
            return;
        }
        if cue_gain(settings).is_some()
            && let Some(voice) = self.voice()
        {
            self.last = voice.play_frame(cues, settings);
        }
        if settings.haptics
            && let Some(pads) = &mut self.pads
        {
            pads.get_or_insert_with(PadState::new)
                .ui_cues(cues, settings.haptics);
        }
    }

    /// The voice to play on, opening the device on the first call.
    fn voice(&mut self) -> Option<UiVoice> {
        match &mut self.sound {
            Sound::Silent => None,
            Sound::Voice(voice) => Some(voice.clone()),
            Sound::Device { tried, output } => {
                if !std::mem::replace(tried, true) {
                    *output = UiOutput::open();
                }
                output.as_ref().map(|output| output.voice().clone())
            }
        }
    }

    /// Lets the cue just played ring out: the shelf that ends (a game was chosen) drops its output,
    /// which would cut the launch chime short. At most the length of the cue, and nothing when no
    /// sound is playing.
    pub fn settle(&mut self) {
        if let Some(cue) = self.last.take() {
            std::thread::sleep(Duration::from_millis(u64::from(cue.duration_ms())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::mixer::{MixerSource, mixer};
    use wolf_host::native_audio::output::Mixing;
    use wolf_host::native_audio::{channel_count, sample_rate};

    /// A shelf that plays into a mixer the test reads, and that mixer.
    fn heard() -> (UiFeedback, MixerSource) {
        let (handle, source) = mixer(channel_count(2), sample_rate(48_000));
        let voice = UiVoice::new(Mixing::Direct(handle), 48_000);
        (UiFeedback::with_voice(voice), source)
    }

    fn loudest(source: MixerSource) -> f32 {
        source
            .take(4_800)
            .fold(0.0, |peak: f32, sample| peak.max(sample.abs()))
    }

    #[test]
    fn a_cue_is_heard_at_the_players_volume() {
        let (mut feedback, source) = heard();
        feedback.play(&[UiCue::SheetThud], &PlayerSettings::default());
        assert!(loudest(source) > 0.0, "the thud reached the mixer");
        assert_eq!(feedback.last, Some(UiCue::SheetThud));
    }

    #[test]
    fn a_muted_player_hears_nothing() {
        let (mut feedback, source) = heard();
        let settings = PlayerSettings {
            se_volume: 0,
            ..PlayerSettings::default()
        };
        feedback.play(&[UiCue::LaunchChime], &settings);
        assert_eq!(loudest(source), 0.0);
        assert_eq!(feedback.last, None);
    }

    #[test]
    fn the_ui_sounds_switch_silences_the_shelf_with_the_sliders_up() {
        let (mut feedback, source) = heard();
        let settings = PlayerSettings {
            ui_sounds: false,
            ..PlayerSettings::default()
        };
        feedback.play(&[UiCue::LaunchChime], &settings);
        assert_eq!(loudest(source), 0.0);
        assert_eq!(feedback.last, None);
    }

    #[test]
    fn a_frame_with_no_cue_is_silent_and_a_silent_shelf_never_opens_a_device() {
        let (mut feedback, source) = heard();
        feedback.play(&[], &PlayerSettings::default());
        assert_eq!(loudest(source), 0.0);
        // The shelf of a test makes no sound and opens no device, whatever the cues.
        let mut silent = UiFeedback::silent();
        silent.play(&[UiCue::LaunchChime], &PlayerSettings::default());
        assert!(silent.pads.is_none() && silent.last.is_none());
        assert!(matches!(silent.sound, Sound::Silent));
    }

    #[test]
    fn nothing_is_opened_until_a_cue_is_felt() {
        let mut feedback = UiFeedback::on_device();
        assert!(matches!(feedback.sound, Sound::Device { tried: false, .. }));
        // No cue, no device and no pad; muted with haptics off, a cue opens neither.
        feedback.play(&[], &PlayerSettings::default());
        let quiet = PlayerSettings {
            master_volume: 0,
            haptics: false,
            ..PlayerSettings::default()
        };
        feedback.play(&[UiCue::FocusTick], &quiet);
        assert!(matches!(feedback.sound, Sound::Device { tried: false, .. }));
        assert!(matches!(feedback.pads, Some(None)));
    }
}
