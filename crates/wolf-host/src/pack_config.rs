//! `easywolf.toml`, the creator's manifest of a packaged game: which settings a player sees, what
//! they start with, what is forced, and how the desktop window starts. The game only reads it;
//! what the player sets stays in `settings.ini` ([`crate::settings`]).
//!
//! ```
//! use wolf_host::pack_config::{PackConfig, TargetPlatform};
//!
//! let config = PackConfig::parse("preset = \"minimal\"\n[defaults]\nmaster_volume = 80\n");
//! let policy = config.resolve(TargetPlatform::Desktop);
//! let settings = policy.resolve_settings(Some("no_clip=1\nbgm_volume=40\n"));
//! assert_eq!((settings.master_volume, settings.bgm_volume), (80, 40));
//! assert!(!settings.no_clip && !policy.is_setting_visible("no_clip"));
//! ```
//!
//! Besides the settings, a manifest carries the product's branding (`[branding]` and
//! `[[branding.links]]`), the Android build's features (`[platform.android.features]`), the
//! desktop and web focus and exit behaviour (`[runtime]`) and the on-screen controls' layout
//! (`[controls.touch_layout]`); [`SettingsPolicy`] hands them out resolved.
//!
//! Reading never fails: unknown tables, keys and setting names are ignored, and so is a value
//! that makes no sense. A manifest that names no preset is `commercial`; a game with no manifest
//! is `full` ([`PackConfig::default`]), which changes nothing.

mod branding;
mod controls;
mod policy;
mod toml;
mod values;

use std::fmt;

use wolf_core::KeyRequirements;

use branding::LinkDrafts;

pub use branding::{
    AndroidFeaturesConfig, AndroidFeaturesPolicy, AndroidOrientation, BrandingConfig, CreatorLink,
    MAX_LINK_LABEL_CHARS, MAX_LINKS, MAX_SAVE_FOLDER_CHARS, MAX_SPLASH_MS, RgbColor,
    RuntimeBehaviorConfig, RuntimeBehaviorPolicy, SplashConfig, sanitize_save_folder,
    sanitize_splash_path, validate_package_id,
};
pub use controls::{
    ActionLabels, ButtonArrangement, ControlMode, ControlsConfig, ControlsPolicy, KeyTarget,
    MAX_LABEL_CHARS, MAX_QUICK_BAR_KEYS, MAX_TOUCH_OFFSET, PadButtonLayout, TouchLayoutConfig,
    TouchLayoutOverrides, parse_dik_name,
};
pub use policy::SettingsPolicy;
pub use values::{SettingValues, setting_keys};

/// The manifest's file name.
pub const PACK_CONFIG_FILE: &str = "easywolf.toml";
/// The version of the manifest's format this build writes.
pub const PACK_CONFIG_SCHEMA: u32 = 1;
/// The factors a fixed window scale is held within.
const SCALE_RANGE: (u32, u32) = (1, 4);

/// A ready-made set of choices a manifest starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PackPreset {
    /// Everything, as an unpackaged game has it.
    #[default]
    Full,
    /// The player's settings, without the developer and emulator ones.
    Commercial,
    /// Sound and display (on a touch screen, sound and the pad).
    Minimal,
    /// No settings at all.
    Kiosk,
}

impl PackPreset {
    /// Every preset, from the most open to the most closed.
    pub const ALL: [Self; 4] = [Self::Full, Self::Commercial, Self::Minimal, Self::Kiosk];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Commercial => "commercial",
            Self::Minimal => "minimal",
            Self::Kiosk => "kiosk",
        }
    }

    /// The preset `name` spells, in any letter case.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|preset| preset.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// A platform a policy is resolved for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    /// Windows, Linux and macOS.
    Desktop,
    /// Android.
    Android,
    /// The browser.
    Web,
}

impl TargetPlatform {
    /// Every platform, in the order a manifest is written.
    pub const ALL: [Self; 3] = [Self::Desktop, Self::Android, Self::Web];

    /// The manifest's spelling, as in `[platform.<name>.ui]`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Android => "android",
            Self::Web => "web",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// The size the desktop window starts at, in multiples of the game's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowScale {
    /// The player's own default for the screen.
    #[default]
    Auto,
    /// This multiple, `1..=4` (read it with [`Self::factor`]).
    Fixed(u32),
}

impl WindowScale {
    /// The fixed scale of `factor`, clamped to `1..=4`.
    pub fn fixed(factor: u32) -> Self {
        Self::Fixed(factor.clamp(SCALE_RANGE.0, SCALE_RANGE.1))
    }

    /// The multiple, within `1..=4`; `None` for [`Self::Auto`].
    pub fn factor(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::Fixed(factor) => Some(factor.clamp(SCALE_RANGE.0, SCALE_RANGE.1)),
        }
    }

    /// `auto`, or a whole number (clamped).
    fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        let number: i64 = text.parse().ok()?;
        let held = number.clamp(i64::from(SCALE_RANGE.0), i64::from(SCALE_RANGE.1));
        u32::try_from(held).ok().map(Self::Fixed)
    }
}

/// `[platform.desktop.window]`: how the desktop window starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopWindowConfig {
    /// Starts in borderless fullscreen. Default off.
    pub fullscreen: bool,
    /// The starting size. Default [`WindowScale::Auto`].
    pub window_scale: WindowScale,
    /// The player may resize the window. Default on.
    pub resizable: bool,
    /// `Alt+Enter` and the window scale key work. Default on.
    pub allow_fullscreen_toggle: bool,
}

impl Default for DesktopWindowConfig {
    fn default() -> Self {
        Self {
            fullscreen: false,
            window_scale: WindowScale::Auto,
            resizable: true,
            allow_fullscreen_toggle: true,
        }
    }
}

impl DesktopWindowConfig {
    fn apply(&mut self, key: &str, text: &str) {
        let slot = match key {
            "fullscreen" => &mut self.fullscreen,
            "resizable" => &mut self.resizable,
            "allow_fullscreen_toggle" => &mut self.allow_fullscreen_toggle,
            "window_scale" => {
                self.window_scale = WindowScale::from_text(text).unwrap_or(self.window_scale);
                return;
            }
            _ => return,
        };
        *slot = values::flag(text).unwrap_or(*slot);
    }

    fn toml_lines(self) -> Vec<String> {
        let scale = self
            .window_scale
            .factor()
            .map_or_else(|| toml::quote("auto"), |factor| factor.to_string());
        vec![
            format!("fullscreen = {}", self.fullscreen),
            format!("window_scale = {scale}"),
            format!("resizable = {}", self.resizable),
            format!("allow_fullscreen_toggle = {}", self.allow_fullscreen_toggle),
        ]
    }
}

/// A `[ui]` table: what it does not say is `None`, and left to the layer below.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiOverrides {
    /// The Settings modal and its shortcuts.
    pub settings_menu: Option<bool>,
    /// The Quick Actions edge pill.
    pub quick_bar: Option<bool>,
    /// "Save anywhere": its panel, key and button.
    pub save_anywhere: Option<bool>,
    /// The message history: its panel, key and button.
    pub message_history: Option<bool>,
    /// The diagnostic HUD, `F3` and the Diagnostic Panel.
    pub dev_hud: Option<bool>,
    /// "Return to Library" in Settings.
    pub show_return_to_library: Option<bool>,
    /// "Check for Updates" and the automatic check's switch.
    pub show_update_check: Option<bool>,
    /// The `SoundFont` picker.
    pub show_soundfont_picker: Option<bool>,
    /// The only settings Settings shows. An empty list shows none.
    pub visible_settings: Option<Vec<String>>,
    /// Settings taken out of the preset's list, when there is no `visible_settings`.
    pub hidden_settings: Option<Vec<String>>,
}

impl UiOverrides {
    fn switches(&self) -> [(&'static str, Option<bool>); 8] {
        [
            ("settings_menu", self.settings_menu),
            ("quick_bar", self.quick_bar),
            ("save_anywhere", self.save_anywhere),
            ("message_history", self.message_history),
            ("dev_hud", self.dev_hud),
            ("show_return_to_library", self.show_return_to_library),
            ("show_update_check", self.show_update_check),
            ("show_soundfont_picker", self.show_soundfont_picker),
        ]
    }

    fn apply(&mut self, key: &str, value: &toml::Value) {
        let slot = match key {
            "settings_menu" => &mut self.settings_menu,
            "quick_bar" => &mut self.quick_bar,
            "save_anywhere" => &mut self.save_anywhere,
            "message_history" => &mut self.message_history,
            "dev_hud" => &mut self.dev_hud,
            "show_return_to_library" => &mut self.show_return_to_library,
            "show_update_check" => &mut self.show_update_check,
            "show_soundfont_picker" => &mut self.show_soundfont_picker,
            "visible_settings" => {
                self.visible_settings = value.strings().or(self.visible_settings.take());
                return;
            }
            "hidden_settings" => {
                self.hidden_settings = value.strings().or(self.hidden_settings.take());
                return;
            }
            _ => return,
        };
        *slot = value.scalar().and_then(values::flag).or(*slot);
    }

    fn toml_lines(&self) -> Vec<String> {
        let switches = self
            .switches()
            .into_iter()
            .filter_map(|(key, on)| on.map(|on| format!("{key} = {on}")));
        let lists = [
            ("visible_settings", &self.visible_settings),
            ("hidden_settings", &self.hidden_settings),
        ]
        .into_iter()
        .filter_map(|(key, list)| {
            let items: Vec<String> = list.as_ref()?.iter().map(|k| toml::quote(k)).collect();
            Some(format!("{key} = [{}]", items.join(", ")))
        });
        switches.chain(lists).collect()
    }
}

/// The `ui`, `defaults`, `locked` and `controls` tables of the manifest's base or of one platform.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigLayer {
    /// `[ui]`.
    pub ui: UiOverrides,
    /// `[defaults]`: what a new player starts with.
    pub defaults: SettingValues,
    /// `[locked]`: what is forced.
    pub locked: SettingValues,
    /// `[controls]`, `[controls.labels]` and `[controls.keys]`.
    pub controls: ControlsConfig,
}

impl ConfigLayer {
    fn apply(&mut self, table: &str, key: &str, value: &toml::Value) {
        let values = match table {
            "ui" => return self.ui.apply(key, value),
            "defaults" => &mut self.defaults,
            "locked" => &mut self.locked,
            "controls" => return self.controls.apply(None, key, value),
            _ => return,
        };
        if let Some(text) = value.scalar() {
            values.set(key, text);
        }
    }
}

/// Adds the table `name` and its lines to `out`, unless it has none.
fn push_table(out: &mut String, name: &str, lines: impl IntoIterator<Item = String>) {
    let mut lines = lines.into_iter().peekable();
    if lines.peek().is_none() {
        return;
    }
    out.push_str(&format!("\n[{name}]\n"));
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
}

fn push_layer(out: &mut String, prefix: &str, layer: &ConfigLayer) {
    push_table(out, &format!("{prefix}ui"), layer.ui.toml_lines());
    push_table(
        out,
        &format!("{prefix}defaults"),
        layer.defaults.toml_lines(),
    );
    push_table(out, &format!("{prefix}locked"), layer.locked.toml_lines());
    let controls = &layer.controls;
    push_table(out, &format!("{prefix}controls"), controls.toml_lines());
    push_table(
        out,
        &format!("{prefix}controls.labels"),
        controls.label_lines(),
    );
    push_table(out, &format!("{prefix}controls.keys"), controls.key_lines());
    push_table(
        out,
        &format!("{prefix}controls.touch_layout"),
        controls.touch_layout_lines(),
    );
}

/// Adds an element `[[name]]` to `out` for each of `tables`' line lists.
fn push_array_tables(out: &mut String, name: &str, tables: impl IntoIterator<Item = Vec<String>>) {
    for lines in tables {
        out.push_str(&format!("\n[[{name}]]\n"));
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
    }
}

/// Something in a manifest that will not do what it seems to, found when packing
/// ([`PackConfig::validate`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackWarning {
    /// On Android the pad is locked off and tap-to-walk starts off, for a game that reads keys
    /// or pad buttons: a touch player may be unable to play.
    TouchSoftlock,
    /// There is a `visible_settings` list, but no settings menu to show it.
    VisibleSettingsIgnored {
        /// Where.
        platform: TargetPlatform,
    },
    /// `hud_mode` is locked to a HUD, but `dev_hud` is off, which forces it off.
    HudModeForcedOff {
        /// Where.
        platform: TargetPlatform,
        /// The locked mode that has no effect.
        hud_mode: String,
    },
}

impl PackWarning {
    /// The platform the warning is about.
    pub fn platform(&self) -> TargetPlatform {
        match self {
            Self::TouchSoftlock => TargetPlatform::Android,
            Self::VisibleSettingsIgnored { platform } | Self::HudModeForcedOff { platform, .. } => {
                *platform
            }
        }
    }
}

impl fmt::Display for PackWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.platform().name())?;
        match self {
            Self::TouchSoftlock => f.write_str(
                "pad_layout is locked to \"off\" and tap_to_walk is off, but the game reads keys \
                 or pad buttons; touch players may be unable to play",
            ),
            Self::VisibleSettingsIgnored { .. } => {
                f.write_str("settings_menu is off, so visible_settings has no effect")
            }
            Self::HudModeForcedOff { hud_mode, .. } => write!(
                f,
                "dev_hud is off, which forces hud_mode to \"off\"; the locked \"{hud_mode}\" has \
                 no effect"
            ),
        }
    }
}

/// A manifest as written. [`Self::resolve`] says what it comes to on a platform.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackConfig {
    /// `preset`.
    pub preset: PackPreset,
    /// `[ui]`, `[defaults]`, `[locked]` and `[controls]`.
    pub base: ConfigLayer,
    /// `[platform.desktop.*]`, over the base on Windows, Linux and macOS.
    pub desktop: ConfigLayer,
    /// `[platform.android.*]`.
    pub android: ConfigLayer,
    /// `[platform.web.*]`.
    pub web: ConfigLayer,
    /// `[platform.desktop.window]`.
    pub window: DesktopWindowConfig,
    /// `[branding]` and `[[branding.links]]`.
    pub branding: BrandingConfig,
    /// `[platform.android.features]`.
    pub android_features: AndroidFeaturesConfig,
    /// `[runtime]`.
    pub runtime: RuntimeBehaviorConfig,
}

impl PackConfig {
    /// A manifest that says `preset` and nothing else.
    pub fn from_preset(preset: PackPreset) -> Self {
        Self {
            preset,
            ..Self::default()
        }
    }

    /// The manifest in `text`. One that names no preset is `commercial`.
    pub fn parse(text: &str) -> Self {
        let mut config = Self::from_preset(PackPreset::Commercial);
        let mut links = LinkDrafts::default();
        for entry in toml::parse(text) {
            let path: Vec<&str> = entry.path.iter().map(String::as_str).collect();
            match *path {
                ["branding", "links", index, key] => links.set(index, key, &entry.value),
                _ => config.apply(&path, &entry.value),
            }
        }
        config.branding.links = links.finish();
        config
    }

    fn apply(&mut self, path: &[&str], value: &toml::Value) {
        match *path {
            ["preset"] => {
                let named = value.scalar().and_then(PackPreset::from_name);
                self.preset = named.unwrap_or(self.preset);
            }
            ["platform", "desktop", "window", key] => {
                if let Some(text) = value.scalar() {
                    self.window.apply(key, text);
                }
            }
            ["platform", "android", "features", key] => self.android_features.apply(key, value),
            ["platform", platform, "controls", sub, key] => {
                if let Some(platform) = TargetPlatform::from_name(platform) {
                    (self.layer_mut(platform).controls).apply(Some(sub), key, value);
                }
            }
            ["platform", platform, table, key] => {
                if let Some(platform) = TargetPlatform::from_name(platform) {
                    self.layer_mut(platform).apply(table, key, value);
                }
            }
            ["controls", sub, key] => self.base.controls.apply(Some(sub), key, value),
            ["branding", key] => self.branding.apply(key, value),
            ["runtime", key] => self.runtime.apply(key, value),
            [table, key] => self.base.apply(table, key, value),
            _ => {}
        }
    }

    /// The manifest as text, the same for the same manifest. Only what it says is written (the
    /// window table only when it differs from the default), and [`Self::parse`] reads it back
    /// as it is. Comments and what reading ignored are not kept.
    pub fn to_toml(&self) -> String {
        let mut out = format!(
            "schema = {PACK_CONFIG_SCHEMA}\npreset = {}\n",
            toml::quote(self.preset.name())
        );
        push_layer(&mut out, "", &self.base);
        push_table(&mut out, "branding", self.branding.toml_lines());
        push_array_tables(&mut out, "branding.links", self.branding.link_tables());
        push_table(&mut out, "runtime", self.runtime.toml_lines());
        if self.window != DesktopWindowConfig::default() {
            push_table(
                &mut out,
                "platform.desktop.window",
                self.window.toml_lines(),
            );
        }
        for platform in TargetPlatform::ALL {
            let prefix = format!("platform.{}.", platform.name());
            push_layer(&mut out, &prefix, self.layer(platform));
            if platform == TargetPlatform::Android {
                push_table(
                    &mut out,
                    "platform.android.features",
                    self.android_features.toml_lines(),
                );
            }
        }
        out
    }

    /// The tables of `platform`.
    pub fn layer(&self, platform: TargetPlatform) -> &ConfigLayer {
        match platform {
            TargetPlatform::Desktop => &self.desktop,
            TargetPlatform::Android => &self.android,
            TargetPlatform::Web => &self.web,
        }
    }

    /// The tables of `platform`, to edit.
    pub fn layer_mut(&mut self, platform: TargetPlatform) -> &mut ConfigLayer {
        match platform {
            TargetPlatform::Desktop => &mut self.desktop,
            TargetPlatform::Android => &mut self.android,
            TargetPlatform::Web => &mut self.web,
        }
    }

    /// The `visible_settings` list in force on `platform`: its own, else the base's.
    fn visible_settings(&self, platform: TargetPlatform) -> Option<&[String]> {
        (self.layer(platform).ui.visible_settings.as_ref())
            .or(self.base.ui.visible_settings.as_ref())
            .map(Vec::as_slice)
    }

    /// What the manifest comes to on `platform`.
    pub fn resolve(&self, platform: TargetPlatform) -> SettingsPolicy {
        SettingsPolicy::resolve(self, platform)
    }

    /// What will not do what it seems to, on every platform ([`PackWarning::platform`] says
    /// which). `key_requirements` is what the game reads; `None` when it was not scanned, which
    /// counts as reading the basic keys.
    pub fn validate(&self, key_requirements: Option<KeyRequirements>) -> Vec<PackWarning> {
        let reads = key_requirements.unwrap_or_default();
        let mut warnings = Vec::new();
        for platform in TargetPlatform::ALL {
            let policy = self.resolve(platform);
            if platform == TargetPlatform::Android && is_touch_softlock(&policy, reads) {
                warnings.push(PackWarning::TouchSoftlock);
            }
            let listed = self
                .visible_settings(platform)
                .is_some_and(|list| !list.is_empty());
            if listed && !policy.settings_menu_enabled() {
                warnings.push(PackWarning::VisibleSettingsIgnored { platform });
            }
            let layer = self.layer(platform);
            let locked_hud = (layer.locked.get("hud_mode")).or(self.base.locked.get("hud_mode"));
            if let Some(hud_mode) = locked_hud.filter(|&mode| mode != "off")
                && !policy.dev_hud_enabled()
            {
                warnings.push(PackWarning::HudModeForcedOff {
                    platform,
                    hud_mode: hud_mode.to_owned(),
                });
            }
        }
        warnings
    }
}

/// Whether a touch player of `policy` has neither a pad nor tap-to-walk, in a game that is not
/// played with the mouse alone. A creator who chose the touch-only or the mouse paradigm
/// ([`ControlMode`]) has meant it.
fn is_touch_softlock(policy: &SettingsPolicy, reads: KeyRequirements) -> bool {
    let chosen = matches!(
        policy.controls().mode(),
        Some(ControlMode::TouchOnly | ControlMode::MouseDirect)
    );
    let buttons = reads.confirm
        || reads.cancel
        || reads.sub
        || reads.button_4
        || reads.extended_buttons
        || reads.keyboard;
    let mouse_only = reads.mouse && !buttons;
    !chosen
        && policy.locked_value("pad_layout") == Some("off")
        && !policy.resolve_settings(None).tap_to_walk
        && !mouse_only
}

#[cfg(test)]
mod branding_tests;
#[cfg(test)]
mod controls_tests;
#[cfg(test)]
mod tests;
