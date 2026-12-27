//! The distribution profile of the export sheet: the switches a creator sets for the
//! `easywolf.toml` the builds get. The sheet only holds them; what they come to in the manifest
//! is the host's to say (the desktop shelf maps them to and from a `PackConfig`).

use super::*;
use wolf_host::pack_config::{AndroidOrientation, ControlMode, PadButtonLayout, WindowScale};

/// Which groups of settings the player of a packaged game sees in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownSettings {
    /// "Sound Volumes": the master, music and sound effect volumes.
    pub volumes: bool,
    /// "On-Screen Controls": the touch pad and the taps.
    pub controls: bool,
    /// "Display Scaling & Filter": the scale, the filter and the frame pacing.
    pub display: bool,
    /// "Keybindings": the keys of Confirm, Cancel and Sub.
    pub keys: bool,
}

impl ShownSettings {
    /// Every group shown.
    pub const ALL: Self = Self {
        volumes: true,
        controls: true,
        display: true,
        keys: true,
    };
    /// No group shown.
    pub const NONE: Self = Self {
        volumes: false,
        controls: false,
        display: false,
        keys: false,
    };
}

/// What the distribution profile of the export sheet holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportProfile {
    /// The preset.
    pub preset: PackPreset,
    /// "Settings Menu": the Settings modal exists.
    pub settings_menu: bool,
    /// "Quick Bar": the Quick Actions edge pill exists.
    pub quick_bar: bool,
    /// "Developer HUD": the diagnostic HUD and `F3` exist.
    pub dev_hud: bool,
    /// "Start Fullscreen" of the desktop window.
    pub fullscreen: bool,
    /// "Window Scale" of the desktop window.
    pub window_scale: WindowScale,
    /// "Resizable" of the desktop window.
    pub resizable: bool,
    /// The groups of settings the player sees.
    pub shown: ShownSettings,
    /// "Control Mode": how the game is meant to be played on a touch screen or with a pointer;
    /// `None` is "Auto", which leaves it to the game.
    pub control_mode: Option<ControlMode>,
    /// "WASD Movement": W, A, S and D walk on a keyboard (desktop and web).
    pub wasd_movement: bool,
    /// "On-Screen Buttons" of the touch pad (Android and web).
    pub pad_buttons: PadButtonLayout,
    /// "Accent Color": `#RRGGBB` as typed, or empty for none. The host checks the spelling when
    /// the profile is saved or packaged.
    pub accent_color: String,
    /// "Embed Manifest in Executable": the Windows and Linux builds carry the manifest inside the
    /// executable instead of beside it. A packaging choice: the manifest has no key for it.
    pub embed_config: bool,
    /// "Include Save Files": the builds get the game's save files too. A packaging choice.
    pub include_saves: bool,
    /// "Android Package ID" as typed, or empty for the automatic one.
    pub package_id: String,
    /// "Orientation" of the Android build.
    pub orientation: AndroidOrientation,
    /// "Internet Permission" of the Android build.
    pub internet: bool,
    /// "Vibrate Permission" of the Android build.
    pub vibrate: bool,
    /// "Mute on Unfocus": the sound is silent while the window or tab is not in focus.
    pub mute_on_unfocus: bool,
}

impl Default for ExportProfile {
    /// The `full` preset with every switch on and the window as the player would have it.
    fn default() -> Self {
        Self {
            preset: PackPreset::Full,
            settings_menu: true,
            quick_bar: true,
            dev_hud: true,
            fullscreen: false,
            window_scale: WindowScale::Auto,
            resizable: true,
            shown: ShownSettings::ALL,
            control_mode: None,
            wasd_movement: false,
            pad_buttons: PadButtonLayout::Auto,
            accent_color: String::new(),
            embed_config: false,
            include_saves: false,
            package_id: String::new(),
            orientation: AndroidOrientation::SensorLandscape,
            internet: true,
            vibrate: true,
            mute_on_unfocus: false,
        }
    }
}

/// The place of `preset` in the sheet's choice.
fn preset_index(preset: PackPreset) -> i32 {
    let at = PackPreset::ALL.iter().position(|p| *p == preset);
    index(at.unwrap_or(0))
}

/// The window scale choice's place: 0 is "Auto", else the factor.
fn scale_index(scale: WindowScale) -> i32 {
    scale.factor().map_or(0, |factor| index(factor as usize))
}

/// The control mode choice's place: 0 is "Auto", then the modes in their order.
fn control_mode_index(mode: Option<ControlMode>) -> i32 {
    let at = mode.and_then(|mode| ControlMode::ALL.iter().position(|m| *m == mode));
    at.map_or(0, |at| index(at + 1))
}

fn control_mode_of(at: i32) -> Option<ControlMode> {
    place(at)?
        .checked_sub(1)
        .and_then(|at| ControlMode::ALL.get(at).copied())
}

/// The on-screen buttons choice's place: the layouts in their order, "Auto" first.
fn pad_buttons_index(layout: PadButtonLayout) -> i32 {
    let at = PadButtonLayout::ALL.iter().position(|l| *l == layout);
    index(at.unwrap_or(0))
}

fn pad_buttons_of(at: i32) -> PadButtonLayout {
    place(at)
        .and_then(|at| PadButtonLayout::ALL.get(at).copied())
        .unwrap_or_default()
}

/// The orientation choice's place: the orientations in their order, "Sensor Landscape" first.
fn orientation_index(orientation: AndroidOrientation) -> i32 {
    let at = AndroidOrientation::ALL
        .iter()
        .position(|o| *o == orientation);
    index(at.unwrap_or(0))
}

fn orientation_of(at: i32) -> AndroidOrientation {
    place(at)
        .and_then(|at| AndroidOrientation::ALL.get(at).copied())
        .unwrap_or_default()
}

fn scale_of(at: i32) -> WindowScale {
    match u32::try_from(at) {
        Ok(factor) if factor > 0 => WindowScale::fixed(factor),
        _ => WindowScale::Auto,
    }
}

impl SlintLauncher {
    /// Fills the distribution profile of the export sheet with `profile`.
    pub fn set_export_profile(&mut self, profile: &ExportProfile) {
        let ui = &self.ui;
        ui.set_export_preset(preset_index(profile.preset));
        ui.set_export_settings_menu(profile.settings_menu);
        ui.set_export_quick_bar(profile.quick_bar);
        ui.set_export_dev_hud(profile.dev_hud);
        ui.set_export_fullscreen(profile.fullscreen);
        ui.set_export_window_scale(scale_index(profile.window_scale));
        ui.set_export_resizable(profile.resizable);
        ui.set_export_show_volumes(profile.shown.volumes);
        ui.set_export_show_controls(profile.shown.controls);
        ui.set_export_show_display(profile.shown.display);
        ui.set_export_show_keys(profile.shown.keys);
        ui.set_export_control_mode(control_mode_index(profile.control_mode));
        ui.set_export_wasd(profile.wasd_movement);
        ui.set_export_pad_buttons(pad_buttons_index(profile.pad_buttons));
        ui.set_export_accent(SharedString::from(profile.accent_color.as_str()));
        ui.set_export_embed_config(profile.embed_config);
        ui.set_export_include_saves(profile.include_saves);
        ui.set_export_package_id(SharedString::from(profile.package_id.as_str()));
        ui.set_export_orientation(orientation_index(profile.orientation));
        ui.set_export_internet(profile.internet);
        ui.set_export_vibrate(profile.vibrate);
        ui.set_export_mute_unfocus(profile.mute_on_unfocus);
        self.fresh = true;
    }

    /// What the distribution profile of the export sheet holds now.
    pub fn export_profile(&self) -> ExportProfile {
        let ui = &self.ui;
        let preset = place(ui.get_export_preset())
            .and_then(|at| PackPreset::ALL.get(at).copied())
            .unwrap_or_default();
        ExportProfile {
            preset,
            settings_menu: ui.get_export_settings_menu(),
            quick_bar: ui.get_export_quick_bar(),
            dev_hud: ui.get_export_dev_hud(),
            fullscreen: ui.get_export_fullscreen(),
            window_scale: scale_of(ui.get_export_window_scale()),
            resizable: ui.get_export_resizable(),
            shown: ShownSettings {
                volumes: ui.get_export_show_volumes(),
                controls: ui.get_export_show_controls(),
                display: ui.get_export_show_display(),
                keys: ui.get_export_show_keys(),
            },
            control_mode: control_mode_of(ui.get_export_control_mode()),
            wasd_movement: ui.get_export_wasd(),
            pad_buttons: pad_buttons_of(ui.get_export_pad_buttons()),
            accent_color: ui.get_export_accent().to_string(),
            embed_config: ui.get_export_embed_config(),
            include_saves: ui.get_export_include_saves(),
            package_id: ui.get_export_package_id().to_string(),
            orientation: orientation_of(ui.get_export_orientation()),
            internet: ui.get_export_internet(),
            vibrate: ui.get_export_vibrate(),
            mute_on_unfocus: ui.get_export_mute_unfocus(),
        }
    }

    /// Says where the profile came from, or how "Save easywolf.toml" went: the line beside the
    /// button, red when `failed`.
    pub fn set_export_profile_status(&mut self, status: &str, failed: bool) {
        self.ui
            .set_export_profile_status(SharedString::from(status));
        self.ui.set_export_profile_failed(failed);
        self.fresh = true;
    }

    /// The line beside "Save easywolf.toml", and whether it tells of a failure.
    pub fn export_profile_status(&self) -> (String, bool) {
        (
            self.ui.get_export_profile_status().to_string(),
            self.ui.get_export_profile_failed(),
        )
    }

    /// Whether the distribution profile of the export sheet is folded open.
    pub fn export_profile_is_open(&self) -> bool {
        self.ui.get_export_profile_open()
    }
}
