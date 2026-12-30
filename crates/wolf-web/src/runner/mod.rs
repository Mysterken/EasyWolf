//! The running game: the per-frame tick and present, the settings overlay and its
//! storage, the streaming progress, and the shutdown.

use super::*;

mod input;

pub(super) const IME_SENTINEL: &str = "\u{200B}";

/// The running game and what it is shown on.
pub(super) struct Runner {
    pub(super) host: EngineHost,
    pub(super) keys: KeyMap,
    pub(super) clock: TickClock,
    pub(super) presenter: Presenter,
    pub(super) document: Document,
    /// The hidden `<input>` that has the focus while the input box is open.
    pub(super) ime_input: HtmlInputElement,
    /// An IME composition is in flight in `ime_input`.
    pub(super) composing: bool,
    /// `compositionend` just committed its text: Safari fires one more
    /// `input` for it, which must not type the text a second time. Cleared by
    /// that `input`, or at the next frame for browsers that fire none.
    pub(super) just_composed: bool,
    /// The page shows the input box as open (see [`Self::sync_text_entry`]).
    pub(super) entry_open: bool,
    pub(super) navigator: Navigator,
    pub(super) audio: WebAudio,
    /// The archive the game streams from, when it does.
    pub(super) streaming: Option<StreamingSource>,
    /// When the map on screen is a new one to prefetch for.
    pub(super) prefetch: PrefetchTrigger,
    /// The transfer the host holds for a map still downloading.
    pub(super) transfer_guard: TransferGuard,
    /// Fetches in the background the rest of the archive the game streams
    /// from, when it does.
    pub(super) saturator: Option<ArchiveSaturator>,
    /// Keeps the screen on while the game runs.
    pub(super) wake_lock: WakeLock,
    /// Frames run; the overlay's download progress is read every few.
    pub(super) frames: u32,
    /// The player's settings, and the modal that edits them.
    pub(super) session: SettingsSession,
    /// Where the settings are kept, when the browser lets the page keep anything.
    pub(super) storage: Option<LocalStorage>,
    /// The canvas the settings modal, the diagnostic HUD and the gear are shown on.
    pub(super) overlay: OverlayCanvas,
    /// The pointers that went down on the gear or the modal: the settings own them until they lift.
    pub(super) modal_pointers: HashSet<u64>,
    /// The pointers that went down on the quick bar island: it owns them until they lift, so the
    /// game sees neither their moves nor their lifts.
    pub(super) quick_pointers: HashSet<u64>,
    /// What the gamepads held at the last frame the settings modal was open: the baseline a new
    /// press is told from. `None` while the modal is closed.
    pub(super) modal_pad: Option<InputSnapshot>,
    /// What of the gamepads the game may read.
    pub(super) pad_gate: wolf_host::gamepad::PadGate,
    /// The keys the settings or a panel took and that are not up yet: their repeats are not
    /// the game's.
    pub(super) taken_keys: HashSet<String>,
    /// The pointers that went down on the open diagnostic panel, with the buffer y the last
    /// scrolled line and the last pan were measured from: the panel owns them until they lift.
    pub(super) panel_pointers: HashMap<u64, (i32, i32)>,
    /// The overlay changed and has to be drawn again, ticks or not.
    pub(super) overlay_dirty: bool,
    /// The size the overlay was last drawn at: a standing game is drawn again when the page's
    /// size leaves it.
    pub(super) overlay_size: (u32, u32),
    /// The no-clip chord (`Alt+Ctrl`): while held, no-clip besides the developer setting.
    pub(super) no_clip_chord: NoClipChord,
    /// A developer fast-forward key (`F5`, backquote) is held.
    pub(super) fast_forward_held: bool,
    /// The gamepad as the page was last dressed.
    pub(super) pad_look: Option<PadLook>,
    /// The page's focus and visibility under the pack's `[runtime]` table: what mutes the sound,
    /// pauses the game and guards the exit.
    pub(super) page: PageRuntime,
    /// The game's title, and the title the page shows now (the game may set its own in system
    /// string 60).
    pub(super) title: String,
    pub(super) title_shown: String,
}

impl Runner {
    /// Gets the map a held transfer waits for and lets it go on once the map
    /// and its images are here; a map that cannot be fetched drops the
    /// transfer, as a missing one always has.
    pub(super) fn guard_transfer(&mut self) {
        let Some(source) = &self.streaming else {
            return;
        };
        let pending = self.host.pending_transfer().map(|p| p.target_map_id);
        match self.transfer_guard.next(pending) {
            GuardAction::Idle => {}
            GuardAction::Fetch { map_id, status } => source.hydrate_transfer(map_id, status),
            GuardAction::Resume => match self.host.resume_pending_transfer() {
                Ok(true) => {}
                Ok(false) => {
                    audio::warn("map transfer skipped: the map is not readable");
                    self.host.cancel_pending_transfer();
                }
                Err(error) => audio::warn(&format!("map transfer skipped: {error:?}")),
            },
            GuardAction::GiveUp => {
                audio::warn("map transfer skipped: the map could not be fetched");
                self.host.cancel_pending_transfer();
            }
        }
    }

    /// Puts the saturator of a streamed game in turbo mode.
    pub(super) fn download_all(&self) {
        if let Some(saturator) = &self.saturator {
            saturator.set_turbo(true);
        }
    }

    /// How far the streamed archive is stored; `None` for a game that is not
    /// streamed.
    pub(super) fn stream_progress(&self) -> Option<StreamProgress> {
        self.saturator.as_ref().map(ArchiveSaturator::progress)
    }

    /// Hands the overlay how far the streamed archive is stored, a few times
    /// a second.
    pub(super) fn sync_stream_progress(&mut self) {
        const EVERY_FRAMES: u32 = 30;
        self.frames = self.frames.wrapping_add(1);
        if self.frames % EVERY_FRAMES != 1 {
            return;
        }
        self.host.set_stream_progress(self.stream_progress());
    }

    /// Fetches the files of the map on screen and of the maps it leads to
    /// ahead of need, the first frame on it: the game's boot map, and each
    /// map a transfer brings it to.
    pub(super) fn prefetch_scene(&mut self) {
        let Some(source) = &self.streaming else {
            return;
        };
        if self.prefetch.entered(self.host.events.map_id) {
            source.prefetch(self.host.current_scene_dependencies());
        }
    }

    /// Runs the ticks due at `now` (a `requestAnimationFrame` timestamp)
    /// and presents the frame if any ran, or if something on screen is still
    /// moving between two ticks; MIDI music is rendered ahead every frame.
    pub(super) fn frame(&mut self, now: f64) {
        self.transfer_guard.tick();
        self.guard_transfer();
        self.sync_stream_progress();
        self.prefetch_scene();
        if let Some(source) = &self.streaming {
            source.fetch_demanded();
        }
        // Safari's trailing `input` arrives within the `compositionend` task.
        self.just_composed = false;
        // A key or touch button may have closed the box since the last frame.
        self.sync_text_entry();
        let ticks = self.clock.advance(now);
        self.modal_gamepad();
        // The modal stands the game still, and so does a page the pack pauses out of focus; the
        // time that passes is not caught up afterwards (the clock has counted those ticks).
        let stands_still = self.session.freezes_game() || self.page.paused();
        if stands_still {
            self.clock.pause_frames();
        }
        if ticks == 0 || stands_still {
            self.audio.pump();
            // No tick draws after a resize behind a modal: both canvases are drawn here.
            let resized = stands_still && self.overlay.buffer_size() != self.overlay_size;
            self.overlay_dirty |= resized;
            // A display faster than the game shows the motion between its ticks.
            if !stands_still && self.host.has_visual_motion() {
                self.draw_game_frame(now);
            } else if resized || self.presenter.awaits_repaint() {
                // The game stands still behind the modal, but a restored context is blank.
                self.present_frame();
            }
            // A switch still sliding on the open modal asks for frames as well.
            if std::mem::take(&mut self.overlay_dirty) || self.session.is_animating() {
                self.refresh_overlay();
            }
            return;
        }
        self.keys
            .set_gamepad(self.pad_gate.game(poll_gamepads(&self.navigator)));
        // A finger resting on the canvas turns into a right click.
        self.keys.advance_pointer(self.clock.elapsed(ticks));
        self.keys.set_touch_conversion(self.host.touch_conversion());
        let mut input = self
            .keys
            .snapshot_with_rules(self.session.policy().controls());
        self.session.add_quick_bar_input(&mut input);
        self.host.input = input;
        let stops = &mut self.host.events.walk_release_stops;
        *stops = self.keys.walk_release_stops(*stops);
        let began = now_ms();
        // The developer fast-forward runs several ticks for each one that is due.
        let simulated = ticks.saturating_mul(self.session.tick_multiplier(self.fast_forward_held));
        for _ in 0..simulated {
            self.host.step();
        }
        // A transfer a tick held for its map starts fetching it right away.
        self.guard_transfer();
        // One short buzz for the haptic ticks of the frame, where the browser can.
        if wants_buzz(self.host.take_haptics(), self.session.settings().haptics) {
            vibrate(&self.navigator, TAP_VIBRATION_MS);
        }
        self.host.record_ticks(
            Duration::from_secs_f64(now.max(0.0) / 1000.0),
            simulated,
            Duration::from_secs_f64((now_ms() - began).max(0.0) / 1000.0),
        );
        // A click made between frames has now been seen by a tick.
        self.keys.end_frame();
        self.update_title();
        self.sync_text_entry();
        self.audio.pump();
        let canvas = self.presenter.canvas();
        self.host.set_extend_aspect(extend_aspect(
            self.session.settings().extend_map,
            (canvas.client_width(), canvas.client_height()),
        ));
        self.draw_game_frame(now);
        self.overlay_dirty = false;
        self.refresh_overlay();
    }

    /// Draws the frame shown at `now`, as far between the last two ticks as
    /// `now` is, and presents it.
    fn draw_game_frame(&mut self, now: f64) {
        let since = self.clock.frame_interval(now);
        let alpha = self.clock.alpha(now);
        let began = now_ms();
        self.host.render_frame_at(alpha, since, None);
        self.host.record_draw(Duration::from_secs_f64(
            (now_ms() - began).max(0.0) / 1000.0,
        ));
        self.present_frame();
    }

    /// Shows the host's frame; a frame already uploaded is not uploaded again.
    pub(super) fn present_frame(&mut self) {
        if let Err(error) = self
            .presenter
            .present_generation(self.host.shown_frame(), self.host.frame_generation())
        {
            web_sys::console::error_1(&error);
        }
        // A graphics context that came back had lost the other canvases' pixels with it.
        if self.presenter.take_restored() {
            self.overlay.invalidate();
            self.overlay_dirty = true;
        }
    }

    /// Draws the overlay again: the settings modal when it is open, else the diagnostic HUD of
    /// the settings and the gear.
    pub(super) fn refresh_overlay(&mut self) {
        let (width, height) = self.overlay.buffer_size();
        self.overlay_size = (width, height);
        let detailed = self.session.settings().hud_mode == HudMode::Detailed;
        let stats = self.host.overlay_stats(detailed);
        // The list of moments can be opened by ways that change no setting: it is told the
        // time before it is first drawn, or it dates them as of 1970, in UTC.
        if self.session.panel().is_some() {
            self.stamp_moment_time();
        }
        let layer = self
            .session
            .compose_with_host(width, height, &stats, Some(&self.host));
        if let Err(error) = self.overlay.show(layer) {
            web_sys::console::error_1(&error);
        }
    }

    /// Puts the player's settings to work: what the host owns (volumes, tap switches, no-clip),
    /// then the gamepad's look on the page.
    pub(super) fn apply_settings(&mut self) {
        self.session
            .sync_host(&mut self.host, self.no_clip_chord.held());
        // How frames are drawn between ticks.
        let settings = self.session.settings();
        self.host.frame_interpolation = settings.frame_interpolation;
        self.host.subpixel_scrolling = settings.subpixel_scrolling;
        self.host.camera_smoothing = settings.camera_smoothing;
        self.sync_quick_bar();
        // The developer panel's Copy, Report and Bundle chips; the browser saves no bundle, so
        // Bundle copies the report.
        if let Some(clip) = self.session.take_hud_copy() {
            let note = diagnostics::copy_text(
                &self.document,
                &clip.text,
                matches!(
                    clip.copy,
                    wolf_host_ui::slint_hud::HudCopy::Report
                        | wolf_host_ui::slint_hud::HudCopy::Bundle
                ),
            );
            self.session.set_hud_copy_status(clip.copy, note);
        }
        self.keys.set_long_press_ms(self.host.long_press_ms);
        self.keys.set_swipe_step_mm(self.host.swipe_step_mm);
        self.keys.set_two_finger_cancel(self.host.two_finger_cancel);
        let settings = self.session.settings();
        self.presenter
            .set_display(settings.scale_mode.into(), settings.filter_mode.into());
        self.dress_pad();
    }

    /// Shows the quick bar island over the game, and hides it while the game asks for text (the
    /// input box has the screen then). Hiding it lets go of its keys.
    pub(super) fn sync_quick_bar(&mut self) {
        self.session.set_safe_top(safe_top());
        self.session
            .set_quick_bar_visible(self.host.text_entry.is_none());
    }

    /// Sets the page's gamepad to the size, opacity, side and layout of the settings: custom
    /// properties and attributes of the root element, which the style sheet reads.
    pub(super) fn dress_pad(&mut self) {
        let controls = self.session.policy().controls();
        let settings = self.session.settings();
        let directions = self.host.events.character_settings.directions;
        let mut look = PadLook::for_game(settings, directions)
            .with_buttons(controls.pad_buttons())
            .with_touch_layout(*controls.touch_layout());
        // A game that changes its movement never swaps the control under the finger on it (the
        // page marks a held D-pad `data-pressed`).
        let held = self
            .document
            .query_selector("[data-dpad][data-pressed]")
            .ok()
            .flatten()
            .and_then(|_| self.pad_look.as_ref().map(|shown| shown.style));
        look.style = settings.dpad_style.on_screen(directions, held);
        if self.pad_look.as_ref() == Some(&look) {
            return;
        }
        if let Some(root) = self.document.document_element() {
            if let Some(html) = root.dyn_ref::<web_sys::HtmlElement>() {
                for (name, value) in look.properties() {
                    let _ = html.style().set_property(name, &value);
                }
            }
            let _ = root.set_attribute("data-pad-layout", look.layout_name());
            let _ = root.set_attribute("data-dpad-style", look.style_name());
            let _ = root.set_attribute("data-pad-buttons", look.buttons_name());
            let _ = root.set_attribute("data-pad-arrangement", look.arrangement_name());
            if look.left_handed {
                let _ = root.set_attribute("data-left-handed", "");
            } else {
                let _ = root.remove_attribute("data-left-handed");
            }
            if look.confirm_right {
                let _ = root.set_attribute("data-confirm-right", "");
            } else {
                let _ = root.remove_attribute("data-confirm-right");
            }
        }
        // A gamepad that goes away takes the fingers it held with it.
        let hid = self.pad_look.as_ref().is_some_and(|before| {
            before.shows_controls() != look.shows_controls()
                || before.shows_dpad() != look.shows_dpad()
                || before.buttons != look.buttons
        });
        if hid {
            self.keys.release_all();
        }
        self.pad_look = Some(look);
    }

    /// Writes the settings to the browser's storage when an edit is waiting. `held` is a pointer
    /// still on the modal, which defers the write so a slider drag saves once.
    pub(super) fn save_settings(&mut self, held: bool) {
        if !self.session.take_save(held) {
            return;
        }
        if let Some(storage) = &self.storage
            && !save_settings(storage, self.session.settings())
        {
            audio::warn("the settings could not be saved: the browser's storage refused them");
        }
    }

    /// The modal opened or closed, or an edit was made: the game lets go of its keys when the
    /// modal opens (and the page's gamepad gives way to it), the settings reach the host, and the
    /// overlay is drawn again.
    pub(super) fn settings_touched(&mut self, was_open: bool) {
        let open = self.session.freezes_game();
        self.stamp_moment_time();
        if open != was_open {
            self.keys.release_all();
            self.session.quick_bar_release_all();
            if let Some(root) = self.document.document_element() {
                if open {
                    let _ = root.set_attribute("data-settings-open", "");
                } else {
                    let _ = root.remove_attribute("data-settings-open");
                }
            }
        }
        // "Export Logs": easywolf.log is downloaded and the modal says so.
        if self.session.take_log_export() {
            let status = diagnostics::export_logs(&self.document, Some(self.title.clone()));
            self.session.set_export_status(status);
        }
        // "Return to Launcher" has nowhere to go in a page that is the whole app: the press only
        // closes the modal.
        let _ = self.session.take_return_to_launcher();
        self.apply_settings();
        self.save_settings(open && !self.modal_pointers.is_empty());
        self.overlay_dirty = true;
    }

    /// Tells the session the time: what a new moment is stamped with.
    fn stamp_moment_time(&mut self) {
        let now = js_sys::Date::new_0();
        // The browser counts the offset in minutes west of UTC.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (now_ms, offset) = (
            now.get_time().max(0.0) as u64,
            (now.get_timezone_offset() * -60.0) as i32,
        );
        self.session.set_moment_time(now_ms, offset);
    }

    /// Leaves the page as the game found it: no key held, no input box.
    pub(super) fn shut_down(&mut self) {
        self.save_settings(false);
        self.keys.release_all();
        self.session.quick_bar_release_all();
        self.composing = false;
        self.entry_open = false;
        if let Some(root) = self.document.document_element() {
            let _ = root.remove_attribute("data-text-entry");
        }
        let _ = self.ime_input.blur();
        speech::cancel();
        if let Some(saturator) = self.saturator.take() {
            saturator.stop();
        }
        self.wake_lock.release();
    }

    /// Releases are not delivered while the page is unfocused; never leave
    /// keys stuck.
    pub(super) fn focus(&mut self, focused: bool) {
        self.page.set_focused(focused);
        self.sync_presence();
        if !focused {
            self.no_clip_chord = NoClipChord::default();
            self.fast_forward_held = false;
            self.session.sync_host(&mut self.host, false);
            self.modal_pointers.clear();
            self.taken_keys.clear();
            self.panel_pointers.clear();
            self.quick_pointers.clear();
            self.save_settings(false);
            self.keys.release_all();
            self.session.quick_bar_release_all();
        }
        self.host.set_window_active(focused);
        if focused {
            // A browser lets the lock go when the page is hidden.
            self.wake_lock.request();
        }
    }

    /// The tab was hidden or shown (`visibilitychange`). The keys are let go of when it is hidden,
    /// as when the focus goes, since a hidden tab gets no releases either.
    pub(super) fn visibility(&mut self, visible: bool) {
        self.page.set_visible(visible);
        self.sync_presence();
        if !visible {
            self.keys.release_all();
            self.session.quick_bar_release_all();
        } else {
            // A browser lets the lock go when the page is hidden.
            self.wake_lock.request();
            // It may have dropped what the overlay showed, too.
            self.overlay.invalidate();
            self.overlay_dirty = true;
        }
    }

    /// Puts the page's presence to work: the sound is silent while the pack mutes an absent page
    /// and back at its level when the page returns. (The ticks of a paused page are skipped in
    /// [`Self::frame`].)
    pub(super) fn sync_presence(&mut self) {
        let muted = self.page.muted();
        if self.audio.is_muted() != muted {
            self.audio.set_muted(muted);
        }
    }
}
/// How far the screen's unsafe area reaches down from the top, in layer pixels: the height of the
/// page's `#safe-top` strip, which the style sheet makes as tall as `safe-area-inset-top`.
fn safe_top() -> u32 {
    let Some(window) = web_sys::window() else {
        return 0;
    };
    let height = window
        .document()
        .and_then(|document| document.get_element_by_id("safe-top"))
        .map_or(0, |strip| strip.client_height());
    // A screen inset is a small pixel count.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixels = (f64::from(height) * window.device_pixel_ratio())
        .round()
        .max(0.0) as u32;
    pixels
}
