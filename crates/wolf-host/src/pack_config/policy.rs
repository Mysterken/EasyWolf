//! What a manifest comes to on one platform: the presets, and the [`SettingsPolicy`] a front end
//! asks what to show, what is forced and what a new player starts with.

use std::collections::BTreeSet;

use super::{
    AndroidFeaturesPolicy, BrandingConfig, ControlMode, ControlsPolicy, DesktopWindowConfig,
    PackConfig, PackPreset, RuntimeBehaviorPolicy, SettingValues, TargetPlatform, UiOverrides,
};
use crate::settings::{HudMode, PlayerSettings};

/// What every preset but `full` forces, until the manifest says otherwise.
const PRESET_LOCKS: [(&str, &str); 6] = [
    ("developer_options", "0"),
    ("no_clip", "0"),
    ("show_collision", "0"),
    ("show_event_ids", "0"),
    ("hud_mode", "off"),
    ("auto_check_updates", "0"),
];

const COMMERCIAL_DESKTOP: &[&str] = &[
    "key_confirm",
    "key_cancel",
    "key_sub",
    "pad_confirm_cancel_swap",
    "scale_mode",
    "filter_mode",
    "frame_interpolation",
    "subpixel_scrolling",
    "camera_smoothing",
    "vsync_mode",
    "master_volume",
    "bgm_volume",
    "se_volume",
];
const COMMERCIAL_TOUCH: &[&str] = &[
    "pad_layout",
    "dpad_style",
    "pad_opacity",
    "pad_scale",
    "left_handed",
    "button_layout",
    "haptics",
    "tap_to_walk",
    "tap_to_interact",
    "scale_mode",
    "filter_mode",
    "frame_interpolation",
    "subpixel_scrolling",
    "camera_smoothing",
    "master_volume",
    "bgm_volume",
    "se_volume",
];
const MINIMAL_DESKTOP: &[&str] = &[
    "master_volume",
    "bgm_volume",
    "se_volume",
    "scale_mode",
    "filter_mode",
];
const MINIMAL_TOUCH: &[&str] = &["pad_layout", "master_volume", "bgm_volume", "se_volume"];

/// The switches of `[ui]`, resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UiFlags {
    settings_menu: bool,
    quick_bar: bool,
    save_anywhere: bool,
    message_history: bool,
    dev_hud: bool,
    show_return_to_library: bool,
    show_update_check: bool,
    show_soundfont_picker: bool,
}

impl UiFlags {
    fn of_preset(preset: PackPreset, platform: TargetPlatform) -> Self {
        let full = preset == PackPreset::Full;
        let with_menu = preset != PackPreset::Kiosk;
        Self {
            settings_menu: with_menu,
            quick_bar: full || (with_menu && platform != TargetPlatform::Desktop),
            save_anywhere: full,
            message_history: with_menu,
            dev_hud: full,
            show_return_to_library: full,
            show_update_check: full,
            show_soundfont_picker: full,
        }
    }

    /// Puts what `ui` says over these.
    fn overlay(&mut self, ui: &UiOverrides) {
        for (flag, said) in [
            (&mut self.settings_menu, ui.settings_menu),
            (&mut self.quick_bar, ui.quick_bar),
            (&mut self.save_anywhere, ui.save_anywhere),
            (&mut self.message_history, ui.message_history),
            (&mut self.dev_hud, ui.dev_hud),
            (&mut self.show_return_to_library, ui.show_return_to_library),
            (&mut self.show_update_check, ui.show_update_check),
            (&mut self.show_soundfont_picker, ui.show_soundfont_picker),
        ] {
            *flag = said.unwrap_or(*flag);
        }
    }
}

/// The settings the menu may show.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Visible {
    /// Every one but these, also a row that is no saved setting.
    AllBut(BTreeSet<String>),
    /// These alone.
    Only(BTreeSet<String>),
}

impl Visible {
    /// `allowed` when the manifest has a `visible_settings` list; else the preset's set without
    /// the `hidden` ones.
    fn resolve(
        preset: PackPreset,
        platform: TargetPlatform,
        allowed: Option<&[String]>,
        hidden: &[String],
    ) -> Self {
        if let Some(allowed) = allowed {
            return Self::Only(allowed.iter().cloned().collect());
        }
        let desktop = platform == TargetPlatform::Desktop;
        let set = match preset {
            PackPreset::Full => return Self::AllBut(hidden.iter().cloned().collect()),
            PackPreset::Commercial if desktop => COMMERCIAL_DESKTOP,
            PackPreset::Commercial => COMMERCIAL_TOUCH,
            PackPreset::Minimal if desktop => MINIMAL_DESKTOP,
            PackPreset::Minimal => MINIMAL_TOUCH,
            PackPreset::Kiosk => &[],
        };
        Self::Only(
            set.iter()
                .map(|&key| key.to_owned())
                .filter(|key| !hidden.contains(key))
                .collect(),
        )
    }

    fn contains(&self, key: &str) -> bool {
        match self {
            Self::AllBut(hidden) => !hidden.contains(key),
            Self::Only(shown) => shown.contains(key),
        }
    }
}

/// What the preset forces. A lock is lifted when the manifest opts in: it gives the setting a
/// default of its own (so the player starts there and may change it), or turns on what the lock
/// goes with (`dev_hud` for `hud_mode`, `show_update_check` for `auto_check_updates`).
fn preset_locks(preset: PackPreset, flags: UiFlags, defaults: &SettingValues) -> SettingValues {
    let mut locks = SettingValues::default();
    if preset == PackPreset::Full {
        return locks;
    }
    for (key, value) in PRESET_LOCKS {
        let opted_in = defaults.get(key).is_some()
            || (key == "hud_mode" && flags.dev_hud)
            || (key == "auto_check_updates" && flags.show_update_check);
        if !opted_in {
            locks.set(key, value);
        }
    }
    locks
}

/// Puts what `mode` starts and forces into `defaults` and `locks`. A lock is lifted for a setting
/// the manifest gave a default of its own, as a preset's is.
fn mode_defaults(
    mode: ControlMode,
    defaults: &mut SettingValues,
    explicit: &SettingValues,
    locks: &mut SettingValues,
) {
    for &(key, value) in mode.setting_defaults() {
        defaults.set(key, value);
    }
    for &(key, value) in mode.setting_locks() {
        if explicit.get(key).is_none() {
            locks.set(key, value);
        }
    }
}

/// What the Android features force: with no `VIBRATE` permission the haptics setting does
/// nothing, so it is locked off, unless the manifest gave it a default of its own, as for a
/// preset's lock.
fn feature_locks(
    platform: TargetPlatform,
    features: AndroidFeaturesPolicy,
    explicit: &SettingValues,
) -> SettingValues {
    let mut locks = SettingValues::default();
    if platform == TargetPlatform::Android && !features.vibrate && explicit.get("haptics").is_none()
    {
        locks.set("haptics", "0");
    }
    locks
}

/// A manifest resolved for one platform ([`PackConfig::resolve`]).
///
/// The settings come in four layers: the engine's defaults, the manifest's, what the player
/// saved, and what the manifest locks ([`Self::resolve_settings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsPolicy {
    platform: TargetPlatform,
    preset: PackPreset,
    flags: UiFlags,
    visible: Visible,
    defaults: SettingValues,
    locked: SettingValues,
    window: DesktopWindowConfig,
    controls: ControlsPolicy,
    branding: BrandingConfig,
    android_features: AndroidFeaturesPolicy,
    runtime: RuntimeBehaviorPolicy,
}

impl SettingsPolicy {
    /// The policy of a game with no manifest: the `full` preset, which changes nothing.
    pub fn unpackaged(platform: TargetPlatform) -> Self {
        PackConfig::default().resolve(platform)
    }

    pub(super) fn resolve(config: &PackConfig, platform: TargetPlatform) -> Self {
        let layer = config.layer(platform);
        let mut flags = UiFlags::of_preset(config.preset, platform);
        flags.overlay(&config.base.ui);
        flags.overlay(&layer.ui);

        let controls = ControlsPolicy::resolve(&config.base.controls, &layer.controls);
        // The control mode comes first: what the manifest says itself is laid over it.
        let mut explicit = config.base.defaults.clone();
        explicit.overlay(&layer.defaults);
        let mut defaults = SettingValues::default();
        let mut mode_locks = SettingValues::default();
        if let Some(mode) = controls.mode() {
            mode_defaults(mode, &mut defaults, &explicit, &mut mode_locks);
        }
        defaults.overlay(&explicit);
        let android_features = config.android_features.resolve(config.preset);
        let mut locked = preset_locks(config.preset, flags, &defaults);
        locked.overlay(&mode_locks);
        locked.overlay(&feature_locks(platform, android_features, &explicit));
        locked.overlay(&config.base.locked);
        locked.overlay(&layer.locked);

        let hidden = (layer.ui.hidden_settings.as_ref())
            .or(config.base.ui.hidden_settings.as_ref())
            .map_or(&[][..], Vec::as_slice);
        let visible = Visible::resolve(
            config.preset,
            platform,
            config.visible_settings(platform),
            hidden,
        );
        let window = match platform {
            TargetPlatform::Desktop => config.window,
            TargetPlatform::Android | TargetPlatform::Web => DesktopWindowConfig::default(),
        };
        Self {
            platform,
            preset: config.preset,
            flags,
            visible,
            defaults,
            locked,
            window,
            controls,
            branding: config.branding.sanitized(),
            android_features,
            runtime: config.runtime.resolve(config.preset),
        }
    }

    /// The platform this is for.
    pub fn platform(&self) -> TargetPlatform {
        self.platform
    }

    /// The manifest's preset.
    pub fn preset(&self) -> PackPreset {
        self.preset
    }

    /// Whether the Settings modal and its shortcuts exist at all.
    pub fn settings_menu_enabled(&self) -> bool {
        self.flags.settings_menu
    }

    /// Whether the quick bar island exists: `[ui] quick_bar` is on and no lock turns the
    /// setting off.
    pub fn quick_bar_enabled(&self) -> bool {
        self.flags.quick_bar && self.locked.get("quick_bar") != Some("0")
    }

    /// Whether "Save anywhere" exists: by default only in the `full` preset.
    pub fn save_anywhere_enabled(&self) -> bool {
        self.flags.save_anywhere
    }

    /// Whether the message history exists: by default in every preset but `kiosk`.
    pub fn message_history_enabled(&self) -> bool {
        self.flags.message_history
    }

    /// Whether the diagnostic HUD, `F3` and the Diagnostic Panel exist.
    pub fn dev_hud_enabled(&self) -> bool {
        self.flags.dev_hud
    }

    /// Whether Settings offers "Return to Library".
    pub fn show_return_to_library(&self) -> bool {
        self.flags.show_return_to_library
    }

    /// Whether Settings offers "Check for Updates" and the automatic check's switch.
    pub fn show_update_check(&self) -> bool {
        self.flags.show_update_check
    }

    /// Whether Settings offers the `SoundFont` picker.
    pub fn show_soundfont_picker(&self) -> bool {
        self.flags.show_soundfont_picker
    }

    /// The controls the manifest sets: the paradigm, WASD, the on-screen buttons, the Quick Bar's
    /// keys, the action labels and the keyboard remaps.
    pub fn controls(&self) -> &ControlsPolicy {
        &self.controls
    }

    /// The product's branding, every field checked: accent colour, titles, store metadata, the
    /// splash and the creator links.
    pub fn branding(&self) -> &BrandingConfig {
        &self.branding
    }

    /// Whether Settings credits the engine: what `[branding] show_engine_credit` says, else on
    /// in every preset but `kiosk`.
    pub fn show_engine_credit(&self) -> bool {
        (self.branding.show_engine_credit).unwrap_or(self.preset != PackPreset::Kiosk)
    }

    /// The Android build's permissions, wake lock and orientation. Resolved the same on every
    /// platform; only the Android front end and packer read it.
    pub fn android_features(&self) -> AndroidFeaturesPolicy {
        self.android_features
    }

    /// How the desktop window and the web tab behave out of focus and at exit.
    pub fn runtime_behavior(&self) -> RuntimeBehaviorPolicy {
        self.runtime
    }

    /// How the desktop window starts; the defaults on the other platforms.
    pub fn window(&self) -> DesktopWindowConfig {
        self.window
    }

    /// The value `key` is forced to, as the settings file writes it (a switch is `1` or `0`);
    /// `None` when the player's own value stands. A HUD or quick bar that does not exist forces
    /// its setting off.
    pub fn locked_value(&self, key: &str) -> Option<&str> {
        match key {
            "hud_mode" if !self.flags.dev_hud => Some("off"),
            "quick_bar" if !self.flags.quick_bar => Some("0"),
            _ => self.locked.get(key),
        }
    }

    /// Whether `key` is forced ([`Self::locked_value`]).
    pub fn is_locked(&self, key: &str) -> bool {
        self.locked_value(key).is_some()
    }

    /// Whether Settings shows the setting `key`. A locked one never shows.
    pub fn is_setting_visible(&self, key: &str) -> bool {
        let chrome_allows = match key {
            "hud_mode" | "hud_corner" => self.flags.dev_hud,
            "soundfont" => self.flags.show_soundfont_picker,
            "auto_check_updates" => self.flags.show_update_check,
            // Windows, Linux and macOS draw no buttons on the screen.
            "button_layout" => self.platform != TargetPlatform::Desktop,
            _ => true,
        };
        self.flags.settings_menu
            && !self.is_locked(key)
            && chrome_allows
            && self.visible.contains(key)
    }

    /// What a new player starts with, and what "Reset to Defaults" goes back to: the engine's
    /// defaults under the manifest's. Locks are not in it ([`Self::apply_locks`]).
    pub fn defaults(&self) -> PlayerSettings {
        let mut settings = PlayerSettings::default();
        self.defaults.apply_to(&mut settings);
        settings
    }

    /// Writes every forced value over `settings`. Apply it after reading, editing or resetting
    /// the settings.
    pub fn apply_locks(&self, settings: &mut PlayerSettings) {
        self.locked.apply_to(settings);
        if !self.flags.dev_hud {
            settings.hud_mode = HudMode::Off;
        }
        if !self.flags.quick_bar {
            settings.quick_bar = false;
        }
    }

    /// The settings in effect: [`Self::defaults`], then the player's `settings.ini` text (if
    /// there is one), then the locks.
    pub fn resolve_settings(&self, ini_text: Option<&str>) -> PlayerSettings {
        let defaults = self.defaults();
        let mut settings = match ini_text {
            Some(text) => PlayerSettings::parse_over(&defaults, text),
            None => defaults,
        };
        self.apply_locks(&mut settings);
        settings
    }
}
