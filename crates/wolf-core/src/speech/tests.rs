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
fn the_se_master_scales_a_volume_in_whole_percent() {
    assert_eq!(under_se_master(Some(80), 100), 80);
    assert_eq!(under_se_master(Some(80), 50), 40);
    assert_eq!(under_se_master(None, 50), 50, "a missing volume is 100");
    assert_eq!(under_se_master(Some(99), 50), 49, "truncated");
    assert_eq!(under_se_master(Some(80), 0), 0);
    assert_eq!(under_se_master(Some(80), -30), 0, "a negative master is 0");
    assert_eq!(under_se_master(Some(80), 200), 160, "not clamped above");
    assert_eq!(under_se_master(Some(i32::MAX), i32::MAX), i32::MAX);
    assert_eq!(under_se_master(Some(i32::MIN), i32::MAX), i32::MIN);
}

#[test]
fn voices_match_by_name_then_language() {
    let platform = voices(&[
        ("Google Deutsch", "de-DE"),
        ("Microsoft Zira - English (United States)", "en-US"),
        ("Microsoft Haruka - Japanese (Japan)", "ja-JP"),
        ("Google 日本語", "ja-JP"),
    ]);
    // A name part matches, ignoring case.
    assert_eq!(pick_voice("haruka", &platform), Some(2));
    assert_eq!(pick_voice("Google", &platform), Some(0), "the first");
    // The Sample Game's desktop voices fall back to their language.
    let haruka = "Microsoft Haruka Desktop - Japanese";
    let zira = "Microsoft Zira Desktop - English (United States)";
    assert_eq!(pick_voice(haruka, &platform), Some(2));
    assert_eq!(pick_voice(zira, &platform), Some(1));
    let other = voices(&[("Kyoko", "ja-JP"), ("Samantha", "en-US")]);
    assert_eq!(pick_voice(haruka, &other), Some(0));
    assert_eq!(pick_voice(zira, &other), Some(1));
    // Unknown names and the empty name keep the default voice.
    assert_eq!(pick_voice("Microsoft Hortense Desktop", &platform), None);
    assert_eq!(pick_voice("", &platform), None);
    assert_eq!(pick_voice(haruka, &[]), None);
}

#[test]
fn only_the_trigger_words_name_a_language() {
    assert_eq!(voice_language("Haruka"), Some("ja"));
    assert_eq!(voice_language("some Japanese voice"), Some("ja"));
    assert_eq!(voice_language("Zira"), Some("en"));
    assert_eq!(voice_language("English (United Kingdom)"), Some("en"));
    // Bare "ja" / "en" would collide with unrelated names.
    assert_eq!(voice_language("Benjamin"), None);
    assert_eq!(voice_language(""), None);
}
