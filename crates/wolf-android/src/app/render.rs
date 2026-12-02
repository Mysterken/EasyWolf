//! Frames: the library tick, the game frame with the overlays drawn over it, and the presentation
//! settings of the library screen.

use super::*;
impl MobileApp {
    /// The system's theme as the window reports it (`None` when it cannot): for the player whose
    /// theme mode is "System".
    pub(super) fn set_system_theme(&mut self, theme: Option<Theme>) {
        self.system_light = theme.map(|theme| theme == Theme::Light);
        self.session.set_system_light(self.system_light);
    }

    /// Opens the settings over the library as a drawer on a wide window and as a dialog on a
    /// narrow one ([`SettingsPresentation::for_library`]).
    pub(super) fn set_library_presentation(&mut self) {
        let (width, height) = self.screen;
        self.session
            .set_presentation(SettingsPresentation::for_library(
                width,
                height,
                self.session.settings().ui_scale,
            ));
    }

    /// The library screen's clock and its background work: a long press, the picker's answer, the
    /// import's progress and end.
    pub(super) fn tick_launcher(&mut self, elapsed: Duration) {
        if let Mode::Launcher(scene) = &mut self.mode {
            let settings = self.session.settings();
            scene.set_ui_scale(settings.ui_scale);
            scene.set_theme(settings.theme_mode, self.system_light);
            scene.advance(elapsed);
        }
        self.poll_picker();
        self.poll_start();
        self.poll_import();
        self.poll_remove();
        self.poll_patch_job();
        self.poll_created();
        self.poll_saves_plan();
        self.poll_saves_import();
        self.poll_saves_export();
        self.poll_soundfont();
    }

    pub(super) fn request_redraw(&self) {
        if let Some(presenter) = &self.presenter {
            presenter.window.request_redraw();
        }
    }

    /// True while the window and its surface exist.
    pub fn is_presenting(&self) -> bool {
        self.presenter.is_some()
    }

    /// Draws and presents the running game for a redraw: its frame, then the layer over it: the
    /// settings, the developer HUD and the Quick Actions pill, or the touch editor's chrome.
    pub(super) fn redraw_game(&mut self) {
        self.sync_extend_aspect();
        self.draw_game_frame();
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        let settings = self.session.settings();
        presenter.set_display(
            settings.scale_mode,
            settings.portrait_position,
            settings.filter_mode,
        );
        presenter.set_vsync(settings.vsync_mode);
        presenter.set_frame_rate(LOCKED_GAME_FRAME_RATE_HZ);
        let (width, height) = self.screen;
        let detailed = settings.hud_mode == HudMode::Detailed;
        let ui_scale = settings.ui_scale;
        self.host.set_pacing(Some(self.pacing.hud()));
        self.host.set_audio_telemetry(self.audio.telemetry());
        let stats = self.host.overlay_stats(detailed);
        let composing = Instant::now();
        let layer = match &mut self.editor {
            Some(editor) => editor.compose(self.screen, ui_scale),
            None => self
                .session
                .compose_with_host(width, height, &stats, Some(&self.host)),
        };
        self.host.record_ui_overlay(composing.elapsed());
        let presenting = Instant::now();
        presenter.present(&self.host, &self.tracker, layer);
        let present = presenting.elapsed();
        self.adpf.report_actual(wolf_host::perf_hint::frame_work(
            self.host.phase_times(),
            present,
        ));
        self.pacing.end_frame(PresentTimes {
            at: self.epoch.elapsed(),
            acquire: Duration::ZERO,
            present,
        });
    }

    /// Draws the game's frame for a redraw. The settings stand the game still, so the frame shown
    /// is the one it froze on, and drawing it again at every frame of a drag on the drawer is
    /// what a phone cannot afford. It is drawn again only for what shapes it: the screen it fills
    /// and the extended map. Returns whether it drew.
    pub(super) fn draw_game_frame(&mut self) -> bool {
        let frozen = self.game_stands_still();
        // Game.exe runs a tick before its first draw: a frame shown before one would flash the
        // bare initial map ahead of the title.
        if !self.has_stepped && !frozen {
            self.host.input = self.input();
            self.host.step();
            self.has_stepped = true;
        }
        let frame_for = (self.screen, self.session.settings().extend_map);
        let draw = !frozen || self.frozen_frame_for != Some(frame_for);
        if draw {
            // The frames are drawn with the scene renderer of the presenter's GPU, if it has one.
            if let Some(presenter) = self.presenter.as_mut() {
                presenter.sync_scene_renderer(&mut self.host);
            }
            let began = Instant::now();
            self.host.render();
            let spent = began.elapsed();
            self.host.record_draw(spent);
            self.pacing.note_render(spent);
        }
        self.frozen_frame_for = frozen.then_some(frame_for);
        draw
    }

    /// A new map, or a return to the title, lets go of the buttons the player latched on: a toggle
    /// held across a scene change would walk the hero off or stall the next one.
    fn release_latches_on_new_map(&mut self) {
        let marker = (self.host.events.map_id, self.host.title_returns);
        if marker != self.latch_marker {
            self.latch_marker = marker;
            self.tracker.clear_latches();
        }
    }

    /// Runs the ticks that are due at `now` with the current input. While the
    /// library shows nothing runs. Two fingers resting on the game for
    /// `LONG_PRESS_SECONDS` return to the library; fingers that drag (a wheel scroll) are not
    /// resting.
    pub fn tick(&mut self, now: Instant) -> TickReport {
        self.poll_update_check();
        self.repeat_stick();
        // When the first of the ticks this wake-up runs is due.
        let due = self.timestep.next_tick();
        let ticks = self.timestep.advance(now);
        if matches!(self.mode, Mode::Launcher(_)) {
            self.tick_launcher(self.timestep.elapsed(ticks));
            return TickReport {
                ticks: 0,
                text_entry: None,
            };
        }
        self.step_controls_scan();
        // The settings are put to work on every tick, so an edit of the pad (opacity, size, side,
        // layout) or of the host's switches shows on the very next frame, whichever way it was
        // made. Unchanged settings cost a comparison.
        self.apply_settings();
        // The modal and the touch editor stand the game still; the time that passes is not caught
        // up afterwards.
        if self.game_stands_still() {
            return TickReport {
                ticks: 0,
                text_entry: None,
            };
        }
        let mut text_entry = None;
        if ticks > 0 {
            self.has_stepped = true;
            let typing = self.host.text_entry.is_some();
            // A finger resting on the game turns into a right click.
            self.pointer.advance(self.timestep.elapsed(ticks));
            // A message or a menu that opened takes the drag from the invisible joystick.
            self.update_map_stick();
            self.host.input = self.input();
            let began = Instant::now();
            // The developer fast-forward runs several ticks for each one that is due.
            let simulated = ticks.saturating_mul(self.session.tick_multiplier(
                self.hardware_keys.fast_forward_held() || self.tracker.fast_forward_held(),
            ));
            for _ in 0..simulated {
                self.host.step();
            }
            let spent = began.elapsed();
            self.host
                .record_ticks(now.saturating_duration_since(self.epoch), simulated, spent);
            self.pacing.note_ticks(TickBatch {
                due: due.saturating_duration_since(self.epoch),
                interval: self.timestep.elapsed(1),
                ran_at: began.saturating_duration_since(self.epoch),
                ticks: simulated,
                spent,
            });
            // The game's ExitGame ends the game, not the app, when there is a library to return to.
            if self.host.should_exit && self.library.is_some() {
                self.show_library();
                return TickReport {
                    ticks,
                    text_entry: None,
                };
            }
            self.tracker.advance(ticks);
            self.buzz_for_haptics();
            // A tap made between ticks has now been seen by one.
            self.pointer.end_frame();
            text_entry = self.follow_text_entry(typing);
            self.title.observe(&self.host);
            self.release_latches_on_new_map();
            if self.library.is_some() && self.game_fingers.len() >= 2 && !self.tracker.has_drifted()
            {
                self.long_press_ticks += ticks;
                if self.long_press_ticks >= LONG_PRESS_SECONDS * self.fps {
                    self.show_library();
                    return TickReport {
                        ticks,
                        text_entry: None,
                    };
                }
            } else {
                self.long_press_ticks = 0;
            }
        }
        TickReport { ticks, text_entry }
    }
}
