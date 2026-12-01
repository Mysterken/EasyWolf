//! Command 122's `<<MS_VOICE_PLAY` through the Web
//! Speech API: Game.exe renders the text with SAPI and plays it as a
//! sound, one at a time (stopping the voice still speaking); the
//! browser's `speechSynthesis` is cancelled the same way before each
//! utterance. Speech starts without waiting for its end, as in Game.exe.
//!
//! Voices differ by platform: SAPI picks the first voice whose name
//! contains the requested one (`wcsstr`), and a browser's
//! voice names rarely match Windows' desktop voices ("Microsoft Haruka
//! Desktop - Japanese"), so a request that names a language falls back to
//! any voice of it ([`pick_voice`]). The volume, rate and voice mappings
//! are `wolf-core`'s, shared with the native backends.

use wolf_core::SpeechRequest;
pub use wolf_core::{pick_voice, speech_rate, speech_volume};

/// Speaks `request` through the window's `speechSynthesis`, cancelling
/// what it was saying. False when the browser has no speech synthesis.
#[cfg(target_arch = "wasm32")]
pub fn speak(request: &SpeechRequest<'_>) -> bool {
    use wasm_bindgen::JsCast;
    use web_sys::{SpeechSynthesisUtterance, SpeechSynthesisVoice};

    let Some(window) = web_sys::window() else {
        return false;
    };
    // An absent `speechSynthesis` reads as `undefined`, not an error.
    let present = js_sys::Reflect::has(&window, &"speechSynthesis".into()).unwrap_or(false);
    let Some(synth) = present.then(|| window.speech_synthesis().ok()).flatten() else {
        return false;
    };
    synth.cancel();
    let Ok(utterance) = SpeechSynthesisUtterance::new_with_text(request.text) else {
        return false;
    };
    utterance.set_volume(speech_volume(request.volume));
    utterance.set_rate(speech_rate(request.speed));
    if let Some(target) = request.voice {
        // Empty until the browser has loaded its voices (Chrome fills them
        // after `voiceschanged`): the default voice speaks meanwhile.
        let voices: Vec<SpeechSynthesisVoice> = synth
            .get_voices()
            .iter()
            .filter_map(|voice| voice.dyn_into().ok())
            .collect();
        let named: Vec<(String, String)> = voices.iter().map(|v| (v.name(), v.lang())).collect();
        if let Some(index) = pick_voice(target, &named) {
            utterance.set_voice(voices.get(index));
        }
    }
    synth.speak(&utterance);
    true
}

/// Silences what the window's `speechSynthesis` is saying.
#[cfg(target_arch = "wasm32")]
pub fn cancel() {
    if let Some(window) = web_sys::window()
        && js_sys::Reflect::has(&window, &"speechSynthesis".into()).unwrap_or(false)
        && let Ok(synth) = window.speech_synthesis()
    {
        synth.cancel();
    }
}

/// Outside a browser there is no speech to silence.
#[cfg(not(target_arch = "wasm32"))]
pub fn cancel() {}

/// Outside a browser there is no speech: the command leaves its text.
#[cfg(not(target_arch = "wasm32"))]
pub fn speak(request: &SpeechRequest<'_>) -> bool {
    let _ = request;
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_speech_outside_a_browser() {
        let request = SpeechRequest {
            text: "Hi there!",
            voice: None,
            speed: None,
            volume: None,
            absolute: false,
        };
        assert!(!speak(&request));
    }
}
