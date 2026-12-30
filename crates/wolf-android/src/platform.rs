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
    /// The device locale's language; Japanese when it is not known.
    pub language: std::cell::Cell<wolf_core::SystemLanguage>,
    /// The device's local time, in seconds east of UTC.
    pub utc_offset: i32,
}

impl AndroidPlatform {
    /// A platform that looks for `SoundFont`s as `soundfonts` says.
    pub fn new(soundfonts: SoundFontPlan) -> Self {
        Self {
            soundfonts,
            language: std::cell::Cell::default(),
            utc_offset: 0,
        }
    }

    /// This platform on a device of the locale language `language` (`ja`, `en`), if it
    /// says one.
    #[must_use]
    pub fn with_locale(self, language: Option<&str>) -> Self {
        self.follow_locale(language);
        self
    }

    /// Takes the device's locale language anew, as when the player changes it while the app
    /// runs: for the games started from now on and for the app's own menus.
    pub fn follow_locale(&self, language: Option<&str>) {
        let language = language.unwrap_or_default();
        self.language
            .set(wolf_core::SystemLanguage::from_locale_name(language));
        // The app's own menus follow the system too, unless the settings say otherwise.
        wolf_text::set_system_language(language);
    }
}

impl SessionPlatform for AndroidPlatform {
    fn utc_offset_seconds(&self) -> i32 {
        self.utc_offset
    }

    fn system_language(&self) -> wolf_core::SystemLanguage {
        self.language.get()
    }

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
