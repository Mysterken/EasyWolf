// crates/wolf-host/src/settings_session.rs
//! The player's settings while the game runs: the values, the in-game modal that edits them, the
//! overlay drawn over the game, and what has to follow an edit.
//!
//! Every front end holds one [`SettingsSession`] and forwards its input to it, so the three of
//! them behave the same: the modal opens from the gear or a key and freezes the game while it is
//! open, the sliders reach the audio at once, the host's interaction switches follow the
//! settings, and an edit is reported once for the front end to save. The session reads no file
//! and draws on no window; the front end gives it input and takes pixels.

use std::sync::Arc;

use wolf_core::AudioEngine;
use wolf_render::overlay::{HudBounds, HudStats, OverlayCanvas, hud_bounds, render_hud};
use wolf_render::{AudioLevels, HudTab};

use crate::audio_volume::{VolumeHandle, Volumes, scaled};
use crate::engine::EngineHost;
use crate::overlay_layer::OverlayLayer;
use crate::settings::{HudMode, PlayerSettings, SoundFontChoice};
use crate::settings_overlay::{SettingsNav, SettingsOverlay};

/// See the [module](self).
#[derive(Debug)]
pub struct SettingsSession {
    settings: PlayerSettings,
    overlay: SettingsOverlay,
    soundfonts: Vec<String>,
    layer: OverlayLayer,
    /// The face the overlay's text is drawn with; `None` is the built-in 8 x 8 font.
    font: Option<Arc<fontdue::Font>>,
    volume: Option<VolumeHandle>,
    /// Counts the edits, so [`Self::sync_host`] knows when to apply.
    revision: u64,
    applied: Option<u64>,
    /// An edit has not been reported by [`Self::take_save`] yet.
    unsaved: bool,
    /// The modal's "Diagnostic Panel" row closed it, and [`Self::sync_host`] has not opened the
    /// panel yet.
    diagnostic_pending: bool,
}

impl SettingsSession {
    pub fn new(settings: PlayerSettings) -> Self {
        Self {
            settings,
            overlay: SettingsOverlay::new(),
            soundfonts: Vec::new(),
            layer: OverlayLayer::new(),
            font: None,
            volume: None,
            revision: 0,
            applied: None,
            unsaved: false,
            diagnostic_pending: false,
        }
    }

    /// Draws the overlay's text (the modal, the HUD, the gear, the developer panel's chrome) with
    /// `font`, a face of the device; `None` returns to the built-in 8 x 8 font. The next
    /// [`Self::compose`] redraws the whole overlay in it.
    pub fn set_font(&mut self, font: Option<Arc<fontdue::Font>>) {
        self.font = font;
        self.layer = OverlayLayer::new();
    }

    /// The face the overlay's text is drawn with.
    pub fn font(&self) -> Option<&Arc<fontdue::Font>> {
        self.font.as_ref()
    }

    pub fn settings(&self) -> &PlayerSettings {
        &self.settings
    }

    /// Takes `settings` as the player's, for a change the modal did not make (the SoundFont
    /// that finished copying). Reported for saving like any edit.
    pub fn replace_settings(&mut self, settings: PlayerSettings) {
        if self.settings != settings {
            self.settings = settings;
            self.edited();
        }
    }

    /// Takes `settings` as the player's when they changed somewhere that has already kept them
    /// (a setting screen outside the game, a job that wrote the file): applied like an edit,
    /// but not reported for saving.
    pub fn adopt(&mut self, settings: PlayerSettings) {
        if self.settings != settings {
            self.settings = settings;
            self.revision += 1;
        }
    }

    /// Forgets what was applied to the host, so the next [`Self::sync_host`] applies everything
    /// again: for a new host, or a new audio output.
    pub fn rebind(&mut self) {
        self.applied = None;
    }

    /// The names of the `SoundFont` files the modal offers.
    pub fn set_soundfonts(&mut self, soundfonts: Vec<String>) {
        self.soundfonts = soundfonts;
    }

    /// Lets go of the volume handle, and with it the audio engine the handle keeps alive: after
    /// the game it wrapped ended, nothing may hold the engine and its output stream open.
    pub fn clear_audio(&mut self) {
        self.volume = None;
    }

    fn edited(&mut self) {
        self.revision += 1;
        self.unsaved = true;
    }

    /// Puts the volume settings in front of `audio`; hand the result to
    /// [`EngineHost::set_audio`]. The sliders then reach the music that is playing.
    pub fn wrap_audio(&mut self, audio: Box<dyn AudioEngine>) -> Box<dyn AudioEngine> {
        let (audio, handle) = scaled(audio, Volumes::from_settings(&self.settings));
        self.volume = Some(handle);
        audio
    }

    pub fn is_open(&self) -> bool {
        self.overlay.is_open()
    }

    /// Opens the modal, or closes it. A close reports the edits for saving.
    pub fn toggle(&mut self) {
        self.overlay.toggle();
    }

    pub fn close(&mut self) {
        self.overlay.close();
    }

    pub fn overlay(&self) -> &SettingsOverlay {
        &self.overlay
    }

    /// Whether the game must stand still: the modal is open.
    pub fn freezes_game(&self) -> bool {
        self.is_open()
    }

    /// A keyboard or gamepad input for the modal. True when the modal took it (every input while
    /// it is open, none while it is closed).
    pub fn nav(&mut self, nav: SettingsNav) -> bool {
        let before = self.settings.clone();
        let taken = self
            .overlay
            .handle_nav(nav, &mut self.settings, &self.soundfonts);
        self.after_input(&before);
        self.hand_over_to_diagnostic();
        taken
    }

    /// A press at window pixel `(x, y)` of a `width` x `height` window. True when the modal took
    /// it. While the modal is closed a press on the gear opens it and is taken as well.
    pub fn press(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        if self.is_open() {
            let before = self.settings.clone();
            let taken = self.overlay.handle_click(
                x,
                y,
                &mut self.settings,
                width,
                height,
                &self.soundfonts,
            );
            self.after_input(&before);
            self.hand_over_to_diagnostic();
            return taken;
        }
        if self.gear_hit(x, y, width, height) {
            self.overlay.toggle();
            return true;
        }
        false
    }

    /// The pointer or finger that pressed the modal moved to window pixel `(x, y)` of a `width` x
    /// `height` window. Only a slider follows it, so a held pointer never flips a toggle or
    /// cycles a choice. True when it set a slider; always false while the modal is closed.
    pub fn drag(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        if !self.is_open() {
            return false;
        }
        let before = self.settings.clone();
        let moved = self
            .overlay
            .handle_drag(x, y, &mut self.settings, width, height);
        self.after_input(&before);
        moved
    }

    /// Whether `(x, y)` is on the gear button, which only a closed modal shows.
    pub fn gear_hit(&self, x: i32, y: i32, width: u32, height: u32) -> bool {
        !self.is_open()
            && SettingsOverlay::hit_test_gear_avoiding(
                x,
                y,
                width,
                height,
                self.settings.hud_corner,
                self.settings.hud_mode != HudMode::Off,
            )
    }

    /// Where the gear is in a `width` x `height` window.
    pub fn gear_bounds(&self, width: u32, height: u32) -> HudBounds {
        SettingsOverlay::gear_bounds_avoiding(
            width,
            height,
            self.settings.hud_corner,
            self.settings.hud_mode != HudMode::Off,
        )
    }

    /// Closes the modal when its "Diagnostic Panel" row asked for the panel, leaving the opening
    /// to the next [`Self::sync_host`].
    fn hand_over_to_diagnostic(&mut self) {
        if self.overlay.take_open_diagnostic() {
            self.overlay.close();
            self.diagnostic_pending = true;
        }
    }

    /// True once per press of the modal's "Return to Launcher" button: the front end then ends the
    /// running game (the modal has closed itself).
    pub fn take_return_to_launcher(&mut self) -> bool {
        self.overlay.take_return_to_launcher()
    }

    fn after_input(&mut self, before: &PlayerSettings) {
        if self.settings != *before {
            self.edited();
        }
    }

    /// True once per edit, when the settings are ready to be saved: `pointer_held` defers it
    /// until the finger or button is up, so dragging a slider writes the file once, not on every
    /// move.
    pub fn take_save(&mut self, pointer_held: bool) -> bool {
        if self.unsaved && !pointer_held {
            self.unsaved = false;
            return true;
        }
        false
    }

    /// True when an edit is waiting to be saved, whatever `take_save` would say.
    pub fn has_unsaved(&self) -> bool {
        self.unsaved
    }

    /// The developer no-clip switch as the player has set it: on only while the developer
    /// options are unlocked.
    pub fn no_clip(&self) -> bool {
        self.settings.developer_options && self.settings.no_clip
    }

    /// Applies the settings the host owns, once after each edit and once at the start: the
    /// volumes, the tap switches and the no-clip cheat. `held_no_clip` is a held debug key that
    /// has no-clip on besides.
    pub fn sync_host(&mut self, host: &mut EngineHost, held_no_clip: bool) {
        if self.applied != Some(self.revision) {
            self.applied = Some(self.revision);
            if let Some(handle) = &self.volume {
                handle.set(Volumes::from_settings(&self.settings));
            }
            host.tap_to_walk = self.settings.tap_to_walk;
            host.tap_interact = self.settings.tap_to_interact;
            host.tap_assist = self.settings.tap_assist;
            host.set_audio_levels(
                Some(AudioLevels {
                    master: self.settings.master_volume,
                    bgm: self.settings.bgm_volume,
                    se: self.settings.se_volume,
                }),
                Some(match &self.settings.soundfont {
                    SoundFontChoice::Builtin => "Built-in".to_owned(),
                    SoundFontChoice::File(name) => name.clone(),
                }),
            );
        }
        host.events.world.no_clip = self.no_clip() || held_no_clip;
        if std::mem::take(&mut self.diagnostic_pending) && host.hud.tab() != HudTab::Engine {
            host.hud.toggle(HudTab::Engine);
        }
    }

    /// Redraws the overlay layer for a `width` x `height` window and returns it: the modal when
    /// open, else the diagnostic HUD of the settings and the gear.
    pub fn compose(&mut self, width: u32, height: u32, stats: &HudStats) -> &OverlayLayer {
        self.compose_with_host(width, height, stats, None)
    }

    /// Like [`Self::compose`], with the `host` whose developer diagnostic panel is drawn when it
    /// is open and the modal is not; the panel then takes the whole window, in place of the HUD
    /// badge and the gear.
    pub fn compose_with_host(
        &mut self,
        width: u32,
        height: u32,
        stats: &HudStats,
        host: Option<&EngineHost>,
    ) -> &OverlayLayer {
        let settings = &self.settings;
        let hud_on = settings.hud_mode != HudMode::Off;
        let diagnostic = host.filter(|host| host.hud.is_open());
        let mut regions: Vec<HudBounds> = Vec::new();
        if self.overlay.is_open() || diagnostic.is_some() {
            regions.push(HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            });
        } else {
            regions.push(SettingsOverlay::gear_bounds_avoiding(
                width,
                height,
                settings.hud_corner,
                hud_on,
            ));
            regions.extend(hud_bounds(
                width,
                height,
                settings.hud_mode,
                settings.hud_corner,
                stats,
            ));
        }
        let overlay = &self.overlay;
        let soundfonts = &self.soundfonts;
        self.layer.update_with_font(
            width,
            height,
            &regions,
            self.font.as_deref(),
            |canvas: &mut OverlayCanvas<'_>| {
                if overlay.is_open() {
                    overlay.render(canvas, settings, soundfonts);
                } else if let Some(host) = diagnostic {
                    host.render_diagnostic_overlay(canvas);
                } else {
                    render_hud(canvas, settings.hud_mode, settings.hud_corner, stats);
                    overlay.render_gear(canvas, settings.hud_corner, hud_on);
                }
            },
        );
        &self.layer
    }

    /// The layer [`Self::compose`] last drew.
    pub fn layer(&self) -> &OverlayLayer {
        &self.layer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::RecordingAudio;
    use wolf_render::Color;
    use wolf_render::overlay::HudCorner;

    use crate::settings_overlay::SettingsTab;

    fn session() -> SettingsSession {
        SettingsSession::new(PlayerSettings::default())
    }

    fn open_on_audio(session: &mut SettingsSession) {
        session.overlay.open(SettingsTab::Audio);
    }

    fn host() -> EngineHost {
        EngineHost::new(crate::AssetLoader::load_from(None))
    }

    /// A face with a glyph for every character of the modal's title.
    fn title_face() -> Arc<fontdue::Font> {
        use wolf_render::test_font::{TestGlyph, synthetic_font_with};
        let glyphs: Vec<TestGlyph> = "SETINGS"
            .chars()
            .map(|c| TestGlyph {
                c,
                advance: 600,
                bottom: 0,
            })
            .collect();
        let bytes = synthetic_font_with("Title", &glyphs, 800);
        Arc::new(fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).unwrap())
    }

    #[test]
    fn the_overlay_is_drawn_in_the_face_and_back_in_the_builtin_font() {
        let (w, h) = (960, 540);
        let stats = HudStats::default();
        let mut session = session();
        session.toggle();
        let builtin = session.compose(w, h, &stats).pixels().to_vec();

        session.set_font(Some(title_face()));
        assert!(session.font().is_some());
        let smooth = session.compose(w, h, &stats).pixels().to_vec();
        assert_ne!(smooth, builtin);
        // The face blends partly covered pixels; the 8 x 8 font paints whole squares.
        let partial = |pixels: &[Color]| pixels.iter().any(|p| p.a != 0 && p.a != 255);
        assert!(partial(&smooth));

        session.set_font(None);
        assert_eq!(session.compose(w, h, &stats).pixels(), builtin);
    }

    #[test]
    fn the_launcher_button_closes_the_modal_and_is_taken_once() {
        let (w, h) = (1060, 2376);
        let mut session = session();
        assert!(!session.take_return_to_launcher());
        session.toggle();
        let button = SettingsOverlay::launcher_bounds(w, h);
        let (x, y) = (
            button.x + i32::try_from(button.width / 2).unwrap(),
            button.y + i32::try_from(button.height / 2).unwrap(),
        );
        assert!(session.press(x, y, w, h));
        assert!(!session.is_open());
        assert!(session.take_return_to_launcher());
        assert!(!session.take_return_to_launcher());
    }

    #[test]
    fn the_modal_toggles_and_freezes_the_game() {
        let mut session = session();
        assert!(!session.is_open() && !session.freezes_game());
        session.toggle();
        assert!(session.is_open() && session.freezes_game());
        session.toggle();
        assert!(!session.freezes_game());
    }

    #[test]
    fn input_is_taken_only_while_open() {
        let mut session = session();
        assert!(!session.nav(SettingsNav::Down));
        assert!(!session.press(5, 5, 1280, 720));
        session.toggle();
        assert!(session.nav(SettingsNav::Down));
        assert!(session.press(5, 5, 1280, 720), "the backdrop is taken too");
        assert!(!session.is_open(), "a press outside the card closes it");
    }

    #[test]
    fn the_gear_opens_the_modal_where_the_hud_leaves_it() {
        let mut session = session();
        let (w, h) = (1280, 720);
        let gear = session.gear_bounds(w, h);
        let (x, y) = (gear.x + 2, gear.y + 2);
        assert!(session.gear_hit(x, y, w, h));
        assert!(session.press(x, y, w, h));
        assert!(session.is_open());
        assert!(
            !session.gear_hit(x, y, w, h),
            "no gear while the modal shows"
        );

        // An active HUD in the top-right corner moves the gear to the top-left.
        session.close();
        session.settings.hud_mode = HudMode::Standard;
        session.settings.hud_corner = HudCorner::TopRight;
        let moved = session.gear_bounds(w, h);
        assert!(moved.x < gear.x);
        assert!(!session.gear_hit(x, y, w, h));
        assert!(session.press(moved.x + 1, moved.y + 1, w, h));
        assert!(session.is_open());
    }

    #[test]
    fn an_edit_is_reported_for_saving_once() {
        let mut session = session();
        assert!(!session.take_save(false));
        session.toggle();
        session.nav(SettingsNav::NextTab);
        assert!(!session.has_unsaved(), "moving between tabs edits nothing");
        open_on_audio(&mut session);
        session.nav(SettingsNav::Left);
        assert_eq!(session.settings().master_volume, 95);
        assert!(session.has_unsaved());
        assert!(!session.take_save(true), "a held pointer defers the save");
        assert!(session.take_save(false));
        assert!(!session.take_save(false), "once per edit");
        session.nav(SettingsNav::Left);
        assert!(session.take_save(false));
    }

    #[test]
    fn a_press_on_the_modal_can_edit_the_settings() {
        let mut session = session();
        let (w, h) = (1280, 720);
        'sweep: for y in (0..h as i32).step_by(4) {
            for x in (0..w as i32).step_by(4) {
                if !session.is_open() {
                    open_on_audio(&mut session);
                }
                session.press(x, y, w, h);
                if session.settings() != &PlayerSettings::default() {
                    break 'sweep;
                }
            }
        }
        assert!(session.settings() != &PlayerSettings::default());
        assert!(session.take_save(false));
    }

    #[test]
    fn a_drag_edits_a_slider_and_nothing_else() {
        let (w, h) = (1280, 720);
        let mut session = session();
        // Closed: no drag.
        assert!(!session.drag(640, 360, w, h));

        // A press flips the toggle once; the finger moving on edits nothing more.
        session.overlay.open(SettingsTab::Controls);
        let toggle = SettingsOverlay::row_bounds(w, h, 3);
        let (x, y) = (toggle.x + 4, toggle.y + 4);
        assert!(session.press(x, y, w, h));
        assert!(session.settings().left_handed);
        assert!(session.take_save(false));
        for step in 0..20 {
            assert!(!session.drag(x + step, y, w, h));
        }
        assert!(session.settings().left_handed);
        assert!(!session.has_unsaved(), "a drag over a toggle is no edit");

        // Over a slider it follows the pointer and is an edit.
        let slider = SettingsOverlay::row_bounds(w, h, 1);
        let right = slider.x + i32::try_from(slider.width).unwrap();
        assert!(session.press(slider.x + 4, slider.y + 4, w, h));
        assert!(session.drag(right, slider.y + 4, w, h));
        assert_eq!(session.settings().pad_opacity, 1.0);
        assert!(session.has_unsaved());
        assert!(!session.take_save(true), "a held pointer defers the save");
    }

    #[test]
    fn replacing_the_settings_is_an_edit_only_when_they_differ() {
        let mut session = session();
        session.replace_settings(PlayerSettings::default());
        assert!(!session.has_unsaved());
        session.replace_settings(PlayerSettings {
            master_volume: 10,
            ..PlayerSettings::default()
        });
        assert!(session.has_unsaved());
        assert_eq!(session.settings().master_volume, 10);
    }

    #[test]
    fn the_volumes_follow_the_edits_through_the_wrapped_audio() {
        let recording = RecordingAudio::new();
        let mut session = SettingsSession::new(PlayerSettings {
            master_volume: 50,
            ..PlayerSettings::default()
        });
        let audio = session.wrap_audio(Box::new(recording.clone()));
        audio.play_bgm(&wolf_core::BgmTrack::from_percents(
            "BGM/a.ogg".into(),
            100,
            100,
        ));
        assert!((recording.log().bgm.unwrap().volume - 0.5).abs() < 1e-6);

        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(recording.log().bgm_levels.is_empty(), "unchanged volumes");
        session.replace_settings(PlayerSettings {
            master_volume: 100,
            ..session.settings().clone()
        });
        session.sync_host(&mut host, false);
        assert_eq!(recording.log().bgm_levels, vec![2.0]);
        session.sync_host(&mut host, false);
        assert_eq!(recording.log().bgm_levels.len(), 1, "applied once per edit");
    }

    #[test]
    fn clearing_the_audio_lets_go_of_the_wrapped_engine() {
        struct Probe(std::rc::Rc<std::cell::Cell<bool>>);
        impl wolf_core::AudioEngine for Probe {
            fn play_sound(&self, _: &wolf_core::audio::SoundEffect) {}
            fn play_bgm(&self, _: &wolf_core::BgmTrack) {}
            fn stop_bgm(&self) {}
        }
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let dropped = std::rc::Rc::<std::cell::Cell<bool>>::default();
        let mut session = session();
        let audio = session.wrap_audio(Box::new(Probe(dropped.clone())));
        drop(audio);
        assert!(!dropped.get(), "the volume handle still holds the engine");
        session.clear_audio();
        assert!(dropped.get(), "the engine is gone with its handle");
        // A second clear, or a sync with no audio, is harmless.
        session.clear_audio();
        session.sync_host(&mut host(), false);
    }

    #[test]
    fn the_host_follows_the_tap_switches_and_no_clip() {
        let mut session = session();
        let mut host = host();
        session.sync_host(&mut host, false);
        assert!(host.tap_to_walk && host.tap_interact);
        assert!(!host.events.world.no_clip);

        session.replace_settings(PlayerSettings {
            tap_to_walk: false,
            tap_to_interact: false,
            tap_assist: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(!host.tap_to_walk && !host.tap_interact && host.tap_assist);

        // No-clip counts only with the developer options unlocked, and a held key adds to it.
        session.replace_settings(PlayerSettings {
            no_clip: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(!host.events.world.no_clip, "locked");
        session.sync_host(&mut host, true);
        assert!(host.events.world.no_clip, "the held key");
        session.replace_settings(PlayerSettings {
            no_clip: true,
            developer_options: true,
            ..PlayerSettings::default()
        });
        session.sync_host(&mut host, false);
        assert!(host.events.world.no_clip, "unlocked");
        session.sync_host(&mut host, false);
        assert!(session.no_clip());
    }

    #[test]
    fn compose_draws_the_gear_and_the_hud_and_then_the_modal() {
        let mut session = session();
        let (w, h) = (1280, 720);
        let stats = HudStats {
            fps: 60.0,
            ..HudStats::default()
        };
        let layer = session.compose(w, h, &stats);
        assert_eq!(
            layer.drawn().len(),
            1,
            "the gear alone while the HUD is off"
        );

        session.settings.hud_mode = HudMode::Minimal;
        let layer = session.compose(w, h, &stats);
        assert_eq!(layer.drawn().len(), 2, "gear and HUD");
        let inked = layer
            .pixels()
            .iter()
            .filter(|pixel| **pixel != Color::TRANSPARENT)
            .count();
        assert!(inked > 0);

        session.toggle();
        let layer = session.compose(w, h, &stats);
        assert_eq!(layer.drawn().len(), 1);
        assert_eq!(layer.drawn()[0].width, w, "the modal covers the window");

        session.toggle();
        let layer = session.compose(w, h, &stats);
        let covered = layer.pixels()[(h as usize / 2) * w as usize + w as usize / 2];
        assert_eq!(covered, Color::TRANSPARENT, "the backdrop is gone");
    }

    #[test]
    fn compose_with_a_closed_panel_matches_compose() {
        let (w, h) = (1280, 720);
        let stats = HudStats::default();
        let mut plain = session();
        let expected = plain.compose(w, h, &stats).pixels().to_vec();
        let mut with_host = session();
        let host = host();
        let layer = with_host.compose_with_host(w, h, &stats, Some(&host));
        assert_eq!(layer.pixels(), expected.as_slice());
    }

    #[test]
    fn an_open_panel_takes_the_window_in_place_of_the_hud_and_the_gear() {
        use wolf_render::HudTab;
        let mut session = session();
        session.settings.hud_mode = HudMode::Minimal;
        let mut host = host();
        host.hud.toggle(HudTab::Engine);
        let (w, h) = (1280, 720);
        let stats = HudStats::default();
        let layer = session.compose_with_host(w, h, &stats, Some(&host));
        let [whole] = layer.drawn() else {
            panic!("one full-window region");
        };
        assert_eq!((whole.width, whole.height), (w, h));
        let corner = layer.pixels()[0];
        assert_ne!(corner, Color::TRANSPARENT, "the backdrop dims the window");

        host.hud.close();
        let layer = session.compose_with_host(w, h, &stats, Some(&host));
        assert_eq!(layer.drawn().len(), 2, "gear and HUD are back");
        assert_eq!(layer.pixels()[0], Color::TRANSPARENT);
    }

    #[test]
    fn the_modal_wins_over_the_panel() {
        use wolf_render::HudTab;
        let mut session = session();
        let mut host = host();
        host.hud.toggle(HudTab::Engine);
        session.toggle();
        let (w, h) = (1280, 720);
        let with_both = session
            .compose_with_host(w, h, &HudStats::default(), Some(&host))
            .pixels()
            .to_vec();
        let modal_alone = session
            .compose(w, h, &HudStats::default())
            .pixels()
            .to_vec();
        assert_eq!(with_both, modal_alone);
    }

    #[test]
    fn the_developer_row_closes_the_modal_and_opens_the_panel_on_the_engine_tab() {
        use wolf_render::HudTab;
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        });
        let mut host = host();
        session.sync_host(&mut host, false);
        session.overlay.open(SettingsTab::Developer);
        assert!(session.nav(SettingsNav::Up), "wraps to the last row");
        assert!(session.is_open());
        assert!(!host.hud.is_open());

        assert!(session.nav(SettingsNav::Confirm));
        assert!(!session.is_open(), "the modal is closed at once");
        assert!(!host.hud.is_open(), "the panel opens with the next sync");
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);

        // The request is spent: another sync does not toggle the panel off.
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);
    }

    #[test]
    fn a_press_on_the_developer_row_opens_the_panel_even_over_another_tab() {
        use wolf_render::HudTab;
        let (w, h) = (1280, 720);
        let mut session = SettingsSession::new(PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        });
        let mut host = host();
        host.hud.toggle(HudTab::Audio);
        session.overlay.open(SettingsTab::Developer);
        let row = SettingsOverlay::row_bounds(w, h, 5);
        let (x, y) = (
            row.x + i32::try_from(row.width / 2).unwrap(),
            row.y + i32::try_from(row.height / 2).unwrap(),
        );
        assert!(session.press(x, y, w, h));
        assert!(!session.is_open());
        session.sync_host(&mut host, false);
        assert_eq!(host.hud.tab(), HudTab::Engine);
    }

    #[test]
    fn the_audio_tab_gets_the_players_levels() {
        let mut session = session();
        session.settings.master_volume = 40;
        let mut host = host();
        session.sync_host(&mut host, false);
        host.hud.toggle(wolf_render::HudTab::Audio);
        // The same panel with other levels differs, so the levels reached it.
        let paint = |host: &EngineHost| {
            let mut pixels = vec![Color::TRANSPARENT; 800 * 600];
            host.render_diagnostic_overlay(&mut OverlayCanvas::from_slice(800, 600, &mut pixels));
            pixels
        };
        let first = paint(&host);
        session.settings.master_volume = 90;
        session.edited();
        session.sync_host(&mut host, false);
        assert_ne!(paint(&host), first);
    }

    #[test]
    fn the_hud_never_covers_the_gear() {
        let mut session = session();
        session.settings.hud_mode = HudMode::Detailed;
        session.settings.hud_corner = HudCorner::TopRight;
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080), (2344, 2156)] {
            let stats = HudStats::default();
            let layer = session.compose(w, h, &stats);
            let [a, b] = layer.drawn() else {
                panic!("gear and HUD");
            };
            let apart = a.x + a.width <= b.x
                || b.x + b.width <= a.x
                || a.y + a.height <= b.y
                || b.y + b.height <= a.y;
            assert!(apart, "{w}x{h}: {a:?} {b:?}");
        }
    }

    #[test]
    fn adopted_settings_apply_without_asking_to_be_saved() {
        let mut session = session();
        let mut host = host();
        session.sync_host(&mut host, false);
        session.adopt(PlayerSettings {
            tap_to_walk: false,
            ..PlayerSettings::default()
        });
        assert!(!session.has_unsaved());
        session.sync_host(&mut host, false);
        assert!(!host.tap_to_walk);
        session.adopt(session.settings().clone());
        assert!(!session.take_save(false));
    }

    #[test]
    fn a_new_host_gets_everything_again_after_a_rebind() {
        let mut session = SettingsSession::new(PlayerSettings {
            tap_to_walk: false,
            ..PlayerSettings::default()
        });
        let mut first = host();
        session.sync_host(&mut first, false);
        assert!(!first.tap_to_walk);
        let mut second = host();
        session.sync_host(&mut second, false);
        assert!(second.tap_to_walk, "nothing changed, nothing applied");
        session.rebind();
        session.sync_host(&mut second, false);
        assert!(!second.tap_to_walk);
    }

    #[test]
    fn overlay_stats_come_from_the_host_measurements() {
        let mut host = host();
        let idle = host.overlay_stats(false);
        assert_eq!((idle.fps, idle.frame_time_ms), (0.0, 0.0));
        assert_eq!(idle.heap_bytes, None);
        host.record_ticks(
            std::time::Duration::ZERO,
            1,
            std::time::Duration::from_micros(40),
        );
        host.record_ticks(
            std::time::Duration::from_secs(1),
            60,
            std::time::Duration::from_micros(2400),
        );
        host.record_draw(std::time::Duration::from_micros(700));
        let stats = host.overlay_stats(false);
        assert!(stats.fps > 55.0 && stats.fps < 65.0, "{}", stats.fps);
        assert!((stats.frame_time_ms - 1000.0 / stats.fps).abs() < 1e-3);
        assert_eq!((stats.tick_time_us, stats.draw_time_us), (40, 700));
    }
}
