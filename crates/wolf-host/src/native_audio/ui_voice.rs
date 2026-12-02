//! Plays the UI micro-acoustics ([`crate::ui_feedback`]) on a native front end's mixer.
//!
//! A cue joins the mixer straight, with no sink: a sink's queue is started and polled first and
//! the sound then waits for the next audio callback behind its silence, where a source added to
//! the mixer is read by the callback that finds it. The cue is mono, spread to both channels as
//! the game's own sound effects are, and scaled by the player's sliders.

use rodio::Source;
use rodio::source::ChannelVolume;

use super::output::Mixing;
use super::sources::{DecodedSound, PcmSource};
use crate::settings::PlayerSettings;
use crate::ui_feedback::{UiCue, UiSounds, cue_gain};

/// The UI sounds, ready to play on one output. Cheap to clone: the samples are shared.
#[derive(Clone)]
pub struct UiVoice {
    mixing: Mixing,
    sounds: UiSounds,
}

impl UiVoice {
    /// A voice on `mixing` whose sounds are made at `rate` Hz, the rate the mixer runs at.
    pub fn new(mixing: Mixing, rate: u32) -> Self {
        Self {
            mixing,
            sounds: UiSounds::new(rate),
        }
    }

    /// The sounds this voice plays.
    pub fn sounds(&self) -> &UiSounds {
        &self.sounds
    }

    /// Plays `cue` once at `gain` (`0.0` and below play nothing).
    pub fn play(&self, cue: UiCue, gain: f32) {
        if gain <= 0.0 {
            return;
        }
        let sound = DecodedSound {
            channels: 1,
            sample_rate: self.sounds.rate(),
            samples: self.sounds.samples(cue).clone(),
        };
        let source = ChannelVolume::new(PcmSource::new(&sound).amplify(gain), vec![1.0, 1.0]);
        self.mixing.add(source);
    }

    /// Plays the strongest of `cues` ([`UiCue::strongest`]) under the player's volume sliders
    /// (`settings`); a muted player hears nothing. The cue played, if any.
    pub fn play_frame(&self, cues: &[UiCue], settings: &PlayerSettings) -> Option<UiCue> {
        let cue = UiCue::strongest(cues)?;
        let gain = cue_gain(settings)?;
        self.play(cue, gain);
        Some(cue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::mixer::mixer;

    fn rig() -> (UiVoice, rodio::mixer::MixerSource) {
        let (handle, source) = mixer(
            rodio::ChannelCount::new(2).unwrap(),
            rodio::SampleRate::new(48_000).unwrap(),
        );
        (UiVoice::new(Mixing::Direct(handle), 48_000), source)
    }

    fn pull(source: rodio::mixer::MixerSource, frames: usize) -> Vec<f32> {
        source.take(frames * 2).collect()
    }

    #[test]
    fn a_cue_reaches_both_channels_from_the_first_frame() {
        let (voice, source) = rig();
        voice.play(UiCue::FocusTick, 1.0);
        let out = pull(source, 600);
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let right: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
        assert_eq!(left, right);
        assert!(left.iter().any(|s| s.abs() > 0.05), "the tick is heard");
        // 6 ms is 288 frames, and the mixer has nothing after them.
        assert_eq!(left.len(), 288);
    }

    #[test]
    fn the_volume_scales_the_cue_and_nothing_plays_when_muted() {
        let (loud, source) = rig();
        loud.play(UiCue::SheetThud, 1.0);
        let full = pull(source, 800);
        let (quiet, source) = rig();
        quiet.play(UiCue::SheetThud, 0.5);
        let half = pull(source, 800);
        for (a, b) in full.iter().zip(&half) {
            assert!((a * 0.5 - b).abs() < 1e-5);
        }

        let (voice, source) = rig();
        let muted = PlayerSettings {
            se_volume: 0,
            ..PlayerSettings::default()
        };
        assert_eq!(voice.play_frame(&[UiCue::LaunchChime], &muted), None);
        voice.play(UiCue::LaunchChime, 0.0);
        assert!(pull(source, 100).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn ui_sounds_off_plays_nothing_with_the_sliders_up() {
        let (voice, source) = rig();
        let off = PlayerSettings {
            ui_sounds: false,
            ..PlayerSettings::default()
        };
        assert_eq!(voice.play_frame(&[UiCue::LaunchChime], &off), None);
        assert!(pull(source, 4800).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_frame_plays_its_strongest_cue_under_the_players_volume() {
        let (voice, source) = rig();
        let settings = PlayerSettings::default();
        let played = voice.play_frame(&[UiCue::FocusTick, UiCue::LaunchChime], &settings);
        assert_eq!(played, Some(UiCue::LaunchChime));
        assert!(pull(source, 4800).iter().any(|s| s.abs() > 0.05));
        assert_eq!(voice.play_frame(&[], &settings), None);
    }
}
