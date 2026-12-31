//! A redraw: the frame-locked ticks, the game's frame (held while the settings freeze
//! it), the overlay, the present (left out while it would change nothing) and the pacing
//! figures; and what asks for the frames a fast display shows between two ticks.

use wolf_render::Camera2D;

use super::present_gate::PresentState;
use super::*;
use crate::options::TickSource;
use wolf_host::gamepad::{R3_BIT, SELECT_BIT};

/// The refresh rate frames between ticks are paced by when the monitor reports none, in
/// millihertz.
const UNKNOWN_REFRESH: u32 = 120_000;

/// The time between two refreshes of a monitor at `refresh_millihertz`.
pub(super) fn display_interval(refresh_millihertz: Option<u32>) -> Duration {
    let mhz = refresh_millihertz
        .filter(|&mhz| mhz > 0)
        .unwrap_or(UNKNOWN_REFRESH);
    Duration::from_nanos(1_000_000_000_000 / u64::from(mhz))
}

/// What asks for the frames between two ticks of timer-paced ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BetweenTicks {
    /// Nothing: a frame a tick.
    Nothing,
    /// The present waits for the display, so each frame asks for the next.
    Chain,
    /// The present does not wait, so a deadline at the display's rate asks for them.
    Deadline,
}

/// `moving`: the next frame would differ from the last. `waits`: presenting waits for the
/// display.
const fn between_ticks(moving: bool, minimized: bool, waits: bool) -> BetweenTicks {
    match (moving && !minimized, waits) {
        (false, _) => BetweenTicks::Nothing,
        (true, true) => BetweenTicks::Chain,
        (true, false) => BetweenTicks::Deadline,
    }
}

/// What a present of the host's frame and the session's overlay would put on a `window`.
pub(super) fn present_state(
    host: &EngineHost,
    session: &SettingsSession,
    window: (u32, u32),
    look: ScaleLook,
    vsync: VsyncMode,
) -> PresentState {
    let layer = session.layer();
    PresentState {
        scene: host.frame_generation(),
        gpu: host.gpu_frame().is_some(),
        window,
        look,
        vsync,
        overlay: (layer.revision(), layer.size()),
    }
}

impl DesktopApp {
    /// The window asked for a frame.
    pub(super) fn on_redraw(&mut self) {
        self.present_gate.begin_redraw();
        self.take_audio_links();
        self.poll_pads();
        // Frame-locked ticks run first, so the frame shows their result.
        let locked = self.vsync.as_mut().map(|steps| {
            let due = steps.next_due();
            (due, steps.frame(Instant::now()))
        });
        if let Some((due, ticks)) = locked {
            self.run_ticks(ticks, due.unwrap_or_else(Instant::now));
            self.watch_vsync(Instant::now(), ticks);
        }
        self.ensure_first_tick();
        self.expire_title_flash();
        self.sync_extend_aspect();
        self.settle_rest();
        let rendered = self.draw_frame();
        self.present_frame(rendered, self.vsync.is_some());
        self.feel_ui_cues();
        let ticks = self.host.take_haptics();
        self.pads.haptics(ticks, self.session.settings().haptics);
    }

    /// Plays the cues the settings modal raised in the frame just composed, which is when it opens
    /// and closes: the strongest as a sound on the game's output and as a pulse on the pads that
    /// rumble, under the player's volume and `haptics` settings.
    pub(super) fn feel_ui_cues(&mut self) {
        let cues = self.session.take_ui_cues();
        if cues.is_empty() {
            return;
        }
        let settings = self.session.settings();
        if let Some(voice) = &self.ui_voice {
            voice.play_frame(&cues, settings);
        }
        self.pads.ui_cues(&cues, settings.haptics);
    }

    /// Reads the gamepads for this frame's ticks. Start opens and closes the settings, as `F2`
    /// does; while they are open, a button that went down steers them as its arrow, Enter or
    /// Escape key would.
    fn poll_pads(&mut self) {
        let swap = self.session.settings().pad_confirm_cancel_swap;
        let was_open = self.session.freezes_game();
        let mut kept = 0;
        if self.session.panel_allowed(PlayPanelKind::Messages) {
            kept |= SELECT_BIT;
        }
        if self.session.panel_allowed(PlayPanelKind::SaveAnywhere) {
            kept |= R3_BIT;
        }
        self.pads.keep(kept);
        let poll = self.pads.poll(swap, was_open);
        if poll.messages && self.open_panel_from_game(PlayPanelKind::Messages) {
            // Select opened or closed the history.
        } else if poll.save_anywhere && self.open_panel_from_game(PlayPanelKind::SaveAnywhere) {
            // The right stick's button did the same for "Save anywhere".
        } else if poll.toggle_settings && self.host.text_entry.is_none() {
            self.session.toggle();
            self.settings_touched(was_open);
        } else if let Some(nav) = poll.nav
            && was_open
        {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
    }

    /// Whether no tick moves the game on: the settings, the developer pause, a pause out of
    /// focus or the developer HUD holds it.
    pub(super) fn holds_game_still(&self) -> bool {
        self.session.freezes_game()
            || self.debug_paused
            || self.runtime.paused()
            || self.host.hud.is_open()
    }

    /// Gives the frame lock up for the timer when its ticks run too fast for the display to
    /// be pacing them. Only `--tick-source auto` does; `vsync` asked for the lock.
    fn watch_vsync(&mut self, now: Instant, ticks: u32) {
        if self.options.tick_source != TickSource::Auto || self.vsync.is_none() {
            return;
        }
        if self.holds_game_still() {
            self.vsync_watchdog.reset();
            return;
        }
        if !self.vsync_watchdog.observe(now, ticks, self.fps) {
            return;
        }
        let notice = "presenting does not wait for the display (vsync forced off by the \
                      graphics driver?); ticks move to the timer";
        eprintln!("notice: {notice}");
        self.display_unpaced = true;
        self.pace_ticks(None);
        let refresh = self
            .presenter
            .as_ref()
            .and_then(|presenter| refresh_rate(presenter.window()));
        let choice = TickChoice {
            vsync: None,
            notice: Some(notice.to_owned()),
        };
        self.update_pacing_facts(refresh, &choice);
    }

    /// What asks for the next frame before the next tick, with the ticks on the timer.
    fn between_ticks(&self) -> BetweenTicks {
        let Some(presenter) = &self.presenter else {
            return BetweenTicks::Nothing;
        };
        let size = presenter.window().inner_size();
        let minimized =
            size.width == 0 || size.height == 0 || presenter.window().is_minimized() == Some(true);
        let moving =
            self.vsync.is_none() && !self.holds_game_still() && self.host.has_visual_motion();
        let waits = presenter.waits_for_display() && !self.display_unpaced;
        between_ticks(moving, minimized, waits)
    }

    /// Asks for the next frame at once when the present that follows paces it.
    fn chain_redraw(&self) {
        if self.between_ticks() == BetweenTicks::Chain {
            self.request_redraw();
        }
    }

    /// Asks for the frames between ticks that no present paces, and returns when to wake:
    /// `wake`, or the next such frame if that is sooner.
    pub(super) fn pace_display_frames(
        &mut self,
        wake: Option<Instant>,
        ran_ticks: bool,
    ) -> Option<Instant> {
        if self.between_ticks() != BetweenTicks::Deadline {
            self.next_display_frame = None;
            return wake;
        }
        let now = Instant::now();
        let interval = self.display_interval;
        // A tick has just asked for a frame: the next one is an interval from it.
        let due = self.next_display_frame.filter(|_| !ran_ticks);
        let next = match due {
            Some(due) if now < due => due,
            Some(due) => {
                self.request_redraw();
                // A late wake-up does not owe the frames it missed.
                Some(due + interval)
                    .filter(|&next| next > now)
                    .unwrap_or(now + interval)
            }
            None => now + interval,
        };
        self.next_display_frame = Some(next);
        Some(wake.map_or(next, |wake| wake.min(next)))
    }

    /// How far the frame drawn at `now` is from the tick before the last one to the last one,
    /// and the time since the previous frame. A game standing still shows its last tick.
    fn frame_timing(&mut self, now: Instant) -> (f32, Duration) {
        if self.holds_game_still() {
            self.last_render = None;
            return (1.0, Duration::ZERO);
        }
        let alpha = self
            .vsync
            .as_ref()
            .map_or_else(|| self.timestep.alpha(now), VsyncSteps::alpha);
        let render_dt = self
            .last_render
            .replace(now)
            .map_or(Duration::ZERO, |previous| {
                now.saturating_duration_since(previous)
            });
        (alpha, render_dt)
    }

    /// The size in window pixels for the scene renderer to draw the next frame at; `None`
    /// to draw it at the game's own size.
    fn output_size(&self) -> Option<(u32, u32)> {
        if !self.host.subpixel_scrolling || self.host.gpu_frame().is_none() {
            return None;
        }
        // The scene the frame will have, which "Extend Map" widens to the window's shape.
        let nominal = self.host.resolution();
        let scene = self
            .extend_aspect()
            .filter(|_| self.host.events.world.map_zoom.is_neutral())
            .map_or(nominal, |aspect| {
                Camera2D::extended_size(aspect, nominal.0, nominal.1)
            });
        self.presenter.as_ref()?.target_display_size(scene)
    }

    /// Draws the game's frame; `None` when it was not drawn. The settings stand the game
    /// still: the frame shown is the one it froze on, drawn once, not again at every frame
    /// of a drag on the modal.
    pub(super) fn draw_frame(&mut self) -> Option<Duration> {
        // The developer pause stands the game still too: a frame step changes the frame
        // generation, which draws the stepped frame once.
        let frozen = self.session.freezes_game() || self.debug_paused || self.runtime.paused();
        let draw = !frozen || self.frozen_at != Some(self.host.frame_generation());
        let mut rendered = None;
        if draw {
            let began = Instant::now();
            let (alpha, render_dt) = self.frame_timing(began);
            let output_size = self.output_size();
            self.host.render_frame_at(alpha, render_dt, output_size);
            let elapsed = began.elapsed();
            self.host.record_draw(elapsed);
            rendered = Some(elapsed);
        }
        self.frozen_at = frozen.then(|| self.host.frame_generation());
        rendered
    }

    /// Composes the overlay and presents the frame; `rendered` is the time the game's frame
    /// took to draw this redraw, when it was drawn, and `locked` whether the ticks follow
    /// the display.
    fn present_frame(&mut self, rendered: Option<Duration>, locked: bool) {
        // The list of moments can be opened by ways that change no setting: it is told the
        // time before it is first drawn, or it dates them as of 1970, in UTC.
        if self.session.panel().is_some() {
            self.stamp_moment_time();
        }
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        let look = ScaleLook::of(&self.options, self.session.settings());
        let vsync = self.session.settings().vsync_mode;
        presenter.set_look(look);
        presenter.set_vsync(vsync);
        let size = presenter.window().inner_size();
        let detailed = self.session.settings().hud_mode == HudMode::Detailed;
        self.host.set_audio_telemetry(
            self.audio_probe
                .as_ref()
                .map(crate::audio::AudioProbe::telemetry),
        );
        let stats = self.host.overlay_stats(detailed);
        let composed = Instant::now();
        self.session
            .compose_with_host(size.width, size.height, &stats, Some(&self.host));
        self.host.record_ui_overlay(composed.elapsed());
        let state = present_state(
            &self.host,
            &self.session,
            (size.width, size.height),
            look,
            vsync,
        );
        let layer = self.session.layer();
        // While start-up work is left, every frame is presented.
        if self.after_first_frame.is_done() && self.present_gate.skips(&state, locked) {
            self.pacing.frame_skipped(Instant::now());
            // A frame at the start of a move can match the one shown: the next one, which
            // presents, must still be asked for.
            self.chain_redraw();
            return;
        }
        let timing = presenter.present(&self.host, layer);
        self.present_gate.record(state, timing);
        if timing.shown {
            if let Some(path) = self.ready_file.take() {
                crate::ready::report(&path);
            }
            self.after_first_frame.presented();
            if let Some(rendered) = rendered {
                self.pacing.note_render(rendered);
            }
            // The detailed pill shows the 1% low with the overlay closed.
            let hud_needs_pacing = self.host.hud.is_open() || detailed;
            let figures = self
                .pacing
                .frame_presented(Instant::now(), timing, hud_needs_pacing);
            if let Some(figures) = figures {
                self.host.set_pacing(Some(figures));
            }
        }
        // The present waits for the display, which paces the next frame; a
        // minimized window has nothing to wait for and restarts on a resize.
        if locked && size.width > 0 && size.height > 0 {
            presenter.window().request_redraw();
        } else if timing.shown {
            self.chain_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::app::tests::rig;

    #[test]
    fn frames_between_ticks_follow_how_presenting_waits() {
        assert_eq!(between_ticks(true, false, true), BetweenTicks::Chain);
        assert_eq!(between_ticks(true, false, false), BetweenTicks::Deadline);
        for waits in [true, false] {
            assert_eq!(between_ticks(false, false, waits), BetweenTicks::Nothing);
            assert_eq!(between_ticks(true, true, waits), BetweenTicks::Nothing);
        }
    }

    #[test]
    fn the_display_interval_is_the_monitors_or_that_of_120_hz() {
        assert_eq!(display_interval(Some(100_000)), Duration::from_millis(10));
        let at_120 = Duration::from_nanos(8_333_333);
        assert_eq!(display_interval(None), at_120);
        assert_eq!(display_interval(Some(0)), at_120);
    }

    #[test]
    fn a_frame_is_timed_from_the_one_before_and_a_still_game_shows_its_last_tick() {
        let mut rig = rig("frame-timing");
        let app = &mut rig.app;
        let start = Instant::now();
        app.timestep.reset(start);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(app.frame_timing(start), (0.0, Duration::ZERO));
        let (alpha, render_dt) = app.frame_timing(at(5));
        assert!((alpha - 0.3).abs() < 0.01, "{alpha}");
        assert_eq!(render_dt, Duration::from_millis(5));

        app.debug_paused = true;
        assert_eq!(app.frame_timing(at(8)), (1.0, Duration::ZERO));
        app.debug_paused = false;
        assert_eq!(app.frame_timing(at(9)).1, Duration::ZERO, "no time passed");

        app.vsync = Some(VsyncSteps::new(4, 60));
        assert_eq!(app.frame_timing(at(10)).0, 0.0, "counted, not timed");
    }

    /// Runs the watchdog on 300 frame-locked ticks, `every` apart, moving `now` on.
    fn run_locked(app: &mut DesktopApp, now: &mut Instant, every: Duration) {
        for _ in 0..300 {
            *now += every;
            app.watch_vsync(*now, 1);
        }
    }

    #[test]
    fn auto_leaves_a_frame_lock_whose_ticks_run_too_fast() {
        let mut rig = rig("vsync-watchdog");
        let app = &mut rig.app;
        app.pace_ticks(Some(VsyncSteps::new(1, 60)));
        let mut now = Instant::now();
        run_locked(app, &mut now, Duration::from_micros(16_667));
        assert!(app.vsync.is_some() && !app.display_unpaced);
        run_locked(app, &mut now, Duration::from_micros(8_333));
        assert!(app.vsync.is_none() && app.display_unpaced);
        assert!(app.auto_timer.is_some());
        assert_eq!(app.timestep.spin(), AUTO_SPIN);
    }

    #[test]
    fn a_frame_lock_that_was_asked_for_or_a_still_game_is_not_watched() {
        let mut rig = rig("vsync-unwatched");
        let app = &mut rig.app;
        let fast = Duration::from_micros(8_333);
        let mut now = Instant::now();
        app.pace_ticks(Some(VsyncSteps::new(1, 60)));
        app.debug_paused = true;
        run_locked(app, &mut now, fast);
        assert!(app.vsync.is_some());

        app.debug_paused = false;
        app.options.tick_source = TickSource::Vsync;
        run_locked(app, &mut now, fast);
        assert!(app.vsync.is_some());
    }
}
