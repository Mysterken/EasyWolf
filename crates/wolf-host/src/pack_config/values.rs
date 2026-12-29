//! The settings a manifest may name, and a checked set of their values.
//!
//! The values are read by the rules of the settings file ([`PlayerSettings`]), with one
//! difference: the settings file forgives a value that makes no sense with the default, but a
//! manifest drops it. A mistyped lock must not lock its setting to whatever it was.

use std::collections::BTreeMap;

use crate::settings::{
    ButtonLayout, CameraSmoothing, DpadStyle, FilterMode, HudCorner, HudMode, KEY_CODE,
    MenuLanguage, PadLayout, PlayerSettings, PortraitPosition, ScaleMode, SettingText, TapDashMode,
    ThemeMode, UiSize, VsyncMode, is_plain_file_name, parse_flag,
};

/// What kind of value a setting takes.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// On or off.
    Flag,
    /// A whole number, clamped into the setting's range.
    Count,
    /// A keyboard binding, `100..=355`.
    KeyCode,
    /// A number, clamped into the setting's range.
    Decimal,
    /// One of a few words: whether the text is one.
    Word(fn(&str) -> bool),
    /// An interface size: a word or a factor.
    UiScale,
    /// `builtin` or `file:<name>`.
    SoundFont,
}

/// Whether `text` names a value of `T`.
fn names<T: SettingText>(text: &str) -> bool {
    T::from_text(text).is_some()
}

/// Every setting a manifest may name, in the order of [`PlayerSettings`].
const SETTINGS: &[(&str, Kind)] = &[
    ("pad_layout", Kind::Word(names::<PadLayout>)),
    ("dpad_style", Kind::Word(names::<DpadStyle>)),
    ("pad_opacity", Kind::Decimal),
    ("pad_scale", Kind::Decimal),
    ("left_handed", Kind::Flag),
    ("button_layout", Kind::Word(names::<ButtonLayout>)),
    ("haptics", Kind::Flag),
    ("pad_confirm_cancel_swap", Kind::Flag),
    ("key_confirm", Kind::KeyCode),
    ("key_cancel", Kind::KeyCode),
    ("key_sub", Kind::KeyCode),
    ("tap_assist", Kind::Flag),
    ("tap_to_walk", Kind::Flag),
    ("tap_to_interact", Kind::Flag),
    ("long_press_ms", Kind::Count),
    ("two_finger_cancel", Kind::Flag),
    ("tap_dash_mode", Kind::Word(names::<TapDashMode>)),
    ("quick_bar", Kind::Flag),
    ("probe_taps", Kind::Flag),
    ("swipe_step_mm", Kind::Decimal),
    ("margin_taps", Kind::Flag),
    ("scale_mode", Kind::Word(names::<ScaleMode>)),
    ("filter_mode", Kind::Word(names::<FilterMode>)),
    ("hud_mode", Kind::Word(names::<HudMode>)),
    ("hud_corner", Kind::Word(names::<HudCorner>)),
    ("extend_map", Kind::Flag),
    ("frame_interpolation", Kind::Flag),
    ("subpixel_scrolling", Kind::Flag),
    ("camera_smoothing", Kind::Word(names::<CameraSmoothing>)),
    ("ui_scale", Kind::UiScale),
    ("theme_mode", Kind::Word(names::<ThemeMode>)),
    ("menu_language", Kind::Word(names::<MenuLanguage>)),
    ("portrait_position", Kind::Word(names::<PortraitPosition>)),
    ("vsync_mode", Kind::Word(names::<VsyncMode>)),
    ("master_volume", Kind::Count),
    ("bgm_volume", Kind::Count),
    ("se_volume", Kind::Count),
    ("ui_sounds", Kind::Flag),
    ("soundfont", Kind::SoundFont),
    ("developer_options", Kind::Flag),
    ("no_clip", Kind::Flag),
    ("fast_forward_speed", Kind::Count),
    ("show_collision", Kind::Flag),
    ("show_event_ids", Kind::Flag),
    ("auto_check_updates", Kind::Flag),
];

/// The keys of the settings a manifest may default, lock, show or hide.
pub fn setting_keys() -> impl Iterator<Item = &'static str> {
    SETTINGS.iter().map(|&(key, _)| key)
}

fn find(key: &str) -> Option<(&'static str, Kind)> {
    SETTINGS.iter().copied().find(|&(name, _)| name == key)
}

/// `text` as an on / off switch, in the spellings of the settings file; `None` for anything else.
pub(super) fn flag(text: &str) -> Option<bool> {
    let read = parse_flag(text, false);
    (read == parse_flag(text, true)).then_some(read)
}

/// `text` as a finite number (TOML's `_` separators allowed), held within a billion either way.
fn number(text: &str) -> Option<f64> {
    let number: f64 = text.replace('_', "").parse().ok()?;
    number.is_finite().then(|| number.clamp(-1e9, 1e9))
}

impl Kind {
    /// `text` as the settings file's reader takes it; `None` when it makes no sense.
    fn accept(self, text: &str) -> Option<String> {
        let kept = |valid: bool| valid.then(|| text.to_owned());
        match self {
            Self::Flag => flag(text).map(|on| u8::from(on).to_string()),
            Self::Count => number(text).map(|n| format!("{:.0}", n.round())),
            Self::KeyCode => number(text)
                .filter(|n| {
                    n.fract() == 0.0
                        && *n >= f64::from(*KEY_CODE.start())
                        && *n <= f64::from(*KEY_CODE.end())
                })
                .map(|n| format!("{n:.0}")),
            Self::Decimal => number(text).map(|n| n.to_string()),
            Self::Word(valid) => kept(valid(text)),
            Self::UiScale => kept(UiSize::from_text(text).is_some()),
            Self::SoundFont => kept(
                text == "builtin" || text.strip_prefix("file:").is_some_and(is_plain_file_name),
            ),
        }
    }
}

/// `value` of the setting `key` as the settings file writes it; `None` for a key that is no
/// setting or a value that makes no sense.
fn canonical(key: &str, value: &str) -> Option<(&'static str, String)> {
    let (key, kind) = find(key)?;
    let accepted = kind.accept(value.trim())?;
    // A switch is written as accepted. (The file leaves some switches out when they are on.)
    if matches!(kind, Kind::Flag) {
        return Some((key, accepted));
    }
    let base = PlayerSettings::default();
    let mut settings = base.clone();
    settings.apply_key(&base, key, &accepted);
    let written = settings
        .to_text()
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        .map(str::to_owned)?;
    Some((key, written))
}

/// Values of settings, each checked when it is put in and held as the settings file writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingValues(BTreeMap<&'static str, String>);

impl SettingValues {
    /// Sets `key` to `value`. False, with nothing changed, for a key that is no setting
    /// ([`setting_keys`]) or a value that makes no sense; a number out of range is clamped.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        match canonical(key, value) {
            Some((key, value)) => {
                self.0.insert(key, value);
                true
            }
            None => false,
        }
    }

    /// The value of `key` as the settings file writes it (a switch is `1` or `0`).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Takes `key` out.
    pub fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }

    /// Whether there is no value at all.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The keys and values, by key.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.0.iter().map(|(&key, value)| (key, value.as_str()))
    }

    /// Puts `other`'s values over these.
    pub(super) fn overlay(&mut self, other: &Self) {
        self.0
            .extend(other.0.iter().map(|(&key, value)| (key, value.clone())));
    }

    /// Writes every value into `settings`.
    pub(super) fn apply_to(&self, settings: &mut PlayerSettings) {
        // Every value is checked, so the base a senseless one would fall back to is never read.
        let base = PlayerSettings::default();
        for (key, value) in self.iter() {
            settings.apply_key(&base, key, value);
        }
    }

    /// The `key = value` line of each, as TOML.
    pub(super) fn toml_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.iter().map(|(key, value)| {
            let literal = match find(key).map(|(_, kind)| kind) {
                Some(Kind::Flag) => (value == "1").to_string(),
                Some(Kind::Count | Kind::KeyCode | Kind::Decimal | Kind::UiScale) => {
                    value.to_owned()
                }
                Some(Kind::Word(_) | Kind::SoundFont) | None => super::toml::quote(value),
            };
            format!("{key} = {literal}")
        })
    }
}
