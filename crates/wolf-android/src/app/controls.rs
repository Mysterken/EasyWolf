//! The player's own controls of the running game: the `controls.toml` kept beside the game's
//! `settings.ini`, the controller bindings it holds applied to [`HardwareKeys`], and the
//! Gamepad Remapping list of the settings modal.

use std::path::PathBuf;

use wolf_host::custom_controls::{
    CustomControlsProfile, GamepadBinding, OrientationLayout, TouchPreset, load_profile,
    save_profile,
};
use wolf_host_ui::GamepadRemapSetup;

use crate::key_capture::key_dik;
use wolf_host::winit_keys::is_enter;

use super::*;

/// The extension of a game's controls file: `<slug>.controls.toml` beside its `<slug>.ini`, as
/// the games' settings share one folder.
pub(super) const CONTROLS_EXTENSION: &str = "controls.toml";

impl GameScope {
    /// Where the game's controls are kept: beside its settings file.
    pub(super) fn controls_file(&self) -> PathBuf {
        self.file.with_extension(CONTROLS_EXTENSION)
    }
}

impl MobileApp {
    /// The controls of the game in [`Self::game_scope`] as kept on disk; none without a scope or
    /// a readable file.
    pub(super) fn stored_controls(&self) -> Option<CustomControlsProfile> {
        load_profile(&self.game_scope.as_ref()?.controls_file())
    }

    /// Takes the controls of the game in scope: its controller bindings reach the hardware keys
    /// and the settings list. Without a scope (the library's own settings) there are none.
    pub(super) fn load_game_controls(&mut self) {
        let profile = self.stored_controls().unwrap_or_default();
        self.hardware_keys.set_bindings(&profile.gamepad);
        self.tracker.set_preset(profile.preset);
        self.tracker.set_custom_layout(profile.touch);
        self.refresh_gamepad_remap();
    }

    /// Sets the Gamepad Remapping list up from the game in scope: the keys its scan found (when
    /// known) and the bindings on disk. The list is taken away without a scope, or when settings
    /// cannot be kept for the game.
    pub(super) fn refresh_gamepad_remap(&mut self) {
        let setup = self.game_scope.as_ref().map(|scope| GamepadRemapSetup {
            game_keys: self
                .controls_found
                .get(&scope.slug)
                .map(wolf_core::KeyRequirements::suggested_quick_keys)
                .unwrap_or_default(),
            bindings: self
                .stored_controls()
                .map(|profile| profile.gamepad)
                .unwrap_or_default(),
        });
        self.session.set_gamepad_remap(setup);
    }

    /// Lets go of the game's controls: back on the library nothing is bound or listed.
    pub(super) fn clear_game_controls(&mut self) {
        self.hardware_keys.set_bindings(&[]);
        self.tracker.set_preset(TouchPreset::default());
        self.tracker.set_custom_layout(None);
        self.session.set_gamepad_remap(None);
    }

    /// Keeps the touch layout in the game's controls file (`None`: the standard pad, as `preset`
    /// has it), leaving
    /// the controller bindings in it as they are.
    pub(super) fn write_touch_layout(
        &mut self,
        touch: Option<&OrientationLayout>,
        preset: TouchPreset,
    ) {
        let Some(scope) = &self.game_scope else {
            return;
        };
        let file = scope.controls_file();
        let mut profile = load_profile(&file).unwrap_or_default();
        profile.touch = touch.cloned();
        profile.preset = preset;
        if let Err(error) = save_profile(&file, &profile) {
            log::warn!("The touch layout of {} was not kept: {error}", scope.slug);
        }
    }

    /// Applies the bindings the player just made in the settings list and keeps them in the
    /// game's controls file (the rest of the file stays as it was).
    pub(super) fn take_gamepad_bindings(&mut self) {
        let Some(bindings) = self.session.take_gamepad_bindings() else {
            return;
        };
        self.apply_gamepad_bindings(&bindings);
    }

    fn apply_gamepad_bindings(&mut self, bindings: &[GamepadBinding]) {
        self.hardware_keys.set_bindings(bindings);
        let Some(scope) = &self.game_scope else {
            return;
        };
        let file = scope.controls_file();
        let mut profile = load_profile(&file).unwrap_or_default();
        profile.gamepad = bindings.to_vec();
        if profile.is_empty() && !file.exists() {
            return;
        }
        if let Err(error) = save_profile(&file, &profile) {
            log::warn!("The controls of {} were not kept: {error}", scope.slug);
        }
    }

    /// A key while the `+ Add Key` picker is up: a physical key is the key picked (its line then
    /// waits for a controller button), Enter picks the first match of a typed query, Backspace
    /// edits the query, Back and Escape close the picker.
    fn gamepad_picker_key(&mut self, logical: &Key) {
        let typed = self.session.gamepad_picker_has_query();
        let typing = self.session.is_typing_gamepad_query();
        match logical {
            Key::Named(NamedKey::BrowserBack | NamedKey::Escape) => {
                self.session.close_gamepad_picker();
            }
            key if is_enter(key) && typed => {
                if !self.session.submit_gamepad_picker() {
                    self.session.stop_typing_gamepad_query();
                }
            }
            // The keyboard's Done on an empty box.
            key if is_enter(key) && typing => self.session.stop_typing_gamepad_query(),
            Key::Named(NamedKey::Backspace) if typed => {
                self.session.gamepad_picker_backspace();
            }
            Key::Named(NamedKey::Backspace) if typing => {}
            // The on-screen keyboard sends its characters as key presses.
            Key::Character(text) if typing => {
                self.session.type_in_gamepad_picker(text);
            }
            other => {
                if let Some(dik) = key_dik(other) {
                    self.session.pick_gamepad_key(dik);
                }
            }
        }
    }

    /// Text the input method committed while the `+ Add Key` picker is up: it narrows the chips (a
    /// newline, the soft keyboard's Done, picks the first match). True when the picker took it.
    pub(super) fn gamepad_picker_text(&mut self, text: &str) -> bool {
        if !self.session.is_picking_gamepad_key() {
            return false;
        }
        let typed = text.replace(['\n', '\r'], "");
        self.session.type_in_gamepad_picker(&typed);
        if typed.len() != text.len() && !self.session.submit_gamepad_picker() {
            self.session.stop_typing_gamepad_query();
        }
        self.settings_touched(true);
        true
    }

    /// A key while a line of the Gamepad Remapping list waits for a controller button, or the
    /// `+ Add Key` picker is up: the next button binds, Back and Escape give up, and every other
    /// key is the list's, not the game's. True when the key was taken.
    pub(super) fn gamepad_capture_key(&mut self, logical: &Key) -> bool {
        if self.session.is_picking_gamepad_key() {
            self.gamepad_picker_key(logical);
            return true;
        }
        if !self.session.is_capturing_gamepad() {
            return false;
        }
        match logical {
            Key::Named(NamedKey::BrowserBack | NamedKey::Escape) => {
                self.session.cancel_gamepad_capture();
            }
            Key::Unidentified(NativeKey::Android(code)) => {
                self.session.capture_gamepad_button(*code);
            }
            _ => {}
        }
        true
    }
}
