//! What every speech backend shares: how command 122's
//! `<<MS_VOICE_PLAY` options map from SAPI's scales, and which of a
//! platform's voices stands in for a Windows one.
//!
//! The command itself is parsed in [`crate::string_command`], into a
//! [`crate::SpeechRequest`] that the host speaks.

/// The volume of a request that gives none.
const FULL_VOLUME: i32 = 100;

/// The request's volume under the SE master volume (system variable 102,
/// `percent`, negative counting as 0): `raw * percent / 100`, 100 standing
/// for a missing `raw`. Not clamped above 100, which each backend does.
pub(crate) fn under_se_master(raw: Option<i32>, percent: i32) -> i32 {
    let scaled =
        i64::from(raw.unwrap_or(FULL_VOLUME)).saturating_mul(i64::from(percent.max(0))) / 100;
    // The sign tells which end an out-of-range product left by.
    i32::try_from(scaled).unwrap_or(if scaled < 0 { i32::MIN } else { i32::MAX })
}

/// SAPI's volume (clamped to 0..=100; 100 when missing) as a gain of
/// 0.0..=1.0. Game.exe boosts a volume over 100 in software; the backends
/// do not play louder than 1.0.
pub fn speech_volume(volume: Option<i32>) -> f32 {
    let volume = volume.unwrap_or(FULL_VOLUME).clamp(0, FULL_VOLUME);
    // 0..=100 always fits.
    f32::from(u8::try_from(volume).unwrap_or_default()) / 100.0
}

/// SAPI's rate (`ISpVoice::SetRate`, 0 when missing) as a multiplier of
/// the voice's default speed. SAPI documents -10..=10 (values outside are
/// truncated), from a third of that speed to three times it, each step the
/// tenth root of 3: `3^(speed / 10)`.
pub fn speech_rate(speed: Option<i32>) -> f32 {
    let speed = speed.unwrap_or(0).clamp(-10, 10);
    // -10..=10 always fits.
    let speed = f32::from(i8::try_from(speed).unwrap_or_default());
    3f32.powf(speed / 10.0)
}

/// The language (`"ja"` or `"en"`) a Windows voice name stands for:
/// Japanese when it names "Japanese" or "Haruka", English when it names
/// "English" or "Zira". `None` for any other name.
pub fn voice_language(target: &str) -> Option<&'static str> {
    let names = |words: &[&str]| words.iter().any(|word| target.contains(word));
    if names(&["Japanese", "Haruka"]) {
        Some("ja")
    } else if names(&["English", "Zira"]) {
        Some("en")
    } else {
        None
    }
}

/// The voice of `voices` (`(name, lang)` pairs, in the platform's order) to
/// speak `target` with: the first whose name contains it, ignoring case;
/// else the first voice of the language it names ([`voice_language`];
/// `lang` starting `ja` / `en`). `None` (the platform's default voice) for
/// an empty target, as Game.exe skips the search for one.
///
/// SAPI itself takes the first voice whose name contains the requested one
/// (`wcsstr`); other platforms rarely have the Windows desktop voices
/// ("Microsoft Haruka Desktop - Japanese"), hence the language fallback.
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
    let lang = voice_language(target)?;
    voices.iter().position(|(_, l)| l.starts_with(lang))
}

#[cfg(test)]
mod tests;
