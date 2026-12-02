// crates/wolf-host/src/pack_config/branding.rs
//! The Phase 3 tables of a manifest that are about the shipped product rather than the settings:
//! `[branding]` and `[[branding.links]]` (accent colour, window title, store metadata, splash,
//! creator links), `[platform.android.features]` (permissions and orientation) and `[runtime]`
//! (focus and exit behaviour), and what they resolve to.
//!
//! Like the rest of the manifest they read forgivingly: a value that makes no sense (a colour
//! that is not `#RRGGBB`, a link that is not `http(s)`, a folder name with a separator in it) is
//! dropped, never repaired by guessing, and what a table already said stays.

use std::collections::BTreeMap;

use super::{PackPreset, toml, values};

/// The most creator links a manifest keeps.
pub const MAX_LINKS: usize = 8;
/// The longest a link label is, in characters.
pub const MAX_LINK_LABEL_CHARS: usize = 32;
/// The longest the save folder's name is, in characters.
pub const MAX_SAVE_FOLDER_CHARS: usize = 64;
/// The longest a splash is held, in milliseconds.
pub const MAX_SPLASH_MS: u32 = 5000;

/// An opaque colour, `#RRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RgbColor {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl RgbColor {
    /// The foreground on a light accent, and the default splash background: `#08090c`.
    pub const DARK_FOREGROUND: Self = Self::new(0x08, 0x09, 0x0c);
    /// The foreground on a dark accent: `#f8fafc`.
    pub const LIGHT_FOREGROUND: Self = Self::new(0xf8, 0xfa, 0xfc);

    /// The colour of these channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `#RRGGBB` (the digits in either case, surrounding blanks allowed); `None` for any other
    /// spelling: no short `#RGB`, no alpha, no name.
    pub fn parse_hex(text: &str) -> Option<Self> {
        let digits = text.trim().strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok();
        Some(Self::new(channel(0)?, channel(2)?, channel(4)?))
    }

    /// `#rrggbb`, in lower case.
    pub fn to_hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// The WCAG 2.1 relative luminance, `0.0` (black) to `1.0` (white).
    pub fn relative_luminance(&self) -> f64 {
        let linear = |channel: u8| {
            let c = f64::from(channel) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// The WCAG 2.1 contrast ratio against `other`, `1.0` to `21.0`.
    pub fn contrast_ratio(&self, other: &Self) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The colour text on this one is drawn in: [`Self::DARK_FOREGROUND`] on a light colour,
    /// [`Self::LIGHT_FOREGROUND`] on a dark one, whichever contrasts more.
    pub fn contrast_foreground(&self) -> Self {
        let dark = self.contrast_ratio(&Self::DARK_FOREGROUND);
        let light = self.contrast_ratio(&Self::LIGHT_FOREGROUND);
        if dark >= light {
            Self::DARK_FOREGROUND
        } else {
            Self::LIGHT_FOREGROUND
        }
    }
}

/// `text` on one line: control characters (line breaks too) become blanks, the ends are trimmed;
/// `None` when nothing is left.
fn clean_text(text: &str) -> Option<String> {
    let line: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// A web link of the creator (`[[branding.links]]`), shown in Settings and the web footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorLink {
    /// What the link is called, at most [`MAX_LINK_LABEL_CHARS`] characters.
    pub label: String,
    /// Where it goes: `https://` or `http://`, with no blank or control character in it.
    pub url: String,
}

impl CreatorLink {
    /// The link of `label` and `url`, each checked ([`Self::sanitize_label`],
    /// [`Self::sanitize_url`]); `None` when either comes to nothing.
    pub fn new(label: &str, url: &str) -> Option<Self> {
        Some(Self {
            label: Self::sanitize_label(label)?,
            url: Self::sanitize_url(url)?,
        })
    }

    /// `text` as a label: control characters dropped, trimmed, cut to [`MAX_LINK_LABEL_CHARS`]
    /// characters; `None` when nothing is left.
    pub fn sanitize_label(text: &str) -> Option<String> {
        let clean: String = text.chars().filter(|ch| !ch.is_control()).collect();
        let cut: String = clean.trim().chars().take(MAX_LINK_LABEL_CHARS).collect();
        let cut = cut.trim();
        (!cut.is_empty()).then(|| cut.to_owned())
    }

    /// `text` as an address: trimmed, `https://` or `http://` (in any letter case) and something
    /// after it, and no blank or control character; `None` for anything else (`javascript:`,
    /// `file:`, `intent:`, a bare host).
    pub fn sanitize_url(text: &str) -> Option<String> {
        let url = text.trim();
        let scheme_len = ["https://", "http://"].into_iter().find_map(|scheme| {
            let head = url.get(..scheme.len())?;
            head.eq_ignore_ascii_case(scheme).then_some(scheme.len())
        })?;
        let plain =
            url.len() > scheme_len && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control());
        plain.then(|| url.to_owned())
    }
}

/// Collects the keys of the elements of `[[branding.links]]`, which come one at a time, and
/// keeps the elements that are valid, in order.
#[derive(Debug, Default)]
pub(super) struct LinkDrafts(BTreeMap<usize, (Option<String>, Option<String>)>);

impl LinkDrafts {
    /// `key = value` of the element numbered `index`.
    pub(super) fn set(&mut self, index: &str, key: &str, value: &toml::Value) {
        let (Ok(index), Some(text)) = (index.parse::<usize>(), value.scalar()) else {
            return;
        };
        let draft = self.0.entry(index).or_default();
        match key {
            "label" => draft.0 = Some(text.to_owned()),
            "url" => draft.1 = Some(text.to_owned()),
            _ => {}
        }
    }

    /// The valid links, at most [`MAX_LINKS`].
    pub(super) fn finish(self) -> Vec<CreatorLink> {
        self.0
            .into_values()
            .filter_map(|(label, url)| CreatorLink::new(&label?, &url?))
            .take(MAX_LINKS)
            .collect()
    }
}

/// `path` as a path inside the game's folder, written with `/`: backslashes become `/`, empty and
/// `.` parts go; `None` for an empty path, an absolute one (a leading separator, a drive letter,
/// a `scheme:`), one with a `..` part or a control character.
pub fn sanitize_splash_path(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() || path.chars().any(|ch| ch.is_control() || ch == ':') {
        return None;
    }
    let path = path.replace('\\', "/");
    if path.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Names Windows keeps for devices, which no file or folder may have.
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// `name` as the folder the desktop build keeps its settings and saves in: trimmed, one plain
/// segment of at most [`MAX_SAVE_FOLDER_CHARS`] characters. `None` for an empty name, a path
/// (`/`, `\`, `:`), a `..`, a character no file system takes (`<>"|?*`, control characters), a
/// name ending in a dot, or a device name.
pub fn sanitize_save_folder(name: &str) -> Option<String> {
    let name = name.trim();
    let bad = |ch: char| ch.is_control() || "/\\:<>\"|?*".contains(ch);
    let stem = name.split('.').next().unwrap_or_default();
    let valid = !name.is_empty()
        && name.chars().count() <= MAX_SAVE_FOLDER_CHARS
        && !name.contains("..")
        && !name.ends_with('.')
        && name != "."
        && !name.chars().any(bad)
        && !RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem));
    valid.then(|| name.to_owned())
}

/// Whether `id` is an Android application id: at least two segments split by `.`, each an ASCII
/// letter followed by letters, digits and `_`.
pub fn validate_package_id(id: &str) -> bool {
    let segment = |part: &str| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    };
    id.contains('.') && id.split('.').all(segment)
}

/// The loading splash of the web player and the boot splash of the other platforms.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SplashConfig {
    /// The image, a path inside the game's folder ([`sanitize_splash_path`]).
    pub image: Option<String>,
    /// The background colour; [`Self::DEFAULT_BACKGROUND`] when `None`.
    pub background: Option<RgbColor>,
    /// How long the splash is held at least, in milliseconds, `0..=5000`; none when `None`.
    pub duration_ms: Option<u32>,
}

impl SplashConfig {
    /// The background of a splash that names none.
    pub const DEFAULT_BACKGROUND: RgbColor = RgbColor::DARK_FOREGROUND;

    /// [`sanitize_splash_path`].
    pub fn sanitize_image(path: &str) -> Option<String> {
        sanitize_splash_path(path)
    }

    /// The background in force.
    pub fn background_or_default(&self) -> RgbColor {
        self.background.unwrap_or(Self::DEFAULT_BACKGROUND)
    }

    /// The shortest time the splash shows, in milliseconds, within `0..=5000`; `0` when none is
    /// set.
    pub fn duration_or_default(&self) -> u32 {
        self.duration_ms.unwrap_or(0).min(MAX_SPLASH_MS)
    }

    /// `key = text` of `[branding]`, for the three splash keys.
    fn apply(&mut self, key: &str, text: &str) {
        match key {
            "splash_image" => {
                self.image = sanitize_splash_path(text).or(self.image.take());
            }
            "splash_background" => {
                self.background = RgbColor::parse_hex(text).or(self.background);
            }
            "splash_duration_ms" => {
                let read = text.replace('_', "").trim().parse::<i64>().ok();
                let held = read.map(|ms| ms.clamp(0, i64::from(MAX_SPLASH_MS)));
                self.duration_ms = held
                    .and_then(|ms| u32::try_from(ms).ok())
                    .or(self.duration_ms);
            }
            _ => {}
        }
    }

    /// This splash with every field checked again.
    fn sanitized(&self) -> Self {
        Self {
            image: self.image.as_deref().and_then(sanitize_splash_path),
            background: self.background,
            duration_ms: self.duration_ms.map(|ms| ms.min(MAX_SPLASH_MS)),
        }
    }
}

/// `[branding]` and its `[[branding.links]]`: what the creator calls the game and how it looks.
/// Everything is optional; what is not said is `None` and left to the engine's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrandingConfig {
    /// `accent_color`: themes the interface and the web `theme_color`.
    pub accent_color: Option<RgbColor>,
    /// `window_title`: the desktop window, the web page and the APK's label.
    pub window_title: Option<String>,
    /// `save_folder`: the desktop folder for settings and saves ([`sanitize_save_folder`]).
    pub save_folder: Option<String>,
    /// `description`: the web page's description.
    pub description: Option<String>,
    /// `author`: the web page's author.
    pub author: Option<String>,
    /// `package_id`: the Android application id ([`validate_package_id`]).
    pub package_id: Option<String>,
    /// `version`: Android's `versionName`, macOS's `CFBundleShortVersionString`.
    pub version: Option<String>,
    /// `version_code`, `1` or more: Android's `versionCode`, macOS's `CFBundleVersion`.
    pub version_code: Option<u32>,
    /// `show_engine_credit`: whether Settings credits the engine. `None` leaves it to the preset
    /// ([`super::SettingsPolicy::show_engine_credit`]).
    pub show_engine_credit: Option<bool>,
    /// `splash_image`, `splash_background` and `splash_duration_ms`.
    pub splash: SplashConfig,
    /// `[[branding.links]]`, at most [`MAX_LINKS`].
    pub links: Vec<CreatorLink>,
}

impl BrandingConfig {
    /// [`sanitize_save_folder`].
    pub fn sanitize_save_folder(name: &str) -> Option<String> {
        sanitize_save_folder(name)
    }

    /// [`validate_package_id`].
    pub fn validate_package_id(id: &str) -> bool {
        validate_package_id(id)
    }

    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `key = value` of `[branding]`.
    pub(super) fn apply(&mut self, key: &str, value: &toml::Value) {
        let Some(text) = value.scalar() else {
            return;
        };
        match key {
            "accent_color" => self.accent_color = RgbColor::parse_hex(text).or(self.accent_color),
            "window_title" => self.window_title = clean_text(text).or(self.window_title.take()),
            "save_folder" => {
                self.save_folder = sanitize_save_folder(text).or(self.save_folder.take());
            }
            "description" => self.description = clean_text(text).or(self.description.take()),
            "author" => self.author = clean_text(text).or(self.author.take()),
            "package_id" => {
                let id = Some(text.trim()).filter(|id| validate_package_id(id));
                self.package_id = id.map(str::to_owned).or(self.package_id.take());
            }
            "version" => self.version = clean_text(text).or(self.version.take()),
            "version_code" => {
                let code = text.replace('_', "").trim().parse::<u32>().ok();
                self.version_code = code.filter(|&n| n >= 1).or(self.version_code);
            }
            "show_engine_credit" => {
                self.show_engine_credit = values::flag(text).or(self.show_engine_credit);
            }
            _ => self.splash.apply(key, text),
        }
    }

    /// This branding with every field checked again, for a config built by hand: what reading a
    /// manifest keeps is already so.
    pub(super) fn sanitized(&self) -> Self {
        Self {
            accent_color: self.accent_color,
            window_title: self.window_title.as_deref().and_then(clean_text),
            save_folder: self.save_folder.as_deref().and_then(sanitize_save_folder),
            description: self.description.as_deref().and_then(clean_text),
            author: self.author.as_deref().and_then(clean_text),
            package_id: (self.package_id.as_deref())
                .map(str::trim)
                .filter(|id| validate_package_id(id))
                .map(str::to_owned),
            version: self.version.as_deref().and_then(clean_text),
            version_code: self.version_code.filter(|&n| n >= 1),
            show_engine_credit: self.show_engine_credit,
            splash: self.splash.sanitized(),
            links: (self.links.iter())
                .filter_map(|link| CreatorLink::new(&link.label, &link.url))
                .take(MAX_LINKS)
                .collect(),
        }
    }

    /// The lines of `[branding]`.
    pub(super) fn toml_lines(&self) -> Vec<String> {
        let text = |value: &Option<String>| value.as_deref().map(toml::quote);
        let hex = |color: Option<RgbColor>| color.map(|c| toml::quote(&c.to_hex()));
        let entries: [(&str, Option<String>); 12] = [
            ("accent_color", hex(self.accent_color)),
            ("window_title", text(&self.window_title)),
            ("save_folder", text(&self.save_folder)),
            ("description", text(&self.description)),
            ("author", text(&self.author)),
            ("package_id", text(&self.package_id)),
            ("version", text(&self.version)),
            ("version_code", self.version_code.map(|n| n.to_string())),
            (
                "show_engine_credit",
                self.show_engine_credit.map(|on| on.to_string()),
            ),
            ("splash_image", text(&self.splash.image)),
            ("splash_background", hex(self.splash.background)),
            (
                "splash_duration_ms",
                self.splash.duration_ms.map(|ms| ms.to_string()),
            ),
        ];
        entries
            .into_iter()
            .filter_map(|(key, value)| Some(format!("{key} = {}", value?)))
            .collect()
    }

    /// The lines of each `[[branding.links]]` element.
    pub(super) fn link_tables(&self) -> Vec<Vec<String>> {
        (self.links.iter())
            .map(|link| {
                vec![
                    format!("label = {}", toml::quote(&link.label)),
                    format!("url = {}", toml::quote(&link.url)),
                ]
            })
            .collect()
    }
}

/// The screen orientation of the Android build (`orientation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AndroidOrientation {
    /// Landscape, either way up, by the sensor.
    #[default]
    SensorLandscape,
    /// Landscape, one way.
    Landscape,
    /// Portrait.
    Portrait,
    /// Whatever the sensor says.
    Auto,
}

impl AndroidOrientation {
    /// Every orientation.
    pub const ALL: [Self; 4] = [
        Self::SensorLandscape,
        Self::Landscape,
        Self::Portrait,
        Self::Auto,
    ];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SensorLandscape => "sensor_landscape",
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
            Self::Auto => "auto",
        }
    }

    /// The orientation `name` spells, in any letter case.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|orientation| orientation.name().eq_ignore_ascii_case(name))
    }

    /// The value of `android:screenOrientation` in the Android manifest: `SCREEN_ORIENTATION_`
    /// `SENSOR_LANDSCAPE` 6, `LANDSCAPE` 0, `PORTRAIT` 1, `FULL_SENSOR` 10.
    pub const fn manifest_code(self) -> i32 {
        match self {
            Self::SensorLandscape => 6,
            Self::Landscape => 0,
            Self::Portrait => 1,
            Self::Auto => 10,
        }
    }
}

/// `[platform.android.features]`: what is not said is `None`, and left to the preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AndroidFeaturesConfig {
    /// `internet`: keeps `android.permission.INTERNET`.
    pub internet: Option<bool>,
    /// `vibrate`: keeps `android.permission.VIBRATE`; off also locks `haptics` off.
    pub vibrate: Option<bool>,
    /// `keep_screen_on`: `FLAG_KEEP_SCREEN_ON` while playing.
    pub keep_screen_on: Option<bool>,
    /// `orientation`.
    pub orientation: Option<AndroidOrientation>,
}

impl AndroidFeaturesConfig {
    /// `key = value` of the table.
    pub(super) fn apply(&mut self, key: &str, value: &toml::Value) {
        let Some(text) = value.scalar() else {
            return;
        };
        let flag = values::flag(text);
        match key {
            "internet" => self.internet = flag.or(self.internet),
            "vibrate" => self.vibrate = flag.or(self.vibrate),
            "keep_screen_on" => self.keep_screen_on = flag.or(self.keep_screen_on),
            "orientation" => {
                self.orientation = AndroidOrientation::from_name(text).or(self.orientation);
            }
            _ => {}
        }
    }

    /// What the table comes to under `preset`.
    pub fn resolve(&self, preset: PackPreset) -> AndroidFeaturesPolicy {
        AndroidFeaturesPolicy {
            internet: self.internet.unwrap_or(preset == PackPreset::Full),
            vibrate: self.vibrate.unwrap_or(true),
            keep_screen_on: self.keep_screen_on.unwrap_or(true),
            orientation: self.orientation.unwrap_or_default(),
        }
    }

    /// The lines of the table.
    pub(super) fn toml_lines(&self) -> Vec<String> {
        let flags = [
            ("internet", self.internet),
            ("vibrate", self.vibrate),
            ("keep_screen_on", self.keep_screen_on),
        ];
        let mut lines: Vec<String> = flags
            .into_iter()
            .filter_map(|(key, on)| Some(format!("{key} = {}", on?)))
            .collect();
        if let Some(orientation) = self.orientation {
            lines.push(format!("orientation = {}", toml::quote(orientation.name())));
        }
        lines
    }
}

/// What `[platform.android.features]` comes to ([`super::SettingsPolicy::android_features`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AndroidFeaturesPolicy {
    /// The app may use the network: default on in `full`, off in the other presets.
    pub internet: bool,
    /// The app may vibrate. Default on.
    pub vibrate: bool,
    /// The screen stays on while playing. Default on.
    pub keep_screen_on: bool,
    /// The screen's orientation. Default [`AndroidOrientation::SensorLandscape`].
    pub orientation: AndroidOrientation,
}

/// `[runtime]`: how the desktop window and the web tab behave out of focus and at exit. What is
/// not said is `None`, and left to the preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeBehaviorConfig {
    /// `mute_on_unfocus`: silence while the window or tab is not in focus.
    pub mute_on_unfocus: Option<bool>,
    /// `pause_on_unfocus`: the game stands still while it is not in focus.
    pub pause_on_unfocus: Option<bool>,
    /// `confirm_on_exit`: ask before closing a running game.
    pub confirm_on_exit: Option<bool>,
}

impl RuntimeBehaviorConfig {
    /// `key = value` of `[runtime]`.
    pub(super) fn apply(&mut self, key: &str, value: &toml::Value) {
        let flag = value.scalar().and_then(values::flag);
        match key {
            "mute_on_unfocus" => self.mute_on_unfocus = flag.or(self.mute_on_unfocus),
            "pause_on_unfocus" => self.pause_on_unfocus = flag.or(self.pause_on_unfocus),
            "confirm_on_exit" => self.confirm_on_exit = flag.or(self.confirm_on_exit),
            _ => {}
        }
    }

    /// What the table comes to under `preset`.
    pub fn resolve(&self, preset: PackPreset) -> RuntimeBehaviorPolicy {
        RuntimeBehaviorPolicy {
            mute_on_unfocus: self.mute_on_unfocus.unwrap_or(preset != PackPreset::Full),
            pause_on_unfocus: self.pause_on_unfocus.unwrap_or(false),
            confirm_on_exit: self.confirm_on_exit.unwrap_or(false),
        }
    }

    /// The lines of `[runtime]`.
    pub(super) fn toml_lines(&self) -> Vec<String> {
        [
            ("mute_on_unfocus", self.mute_on_unfocus),
            ("pause_on_unfocus", self.pause_on_unfocus),
            ("confirm_on_exit", self.confirm_on_exit),
        ]
        .into_iter()
        .filter_map(|(key, on)| Some(format!("{key} = {}", on?)))
        .collect()
    }
}

/// What `[runtime]` comes to ([`super::SettingsPolicy::runtime_behavior`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeBehaviorPolicy {
    /// Audio is muted out of focus: default off in `full`, on in the other presets.
    pub mute_on_unfocus: bool,
    /// The game is paused out of focus. Default off.
    pub pause_on_unfocus: bool,
    /// Closing a running game asks first. Default off.
    pub confirm_on_exit: bool,
}
