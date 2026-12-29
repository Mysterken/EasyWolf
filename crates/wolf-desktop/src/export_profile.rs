//! The distribution profile of the shelf's Export sheet: what its switches ([`ExportProfile`])
//! come to in the builds' `easywolf.toml` ([`PackConfig`]), and back.
//!
//! The sheet edits the base `[ui]` switches, `[platform.desktop.window]`, the base
//! `visible_settings` / `hidden_settings` lists, the base `[controls]` `mode`, `wasd_movement`
//! and `pad_buttons`, `[branding]` `accent_color` and `package_id`, `[platform.android.features]`
//! `internet`, `vibrate` and `orientation`, and `[runtime]` `mute_on_unfocus`; everything else of the manifest it started from (`[defaults]`, `[locked]`,
//! the platform tables, the other `[ui]` switches, the rest of `[controls]`) is kept as it was. A
//! switch left as the preset has it writes nothing, so an untouched profile of a preset is the
//! manifest `--pack --preset <name>` makes.

use wolf_text::tr;
use std::path::{Path, PathBuf};

use wolf_host::pack_config::{
    AndroidOrientation, PACK_CONFIG_FILE, PackConfig, PackPreset, PadButtonLayout, RgbColor,
    TargetPlatform, validate_package_id,
};
use wolf_host_ui::{ExportProfile, ShownSettings};

use crate::options::PackCommand;

/// "Sound Volumes".
const SOUND_VOLUMES: &[&str] = &["master_volume", "bgm_volume", "se_volume"];
/// "On-Screen Controls".
const ON_SCREEN_CONTROLS: &[&str] = &[
    "pad_layout",
    "dpad_style",
    "pad_opacity",
    "pad_scale",
    "left_handed",
    "haptics",
    "tap_to_walk",
    "tap_to_interact",
];
/// "Display Scaling & Filter".
const DISPLAY: &[&str] = &[
    "scale_mode",
    "filter_mode",
    "vsync_mode",
    "frame_interpolation",
    "subpixel_scrolling",
    "camera_smoothing",
];
/// "Keybindings".
const KEYBINDINGS: &[&str] = &[
    "key_confirm",
    "key_cancel",
    "key_sub",
    "pad_confirm_cancel_swap",
];

/// The groups of [`ShownSettings`], in its order.
const GROUPS: [&[&str]; 4] = [SOUND_VOLUMES, ON_SCREEN_CONTROLS, DISPLAY, KEYBINDINGS];

fn group_flags(shown: ShownSettings) -> [bool; 4] {
    [shown.volumes, shown.controls, shown.display, shown.keys]
}

fn is_grouped(key: &str) -> bool {
    GROUPS.iter().any(|group| group.contains(&key))
}

/// The keys of the groups that are (`on`) or are not shown, in the groups' order.
fn group_keys(shown: ShownSettings, on: bool) -> impl Iterator<Item = String> {
    GROUPS
        .into_iter()
        .zip(group_flags(shown))
        .filter(move |&(_, flag)| flag == on)
        .flat_map(|(group, _)| group.iter().map(|&key| key.to_owned()))
}

/// The groups a player of `config` sees on some platform, its Settings menu taken as on (the
/// sheet hides the groups when the menu is off, but keeps them), and its control mode off.
fn shown_of(config: &PackConfig) -> ShownSettings {
    let mut with_menu = config.clone();
    with_menu.base.ui.settings_menu = Some(true);
    // The control mode locks settings of its own; the groups are told apart from it.
    with_menu.base.controls.mode = None;
    for platform in TargetPlatform::ALL {
        let layer = with_menu.layer_mut(platform);
        layer.ui.settings_menu = None;
        layer.controls.mode = None;
    }
    let policies = TargetPlatform::ALL.map(|platform| with_menu.resolve(platform));
    let [volumes, controls, display, keys] = GROUPS.map(|group| {
        group
            .iter()
            .any(|key| policies.iter().any(|policy| policy.is_setting_visible(key)))
    });
    ShownSettings {
        volumes,
        controls,
        display,
        keys,
    }
}

/// The switches `preset` has: the Settings menu, the quick bar (as a touch screen has it: the
/// desktop drops it under `commercial` and `minimal` by itself) and the developer HUD.
fn preset_switches(preset: PackPreset) -> [bool; 3] {
    let config = PackConfig::from_preset(preset);
    let desktop = config.resolve(TargetPlatform::Desktop);
    let touch = config.resolve(TargetPlatform::Android);
    [
        desktop.settings_menu_enabled(),
        touch.quick_bar_enabled(),
        desktop.dev_hud_enabled(),
    ]
}

/// The Android and runtime switches `preset` has: `internet` and `mute_on_unfocus`.
fn preset_phase_three(preset: PackPreset) -> (bool, bool) {
    let config = PackConfig::from_preset(preset);
    (
        config.android_features.resolve(preset).internet,
        config.runtime.resolve(preset).mute_on_unfocus,
    )
}

/// Whether `profile`'s typed fields are spelled right: the accent color `#RRGGBB` and the Android
/// package id (reverse-domain), each optional. The reason, when not. The profile is checked before
/// it is saved or packaged, so a typo is told, not silently dropped from the manifest.
pub fn check_profile(profile: &ExportProfile) -> Result<(), String> {
    let accent = profile.accent_color.trim();
    if !accent.is_empty() && RgbColor::parse_hex(accent).is_none() {
        return Err(format!(
            "Accent Color \"{accent}\" must be six hex digits as #RRGGBB, or empty."
        ));
    }
    let id = profile.package_id.trim();
    if !id.is_empty() && !validate_package_id(id) {
        return Err(format!(
            "Package ID \"{id}\" must be at least two dot-separated words of letters, digits and _, \
             each starting with a letter (com.studio.game), or empty."
        ));
    }
    Ok(())
}

/// What a switch of `[ui]` that says `current` becomes for the sheet to show `wanted`, when the
/// preset has `preset`: kept when it already comes to `wanted`, else said only if the preset does
/// not say it.
fn switch(current: Option<bool>, preset: bool, wanted: bool) -> Option<bool> {
    if current.unwrap_or(preset) == wanted {
        current
    } else {
        (wanted != preset).then_some(wanted)
    }
}

/// What a `[controls]` value that says `current` becomes for the sheet to show `wanted`, when the
/// manifest reads as `default` without it: kept when it already comes to `wanted` (an explicit
/// `pad_buttons = "auto"` stays), else said only if `default` is not `wanted`.
fn control<T: Copy + PartialEq>(current: Option<T>, default: T, wanted: T) -> Option<T> {
    if current.unwrap_or(default) == wanted {
        current
    } else {
        (wanted != default).then_some(wanted)
    }
}

/// What the sheet shows for the manifest `config`.
pub fn profile_of(config: &PackConfig) -> ExportProfile {
    let [settings_menu, quick_bar, dev_hud] = preset_switches(config.preset);
    let ui = &config.base.ui;
    let features = config.android_features.resolve(config.preset);
    ExportProfile {
        preset: config.preset,
        settings_menu: ui.settings_menu.unwrap_or(settings_menu),
        quick_bar: ui.quick_bar.unwrap_or(quick_bar),
        dev_hud: ui.dev_hud.unwrap_or(dev_hud),
        fullscreen: config.window.fullscreen,
        window_scale: config.window.window_scale,
        resizable: config.window.resizable,
        shown: shown_of(config),
        control_mode: config.base.controls.mode,
        wasd_movement: config.base.controls.wasd_movement.unwrap_or(false),
        pad_buttons: config.base.controls.pad_buttons.unwrap_or_default(),
        accent_color: config
            .branding
            .accent_color
            .map(|color| color.to_hex())
            .unwrap_or_default(),
        // Where the manifest goes is the packaging's to say (`--embed-config`), not the file's,
        // and so is what becomes of the save files.
        embed_config: false,
        include_saves: false,
        package_id: config.branding.package_id.clone().unwrap_or_default(),
        orientation: config.android_features.orientation.unwrap_or_default(),
        internet: features.internet,
        vibrate: features.vibrate,
        mute_on_unfocus: config.runtime.resolve(config.preset).mute_on_unfocus,
    }
}

/// `profile` with `preset` picked: the switches and the groups that preset has; the desktop
/// window and the controls, which no preset decides, stay.
pub fn with_preset(profile: ExportProfile, preset: PackPreset) -> ExportProfile {
    let pure = profile_of(&PackConfig::from_preset(preset));
    ExportProfile {
        fullscreen: profile.fullscreen,
        window_scale: profile.window_scale,
        resizable: profile.resizable,
        control_mode: profile.control_mode,
        wasd_movement: profile.wasd_movement,
        pad_buttons: profile.pad_buttons,
        accent_color: profile.accent_color,
        embed_config: profile.embed_config,
        package_id: profile.package_id,
        orientation: profile.orientation,
        vibrate: profile.vibrate,
        ..pure
    }
}

/// The manifest `base` with what `profile` shows written over it.
pub fn config_of(base: &PackConfig, profile: &ExportProfile) -> PackConfig {
    let mut config = base.clone();
    config.preset = profile.preset;
    let [settings_menu, quick_bar, dev_hud] = preset_switches(profile.preset);
    let ui = &mut config.base.ui;
    ui.settings_menu = switch(ui.settings_menu, settings_menu, profile.settings_menu);
    ui.quick_bar = switch(ui.quick_bar, quick_bar, profile.quick_bar);
    ui.dev_hud = switch(ui.dev_hud, dev_hud, profile.dev_hud);
    config.window.fullscreen = profile.fullscreen;
    config.window.window_scale = profile.window_scale;
    config.window.resizable = profile.resizable;
    let controls = &mut config.base.controls;
    controls.mode = profile.control_mode;
    controls.wasd_movement = control(controls.wasd_movement, false, profile.wasd_movement);
    controls.pad_buttons = control(
        controls.pad_buttons,
        PadButtonLayout::Auto,
        profile.pad_buttons,
    );
    write_phase_three(&mut config, profile);
    let untouched = profile.preset == base.preset && profile.shown == shown_of(base);
    if !untouched {
        write_lists(&mut config, base, profile);
    }
    config
}

/// Writes the branding, Android and runtime fields of `profile` over `config`: each only when it
/// differs from what the preset (or the schema) has, a text field emptied clearing its key, and one
/// that is not spelled right ([`check_profile`]) left out.
fn write_phase_three(config: &mut PackConfig, profile: &ExportProfile) {
    let (internet, mute) = preset_phase_three(profile.preset);
    let id = profile.package_id.trim();
    config.branding.accent_color = RgbColor::parse_hex(&profile.accent_color);
    config.branding.package_id = (validate_package_id(id)).then(|| id.to_owned());
    let features = &mut config.android_features;
    features.internet = switch(features.internet, internet, profile.internet);
    features.vibrate = switch(features.vibrate, true, profile.vibrate);
    features.orientation = control(
        features.orientation,
        AndroidOrientation::SensorLandscape,
        profile.orientation,
    );
    config.runtime.mute_on_unfocus = switch(
        config.runtime.mute_on_unfocus,
        mute,
        profile.mute_on_unfocus,
    );
}

/// Writes the lists of what the player sees: none when the groups are the preset's own; else
/// the groups switched off hidden under `full` (which shows every other setting), or the groups
/// switched on as the only ones under the other presets. A setting of no group that `base` lists
/// stays listed.
fn write_lists(config: &mut PackConfig, base: &PackConfig, profile: &ExportProfile) {
    let ui = &mut config.base.ui;
    ui.visible_settings = None;
    ui.hidden_settings = None;
    if profile.shown == shown_of(&PackConfig::from_preset(profile.preset)) {
        return;
    }
    let kept = |list: &Option<Vec<String>>| -> Vec<String> {
        list.iter()
            .flatten()
            .filter(|key| !is_grouped(key))
            .cloned()
            .collect()
    };
    if profile.preset == PackPreset::Full {
        let mut hidden = kept(&base.base.ui.hidden_settings);
        hidden.extend(group_keys(profile.shown, false));
        ui.hidden_settings = Some(hidden);
    } else {
        let mut visible = kept(&base.base.ui.visible_settings);
        visible.extend(group_keys(profile.shown, true));
        ui.visible_settings = Some(visible);
    }
}

/// The distribution profile of the game the Export sheet is open for: the manifest it started
/// from and where "Save easywolf.toml" writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileSheet {
    /// The game's own manifest (or `--config`'s), with `--preset` over it; `None` when there was
    /// neither: the builds then get none unless the sheet is changed.
    base: Option<PackConfig>,
    /// The game's folder; `None` for an archive.
    dir: Option<PathBuf>,
    /// The sheet's "Embed Manifest in Executable" as it opens: `--embed-config`'s.
    embed_config: bool,
    /// The sheet's "Include Save Files" as it opens: `--include-saves`'s.
    include_saves: bool,
}

impl ProfileSheet {
    /// The profile of a game whose `easywolf.toml` says `game_manifest` (`None`: it has none) and
    /// is kept in `dir`, under the flags of `--pack`. Also the line the sheet shows of where the
    /// profile came from, and whether that is a failure.
    pub fn open(
        game_manifest: Option<&str>,
        dir: Option<PathBuf>,
        command: &PackCommand,
    ) -> (Self, String, bool) {
        let (text, mut status, failed) = match &command.config {
            Some(path) => match std::fs::read_to_string(path) {
                Ok(text) => (Some(text), format!("From {}.", path.display()), false),
                Err(error) => (None, format!("{}: {error}", path.display()), true),
            },
            None => match game_manifest {
                Some(text) => (
                    Some(text.to_owned()),
                    tr::messages_from_pack_config(PACK_CONFIG_FILE),
                    false,
                ),
                None => (None, tr::messages_no_pack_config(PACK_CONFIG_FILE), false),
            },
        };
        let mut base = text.map(|text| PackConfig::parse(&text));
        if let Some(preset) = command.preset {
            base.get_or_insert_default().preset = preset;
            if !failed {
                status = format!("{status} {}", tr::messages_preset_named(preset.name()));
            }
        }
        let embed_config = command.embed_config;
        let include_saves = command.include_saves;
        (
            Self {
                base,
                dir,
                embed_config,
                include_saves,
            },
            status,
            failed,
        )
    }

    fn base(&self) -> PackConfig {
        self.base.clone().unwrap_or_default()
    }

    /// What the sheet shows when it opens.
    pub fn profile(&self) -> ExportProfile {
        ExportProfile {
            embed_config: self.embed_config,
            include_saves: self.include_saves,
            ..profile_of(&self.base())
        }
    }

    /// The manifest the builds get for `profile`: `None` when the game had none and the profile
    /// is still the `full` one of a game without (the builds then are what they always were).
    pub fn manifest(&self, profile: &ExportProfile) -> Option<PackConfig> {
        let config = config_of(&self.base(), profile);
        (self.base.is_some() || config != PackConfig::default()).then_some(config)
    }

    /// "Save easywolf.toml": writes the manifest of `profile` into the game's folder, which the
    /// sheet then starts from. Where it went, or why it could not.
    pub fn save(&mut self, profile: &ExportProfile) -> Result<PathBuf, String> {
        check_profile(profile)?;
        let Some(dir) = &self.dir else {
            return Err(tr::messages_archive_no_pack_config(
                PACK_CONFIG_FILE,
            ));
        };
        let config = config_of(&self.base(), profile);
        let path = dir.join(PACK_CONFIG_FILE);
        write(&path, &config.to_toml())?;
        self.base = Some(config);
        Ok(path)
    }
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|error| tr::messages_not_written(path.display(), error))
}

#[cfg(test)]
#[path = "export_profile_tests.rs"]
mod tests;
