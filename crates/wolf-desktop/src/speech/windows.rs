//! Windows' speech synthesizer (`WinRT`), through the `tts` crate.
//!
//! Its voices are Windows' own, but not the SAPI desktop ones Game.exe
//! lists: "Microsoft Haruka Desktop - Japanese" finds no name here, and
//! [`pick_voice`] falls back to a voice of the language it names. Its rate
//! goes no slower than half speed.

use tts::{Tts, Voice};
use wolf_core::{pick_voice, speech_rate, speech_volume};

use super::{Utterance, VoiceBackend};

struct WindowsVoice {
    tts: Tts,
    voices: Vec<Voice>,
    /// `(name, language)` of [`Self::voices`], for [`pick_voice`].
    named: Vec<(String, String)>,
    /// The voice to go back to for a request that finds none.
    default: Option<Voice>,
}

/// The system's synthesizer, which must have a voice installed.
pub(super) fn open() -> Result<Box<dyn VoiceBackend>, String> {
    let tts = Tts::default().map_err(|error| error.to_string())?;
    let voices = tts.voices().map_err(|error| error.to_string())?;
    if voices.is_empty() {
        return Err("Windows has no voice installed".to_owned());
    }
    let named = voices
        .iter()
        .map(|voice| (voice.name(), voice.language().to_string()))
        .collect();
    let default = tts.voice().ok().flatten();
    Ok(Box::new(WindowsVoice {
        tts,
        voices,
        named,
        default,
    }))
}

impl WindowsVoice {
    fn start(&mut self, utterance: &Utterance) -> Result<(), tts::Error> {
        let voice = utterance
            .voice
            .as_deref()
            .and_then(|target| pick_voice(target, &self.named))
            .and_then(|index| self.voices.get(index))
            .or(self.default.as_ref());
        if let Some(voice) = voice {
            self.tts.set_voice(voice)?;
        }
        // The synthesizer's volume runs from 0 to 1, and 1 is its normal rate.
        self.tts.set_volume(speech_volume(utterance.volume))?;
        let rate = self.tts.normal_rate() * speech_rate(utterance.speed);
        self.tts
            .set_rate(rate.clamp(self.tts.min_rate(), self.tts.max_rate()))?;
        // Interrupts what is being spoken.
        self.tts.speak(utterance.text.as_str(), true)?;
        Ok(())
    }
}

impl VoiceBackend for WindowsVoice {
    fn speak(&mut self, utterance: &Utterance) -> Result<(), String> {
        self.start(utterance).map_err(|error| error.to_string())
    }

    fn stop(&mut self) {
        let _ = self.tts.stop();
    }
}
