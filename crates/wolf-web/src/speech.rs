// crates/wolf-web/src/speech.rs
//! Command 122's `<<MS_VOICE_PLAY` (Evidence) through the Web
//! Speech API: Game.exe renders the text with SAPI and plays it as a
//! sound, one at a time (stops the voice still speaking); the
//! browser's `speechSynthesis` is cancelled the same way before each
//! utterance. Speech starts without waiting for its end, as in Game.exe.
//!
//! Voices differ by platform: SAPI picks the first voice whose name
//! contains the requested one (`wcsstr`), and a browser's
//! voice names rarely match Windows' desktop voices ("Microsoft Haruka
//! Desktop - Japanese"), so a request that names a language falls back to
//! any voice of it ([`pick_voice`]).

use wolf_core::SpeechRequest;

/// SAPI's volume (clamps it to 0..=100; 100 when
/// missing) as the utterance's 0.0..=1.0. Game.exe boosts a volume over
/// 100 in software; the browser cannot play louder than 1.0.
pub fn speech_volume(volume: Option<i32>) -> f32 {
    // 0..=100 converts exactly.
    #[allow(clippy::cast_precision_loss)]
    let volume = volume.unwrap_or(100).clamp(0, 100) as f32;
    volume / 100.0
}

/// SAPI's rate (`ISpVoice::SetRate`, 0 when missing) as the utterance's
/// rate multiplier. SAPI documents -10..=10 (values outside are
/// truncated), from a third of the voice's default speed to three times
/// it, each step the tenth root of 3: `3^(speed / 10)`.
pub fn speech_rate(speed: Option<i32>) -> f32 {
    // -10..=10 converts exactly.
    #[allow(clippy::cast_precision_loss)]
    let speed = speed.unwrap_or(0).clamp(-10, 10) as f32;
    3f32.powf(speed / 10.0)
}

/// The voice of `voices` (`(name, lang)` pairs, in the browser's order) to
/// speak `target` with: the first whose name contains it, ignoring case;
/// else, when it names Japanese ("Japanese", "Haruka") or English
/// ("English", "Zira"), the first voice of that language (`lang` starting
/// `ja` / `en`). `None` (the browser's default voice) for an empty target,
/// as Game.exe skips the search for one.
pub fn pick_voice(target: &str, voices: &[(String, String)]) -> Option<usize> {
    if target.is_empty() {
        return None;
    }
    let wanted = target.to_lowercase();
    if let Some(found) = voices
        .iter()
        .position(|(name, _)| name.to_lowercase().contains(&wanted))
    {
        return Some(found);
    }
    let names = |words: &[&str]| words.iter().any(|word| target.contains(word));
    let lang = if names(&["Japanese", "Haruka"]) {
        "ja"
    } else if names(&["English", "Zira"]) {
        "en"
    } else {
        return None;
    };
    voices.iter().position(|(_, l)| l.starts_with(lang))
}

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
    use pretty_assertions::assert_eq;

    fn voices(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|&(name, lang)| (name.to_owned(), lang.to_owned()))
            .collect()
    }

    #[test]
    fn volume_and_rate_follow_sapi() {
        assert_eq!(speech_volume(None), 1.0);
        assert_eq!(speech_volume(Some(80)), 0.8);
        assert_eq!(speech_volume(Some(250)), 1.0, "no boost over 100");
        assert_eq!(speech_volume(Some(-5)), 0.0);
        assert_eq!(speech_rate(None), 1.0);
        assert_eq!(speech_rate(Some(0)), 1.0);
        assert!((speech_rate(Some(1)) - 1.116_123).abs() < 1e-5);
        assert!((speech_rate(Some(10)) - 3.0).abs() < 1e-5);
        assert!((speech_rate(Some(-10)) - 1.0 / 3.0).abs() < 1e-5);
        assert_eq!(speech_rate(Some(99)), speech_rate(Some(10)), "truncated");
        assert_eq!(speech_rate(Some(-99)), speech_rate(Some(-10)));
    }

    #[test]
    fn voices_match_by_name_then_language() {
        let browser = voices(&[
            ("Google Deutsch", "de-DE"),
            ("Microsoft Zira - English (United States)", "en-US"),
            ("Microsoft Haruka - Japanese (Japan)", "ja-JP"),
            ("Google 日本語", "ja-JP"),
        ]);
        // A name part matches, ignoring case.
        assert_eq!(pick_voice("haruka", &browser), Some(2));
        assert_eq!(pick_voice("Google", &browser), Some(0), "the first");
        // The Sample Game's desktop voices fall back to their language.
        let haruka = "Microsoft Haruka Desktop - Japanese";
        let zira = "Microsoft Zira Desktop - English (United States)";
        assert_eq!(pick_voice(haruka, &browser), Some(2));
        assert_eq!(pick_voice(zira, &browser), Some(1));
        let other = voices(&[("Kyoko", "ja-JP"), ("Samantha", "en-US")]);
        assert_eq!(pick_voice(haruka, &other), Some(0));
        assert_eq!(pick_voice(zira, &other), Some(1));
        // Unknown names and the empty name keep the default voice.
        assert_eq!(pick_voice("Microsoft Hortense Desktop", &browser), None);
        assert_eq!(pick_voice("", &browser), None);
        assert_eq!(pick_voice(haruka, &[]), None);
    }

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
