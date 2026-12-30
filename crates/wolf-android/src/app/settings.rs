//! The player's settings: reading them, applying them to the host and writing them back.

use super::*;
use wolf_text::tr;
impl MobileApp {
    /// The player's settings as the app holds them now.
    pub fn player_settings(&self) -> &PlayerSettings {
        self.session.settings()
    }

    /// Takes the policy of the packaged game's manifest ([`crate::files::bundled_policy`]): the
    /// settings modal, the quick bar island, the developer panel and the Back button follow it,
    /// and its locks are written over the settings. Call it before [`Self::set_settings`], which
    /// then reads the file between the manifest's defaults and its locks.
    pub fn set_policy(&mut self, policy: SettingsPolicy) {
        self.session.set_policy(policy);
        // A pack that names its on-screen buttons has them at once: a bundled game is never
        // scanned, and a scan would not change them.
        if let Some(mode) = PadMode::from_layout(self.session.policy().controls().pad_buttons()) {
            self.tracker.set_mode(mode);
        }
        self.apply_settings();
        self.overlay_dirty = true;
    }

    /// Whether the policy has a settings modal: without one, Back is the game's cancel key.
    pub(super) fn settings_menu_enabled(&self) -> bool {
        self.session.policy().settings_menu_enabled()
    }

    /// Puts the player's settings to work: the gamepad's size, side and look, then what the host
    /// owns (volumes, tap switches, no-clip). Cheap enough to run on every tick.
    pub(super) fn apply_settings(&mut self) {
        // The automatic control follows the game on screen, 4-way in the library.
        let hero_directions = match self.mode {
            Mode::Game => self.host.events.character_settings.directions,
            Mode::Launcher(_) => 4,
        };
        let mut options = PadOptions::for_game(self.session.settings(), hero_directions)
            .with_touch_layout(*self.session.policy().controls().touch_layout());
        // A game that changes its movement never swaps the control under the finger on it.
        let held = self
            .tracker
            .holds_dpad()
            .then(|| self.tracker.options().style);
        options.style = self
            .session
            .settings()
            .dpad_style
            .on_screen(hero_directions, held);
        // The editor shows the pad whatever the player's layout and style, and places it by the
        // player's size and side.
        self.sync_editor_options(options);
        let shown = if self.editor.is_some() {
            options.for_editing()
        } else {
            options
        };
        if *self.tracker.options() != shown {
            self.tracker.set_options(shown);
        }
        self.sync_touch_editor_entry();
        let swapped = self.session.settings().pad_confirm_cancel_swap;
        self.hardware_keys.set_confirm_cancel_swap(swapped);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_pad_swap(swapped);
        }
        self.session
            .sync_host(&mut self.host, self.hardware_keys.no_clip());
        // A preset without a pad needs walking by tapping, unless the pack keeps it off.
        self.host.tap_to_walk = self.session.settings().tap_to_walk
            || (self.tracker.walks_by_tapping()
                && self.session.policy().locked_value("tap_to_walk") != Some("0"));
        // How frames are drawn between ticks.
        let settings = self.session.settings();
        self.host.frame_interpolation = settings.frame_interpolation;
        self.host.subpixel_scrolling = settings.subpixel_scrolling;
        self.host.camera_smoothing = settings.camera_smoothing;
        self.sync_keep_screen_on();
        self.sync_quick_bar();
        // The developer panel's Copy and Report chips: the share sheet, where "Copy" is one of
        // the targets.
        if let Some(clip) = self.session.take_hud_copy() {
            let shared = self
                .picker
                .as_ref()
                .is_some_and(|picker| picker.share_text("EasyWolf developer panel", &clip.text));
            self.session
                .set_hud_copy_status(clip.copy, if shared { "Shared" } else { "Failed" });
        }
        self.pointer.set_long_press_ms(self.host.long_press_ms);
        self.pointer.set_swipe_step_mm(self.host.swipe_step_mm);
        self.pointer
            .set_two_finger_cancel(self.host.two_finger_cancel);
        self.pointer
            .set_touch_conversion(self.host.touch_conversion());
    }

    /// Whether the screen is to stay on now: a game is playing and the pack keeps the screen on.
    pub(super) fn wants_screen_on(&self) -> bool {
        matches!(self.mode, Mode::Game) && self.session.policy().android_features().keep_screen_on
    }

    /// Tells the window to keep the screen on, or not, when that has changed.
    pub(super) fn sync_keep_screen_on(&mut self) {
        let wanted = self.wants_screen_on();
        if self.keep_screen_on_applied == Some(wanted) {
            return;
        }
        if let Some(apply) = &self.keep_screen_on {
            apply(wanted);
            self.keep_screen_on_applied = Some(wanted);
        }
    }

    /// Shows the quick bar island in a game, and hides it over the library and while the game
    /// asks for text (the input box has the touches then). Hiding it lets go of its keys.
    pub(super) fn sync_quick_bar(&mut self) {
        let shown = matches!(self.mode, Mode::Game)
            && self.host.text_entry.is_none()
            && self.editor.is_none();
        self.session.set_quick_bar_visible(shown);
    }

    /// Puts the volume settings in front of the host's audio. The new host starts from a clean
    /// slate, so everything is applied again.
    pub(super) fn install_settings(&mut self) {
        let inner = std::mem::replace(&mut self.host.audio, Box::new(NullAudio));
        self.host.audio = self.session.wrap_audio(inner);
        self.session.rebind();
        self.install_speech();
        self.apply_settings();
    }

    /// Gives the host the app's voice, if it has one, behind the volume settings.
    pub(super) fn install_speech(&mut self) {
        if let Some(speech) = &self.speech {
            let shared = Box::new(SharedSpeech(Rc::clone(speech)));
            self.host
                .set_speech_engine(self.session.wrap_speech(shared));
        }
    }

    /// Silences the app's voice: what a game was saying ends with it, and does not go on over
    /// another app.
    pub(super) fn cancel_speech(&self) {
        if let Some(speech) = &self.speech {
            speech.cancel();
        }
    }

    /// Writes the settings to their file when an edit is waiting. `held` is a finger still on the
    /// modal, which defers the write so a slider drag saves once.
    pub(super) fn save_settings(&mut self, held: bool) {
        if !self.session.take_save(held) {
            return;
        }
        let edited = self.session.settings().clone();
        let Some(store) = &mut self.settings else {
            return;
        };
        // A game's settings write only what differs from the system's, to the game's own file;
        // the system's go to theirs.
        let result = match (self.session.context(), &self.game_scope) {
            (SettingsContext::Game { .. }, Some(scope)) => store
                .settings()
                .taking_menu_language(&edited)
                .map_or(Ok(()), |system| store.save_settings(system))
                .and_then(|()| {
                    edited
                        .save_override(store.settings(), &scope.file)
                        .map_err(|error| tr::messages_the_game_s_settings_could(&error))
                }),
            _ => store.save_settings(edited),
        };
        if let Err(message) = result {
            log::warn!("{message}");
        }
    }

    /// The settings the modal edits now: the system's, with the overrides of the game in
    /// [`Self::game_scope`] over them while the context is that game's.
    pub(super) fn effective_settings(&self) -> Option<PlayerSettings> {
        let base = self.settings.as_ref()?.settings();
        Some(match (self.session.context(), &self.game_scope) {
            (SettingsContext::Game { .. }, Some(scope)) => {
                PlayerSettings::load_override(base, &scope.file)
            }
            _ => base.clone(),
        })
    }

    /// Drops the overrides of the game whose settings the library opened, and shows the system
    /// settings in the modal, which stays open.
    pub(super) fn reset_game_settings(&mut self) {
        if let Some(scope) = &self.game_scope
            && let Err(error) = wolf_host::settings::delete_override(&scope.file)
        {
            log::warn!("The game's settings could not be reset: {error}");
        }
        if let Some(store) = &self.settings {
            self.session.apply_defaults(store.settings().clone());
        }
    }

    /// Gives "Save anywhere" the folder of the running game's moments, beside its saves;
    /// `None` (the library, a game that runs unsaved) keeps none.
    pub(crate) fn keep_moments(&mut self, saves: Option<&std::path::Path>) {
        // A phone is played with fingers.
        self.session.set_touch_screen(true);
        use wolf_host::moments::MomentFolder;
        self.session.close_panel();
        let folder = saves.map(MomentFolder::beside);
        self.session
            .set_moment_files(folder.map(|folder| Box::new(folder) as _));
    }

    /// Tells the session the time: what a new moment is stamped with.
    pub(super) fn stamp_moment_time(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let offset = self.utc_offset(i64::try_from(now.as_secs()).unwrap_or(i64::MAX));
        self.session
            .set_moment_time(u64::try_from(now.as_millis()).unwrap_or(u64::MAX), offset);
    }

    /// Saves whatever is left, at the moments the app can end without notice.
    pub(super) fn flush_settings(&mut self) {
        self.save_settings(false);
    }

    /// Takes the settings the library screen's jobs wrote to the store as the player's.
    pub(super) fn adopt_stored_settings(&mut self) {
        if let Some(settings) = self.effective_settings() {
            self.session.adopt(settings);
        }
    }

    /// The modal opened or closed, or an edit was made: the game lets go of its fingers when the
    /// modal opens, the settings reach the host, and the screen is drawn again.
    pub(super) fn settings_touched(&mut self, was_open: bool) {
        // "Reset to Defaults" of a game's settings, opened from the library, drops the overrides
        // and keeps the modal open on the system settings.
        if self.session.take_reset_to_defaults() {
            self.reset_game_settings();
        }
        // "Return to Launcher" ends the game for the library; with no library to return to the
        // press only closes the modal.
        if self.session.take_return_to_launcher()
            && self.library.is_some()
            && matches!(self.mode, Mode::Game)
        {
            self.show_library();
            return;
        }
        self.take_gamepad_bindings();
        self.serve_about();
        let open = self.session.freezes_game();
        if open && !was_open {
            self.release_touches();
        }
        self.stamp_moment_time();
        self.apply_settings();
        self.save_settings(open && !self.modal_fingers.is_empty());
        // "Customize Touch Layout" closed the modal: the editor opens over the paused game.
        if self.session.take_touch_editor_request() {
            self.open_touch_editor();
        }
        // The library's modal is closed: a game's settings were opened over it, and the system's
        // are what it shows again.
        if !open
            && matches!(self.mode, Mode::Launcher(_))
            && matches!(self.session.context(), SettingsContext::Game { .. })
        {
            self.leave_game_scope();
        }
        self.overlay_dirty = true;
    }

    /// Keeps the player's settings in `file`, and the SoundFont they choose in the folder
    /// `soundfonts_dir`. The settings are read now; a missing or corrupt file gives the defaults.
    pub fn set_settings(&mut self, file: std::path::PathBuf, soundfonts_dir: std::path::PathBuf) {
        // A packaged game's manifest ([`Self::set_policy`]) puts its defaults under the file and
        // its locks over it.
        let store = SettingsStore::load_with_policy(file, soundfonts_dir, self.session.policy());
        self.session.adopt(store.settings().clone());
        let chosen = store.settings().shared_games_dir.clone();
        self.settings = Some(store);
        self.sync_favorites();
        self.setup_about();
        self.setup_storage();
        // The folder the player chose for the games last time.
        if let (Some(dir), Some(library)) = (chosen, &mut self.library)
            && library.set_custom_games_dir(Some(PathBuf::from(dir)))
        {
            library.prepare();
            self.refresh_games();
        }
        // A packaged game is running already: its audio and gamepad follow the file now.
        self.apply_settings();
        self.refresh_settings();
    }
}
