//! A redraw: the frame-locked ticks, the game's frame (held while the settings freeze
//! it), the overlay, the present (left out while it would change nothing) and the pacing
//! figures.

use super::present_gate::PresentState;
use super::*;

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
        }
        self.ensure_first_tick();
        self.expire_title_flash();
        self.sync_extend_aspect();
        let rendered = self.draw_frame();
        self.present_frame(rendered, locked.is_some());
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
        let poll = self.pads.poll(swap);
        let was_open = self.session.is_open();
        if poll.toggle_settings && self.host.text_entry.is_none() {
            self.session.toggle();
            self.settings_touched(was_open);
        } else if let Some(nav) = poll.nav
            && was_open
        {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
    }

    /// Draws the game's frame; `None` when it was not drawn. The settings stand the game
    /// still: the frame shown is the one it froze on, drawn once, not again at every frame
    /// of a drag on the modal.
    fn draw_frame(&mut self) -> Option<Duration> {
        // The developer pause stands the game still too: a frame step changes the frame
        // generation, which draws the stepped frame once.
        let frozen = self.session.freezes_game() || self.debug_paused || self.runtime.paused();
        let draw = !frozen || self.frozen_at != Some(self.host.frame_generation());
        let mut rendered = None;
        if draw {
            let began = Instant::now();
            self.host.render();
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
        let layer = self.session.layer();
        let state = PresentState {
            scene: self.host.frame_generation(),
            gpu: self.host.gpu_frame().is_some(),
            window: (size.width, size.height),
            look,
            vsync,
            overlay: (layer.revision(), layer.size()),
        };
        // While start-up work is left, every frame is presented.
        if self.after_first_frame.is_done() && self.present_gate.skips(&state, locked) {
            self.pacing.frame_skipped(Instant::now());
            return;
        }
        let timing = presenter.present(&self.host, layer);
        self.present_gate.record(state, timing);
        if timing.shown {
            self.after_first_frame.presented();
            if let Some(rendered) = rendered {
                self.pacing.note_render(rendered);
            }
            let figures =
                self.pacing
                    .frame_presented(Instant::now(), timing, self.host.hud.is_open());
            if let Some(figures) = figures {
                self.host.set_pacing(Some(figures));
            }
        }
        // The present waits for the display, which paces the next frame; a
        // minimized window has nothing to wait for and restarts on a resize.
        if locked && size.width > 0 && size.height > 0 {
            presenter.window().request_redraw();
        }
    }
}
