//! The running game: the per-frame tick and present, the settings overlay and its
//! storage, the streaming progress, and the shutdown.

use super::*;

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
    /// What the gamepads held at the last frame the settings modal was open: the baseline a new
    /// press is told from. `None` while the modal is closed.
    pub(super) modal_pad: Option<InputSnapshot>,
    /// The pointers that went down on the open diagnostic panel, with the buffer y the last
    /// scrolled line and the last pan were measured from: the panel owns them until they lift.
    pub(super) panel_pointers: HashMap<u64, (i32, i32)>,
    /// The overlay changed and has to be drawn again, ticks or not.
    pub(super) overlay_dirty: bool,
    /// A Ctrl key is held: no-clip besides the developer setting.
    pub(super) no_clip_held: bool,
    /// A developer fast-forward key (`F5`, backquote) is held.
    pub(super) fast_forward_held: bool,
    /// The gamepad as the page was last dressed.
    pub(super) pad_look: Option<PadLook>,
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
    /// and presents the frame if any ran; MIDI music is rendered ahead
    /// every frame.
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
        // The modal stands the game still; the time that passes is not caught up afterwards.
        if ticks == 0 || self.session.freezes_game() {
            self.audio.pump();
            // A switch still sliding on the open modal asks for frames as well.
            if std::mem::take(&mut self.overlay_dirty) || self.session.is_animating() {
                self.refresh_overlay();
            }
            return;
        }
        self.keys.set_gamepad(poll_gamepads(&self.navigator));
        // A finger resting on the canvas turns into a right click.
        self.keys.advance_pointer(self.clock.elapsed(ticks));
        self.keys.set_touch_conversion(self.host.touch_conversion());
        self.host.input = self.keys.snapshot();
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
        let began = now_ms();
        self.host.render();
        self.host.record_draw(Duration::from_secs_f64(
            (now_ms() - began).max(0.0) / 1000.0,
        ));
        self.present_frame();
        self.overlay_dirty = false;
        self.refresh_overlay();
    }

    /// Shows the host's frame; a frame already uploaded is not uploaded again.
    pub(super) fn present_frame(&mut self) {
        if let Err(error) = self
            .presenter
            .present_generation(self.host.shown_frame(), self.host.frame_generation())
        {
            web_sys::console::error_1(&error);
        }
    }

    /// Draws the overlay again: the settings modal when it is open, else the diagnostic HUD of
    /// the settings and the gear.
    pub(super) fn refresh_overlay(&mut self) {
        let (width, height) = self.overlay.buffer_size();
        let detailed = self.session.settings().hud_mode == HudMode::Detailed;
        let stats = self.host.overlay_stats(detailed);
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
        self.session.sync_host(&mut self.host, self.no_clip_held);
        // The developer panel's Copy and Report chips.
        if let Some(clip) = self.session.take_hud_copy() {
            let note = diagnostics::copy_text(
                &self.document,
                &clip.text,
                clip.copy == wolf_host::slint_hud::HudCopy::Report,
            );
            self.session.set_hud_copy_status(clip.copy, note);
        }
        self.keys.set_long_press_ms(self.host.long_press_ms);
        let settings = self.session.settings();
        self.presenter
            .set_display(settings.scale_mode.into(), settings.filter_mode.into());
        self.dress_pad();
    }

    /// Sets the page's gamepad to the size, opacity, side and layout of the settings: custom
    /// properties and attributes of the root element, which the style sheet reads.
    pub(super) fn dress_pad(&mut self) {
        let look = PadLook::from_settings(self.session.settings());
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
            if look.left_handed {
                let _ = root.set_attribute("data-left-handed", "");
            } else {
                let _ = root.remove_attribute("data-left-handed");
            }
        }
        // A gamepad that goes away takes the fingers it held with it.
        let hid = self.pad_look.as_ref().is_some_and(|before| {
            before.shows_controls() != look.shows_controls()
                || before.shows_dpad() != look.shows_dpad()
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
        let open = self.session.is_open();
        if open != was_open {
            self.keys.release_all();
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

}

impl Runner {
    /// While the settings modal is open the gamepads steer it: a new press of the D-pad or the
    /// stick moves, A confirms and B goes back. It runs every frame, ticks or not, as the game
    /// stands still behind the modal. The first frame it is open only takes the baseline, so a
    /// button held when it opened is no press.
    pub(super) fn modal_gamepad(&mut self) {
        if !self.session.is_open() {
            self.modal_pad = None;
            return;
        }
        let now = poll_gamepads(&self.navigator);
        let before = self.modal_pad.replace(now);
        if let Some(nav) = before.and_then(|before| gamepad_settings_nav(&before, &now)) {
            self.session.nav(nav);
            self.settings_touched(true);
        }
    }

    /// A key for the settings modal: F2 opens and closes it, and while it is open it takes every
    /// press (the game and the developer HUD see none). True when the key was taken; a release
    /// never is, so no key stays held.
    pub(super) fn settings_key(&mut self, code: &str, pressed: bool, repeat: bool) -> bool {
        if !pressed {
            return false;
        }
        let was_open = self.session.is_open();
        let toggle = is_settings_toggle(code);
        if !was_open && (!toggle || self.host.text_entry.is_some()) {
            return false;
        }
        if toggle {
            if !repeat {
                self.session.toggle();
                self.settings_touched(was_open);
            }
            return true;
        }
        if let Some(nav) = settings_nav(code) {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// A pointer event for the open diagnostic panel: true when the panel owns this pointer (it
    /// went down while the panel was open), so the game never sees it. A press hits a tab, the
    /// close box, a page button or the backdrop; dragging scrolls the list.
    pub(super) fn panel_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let (x, y) = self.overlay.to_buffer(client);
        let (width, height) = self.overlay.buffer_size();
        match event.type_().as_str() {
            "pointerdown"
                if event.button() == 0
                    && self.host.hud.is_open()
                    && !self.session.is_open()
                    && self.host.text_entry.is_none() =>
            {
                self.panel_pointers.insert(id, (x, y));
                let _ = self
                    .presenter
                    .canvas()
                    .set_pointer_capture(event.pointer_id());
                self.host.hud.handle_click(x, y, width, height);
                self.overlay_dirty = true;
                true
            }
            "pointermove" if self.panel_pointers.contains_key(&id) => {
                if let Some((anchor_x, anchor_y)) = self.panel_pointers.get(&id).copied() {
                    // The drag that went further moves the panel: down scrolls, sideways pans.
                    let (dx, dy) = (x - anchor_x, y - anchor_y);
                    if dx.abs() > dy.abs() {
                        if self.host.hud_pan(dx, self.session.hud_max_pan()) {
                            self.panel_pointers.insert(id, (x, anchor_y));
                            self.overlay_dirty = true;
                        }
                    } else if self.host.hud_drag(dy) {
                        self.panel_pointers.insert(id, (anchor_x, y));
                        self.overlay_dirty = true;
                    }
                }
                true
            }
            "pointerup" | "pointercancel" if self.panel_pointers.remove(&id).is_some() => true,
            _ => false,
        }
    }

    /// The mouse wheel over the canvas: scrolls the open diagnostic panel's list, and is the
    /// page's otherwise. True when the panel took it.
    pub(super) fn wheel(&mut self, event: &WheelEvent) -> bool {
        if self.session.is_open() {
            // The open modal scrolls its page under the pointer. The DOM counts down as
            // positive, the modal a turn away from the player: the signs flip. A line is 48
            // pixels, a page ten lines of them.
            let scale = match event.delta_mode() {
                0 => 1.0,
                1 => 48.0,
                _ => 480.0,
            };
            #[allow(clippy::cast_possible_truncation)]
            let (dx, dy) = (
                -event.delta_x() as f32 * scale,
                -event.delta_y() as f32 * scale,
            );
            let client = (f64::from(event.client_x()), f64::from(event.client_y()));
            let (x, y) = self.overlay.to_buffer(client);
            let (width, height) = self.overlay.buffer_size();
            if self.session.scroll(x, y, dx, dy, width, height) {
                self.overlay_dirty = true;
            }
            // The page behind the modal does not scroll.
            return true;
        }
        if !self.host.hud.is_open() {
            // The game's own wheel (system variable 76): a notch is about 100 pixels or 3 lines
            // of a page, and the DOM counts down as positive. The page scrolls as it would.
            let notches = match event.delta_mode() {
                0 => event.delta_y() / 100.0,
                1 => event.delta_y() / 3.0,
                _ => event.delta_y(),
            };
            #[allow(clippy::cast_possible_truncation)]
            let notches = -notches.round() as i32;
            if notches != 0 {
                self.keys.add_wheel(notches);
            }
            return false;
        }
        // 0: pixels, 1: lines, 2: pages.
        let lines = match event.delta_mode() {
            0 => event.delta_y() / 20.0,
            1 => event.delta_y(),
            _ => event.delta_y() * 10.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let lines = lines.round() as i32;
        if lines != 0 {
            self.host.hud_scroll(lines);
            self.overlay_dirty = true;
        }
        true
    }

    /// Puts the title the game has set (system string 60) on the page, else the game's own.
    pub(super) fn update_title(&mut self) {
        let wanted = self.host.title_bar().unwrap_or_else(|| self.title.clone());
        if wanted != self.title_shown {
            self.document.set_title(&wanted);
            self.title_shown = wanted;
        }
    }

    /// A pointer event for the settings: true when the settings own this pointer (it went down on
    /// the gear or the modal), so the game never sees it.
    pub(super) fn settings_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let (x, y) = self.overlay.to_buffer(client);
        let (width, height) = self.overlay.buffer_size();
        match event.type_().as_str() {
            "pointerdown" => {
                // The primary button or a finger; the input box has the screen while it is open.
                if event.button() != 0 || self.host.text_entry.is_some() {
                    return false;
                }
                let was_open = self.session.is_open();
                if !self.session.press(x, y, width, height) {
                    return false;
                }
                // The pointer stays the settings' until it lifts, even when this press closed the
                // modal, so the game never sees half a touch.
                self.modal_pointers.insert(id);
                let _ = self
                    .presenter
                    .canvas()
                    .set_pointer_capture(event.pointer_id());
                self.settings_touched(was_open);
                true
            }
            "pointermove" if self.modal_pointers.contains(&id) => {
                // A drag over a slider sets it where the pointer is and edits nothing else.
                if self.session.drag(x, y, width, height) {
                    self.settings_touched(true);
                }
                true
            }
            "pointerup" | "pointercancel" if self.modal_pointers.remove(&id) => {
                // Lifting is what activates a button, a switch or a tab.
                if event.type_() == "pointerup" {
                    self.session.release(x, y, width, height);
                } else {
                    self.session.cancel();
                }
                let open = self.session.is_open();
                self.settings_touched(open);
                true
            }
            _ => false,
        }
    }

    /// Moves the page along with the input box. Opened: keys held until now
    /// are let go, the touch gamepad gives way to the box's buttons, and the
    /// hidden `<input>` takes the focus (which raises a touch screen's
    /// keyboard). Closed: the canvas has the focus again.
    pub(super) fn sync_text_entry(&mut self) {
        let open = self.host.text_entry.is_some();
        if open == self.entry_open {
            return;
        }
        self.entry_open = open;
        self.composing = false;
        self.just_composed = false;
        self.ime_input.set_value(IME_SENTINEL);
        let root = self.document.document_element();
        if open {
            self.keys.release_all();
            if let Some(root) = root {
                let _ = root.set_attribute("data-text-entry", "");
            }
            let _ = self.ime_input.focus();
        } else {
            if let Some(root) = root {
                let _ = root.remove_attribute("data-text-entry");
            }
            let _ = self.ime_input.blur();
            let _ = self.presenter.canvas().focus();
        }
    }

    /// The mouse, pen or finger on the canvas: where it is on the game's
    /// screen and which buttons it holds. The box and the touch gamepad are
    /// not the canvas, so they never reach here.
    pub(super) fn pointer(&mut self, event: &PointerEvent) {
        if self.panel_pointer(event) || self.settings_pointer(event) {
            return;
        }
        let rect = self.presenter.view_rect();
        // The game's screen, or the wider map "Extend Map" draws around it, which is what the
        // canvas shows.
        let scene = self.host.scene_size();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let at = mapped_point_extended(client, rect, scene, self.host.resolution());
        let kind = event.type_();
        self.keys.set_pointer_scale(rect, scene);
        if event.pointer_type() == "touch" {
            // A finger is the mouse by the engine's own rules: a tap is a
            // left click, a long press a right click.
            let id = u64::try_from(event.pointer_id()).unwrap_or_default();
            match kind.as_str() {
                "pointerdown" => {
                    self.keys.touch_start(id, at);
                    // Touching a choice row highlights it at once.
                    self.keys.assist_drag(&mut self.host);
                }
                "pointermove" => {
                    self.keys.touch_move(id, at);
                    // A drag on a script screen waiting for the keys moves the selection
                    // with the finger, or presses directions; elsewhere it is dropped.
                    self.keys.assist_drag(&mut self.host);
                }
                "pointercancel" => {
                    self.keys.touch_cancel(id);
                    self.keys.assist_drag(&mut self.host);
                }
                "pointerup" => {
                    self.keys.touch_end(id);
                    // The drag is over: the selection stays where the finger left it.
                    self.keys.assist_drag(&mut self.host);
                    // A tap while a message is shown or on a choice row, or two
                    // fingers, for a game whose windows ignore the mouse.
                    if let Some(tap) = self.keys.take_tap() {
                        self.host.assist_tap(tap);
                    }
                }
                _ => {}
            }
            return;
        }
        // The mouse and the pen drive the same pointer: a click is a tap, a drag with the
        // left button drags, and moving with no button down hovers. The game still reads
        // the mouse itself, as the buttons it holds.
        match kind.as_str() {
            "pointerdown" => {
                if let Some(bit) = button_bit(event.button()) {
                    // The drag goes on outside the canvas, and the release comes back to it.
                    let _ = self
                        .presenter
                        .canvas()
                        .set_pointer_capture(event.pointer_id());
                    self.keys.mouse_button(bit, true, at);
                    self.keys.assist_drag(&mut self.host);
                }
            }
            "pointermove" => {
                self.keys.mouse_sync_buttons(event.buttons(), at);
                self.keys.mouse_move(at);
                self.keys.assist_drag(&mut self.host);
            }
            "pointerup" => {
                if let Some(bit) = button_bit(event.button()) {
                    self.keys.mouse_button(bit, false, at);
                    self.keys.assist_drag(&mut self.host);
                    if let Some(tap) = self.keys.take_tap() {
                        self.host.assist_tap(tap);
                    }
                }
            }
            "pointercancel" => {
                self.keys.mouse_cancel();
                self.keys.assist_drag(&mut self.host);
            }
            // The mouse left the canvas: it hovers nothing now.
            "pointerleave" => {
                self.keys.mouse_move(None);
                self.keys.assist_drag(&mut self.host);
            }
            _ => {}
        }
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held. A press the IME is working on
    /// is left to it: its text arrives with `compositionend`.
    pub(super) fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        if pressed {
            self.audio.resume();
        }
        if self.settings_key(&event.code(), pressed, event.repeat()) {
            event.prevent_default();
            return;
        }
        let typing = pressed && self.host.text_entry.is_some();
        if typing && (event.is_composing() || event.key() == "Process") {
            return;
        }
        let bound = if typing {
            let edit = entry_key(&event.key(), event.repeat());
            let used = edit.is_some();
            if let Some(edit) = edit {
                self.host.text_entry_key(edit);
            }
            used
        } else {
            let code = event.code();
            self.hud_input(&code, pressed, event.repeat()) || self.keys.handle(&code, pressed)
        };
        // The hidden `<input>` has the focus while typing; the key must not
        // reach it as well, or `input` would type it a second time.
        if bound && (typing || self.owns_keys()) {
            event.prevent_default();
        }
    }

    /// Applies the developer keys: Ctrl held is no-clip (the game sees the
    /// key too, so this is never true for it), and the HUD's keys open,
    /// close and page the overlay. True when the HUD took the key, so the
    /// game must not see it.
    pub(super) fn hud_input(&mut self, code: &str, pressed: bool, repeat: bool) -> bool {
        if is_no_clip_key(code) {
            self.no_clip_held = pressed;
            self.session.sync_host(&mut self.host, pressed);
            return false;
        }
        if is_fast_forward_key(code) {
            self.fast_forward_held = pressed;
            return false;
        }
        let Some(key) = hud_key(code) else {
            return false;
        };
        if !pressed {
            return false;
        }
        // Holding an arrow pages or scrolls on; the other keys act once per press.
        let paging = matches!(
            key,
            HudKey::PageNext | HudKey::PagePrevious | HudKey::ScrollUp | HudKey::ScrollDown
        );
        if repeat && !paging {
            return key != HudKey::Close || self.host.hud.is_open();
        }
        let taken = self.host.hud_key(key);
        if taken {
            self.overlay_dirty = true;
        }
        taken
    }

    /// Whether the game has the keyboard: the canvas, or nothing else on
    /// the page, has focus. The game's keys then do not scroll the page.
    pub(super) fn owns_keys(&self) -> bool {
        match self.document.active_element() {
            None => true,
            Some(active) => {
                let active = JsValue::from(active);
                active == JsValue::from(self.presenter.canvas().clone())
                    || self
                        .document
                        .body()
                        .is_some_and(|body| active == JsValue::from(body))
            }
        }
    }

}

impl Runner {
    /// Leaves the page as the game found it: no key held, no input box.
    pub(super) fn shut_down(&mut self) {
        self.save_settings(false);
        self.keys.release_all();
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
        if !focused {
            self.no_clip_held = false;
            self.fast_forward_held = false;
            self.session.sync_host(&mut self.host, false);
            self.modal_pointers.clear();
            self.panel_pointers.clear();
            self.save_settings(false);
            self.keys.release_all();
        }
        self.host.set_window_active(focused);
        if focused {
            // A browser lets the lock go when the page is hidden.
            self.wake_lock.request();
        }
    }
}
