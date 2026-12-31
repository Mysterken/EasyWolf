//! Frames: the library tick, the game frame with the overlays drawn over it, and the presentation
//! settings of the library screen.

use super::*;

/// The time between two frames drawn between ticks when presenting does not pace them: 120 a
/// second.
pub(super) const UNPACED_FRAME_INTERVAL: Duration = Duration::from_micros(8_333);

/// What a drawn frame depends on while the game stands still: the screen, the extended map and
/// the display size the scene is drawn at.
pub(super) type FrameFor = ((u32, u32), bool, Option<(u32, u32)>);

/// When the next frame between two ticks is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NextFrame {
    /// Ask the window for a frame now.
    pub(super) redraw: bool,
    /// Wake then for the following one, if that is before the next tick.
    pub(super) wake: Option<Instant>,
}

/// The next frame of a game in motion. A presenter that waits for the display is asked at once,
/// and the wait paces it; else frames are [`UNPACED_FRAME_INTERVAL`] apart.
pub(super) fn next_motion_frame(
    waits_for_vblank: bool,
    last_render: Option<Instant>,
    now: Instant,
) -> NextFrame {
    if waits_for_vblank {
        return NextFrame {
            redraw: true,
            wake: None,
        };
    }
    let due = last_render.map_or(now, |last| last + UNPACED_FRAME_INTERVAL);
    let redraw = now >= due;
    NextFrame {
        redraw,
        wake: Some(if redraw {
            now + UNPACED_FRAME_INTERVAL
        } else {
            due
        }),
    }
}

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
        // A long press that ran out opened a sheet: it asks for its rows now, not at the
        // next touch.
        self.run_launcher_events();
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
        self.poll_check();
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

    /// Draws a frame of what is on screen. An icon tapped while the app was out of sight is
    /// read first, so that no frame of the library comes between the tap and the game.
    pub(super) fn redraw(&mut self) {
        self.poll_shortcut();
        let Mode::Launcher(scene) = &mut self.mode else {
            self.redraw_game();
            return;
        };
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        presenter.set_frame_rate(NO_FRAME_RATE_PREFERENCE_HZ);
        let (width, height) = self.screen;
        // The settings modal is the only thing drawn over the library; closed, it and the layer
        // a game left behind hold nothing.
        self.session.release_frames();
        let layer = self.session.freezes_game().then(|| {
            self.session
                .compose(width, height, &wolf_render::overlay::HudStats::default())
        });
        presenter.present_launcher(scene, layer);
    }

    /// Draws and presents the running game for a redraw: its frame, then the layer over it: the
    /// settings, the developer HUD and the Quick Actions pill, or the touch editor's chrome.
    pub(super) fn redraw_game(&mut self) {
        self.sync_extend_aspect();
        // Before the frame is drawn: its display size follows where the presenter places it.
        let top = self.game_top();
        if let Some(presenter) = &mut self.presenter {
            let settings = self.session.settings();
            presenter.set_display(
                settings.scale_mode,
                settings.portrait_position,
                settings.filter_mode,
                top,
            );
        }
        // The list of moments can be opened by ways that change no setting: it is told the
        // time before it is first drawn, or it dates them as of 1970, in UTC.
        if self.session.panel().is_some() {
            self.stamp_moment_time();
        }
        self.draw_game_frame();
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        let settings = self.session.settings();
        presenter.set_vsync(settings.vsync_mode);
        // Frames between ticks take whatever rate the display runs at.
        presenter.set_frame_rate(if self.host.frame_interpolation {
            NO_FRAME_RATE_PREFERENCE_HZ
        } else {
            LOCKED_GAME_FRAME_RATE_HZ
        });
        let (width, height) = self.screen;
        let detailed = settings.hud_mode == HudMode::Detailed;
        let ui_scale = settings.ui_scale;
        let stats = self.figures.frame(settings.hud_mode, || {
            self.host.set_pacing(Some(self.pacing.hud()));
            self.host.set_audio_telemetry(self.audio.telemetry());
            self.host.overlay_stats(detailed)
        });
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
        self.tick_phase.queued(Instant::now(), presenter.behind());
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

    /// Whether frames are to be drawn between the ticks: a game is running and something on
    /// screen is still on its way.
    pub(super) fn draws_between_ticks(&self) -> bool {
        matches!(self.mode, Mode::Game)
            && !self.game_stands_still()
            && self.host.frame_interpolation
            && self.host.has_visual_motion()
    }

    /// Whether the ticks are to run at a set place in the display's refresh cycle: a game whose
    /// pictures are those of its ticks. Frames drawn between ticks follow the display already,
    /// and place the motion by the schedule's own times.
    pub(super) fn locks_tick_phase(&self) -> bool {
        matches!(self.mode, Mode::Game) && !self.draws_between_ticks()
    }

    /// The display size to draw the game's frame at, so it is shown texel for pixel: with
    /// "Subpixel Scrolling" on and the GPU drawing the frames.
    fn display_output_size(&self) -> Option<(u32, u32)> {
        if !self.host.subpixel_scrolling || self.host.gpu_frame().is_none() {
            return None;
        }
        self.presenter
            .as_ref()?
            .target_display_size(self.host.scene_size())
    }

    /// Renders the frame shown at `now` and returns the display size it was drawn for. A game
    /// standing still is drawn as its last tick left it; a running one as far between its last
    /// two ticks as `now` is.
    fn render_at(&mut self, frozen: bool, now: Instant) -> Option<(u32, u32)> {
        let output = self.display_output_size();
        if !frozen {
            let since = self
                .last_render
                .replace(now)
                .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
            let alpha = self.timestep.alpha(now);
            self.host.render_frame_at(alpha, since, output);
            return output;
        }
        // The time it stands still is not a frame interval.
        self.last_render = None;
        self.host.render_frame_at(1.0, Duration::ZERO, output);
        // The frame just drawn may be the first to tell the display size, or to change the
        // scene's: no other one follows while the game stands still.
        let settled = self.display_output_size();
        if settled != output {
            self.host.render_frame_at(1.0, Duration::ZERO, settled);
        }
        settled
    }

    /// Draws the game's frame for a redraw. The settings stand the game still, so the frame shown
    /// is the one it froze on, and drawing it again at every frame of a drag on the drawer is
    /// what a phone cannot afford. It is drawn again only for what shapes it: the screen it fills
    /// and the extended map, and the size it is shown at. Returns whether it drew.
    pub(super) fn draw_game_frame(&mut self) -> bool {
        let frozen = self.game_stands_still();
        // Game.exe runs a tick before its first draw: a frame shown before one would flash the
        // bare initial map ahead of the title.
        if !self.has_stepped && !frozen {
            self.host.input = self.input();
            self.follow_walk_release();
            self.host.step();
            self.has_stepped = true;
        }
        // The frames are drawn with the scene renderer of the presenter's GPU, if it has one. A
        // new window has a new one, so the frame the game froze on is drawn again for it.
        let new_renderer = self
            .presenter
            .as_mut()
            .is_some_and(|presenter| presenter.sync_scene_renderer(&mut self.host));
        let extend_map = self.session.settings().extend_map;
        let mut frame_for = (self.screen, extend_map, self.display_output_size());
        let draw = !frozen || new_renderer || self.frozen_frame_for != Some(frame_for);
        if draw {
            let began = Instant::now();
            frame_for.2 = self.render_at(frozen, began);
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
        self.poll_shortcut();
        self.repeat_stick();
        // When the first of the ticks this wake-up runs is due.
        let due = self.timestep.next_tick();
        let locked = self.locks_tick_phase();
        let ticks = self.tick_phase.advance(&mut self.timestep, now, locked);
        // A frame the display did not take is given again. A running game draws the next one
        // anyway; a still one, or the library, would leave the screen as it was.
        if ticks > 0 && self.presenter.as_ref().is_some_and(Presenter::skipped) {
            self.overlay_dirty = true;
        }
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
            self.follow_walk_release();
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
                let halted = self.host.halted_by();
                self.show_library();
                if let Some(refusal) = halted {
                    self.say(refusal.to_string());
                }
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
