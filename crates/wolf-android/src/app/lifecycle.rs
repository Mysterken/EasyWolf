//! The app's life: starting and leaving a game, the surface, resizes, focus, memory trim, suspend and
//! resume.

use super::*;
use wolf_text::tr;
/// The window's size when the surface is still unbound to a usable one but
/// the window now has one. On Android the window often reports `(0, 0)` at
/// `Resumed` and the system's `Resized` may never follow, which would leave
/// the screen blank for good.
pub(super) fn unreported_size(
    bound: PhysicalSize<u32>,
    window: PhysicalSize<u32>,
) -> Option<PhysicalSize<u32>> {
    let usable = |size: PhysicalSize<u32>| size.width > 0 && size.height > 0;
    (!usable(bound) && usable(window)).then_some(window)
}

/// A small synthetic game, standing in for the engine while the library shows.
/// How hard Android asks the app to give memory back, for the `level` its `onTrimMemory` callback
/// gets (`ComponentCallbacks2.TRIM_MEMORY_*`); `None` for a level that asks for nothing (below
/// `TRIM_MEMORY_RUNNING_MODERATE`, 5).
///
/// - 5 to 9 (`RUNNING_MODERATE`): [`MemoryPressureLevel::Moderate`].
/// - 10 to 15 (`RUNNING_LOW`, `RUNNING_CRITICAL`): [`MemoryPressureLevel::Critical`].
/// - 20 and above (`UI_HIDDEN`, and the background levels `BACKGROUND`, `MODERATE`, `COMPLETE`):
///   [`MemoryPressureLevel::Hidden`].
///
/// The levels between (16 to 19) are none Android sends and ask for nothing.
pub fn memory_pressure_for_trim_level(level: i32) -> Option<MemoryPressureLevel> {
    match level {
        5..=9 => Some(MemoryPressureLevel::Moderate),
        10..=15 => Some(MemoryPressureLevel::Critical),
        20.. => Some(MemoryPressureLevel::Hidden),
        _ => None,
    }
}

impl MobileApp {
    /// Puts the modal back on the system settings, after the game's were saved: the library shows
    /// them, and the next game's overrides are read when it is opened.
    pub(super) fn leave_game_scope(&mut self) {
        self.game_scope = None;
        self.clear_game_controls();
        self.session.set_context(SettingsContext::System, false);
        self.adopt_stored_settings();
    }

    pub(super) fn reapply_system_ui(&mut self) {
        if let Some(apply) = &self.system_ui {
            apply();
        }
        if let Some(read) = &self.safe_top {
            let top = read();
            self.session.set_safe_top(top);
            if let Some(editor) = &mut self.editor {
                editor.safe_top = top;
            }
        }
    }

    /// True once Back was pressed on the library: the app should end.
    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// True once the app should end: Back on the library, or the one packaged game's `ExitGame`.
    pub fn wants_exit(&self) -> bool {
        self.exit_requested || self.host.should_exit
    }

    /// Starts the game at `index` of the library screen. A library that can read the game on a
    /// worker thread does so behind a "Starting ..." bar (the screen keeps drawing, so the system
    /// does not call the app unresponsive) and `MobileApp::poll_start` enters the game when it is
    /// read; one that cannot starts it before the call returns. A game that cannot be read keeps
    /// the library up with the reason at the bottom. A tap while something else runs is ignored.
    pub fn start_game(&mut self, index: usize) {
        if self.modal_job_running() {
            return;
        }
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let (Some(game), Some(library)) = (scene.games().get(index).cloned(), &mut self.library)
        else {
            return;
        };
        if game.is_installable {
            // An archive is not played in place: Confirm on its card unpacks it.
            self.install_game(index);
            return;
        }
        // Asked here, so that it cannot be missed, and the game waits for the answer.
        if let Some(found) = library.own_saves(&game) {
            scene.ask_own_saves(found.files);
            self.own_saves_asked = Some((game.slug, found));
            return;
        }
        let scope = library.settings_file(&game).map(|file| GameScope {
            title: game.title.clone(),
            slug: game.slug.clone(),
            file,
        });
        let cache = library.controls_cache();
        let known = self
            .controls_found
            .get(&game.slug)
            .copied()
            .or_else(|| cache.as_ref()?.load(&game.slug));
        match library.prepare_start(&game, known.is_none()) {
            Some(Ok(job)) => {
                scene.show_task(tr::messages_starting_title(&game.title));
                scene.set_import_cancellable(false);
                self.start_job = Some(StartGameJob {
                    job,
                    game,
                    scope,
                    known,
                });
                self.sync_wake_lock();
                self.sync_orientation();
                if let Some(presenter) = &mut self.presenter {
                    presenter.prepare_scene_renderer();
                }
            }
            Some(Err(message)) => scene.set_message(Some(format!("{}: {message}", game.title))),
            None => {
                // A game not yet scanned is scanned while it plays; the pad shows every button
                // until then.
                let scan_files = if known.is_none() {
                    library.scan_files(&game)
                } else {
                    None
                };
                match library.start(&game) {
                    Ok(session) => {
                        self.running_game = Some((game.slug.clone(), game.title.clone()));
                        self.note_launched(&game.slug);
                        self.begin(session, scope);
                        self.begin_controls(&game.slug, known, scan_files);
                    }
                    Err(message) => {
                        scene.set_message(Some(format!("{}: {message}", game.title)));
                    }
                }
            }
        }
    }

    /// Sets the pad for the game that began: from what is known of it, else from a scan that the
    /// frames of the game step.
    pub(super) fn begin_controls(
        &mut self,
        slug: &str,
        known: Option<wolf_core::KeyRequirements>,
        files: Option<Arc<dyn GameFiles>>,
    ) {
        self.controls_scan = None;
        match known {
            Some(found) => {
                self.controls_found.insert(slug.to_owned(), found);
                self.tracker.set_mode(self.pad_mode_for(Some(&found)));
                self.session.set_quick_keys(found.suggested_quick_keys());
                self.refresh_gamepad_remap();
            }
            None => {
                self.tracker.set_mode(self.pad_mode_for(None));
                // The island offers only its own buttons until the scan says what the game reads.
                self.session.set_quick_keys(Vec::new());
                self.controls_scan = files.map(|files| ControlsScan {
                    slug: slug.to_owned(),
                    scanner: wolf_host::game_controls::ControlsScanner::new(files),
                });
            }
        }
    }

    /// Reads a few more files of the running game's scan; once it is done the pad follows it and
    /// the result is kept so the game is not scanned again.
    pub(super) fn step_controls_scan(&mut self) {
        let Some(scan) = &mut self.controls_scan else {
            return;
        };
        let Some(found) = scan.scanner.step(CONTROLS_SCAN_FILES_PER_FRAME) else {
            // A game with nothing to read stays as it is: every button.
            if scan.scanner.progress() >= 1.0 {
                self.controls_scan = None;
            }
            return;
        };
        let Some(scan) = self.controls_scan.take() else {
            return;
        };
        if let Some(cache) = self
            .library
            .as_ref()
            .and_then(|library| library.controls_cache())
            && let Err(error) = cache.save(&scan.slug, found)
        {
            log::warn!("The controls of {} were not kept: {error}", scan.slug);
        }
        self.controls_found.insert(scan.slug, found);
        self.tracker.set_mode(self.pad_mode_for(Some(&found)));
        self.session.set_quick_keys(found.suggested_quick_keys());
        self.refresh_gamepad_remap();
    }

    /// The pad's buttons: the pack's `pad_buttons` when it names a layout, else what the controls
    /// scan found (`found`), else every button (a game not yet scanned).
    pub(super) fn pad_mode_for(&self, found: Option<&wolf_core::KeyRequirements>) -> PadMode {
        PadMode::from_layout(self.session.policy().controls().pad_buttons())
            .or_else(|| found.map(PadMode::of))
            .unwrap_or_default()
    }

    /// Tells the details sheet of game `index` what the game reads, when that is known.
    pub(super) fn show_controls_for(&mut self, index: usize) {
        let Some(slug) = self
            .scene()
            .and_then(|scene| scene.games().get(index))
            .map(|game| game.slug.clone())
        else {
            return;
        };
        let found = self
            .controls_found
            .get(&slug)
            .copied()
            .or_else(|| self.library.as_ref()?.controls_cache()?.load(&slug));
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_controls(&slug, found.map(|found| found.summary()).as_deref());
        }
    }

    /// Runs `session` in place of whatever showed. `scope` is where the game's overrides of the
    /// settings are kept: the game runs with them over the system's, and its gear edits them.
    pub(super) fn begin(&mut self, session: Session, scope: Option<GameScope>) {
        self.release_touches();
        self.editor = None;
        self.spent_fingers.clear();
        self.tracker.clear_latches();
        match &scope {
            Some(scope) => self.session.set_context(
                SettingsContext::Game {
                    title: scope.title.clone(),
                    game_id: scope.slug.clone(),
                },
                true,
            ),
            None => self.session.set_context(SettingsContext::System, true),
        }
        self.game_scope = scope;
        self.load_game_controls();
        self.adopt_stored_settings();
        self.session.close();
        self.session
            .set_presentation(SettingsPresentation::SideDrawer);
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.quick_fingers.clear();
        self.host = prepared(session.host);
        self.install_settings();
        self.keep_moments(session.saves.as_deref());
        self.audio = session.audio;
        self.fps = session.fps;
        self.timestep = FixedTimestep::new(session.fps, Instant::now());
        // What the last game asked of the graphics chip says nothing of this one.
        self.tick_phase = crate::vsync_clock::TickPhase::default();
        self.pacing = PacingStats::new(PACING_FRAMES);
        self.figures = Default::default();
        self.has_stepped = false;
        self.last_render = None;
        self.mode = Mode::Game;
        self.sync_orientation();
        self.sync_keep_screen_on();
        self.sync_quick_bar();
        self.host.set_window_active(self.presenter.is_some());
        if self.presenter.is_some() {
            self.audio.resume();
        }
        self.request_redraw();
    }

    /// Ends the running game and shows the library again, rescanned. The
    /// engine is dropped: its audio stops and its textures are freed.
    pub fn show_library(&mut self) {
        let Some(library) = &mut self.library else {
            return;
        };
        let remembered = library.remembered();
        let games = match &remembered {
            Some(_) => Vec::new(),
            None => library.scan(),
        };
        self.forget_check();
        if remembered.is_some() {
            self.check = self
                .library
                .as_mut()
                .and_then(|library| library.begin_check());
        }
        self.flush_settings();
        self.session.close();
        // The game's settings are a drawer; the library's are one too when the window is wide
        // enough, and a dialog in the middle of a narrow portrait screen.
        self.set_library_presentation();
        self.leave_game_scope();
        self.running_game = None;
        self.switch_to = None;
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.quick_fingers.clear();
        self.editor = None;
        self.spent_fingers.clear();
        self.release_touches();
        self.controls_scan = None;

        // The game's music must not outlive it: stop every sink, and let go of the volume handle
        // that keeps the audio engine (and its output stream) alive.
        self.host.audio.stop_bgm();
        for channel in 0..BGS_CHANNELS {
            self.host.audio.stop_bgs(channel);
        }
        self.host.audio.stop_sounds(None);
        self.audio.pause();
        self.session.clear_audio();
        self.cancel_speech();

        self.keep_moments(None);
        self.host = idle_host();
        self.audio = Box::new(NoAudioHandle);
        let mut scene = LauncherScene::new(games, self.screen.0, self.screen.1);
        scene.set_font(self.ui_font.clone());
        scene.set_ui_scale(self.session.settings().ui_scale);
        scene.set_theme(self.session.settings().theme_mode, self.system_light);
        let known = remembered.is_some();
        if let Some(list) = remembered {
            scene.show_shelved(list);
        }
        self.mode = Mode::Launcher(Box::new(scene));
        self.sync_orientation();
        self.sync_keep_screen_on();
        self.sync_quick_bar();
        self.session.set_quick_keys(Vec::new());
        // The library follows its background work (an import, a removal, a restore) at 60 Hz,
        // whatever pace the game it replaces ran at.
        self.timestep = FixedTimestep::new(LIBRARY_HZ, Instant::now());
        self.last_render = None;
        if known {
            self.sync_after_list();
        } else {
            self.sync_favorites();
            self.sync_patches();
            self.sync_saves();
            self.sync_shortcuts();
            self.sync_location();
            self.remember_games();
        }
        self.refresh_settings();
        self.clear_seen_notifications();
        self.request_redraw();
    }

    /// Where the frame shown ([`EngineHost::shown_frame`]: the game's, or the wider map "Extend
    /// Map" draws around it) is drawn on the screen.
    pub(super) fn game_viewport(&self) -> Viewport {
        let frame = self.host.shown_frame();
        // The presenter places the picture by the size of the texture it holds, which is not the
        // frame's when the GPU drew the scene at the display's size.
        let (width, height) = self
            .host
            .gpu_frame()
            .and_then(wolf_render::gpu::GpuRenderer::output)
            .map_or((frame.width, frame.height), |drawn| {
                (drawn.width(), drawn.height())
            });
        let settings = self.session.settings();
        Viewport::for_mode(
            settings.scale_mode,
            settings.portrait_position,
            width,
            height,
            self.screen.0,
            self.screen.1,
        )
        .below(self.game_top(), self.screen.0, self.screen.1)
    }

    /// The row the game starts at or below on an upright screen with room to spare: under the
    /// camera hole and the closed handle of the quick bar, which would else cover the top of the
    /// game's own menus. The touch controls are placed against the screen and do not move.
    pub(super) fn game_top(&self) -> u32 {
        self.session
            .quick_bar_closed_height(self.screen.0, self.screen.1)
    }

    /// Gives the host the shape of the screen when "Extend Map" is on, so it draws the map out
    /// to the screen's edges; none otherwise or before the screen has a size.
    pub(super) fn sync_extend_aspect(&mut self) {
        let (width, height) = self.screen;
        let aspect = (self.session.settings().extend_map && width > 0 && height > 0)
            .then_some(width as f32 / height as f32);
        self.host.set_extend_aspect(aspect);
    }

    /// The screen changed size: the controls are laid out again. A resize to the size already
    /// shown is ignored: hiding the system bars makes the system send one, which would hide them
    /// again for good and drop the finger of a tap in progress. A surface created for the same
    /// size (after `Resumed`) is not bound to it yet, so that still goes through.
    pub(super) fn on_resize(&mut self, size: PhysicalSize<u32>) {
        let bound = self.presenter.as_ref().is_none_or(|p| p.size == size);
        if (size.width, size.height) == self.screen && bound {
            return;
        }
        self.reapply_system_ui();
        self.screen = (size.width, size.height);
        self.tracker.resize(size.width, size.height);
        self.editor_resized();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.resize(size.width, size.height);
        }
        if let Some(presenter) = &mut self.presenter {
            presenter.resize(size);
        }
    }

    /// The window gained or lost focus. Lifts are not delivered once it
    /// loses it; the system bars may be back when it gains it.
    pub(super) fn on_focus(&mut self, focused: bool) {
        self.window_focused = focused;
        if focused {
            self.reapply_system_ui();
            // The system's All files access page may have run meanwhile.
            if self.sync_shared_folder() {
                self.refresh_games();
                self.refresh_settings();
            }
            self.clear_seen_notifications();
        } else {
            self.flush_settings();
            self.modal_fingers.clear();
            self.panel_fingers.clear();
            self.quick_fingers.clear();
            self.spent_fingers.clear();
            self.release_touches();
        }
        self.host.set_window_active(focused);
    }

    /// Android's `onTrimMemory(level)`: gives the engine's caches back as far as the `level` asks
    /// ([`memory_pressure_for_trim_level`]).
    pub fn on_trim_memory(&mut self, level: i32) {
        if let Some(level) = memory_pressure_for_trim_level(level) {
            self.trim_memory(level);
        }
    }

    /// The system wants memory back: the running game drops the pictures it is not showing, and
    /// the glyphs it keeps, as far as `level` asks. Logged at error level, which the phone's
    /// logcat shows, since a kill that follows needs its cause.
    pub(super) fn trim_memory(&mut self, level: MemoryPressureLevel) {
        let dropped = self.host.trim_memory(level);
        log::error!("memory pressure {level:?}: dropped {dropped} cached pictures");
    }

    /// The activity lost its window: nothing may be drawn until the next
    /// `Resumed`, and no lift events will arrive for the fingers down.
    pub fn suspend(&mut self) {
        self.window_focused = false;
        // What it reads may be changed while the app is away.
        self.forget_check();
        self.just_listed = false;
        self.flush_settings();
        self.presenter = None;
        self.modal_fingers.clear();
        self.panel_fingers.clear();
        self.quick_fingers.clear();
        self.spent_fingers.clear();
        self.release_touches();
        self.host.set_window_active(false);
        self.host.input = wolf_core::InputSnapshot::default();
        self.audio.pause();
        self.ui_audio.close();
        self.cancel_speech();
    }

    pub(super) fn resume(&mut self, window: Arc<Window>) -> Result<(), PresenterError> {
        self.reapply_system_ui();
        let presenter = Presenter::new(window)?;
        self.screen = (presenter.size.width, presenter.size.height);
        self.tracker
            .resize(presenter.size.width, presenter.size.height);
        self.editor_resized();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.resize(presenter.size.width, presenter.size.height);
        }
        // The picker or the system's settings may have run meanwhile, and files may have come or
        // gone: list them again.
        self.list_after_return();
        presenter.window.request_redraw();
        presenter
            .window
            .set_ime_allowed(self.host.text_entry.is_some());
        let theme = presenter.window.theme();
        self.presenter = Some(presenter);
        self.set_system_theme(theme);
        self.host.set_window_active(true);
        self.window_focused = true;
        self.clear_seen_notifications();
        if self.switch_to.is_none() {
            self.audio.resume();
        }
        self.timestep.reset(Instant::now());
        // The gap while the app was away is not a frame interval.
        self.last_render = None;
        self.pacing = PacingStats::new(PACING_FRAMES);
        self.figures = Default::default();
        Ok(())
    }
}
