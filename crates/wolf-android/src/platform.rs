// crates/wolf-android/src/platform.rs
//! What the Android front end adds to starting a game: its sound (`AAudio` through `rodio`, with the
//! SoundFont search of the app) and the share of the device's memory the textures may take.

use wolf_host::library::{AudioRequest, GameAudio, SessionPlatform};

use crate::audio::AndroidAudio;
use crate::memory::texture_budget;
use crate::midi::SoundFontPlan;

/// The Android implementation of [`SessionPlatform`].
#[derive(Debug, Clone, Default)]
pub struct AndroidPlatform {
    /// Where the SoundFont of a game's MIDI music is looked for besides the game's own files.
    pub soundfonts: SoundFontPlan,
}

impl AndroidPlatform {
    /// A platform that looks for `SoundFont`s as `soundfonts` says.
    pub fn new(soundfonts: SoundFontPlan) -> Self {
        Self { soundfonts }
    }
}

impl SessionPlatform for AndroidPlatform {
    fn audio(&self, request: AudioRequest<'_>) -> GameAudio {
        let plan = SoundFontPlan {
            extra_dirs: request.extra_soundfont_dirs,
            ..self.soundfonts.clone()
        };
        let soundfont = plan.find(request.files.as_ref(), request.data_dir);
        match &soundfont {
            Some(source) => log::info!("MIDI SoundFont: {}", source.describe()),
            None => log::info!("MIDI SoundFont: none"),
        }
        let description = soundfont
            .as_ref()
            .map(crate::midi::SoundFontSource::describe);
        let audio = if request.with_audio {
            AndroidAudio::new(request.files, soundfont)
        } else {
            AndroidAudio::silent(request.files)
        };
        let handle = Box::new(audio.control());
        GameAudio {
            engine: Some(Box::new(audio)),
            handle,
            soundfont: description,
        }
    }

    fn texture_budget(&self) -> Option<usize> {
        Some(texture_budget())
    }
}
