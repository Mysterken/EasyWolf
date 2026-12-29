//! The runner's input: the gamepad and keys in the settings modal, the panel and
//! settings pointers, the wheel, the text entry, and the game's pointer and keys.

use super::*;

impl Runner {
    /// The gamepads at the settings and the panels. Select opens the messages and the right
    /// stick "Save anywhere"; while either or the settings are up, a new press of the D-pad or
    /// the stick moves, A confirms and B goes back. It runs every frame, ticks or not, as the
    /// game stands still behind them.
    pub(in super::super) fn modal_gamepad(&mut self) {
        let now = poll_gamepads(&self.navigator);
        let up = self.session.freezes_game();
        let mut kept = 0;
        if self.session.panel_allowed(PlayPanelKind::Messages) {
            kept |= SELECT_BIT;
        }
        if self.session.panel_allowed(PlayPanelKind::SaveAnywhere) {
            kept |= R3_BIT;
        }
        self.pad_gate.keep(kept);
        self.pad_gate.see(&now, up);
        // The first poll is only the baseline: a button already held is no press.
        let Some(before) = self.modal_pad.replace(now) else {
            return;
        };
        let down = now.pad_buttons & !before.pad_buttons & kept;
        let panel = if down & SELECT_BIT != 0 {
            Some(PlayPanelKind::Messages)
        } else {
            (down & R3_BIT != 0).then_some(PlayPanelKind::SaveAnywhere)
        };
        if panel.is_some_and(|panel| self.open_panel_from_game(panel)) {
            return;
        }
        if up && let Some(nav) = gamepad_settings_nav(&before, &now) {
            self.session.nav(nav);
            self.settings_touched(true);
        }
    }

    /// A panel's key or button, unless the input box or the developer HUD has the screen.
    fn open_panel_from_game(&mut self, panel: PlayPanelKind) -> bool {
        let was_open = self.session.freezes_game();
        if self.host.text_entry.is_some()
            || self.host.hud.is_open()
            || !self.session.toggle_panel(panel)
        {
            return false;
        }
        self.settings_touched(was_open);
        true
    }

    /// A key for the settings modal: F2 opens and closes it, and while it is open it takes every
    /// press (the game and the developer HUD see none). True when the key was taken; a release
    /// never is, so no key stays held.
    pub(in super::super) fn settings_key(
        &mut self,
        code: &str,
        pressed: bool,
        repeat: bool,
    ) -> bool {
        if !pressed {
            return false;
        }
        let was_open = self.session.freezes_game();
        let toggle = is_settings_toggle(code);
        if !was_open && (!toggle || self.host.text_entry.is_some()) {
            return false;
        }
        if let Some(panel) = self.session.panel()
            && panel_key(code) == Some(panel)
        {
            if !repeat {
                self.session.close_panel();
                self.settings_touched(true);
            }
            return true;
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
    pub(in super::super) fn panel_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        let client = (f64::from(event.client_x()), f64::from(event.client_y()));
        let (x, y) = self.overlay.to_buffer(client);
        let (width, height) = self.overlay.buffer_size();
        match event.type_().as_str() {
            "pointerdown"
                if event.button() == 0
                    && self.host.hud.is_open()
                    && !self.session.freezes_game()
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
                if let Some(anchor) = self.panel_pointers.get(&id).copied() {
                    self.drag_panel(id, (x, y), anchor);
                }
                true
            }
            "pointerup" | "pointercancel" if self.panel_pointers.remove(&id).is_some() => true,
            _ => false,
        }
    }

    /// A panel pointer `id` moved to `(x, y)` from where it last moved the panel (`anchor`):
    /// the drag that went further moves the panel, down scrolls and sideways pans.
    fn drag_panel(&mut self, id: u64, (x, y): (i32, i32), (anchor_x, anchor_y): (i32, i32)) {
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

    /// The mouse wheel over the canvas: scrolls the open diagnostic panel's list, and is the
    /// page's otherwise. True when the panel took it.
    pub(in super::super) fn wheel(&mut self, event: &WheelEvent) -> bool {
        if self.session.freezes_game() {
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
    pub(in super::super) fn update_title(&mut self) {
        let wanted = self.host.title_bar().unwrap_or_else(|| self.title.clone());
        if wanted != self.title_shown {
            self.document.set_title(&wanted);
            self.title_shown = wanted;
        }
    }

    /// A pointer event for the settings: true when the settings own this pointer (it went down on
    /// the gear or the modal), so the game never sees it.
    pub(in super::super) fn settings_pointer(&mut self, event: &PointerEvent) -> bool {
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
                let was_open = self.session.freezes_game();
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
                let open = self.session.freezes_game();
                self.settings_touched(open);
                true
            }
            _ => false,
        }
    }

    /// A pointer event for the quick bar island: true when the island owns this pointer (it went
    /// down on the island), so the game never sees it go down, move or lift. The handle opens and
    /// closes the strip, SET opens the settings, FF latches Fast-Forward, and a key's button holds
    /// its key until the pointer lifts.
    pub(in super::super) fn quick_bar_pointer(&mut self, event: &PointerEvent) -> bool {
        let id = u64::try_from(event.pointer_id()).unwrap_or_default();
        match event.type_().as_str() {
            "pointerdown" => {
                // A pointer of this id that never lifted (the page lost the focus) is gone.
                self.quick_pointers.remove(&id);
                if event.button() != 0 {
                    return false;
                }
                let client = (f64::from(event.client_x()), f64::from(event.client_y()));
                let (x, y) = self.overlay.to_buffer(client);
                let (width, height) = self.overlay.buffer_size();
                let was_open = self.session.freezes_game();
                if !self.session.quick_bar_press(id, x, y, width, height) {
                    return false;
                }
                self.quick_pointers.insert(id);
                let _ = self
                    .presenter
                    .canvas()
                    .set_pointer_capture(event.pointer_id());
                self.overlay_dirty = true;
                if self.session.freezes_game() != was_open {
                    self.settings_touched(was_open);
                }
                true
            }
            "pointermove" => {
                let client = (f64::from(event.client_x()), f64::from(event.client_y()));
                let (x, y) = self.overlay.to_buffer(client);
                if self.quick_pointers.contains(&id) {
                    if self.session.quick_bar_move(id, x, y) {
                        self.overlay_dirty = true;
                    }
                    return true;
                }
                if event.pointer_type() == "mouse" {
                    let (width, height) = self.overlay.buffer_size();
                    if self.session.quick_bar_hover(Some((x, y)), width, height) {
                        self.overlay_dirty = true;
                    }
                }
                false
            }
            "pointerleave" => {
                let (width, height) = self.overlay.buffer_size();
                if self.session.quick_bar_hover(None, width, height) {
                    self.overlay_dirty = true;
                }
                false
            }
            "pointerup" | "pointercancel" => {
                if !self.quick_pointers.remove(&id) {
                    return false;
                }
                if self.session.quick_bar_release(id) {
                    self.overlay_dirty = true;
                }
                true
            }
            _ => false,
        }
    }

    /// Moves the page along with the input box. Opened: keys held until now
    /// are let go, the touch gamepad gives way to the box's buttons, and the
    /// hidden `<input>` takes the focus (which raises a touch screen's
    /// keyboard). Closed: the canvas has the focus again.
    pub(in super::super) fn sync_text_entry(&mut self) {
        let open = self.host.text_entry.is_some();
        if open == self.entry_open {
            return;
        }
        self.entry_open = open;
        self.composing = false;
        self.just_composed = false;
        self.ime_input.set_value(IME_SENTINEL);
        self.sync_quick_bar();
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
    pub(in super::super) fn pointer(&mut self, event: &PointerEvent) {
        if self.side_button(event)
            || self.panel_pointer(event)
            || self.settings_pointer(event)
            || self.quick_bar_pointer(event)
        {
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
                    if self.open_settings_by_gesture() {
                        return;
                    }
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

    /// The mouse's back button opens the messages and its forward button "Save anywhere";
    /// the browser then stays on the page.
    fn side_button(&mut self, event: &PointerEvent) -> bool {
        let Some(panel) = side_panel(event.button()) else {
            return false;
        };
        let took = match event.type_().as_str() {
            "pointerdown" => self.open_panel_from_game(panel),
            "pointerup" => self.session.panel_allowed(panel),
            _ => false,
        };
        if took {
            event.prevent_default();
        }
        took
    }

    /// Whether the mouse button `button` is a panel's here.
    pub(in super::super) fn has_side_button(&self, button: i16) -> bool {
        side_panel(button).is_some_and(|panel| self.session.panel_allowed(panel))
    }

    /// Opens the settings when three fingers have swiped down on the canvas, the one way to
    /// them on a touch screen with no keys. True when it did. The input box has the screen while
    /// it is open.
    fn open_settings_by_gesture(&mut self) -> bool {
        if !self.keys.take_settings_gesture() || self.host.text_entry.is_some() {
            return false;
        }
        let was_open = self.session.freezes_game();
        self.session.open();
        self.settings_touched(was_open);
        true
    }

    /// The input box takes the presses while it is open; releases still
    /// reach the key map so no key stays held. A press the IME is working on
    /// is left to it: its text arrives with `compositionend`.
    pub(in super::super) fn key(&mut self, event: &KeyboardEvent, pressed: bool) {
        if pressed {
            self.audio.resume();
        }
        let code = event.code();
        if !pressed {
            self.taken_keys.remove(&code);
        } else if self.app_key(&code, event.repeat()) {
            self.taken_keys.insert(code);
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
            self.hud_input(&code, pressed, event.repeat())
                || self.keys.handle(&code, pressed)
                || KeyMap::is_remapped(self.session.policy().controls(), &code)
        };
        // The hidden `<input>` has the focus while typing; the key must not
        // reach it as well, or `input` would type it a second time.
        if bound && (typing || self.owns_keys()) {
            event.prevent_default();
        }
    }

    /// A press the settings or a panel take from the game: theirs while they are up, the keys
    /// that open them, and the repeats of a key they took that is still down.
    fn app_key(&mut self, code: &str, repeat: bool) -> bool {
        if self.settings_key(code, true, repeat) || (repeat && self.taken_keys.contains(code)) {
            return true;
        }
        !repeat && panel_key(code).is_some_and(|panel| self.open_panel_from_game(panel))
    }

    /// Applies the developer keys: `Alt+Ctrl` held is no-clip (the game sees
    /// both keys too, so this is never true for them), and the HUD's keys open,
    /// close and page the overlay. True when the HUD took the key, so the
    /// game must not see it.
    pub(in super::super) fn hud_input(&mut self, code: &str, pressed: bool, repeat: bool) -> bool {
        if self.no_clip_chord.key(code, pressed) {
            self.session
                .sync_host(&mut self.host, self.no_clip_chord.held());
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
    pub(in super::super) fn owns_keys(&self) -> bool {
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

/// The panel the `MouseEvent.button` `button` opens: back the messages, forward "Save anywhere".
fn side_panel(button: i16) -> Option<PlayPanelKind> {
    match button {
        3 => Some(PlayPanelKind::Messages),
        4 => Some(PlayPanelKind::SaveAnywhere),
        _ => None,
    }
}
