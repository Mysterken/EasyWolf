//! The live touch layout editor as a mode of the app: it pauses the running game, takes every
//! finger and key, shows the working layout through the touch pad's own drawing over the game's
//! last frame, and on Save writes it to the game's `controls.toml`.
//!
//! The state machine is [`TouchEditor`]; the chrome (toolbar, inspector, picker) is
//! [`SlintTouchEditor`]. This module is the part that knows the app: the policy that offers the
//! editor, the settings modal that opens it, the window's size and rotation, the keyboard and the
//! file.

use std::collections::HashMap;
use std::path::PathBuf;

use wolf_host::custom_controls::ControlTarget;
use wolf_host::overlay_layer::OverlayLayer;
use wolf_host::pack_config::ControlMode;
use wolf_host::scaler::Viewport;
use wolf_host_ui::{EditorEvent, EditorPicture, SlintTouchEditor};

use super::touch_editor::{EditorSetup, Outcome, TouchEditor};
use super::*;
use crate::key_capture::key_dik;
use wolf_host::winit_keys::is_enter;

/// The name of the folder of the player's presets, beside the settings file.
const PRESETS_FOLDER: &str = "control_presets";
/// The snap grid's step in logical pixels, on a window that has room for it and on a small one.
const SNAP_DP: f32 = 16.0;
const SNAP_DP_SMALL: f32 = 8.0;
/// A window whose short side is under this many logical pixels takes the smaller grid.
const SMALL_WINDOW_DP: f32 = 480.0;
/// The width of the game's picture on a preset card, at most.
const PICTURE_WIDTH: u32 = 400;

/// A session of the editor: its state, its chrome, and the fingers that landed on the chrome.
pub(super) struct EditorRun {
    state: TouchEditor,
    ui: SlintTouchEditor,
    /// The fingers that went down on the toolbar, the inspector or a picker, where they landed:
    /// the chrome owns them until they lift, and a lift that stays put is a press.
    chrome_fingers: HashMap<u64, (f64, f64)>,
    /// Window pixels at the top that a camera cutout takes.
    pub(super) safe_top: u32,
}

impl EditorRun {
    fn new(state: TouchEditor) -> Self {
        Self {
            state,
            safe_top: 0,
            ui: SlintTouchEditor::new(),
            chrome_fingers: HashMap::new(),
        }
    }

    /// Draws the chrome for a `screen` sized window and returns the layer to present over the
    /// game's frame.
    pub(super) fn compose(&mut self, screen: (u32, u32), ui_scale: f32) -> &OverlayLayer {
        self.ui.resize(screen.0, screen.1, ui_scale);
        self.ui.set_safe_top(self.safe_top);
        self.state.set_snap_step(snap_step(self.ui.scale(), screen));
        self.ui.set_chrome(&self.state.chrome());
        self.ui.compose(screen.0, screen.1, ui_scale)
    }

    /// Lets go of the fingers: their lifts will not come, or belong to what was on screen before.
    pub(super) fn release(&mut self) {
        self.chrome_fingers.clear();
        self.state.release();
    }

    /// A finger of the editor. [`Outcome::Save`] and [`Outcome::Cancel`] end the session.
    fn touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> Outcome {
        match phase {
            TouchPhase::Started => {
                if self.ui.chrome_at(x, y) {
                    self.chrome_fingers.insert(id, (x, y));
                } else {
                    self.state.touch_down(id, x, y);
                }
            }
            TouchPhase::Moved => {
                if !self.chrome_fingers.contains_key(&id) {
                    self.state.touch_move(id, x, y);
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => match self.chrome_fingers.remove(&id) {
                Some(start) if phase == TouchPhase::Ended => return self.chrome_tap(start),
                Some(_) => {}
                None => self.state.touch_up(id),
            },
        }
        Outcome::Stay
    }

    /// A press on the chrome at `at`: what the chrome made of it is the state's to carry out.
    fn chrome_tap(&mut self, at: (f64, f64)) -> Outcome {
        #[allow(clippy::cast_possible_truncation)]
        self.ui.tap(at.0.round() as i32, at.1.round() as i32);
        let mut outcome = Outcome::Stay;
        let events = self.ui.take_events();
        // A tap anywhere but on the picker's box puts the keyboard away.
        if !events.contains(&EditorEvent::Query) {
            self.state.stop_typing();
        }
        for event in events {
            match self.state.event(event) {
                Outcome::Stay => {}
                ended => outcome = ended,
            }
        }
        outcome
    }

    /// A key: Back and Escape step back. While a picker of keys is up, a physical key is the key
    /// it picks (Enter picks the first match of a typed query, Backspace edits the query); else
    /// Enter ends the label, Backspace and typed text edit it.
    fn key(&mut self, logical: &Key, text: Option<&str>) -> Outcome {
        if matches!(
            logical,
            Key::Named(NamedKey::BrowserBack | NamedKey::Escape)
        ) {
            return self.state.back();
        }
        if self.state.captures_keys() {
            self.picker_key(logical, text);
            return Outcome::Stay;
        }
        match logical {
            key if is_enter(key) => self.state.end_label_edit(),
            Key::Named(NamedKey::Backspace) => self.state.label_backspace(),
            _ => {
                if let Some(text) = text {
                    self.state.type_label(text);
                }
            }
        }
        Outcome::Stay
    }

    /// A key while a picker of keys is up.
    fn picker_key(&mut self, logical: &Key, text: Option<&str>) {
        match logical {
            key if is_enter(key) && self.state.has_query() => {
                if !self.state.submit_query() {
                    self.state.stop_typing();
                }
            }
            // The keyboard's Done on an empty box.
            key if is_enter(key) && self.state.is_typing() => self.state.stop_typing(),
            Key::Named(NamedKey::Backspace) if self.state.has_query() => {
                self.state.query_backspace();
            }
            Key::Named(NamedKey::Backspace) if self.state.is_typing() => {}
            // The on-screen keyboard sends its characters as key presses.
            Key::Character(typed) if self.state.is_typing() => self.state.type_query(typed),
            _ => match key_dik(logical) {
                Some(dik) => {
                    self.state.capture_key(dik);
                }
                None => {
                    if let Some(text) = text {
                        self.state.type_query(text);
                    }
                }
            },
        }
    }

    /// Text the input method committed: the query's while a picker of keys is up (a newline, the
    /// keyboard's Done, picks the first match), else the label's.
    fn text(&mut self, text: &str) {
        let typed = text.replace(['\n', '\r'], "");
        if self.state.captures_keys() {
            self.state.type_query(&typed);
            if typed.len() != text.len() && !self.state.submit_query() {
                self.state.stop_typing();
            }
            return;
        }
        self.state.type_label(&typed);
        if typed.len() != text.len() {
            self.state.end_label_edit();
        }
    }
}

/// The grid of the snap in window pixels for a chrome of `scale`.
fn snap_step(scale: f32, screen: (u32, u32)) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let short = screen.0.min(screen.1) as f32 / scale.max(f32::EPSILON);
    let dp = if short < SMALL_WINDOW_DP {
        SNAP_DP_SMALL
    } else {
        SNAP_DP
    };
    f64::from((dp * scale).max(1.0))
}

impl MobileApp {
    /// Whether the player may customize the touch layout now: a game runs, with settings of its own,
    /// and its pack neither locks the pad off nor makes the pointer the whole interface
    /// (`pad_layout = "off"` locked, or `mode = "mouse_direct"`).
    pub(super) fn touch_editor_available(&self) -> bool {
        let policy = self.session.policy();
        matches!(self.mode, Mode::Game)
            && self.game_scope.is_some()
            && policy.locked_value("pad_layout") != Some("off")
            && policy.controls().mode() != Some(ControlMode::MouseDirect)
    }

    /// Offers "Customize Touch Layout" in the settings, or not.
    pub(super) fn sync_touch_editor_entry(&mut self) {
        let available = self.touch_editor_available();
        if available != self.session.is_touch_editor_available() {
            self.session.set_touch_editor_available(available);
        }
    }

    /// Whether the game stands still: the settings are open, or the editor is.
    pub(super) fn game_stands_still(&self) -> bool {
        self.session.freezes_game() || self.editor.is_some() || self.switch_to.is_some()
    }

    /// The folder of the player's presets: beside the settings file.
    fn presets_dir(&self) -> Option<PathBuf> {
        let file = self.settings.as_ref()?.file();
        Some(file.parent()?.join(PRESETS_FOLDER))
    }

    /// The keys the controls scan found in the running game, as targets.
    fn scanned_targets(&self) -> Vec<ControlTarget> {
        let found = self
            .game_scope
            .as_ref()
            .and_then(|scope| self.controls_found.get(&scope.slug));
        found
            .map(wolf_core::KeyRequirements::suggested_quick_keys)
            .unwrap_or_default()
            .into_iter()
            .filter_map(ControlTarget::from_quick_key)
            .collect()
    }

    /// Opens the editor over the paused game, on the layout the player saved or else the pad the
    /// game has now. Nothing happens where the editor is not offered.
    pub(super) fn open_touch_editor(&mut self) {
        if self.editor.is_some() || !self.touch_editor_available() {
            return;
        }
        self.release_touches();
        let profile = self.stored_controls().unwrap_or_default();
        let stored = profile.touch;
        let options = *self.tracker.options();
        let state = TouchEditor::new(EditorSetup {
            stored,
            options,
            mode: self.tracker.layout().mode,
            screen: self.screen,
            game_keys: self.scanned_targets(),
            preset_dir: self.presets_dir(),
            preset: profile.preset,
            walk_by_tap_locked_off: self.session.policy().locked_value("tap_to_walk") == Some("0"),
        });
        let mut run = EditorRun::new(state);
        run.safe_top = self.safe_top.as_ref().map_or(0, |read| read());
        self.editor = Some(run);
        self.sync_quick_bar();
        self.sync_editor_layout();
        self.apply_settings();
        self.frozen_frame_for = None;
        self.overlay_dirty = true;
        self.request_redraw();
    }

    /// Ends the session: the layout is kept and applied (`save`), or the edits are thrown away;
    /// the game goes on.
    pub(super) fn close_touch_editor(&mut self, save: bool) {
        let Some(run) = self.editor.take() else {
            return;
        };
        let (kept, preset) = if save {
            let result = run.state.result();
            self.write_touch_layout(result.as_ref(), run.state.preset());
            (result, run.state.preset())
        } else {
            let profile = self.stored_controls().unwrap_or_default();
            (profile.touch, profile.preset)
        };
        self.tracker.set_preset(preset);
        self.tracker.set_custom_layout(kept);
        self.release_touches();
        self.sync_quick_bar();
        self.apply_settings();
        self.frozen_frame_for = None;
        self.overlay_dirty = true;
        self.request_redraw();
    }

    /// Shows the working layout on the pad: the touch pad draws and places it as it does the
    /// player's own.
    fn sync_editor_layout(&mut self) {
        if let Some(run) = &self.editor {
            self.tracker
                .set_custom_layout(Some(run.state.layout().clone()));
        }
    }

    /// Gives the editor the paused game, small, the first time its preset cards are asked for.
    fn sync_editor_picture(&mut self) {
        if !self
            .editor
            .as_ref()
            .is_some_and(|run| run.state.wants_picture())
        {
            return;
        }
        if let Some(picture) = self.paused_picture()
            && let Some(run) = &mut self.editor
        {
            run.state.set_picture(picture);
        }
    }

    /// The game's last frame at [`PICTURE_WIDTH`], with where a sideways window would draw it.
    fn paused_picture(&mut self) -> Option<EditorPicture> {
        // The graphics card draws the game on a phone and leaves the CPU's frame as it was:
        // fetch the card's before reading it.
        self.host.sync_cpu_frame();
        let frame = self.host.presentation();
        if frame.width == 0 || frame.height == 0 {
            return None;
        }
        let (width, height) = (
            PICTURE_WIDTH.min(frame.width),
            (frame.height * PICTURE_WIDTH.min(frame.width) / frame.width).max(1),
        );
        let source = frame.to_rgba_bytes();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let (sx, sy) = (x * frame.width / width, y * frame.height / height);
                let at = ((sy * frame.width + sx) * 4) as usize;
                rgba.extend_from_slice(source.get(at..at + 3)?);
                rgba.push(u8::MAX);
            }
        }
        let window = (
            self.screen.0.max(self.screen.1),
            self.screen.0.min(self.screen.1),
        );
        let settings = self.session.settings();
        let view = Viewport::for_mode(
            settings.scale_mode,
            settings.portrait_position,
            frame.width,
            frame.height,
            window.0,
            window.1,
        );
        #[allow(clippy::cast_precision_loss)]
        let part = |value: u32, of: u32| value as f32 / of.max(1) as f32;
        Some(EditorPicture {
            width,
            height,
            rgba: std::sync::Arc::new(rgba),
            at: [
                part(view.x, window.0),
                part(view.y, window.1),
                part(view.width, window.0),
                part(view.height, window.1),
            ],
        })
    }

    /// Hands the pad's options to the editor, which places the controls by them.
    pub(super) fn sync_editor_options(&mut self, options: crate::input::PadOptions) {
        if let Some(run) = &mut self.editor {
            run.state.set_options(options);
        }
    }

    /// The window changed shape: the other orientation's list is the one edited.
    pub(super) fn editor_resized(&mut self) {
        let screen = self.screen;
        if let Some(run) = &mut self.editor {
            run.state.set_screen(screen);
        }
        self.sync_editor_layout();
        self.overlay_dirty = true;
    }

    /// Carries out what the editor decided.
    fn after_editor(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Stay => {
                self.sync_editor_picture();
                self.sync_editor_layout();
                self.overlay_dirty = true;
            }
            Outcome::Save => self.close_touch_editor(true),
            Outcome::Cancel => self.close_touch_editor(false),
        }
    }

    /// A touch while the editor is open: the chrome's, or the canvas'.
    pub(super) fn editor_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        let Some(run) = &mut self.editor else {
            return;
        };
        let outcome = run.touch(id, phase, x, y);
        self.after_editor(outcome);
    }

    /// A key while the editor is open: the game sees none of it.
    pub(super) fn editor_key(&mut self, logical: &Key, text: Option<&str>, pressed: bool) {
        if !pressed {
            return;
        }
        let Some(run) = &mut self.editor else {
            return;
        };
        let outcome = run.key(logical, text);
        self.after_editor(outcome);
    }

    /// Text the input method committed while the editor is open: the label's.
    pub(super) fn editor_text(&mut self, text: &str) {
        if let Some(run) = &mut self.editor {
            run.text(text);
        }
        self.sync_editor_layout();
        self.overlay_dirty = true;
    }

    /// Whether a field of the editor was tapped since the last call.
    pub(super) fn take_editor_keyboard_request(&mut self) -> bool {
        self.editor
            .as_mut()
            .is_some_and(|run| run.state.take_keyboard_request())
    }

    /// Whether the label, or the query of a picker of keys, takes the soft keyboard.
    pub(super) fn editor_wants_text(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|run| run.state.wants_text())
    }
}

#[cfg(test)]
mod tests;
