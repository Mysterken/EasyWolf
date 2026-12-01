//! The distribution profile of the export sheet: the switches a creator sets for the
//! `easywolf.toml` the builds get. The sheet only holds them; what they come to in the manifest
//! is the host's to say (the desktop shelf maps them to and from a `PackConfig`).

use super::*;
use wolf_host::pack_config::{ControlMode, PadButtonLayout, WindowScale};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
