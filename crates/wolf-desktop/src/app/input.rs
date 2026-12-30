//! The window's input events: keys, the mouse, the wheel, touches and focus, each routed
//! to the settings modal, the diagnostic panel, the text entry box or the game.

use winit::event::Touch;

use super::*;
use crate::runtime::{CloseAnswer, EXIT_CONFIRM_WINDOW};

impl DesktopApp {
    /// Asks the window for a frame, when there is one.
    pub(super) fn request_redraw(&self) {
        if let Some(presenter) = &self.presenter {
            presenter.window().request_redraw();
        }
    }

    /// A key press or release: the settings modal first, then the text entry box, the
    /// window's own keys, the diagnostic panel, and the game.
    pub(super) fn on_keyboard(&mut self, event: &KeyEvent) {
        self.pacing.note_input(Instant::now());
        // The input box takes the presses while it is open; releases
        // still reach the gamepad map so no key stays held.
        let settings_code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            PhysicalKey::Unidentified(_) => None,
        };
        if let Some(code) = settings_code
            && (self.settings_key(code, event.state.is_pressed(), event.repeat)
                || self.opening_key(code, event.state.is_pressed() && !event.repeat))
        {
            // The modal or a panel took the key.
        } else if self.session.freezes_game() {
            // A release while the modal is open: the game's key map only lets go.
            self.input_map.handle_key(event.physical_key, event.state);
        } else if self.host.text_entry.is_some() && event.state.is_pressed() {
            if let Some(key) = entry_key(&event.logical_key, event.text.as_deref(), event.repeat) {
                self.host.text_entry_key(key);
            }
        } else if let Some(key) = settings_code.and_then(system_key) {
            // F4, F11 and F12 are the window's and the game's, never the game's keys.
            if event.state.is_pressed() && !event.repeat {
                self.system_key(key);
            }
        } else if !self.hud_input(event) && !event.repeat {
            // The OS's typematic repeat is not a press: the game has its own key
            // repeat (system variables 59 / 60), and a held key must not answer
            // every message as a fresh press.
            self.input_map.handle_key(event.physical_key, event.state);
        }
    }

    /// The mouse moved to `position` (window pixels).
    pub(super) fn on_cursor_moved(&mut self, position: (f64, f64)) {
        let from = self.cursor.replace(position);
        if let Some(size) = self.window_size() {
            self.quick_bar_reveal(from, position, size, Instant::now());
        }
        self.quick_bar_cursor(Some(position));
        if let Some(anchor) = self.panel_mouse {
            self.panel_mouse = Some(self.panel_drag(anchor, position));
        } else if !self.session.freezes_game() {
            // The mouse moving, a button down or not, is the click's, the drag's and the
            // hover's of a choice window or a script screen.
            self.feed_pointer_scale();
            self.pointer.cursor(self.map_point(position));
            self.host.assist_drag(&mut self.pointer);
        } else if self.modal_mouse
            && let Some(size) = self.window_size()
        {
            self.settings_drag(position, size);
        }
    }

    /// A mouse button went down or up: the diagnostic panel, the gear or the modal take
    /// it first; the game gets it only when nothing covers the window.
    pub(super) fn on_mouse_input(&mut self, state: ElementState, button: MouseButton) {
        self.pacing.note_input(Instant::now());
        let pressed = state == ElementState::Pressed;
        if button == MouseButton::Left && !pressed && self.panel_mouse.take().is_some() {
            // The panel's press ends here.
        } else if pressed
            && let Some(panel) = panel_button(button)
            && self.open_panel_from_game(panel)
        {
            // A side button opened or closed a panel.
        } else if button == MouseButton::Left
            && pressed
            && !self.session.freezes_game()
            && self.host.hud.is_open()
            && let Some(position) = self.cursor
            && let Some(size) = self.window_size()
        {
            self.panel_mouse = Some(position);
            self.panel_press(position, size);
        } else if self.host.hud.is_open() && !self.session.freezes_game() {
            // The panel covers the window: no other button reaches the game.
        } else if button == MouseButton::Left
            && let Some(size) = self.window_size()
            && self.settings_mouse(pressed, size)
        {
            // The gear or the modal took the button.
        } else if button == MouseButton::Left
            && let Some(size) = self.window_size()
            && self.quick_bar_mouse(pressed, size)
        {
            // The quick bar island took the button.
        } else if self.session.freezes_game() {
            // The modal covers the window: no other button reaches the game.
        } else if let Some(bit) = button_bit(button) {
            self.game_button(bit, pressed);
        }
    }

    /// A mouse button that reaches the game; `bit` is its pointer bit (`button_bit`).
    fn game_button(&mut self, bit: u16, pressed: bool) {
        self.feed_pointer_scale();
        let at = self.cursor.and_then(|position| self.map_point(position));
        self.pointer.button(bit, pressed, at);
        self.host.assist_drag(&mut self.pointer);
        // A click that lifted without wandering is a tap, as a finger's is.
        if !pressed && let Some(tap) = self.pointer.take_tap() {
            self.host.assist_tap(tap);
        }
    }

    /// The mouse left the window: it hovers nothing now.
    pub(super) fn on_cursor_left(&mut self) {
        self.cursor = None;
        self.quick_bar_cursor(None);
        if !self.session.freezes_game() {
            self.pointer.cursor(None);
            self.host.assist_drag(&mut self.pointer);
        }
    }

    /// A turn of the mouse wheel: the open modal's page, else the diagnostic panel's list
    /// or the game.
    pub(super) fn on_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        if self.session.freezes_game() {
            self.modal_wheel(delta);
        } else {
            self.game_wheel(delta);
        }
    }

    /// The open modal scrolls its page under the pointer.
    fn modal_wheel(&mut self, delta: MouseScrollDelta) {
        if let Some((x, y)) = self.cursor
            && let Some(size) = self.window_size()
        {
            let (dx, dy) = wheel_pixels(delta);
            #[allow(clippy::cast_possible_truncation)]
            let (x, y) = (x.round() as i32, y.round() as i32);
            if self.session.scroll(x, y, dx, dy, size.0, size.1) {
                self.request_redraw();
            }
        }
    }

    /// The wheel in notches: the open diagnostic panel's list, else the game's.
    fn game_wheel(&mut self, delta: MouseScrollDelta) {
        let notches = match delta {
            MouseScrollDelta::LineDelta(_, y) => f64::from(y),
            MouseScrollDelta::PixelDelta(position) => position.y / 20.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let notches = notches.round() as i32;
        if notches != 0 && self.host.hud.is_open() {
            // A notch up is toward the top of the list.
            self.host.hud_scroll(-notches);
        } else {
            // The game's own: system variable 76 collects it.
            self.pointer.add_wheel(notches);
        }
    }

    /// A touch screen: the diagnostic panel and the modal take a finger first; on the game
    /// the first finger is the left button, or the right one after a long press.
    pub(super) fn on_touch(&mut self, touch: &Touch) {
        self.pacing.note_input(Instant::now());
        let location = (touch.location.x, touch.location.y);
        if !self.session.freezes_game()
            && let Some(size) = self.window_size()
            && self.panel_touch(touch.id, touch.phase, location, size)
        {
            return;
        }
        if touch.phase == TouchPhase::Started && !self.touch_seen {
            self.touch_seen = true;
            self.sync_quick_bar();
        }
        if let Some(size) = self.window_size()
            && self.settings_touch(touch.id, touch.phase, location, size)
        {
            return;
        }
        if let Some(size) = self.window_size()
            && self.quick_bar_touch(touch.id, touch.phase, location, size)
        {
            return;
        }
        if self.session.freezes_game() {
            // The modal covers the window: a finger that did not begin on it is ignored.
            return;
        }
        self.game_touch(touch.id, touch.phase, location);
    }

    /// A finger on the game, at `location` (window pixels).
    fn game_touch(&mut self, id: u64, phase: TouchPhase, location: (f64, f64)) {
        self.feed_pointer_scale();
        let at = self.map_point(location);
        self.game_touch_at(id, phase, at);
    }

    /// A finger on the game, at `at` on the game's screen. Three fingers swiped down open the
    /// settings ([`PointerInput::take_settings_gesture`]), unless the input box has the screen.
    pub(super) fn game_touch_at(&mut self, id: u64, phase: TouchPhase, at: Option<MappedPoint>) {
        match phase {
            TouchPhase::Started => {
                self.pointer.touch_start(id, at);
                // Touching a choice row highlights it at once.
                self.host.assist_drag(&mut self.pointer);
            }
            TouchPhase::Moved => {
                self.pointer.touch_move(id, at);
                self.host.assist_drag(&mut self.pointer);
            }
            TouchPhase::Ended => {
                self.pointer.touch_end(id);
                self.host.assist_drag(&mut self.pointer);
                if let Some(tap) = self.pointer.take_tap() {
                    self.host.assist_tap(tap);
                }
            }
            TouchPhase::Cancelled => {
                self.pointer.touch_cancel(id);
                self.host.assist_drag(&mut self.pointer);
            }
        }
        if self.pointer.take_settings_gesture() && self.host.text_entry.is_none() {
            let was_open = self.session.freezes_game();
            self.session.open();
            self.settings_touched(was_open);
        }
    }

    /// The window gained or lost the focus. Releases are not delivered while unfocused;
    /// never leave keys stuck.
    pub(super) fn on_focused(&mut self, focused: bool) {
        if !focused {
            self.no_clip_chord = NoClipChord::default();
            self.fast_forward_held = false;
            self.session.sync_host(&mut self.host, false);
            self.input_map.release_all();
            self.pointer.release_all();
            self.modal_mouse = false;
            self.modal_touches.clear();
            self.quick_mouse = false;
            self.quick_touches.clear();
            self.session.quick_bar_release_all();
            if self.session.take_save(false) {
                self.store.save(self.session.settings());
            }
        }
        self.host.set_window_active(focused);
        // `mute_on_unfocus` silences the sound while away and brings it back at the player's level;
        // `pause_on_unfocus` is read by the tick loop and the frame drawn.
        self.runtime.set_focused(focused);
        self.session.set_focus_muted(self.runtime.muted());
    }

    /// The window's close button (or the system's close request): the window closes, unless the
    /// pack asks first ([`Self::close_answer`]).
    pub(super) fn on_close_requested(&mut self, event_loop: &ActiveEventLoop) {
        if self.close_answer(Instant::now()) == CloseAnswer::Close {
            event_loop.exit();
        }
    }

    /// What a close request at `now` comes to. A pack with `confirm_on_exit` asks first: the title
    /// shows a note for [`EXIT_CONFIRM_WINDOW`] and a second request inside it closes. A game that
    /// has not run a tick yet closes at once.
    pub(super) fn close_answer(&mut self, now: Instant) -> CloseAnswer {
        let answer = self.runtime.request_close(self.has_stepped, now);
        if answer == CloseAnswer::Ask {
            self.flash_title_for("[CLOSE AGAIN TO EXIT]", EXIT_CONFIRM_WINDOW);
        }
        answer
    }

    /// A key for the settings modal: `F2` opens and closes it, and while it is open it takes
    /// every key (the game and the developer HUD see none). True when the key was taken. Releases
    /// are not: they still reach the game's key map, so no key stays held. A pack with no Settings
    /// leaves `F2` to the game.
    pub(super) fn settings_key(&mut self, code: KeyCode, pressed: bool, repeat: bool) -> bool {
        let was_open = self.session.freezes_game();
        if !pressed || (!was_open && !self.session.policy().settings_menu_enabled()) {
            return false;
        }
        if !was_open && (!is_toggle_key(code) || self.host.text_entry.is_some()) {
            return false;
        }
        if let Some(panel) = self.session.panel()
            && panel_key(code) == Some(panel)
        {
            if !repeat {
                self.session.close_panel();
                self.settings_touched(was_open);
            }
            return true;
        }
        if is_toggle_key(code) {
            if !repeat {
                self.session.toggle();
                self.settings_touched(was_open);
            }
            return true;
        }
        if let Some(nav) = nav_key(code)
            && (!repeat || repeats(nav))
        {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// Page Up or Page Down over the game: its panel. False where the press is the game's.
    fn opening_key(&mut self, code: KeyCode, pressed: bool) -> bool {
        pressed && panel_key(code).is_some_and(|panel| self.open_panel_from_game(panel))
    }

    /// A panel's key or button, unless the input box or the developer HUD has the screen.
    pub(super) fn open_panel_from_game(&mut self, panel: PlayPanelKind) -> bool {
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

    /// A press at window position `position` on a window of `size`: the gear opens the modal and
    /// a press on the open modal edits it. True when the settings took the press.
    pub(super) fn settings_press(&mut self, position: (f64, f64), size: (u32, u32)) -> bool {
        let was_open = self.session.freezes_game();
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        let taken = self.session.press(x, y, size.0, size.1);
        if taken {
            self.settings_touched(was_open);
        }
        taken
    }

    /// The left mouse button went down (`pressed`) or came up, on a window of `size`. True when
    /// the settings took it.
    pub(super) fn settings_mouse(&mut self, pressed: bool, size: (u32, u32)) -> bool {
        if !pressed {
            if std::mem::take(&mut self.modal_mouse) {
                // Lifting is what activates a button, a switch or a tab.
                if let Some((x, y)) = self.cursor {
                    #[allow(clippy::cast_possible_truncation)]
                    self.session.release(x as i32, y as i32, size.0, size.1);
                }
                let open = self.session.freezes_game();
                self.settings_touched(open);
                return true;
            }
            return false;
        }
        let Some(position) = self.cursor else {
            return false;
        };
        // A press on the open modal is always taken; counting it as held first defers the save
        // of a slider press until the button is up.
        self.modal_mouse = self.session.freezes_game();
        let taken = self.settings_press(position, size);
        self.modal_mouse = taken;
        taken
    }

    /// The pointer moved with the left button held on the modal: a drag over a slider.
    pub(super) fn settings_drag(&mut self, position: (f64, f64), size: (u32, u32)) {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        if self.session.drag(x, y, size.0, size.1) {
            let open = self.session.freezes_game();
            self.settings_touched(open);
        }
    }

    /// A press at window position `position` on a window of `size` while the diagnostic panel
    /// is open: the panel takes every one, so the game never sees it.
    pub(super) fn panel_press(&mut self, position: (f64, f64), size: (u32, u32)) -> bool {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0 as i32, position.1 as i32);
        let taken = self.host.hud.handle_click(x, y, size.0, size.1);
        if taken {
            // Slint sees the press on the next sync; serve a Copy or Report chip right away.
            self.session
                .sync_host(&mut self.host, self.no_clip_chord.held());
            self.drain_hud_copy();
            if let Some(presenter) = &self.presenter {
                presenter.window().request_redraw();
            }
        }
        taken
    }

    /// The pointer or finger that pressed the panel moved to window `position`, from which
    /// `anchor` (x, y) was the last pan and the last line's start: scrolls a line per few pixels
    /// down, or pans a few characters per few pixels sideways, whichever way it went further.
    /// Returns the anchor to keep.
    pub(super) fn panel_drag(&mut self, anchor: (f64, f64), position: (f64, f64)) -> (f64, f64) {
        #[allow(clippy::cast_possible_truncation)]
        let (dx, dy) = (
            (position.0 - anchor.0) as i32,
            (position.1 - anchor.1) as i32,
        );
        let (moved, kept) = if dx.abs() > dy.abs() {
            (
                self.host.hud_pan(dx, self.session.hud_max_pan()),
                (position.0, anchor.1),
            )
        } else {
            (self.host.hud_drag(dy), (anchor.0, position.1))
        };
        if moved {
            if let Some(presenter) = &self.presenter {
                presenter.window().request_redraw();
            }
            kept
        } else {
            anchor
        }
    }

    /// A touch while the diagnostic panel is open: true when the panel owns this finger (it
    /// began while the panel was open), so the game never sees it.
    pub(super) fn panel_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        position: (f64, f64),
        size: (u32, u32),
    ) -> bool {
        match phase {
            TouchPhase::Started if self.host.hud.is_open() => {
                self.panel_touch = Some((id, position));
                self.panel_press(position, size);
                true
            }
            TouchPhase::Moved if self.panel_touch.is_some_and(|(held, _)| held == id) => {
                if let Some((_, anchor)) = self.panel_touch {
                    let anchor = self.panel_drag(anchor, position);
                    self.panel_touch = Some((id, anchor));
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled
                if self.panel_touch.is_some_and(|(held, _)| held == id) =>
            {
                self.panel_touch = None;
                true
            }
            _ => false,
        }
    }

    /// A touch for the settings, on a window of `size`: true when the settings own this finger
    /// (it began on the gear or the modal), so the game never sees it.
    pub(super) fn settings_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        position: (f64, f64),
        size: (u32, u32),
    ) -> bool {
        match phase {
            TouchPhase::Started => {
                if self.settings_press(position, size) {
                    if self.session.freezes_game() {
                        self.modal_touches.push(id);
                    }
                    return true;
                }
                false
            }
            TouchPhase::Moved if self.modal_touches.contains(&id) => {
                self.settings_drag(position, size);
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled if self.modal_touches.contains(&id) => {
                self.modal_touches.retain(|touch| *touch != id);
                if phase == TouchPhase::Ended {
                    #[allow(clippy::cast_possible_truncation)]
                    self.session
                        .release(position.0 as i32, position.1 as i32, size.0, size.1);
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

    /// Calls up the island's handle for a mouse: the pointer moved `from` there `to` here in
    /// the top part of a window of `size`, as deep as the open island. The handle goes away
    /// [`QUICK_REVEAL`] after the last such move; a pointer that stands still calls nothing.
    pub(super) fn quick_bar_reveal(
        &mut self,
        from: Option<(f64, f64)>,
        to: (f64, f64),
        size: (u32, u32),
        now: Instant,
    ) {
        if self.touch_seen || from.is_none_or(|from| from == to) {
            return;
        }
        let depth = self.session.quick_bar_reveal_height(size.0, size.1);
        if to.1 < f64::from(depth) {
            self.quick_reveal = Some(now + QUICK_REVEAL);
            self.show_quick_bar_again();
        }
    }

    /// Takes the handle a mouse called up away once its time is over by `now`; else when it is.
    pub(super) fn expire_quick_reveal(&mut self, now: Instant) -> Option<Instant> {
        let until = self.quick_reveal?;
        if now < until {
            return Some(until);
        }
        self.quick_reveal = None;
        self.show_quick_bar_again();
        None
    }

    fn show_quick_bar_again(&mut self) {
        let shown = self.session.quick_bar_shown();
        self.sync_quick_bar();
        if shown != self.session.quick_bar_shown() {
            self.request_redraw();
        }
    }

    /// A press (`id`, with `pressed`) at window `position` of a window of `size` on the Quick
    /// island. True when the island took it: the handle opens and closes it, SET opens
    /// the settings, FF latches Fast-Forward, and a key's button holds its key until it lifts.
    fn quick_bar_press(&mut self, id: u64, position: (f64, f64), size: (u32, u32)) -> bool {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0.round() as i32, position.1.round() as i32);
        let was_open = self.session.freezes_game();
        if !self.session.quick_bar_press(id, x, y, size.0, size.1) {
            return false;
        }
        if self.session.freezes_game() != was_open {
            self.settings_touched(was_open);
        }
        self.request_redraw();
        true
    }

    /// The left mouse button went down (`pressed`) or came up on a window of `size`. True when
    /// the quick bar island took it: it went down on the island, so the game sees neither the
    /// press nor the release.
    pub(super) fn quick_bar_mouse(&mut self, pressed: bool, size: (u32, u32)) -> bool {
        if !pressed {
            if !std::mem::take(&mut self.quick_mouse) {
                return false;
            }
            if self.session.quick_bar_release(QUICK_MOUSE) {
                self.request_redraw();
            }
            // Just closed under the pointer, the handle stays a moment as after a move.
            if !self.touch_seen {
                self.quick_reveal = Some(Instant::now() + QUICK_REVEAL);
                self.show_quick_bar_again();
            }
            return true;
        }
        let Some(position) = self.cursor else {
            return false;
        };
        // Before any touch, only the drawn handle takes a mouse's click: the room around it
        // that a finger gets is the game's.
        if !self.touch_seen && !self.session.quick_bar().is_expanded() {
            let tab = self.session.quick_bar_layout(size.0, size.1).bounds;
            let inside = |at: f64, from: i32, length: u32| {
                at >= f64::from(from) && at < f64::from(from) + f64::from(length)
            };
            if !inside(position.0, tab.x, tab.width) || !inside(position.1, tab.y, tab.height) {
                return false;
            }
        }
        self.quick_mouse = self.quick_bar_press(QUICK_MOUSE, position, size);
        self.quick_mouse
    }

    /// The finger or mouse `id` on the island moved to window `position`.
    fn quick_bar_move(&mut self, id: u64, position: (f64, f64)) {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (position.0.round() as i32, position.1.round() as i32);
        if self.session.quick_bar_move(id, x, y) {
            self.request_redraw();
        }
    }

    /// The mouse moved to window `position` (`None`: it left): the island pulls or scrolls under
    /// a held button, and else lights what the mouse points at.
    fn quick_bar_cursor(&mut self, position: Option<(f64, f64)>) {
        if self.quick_mouse {
            if let Some(position) = position {
                self.quick_bar_move(QUICK_MOUSE, position);
            }
            return;
        }
        let Some((width, height)) = self.window_size() else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = position.map(|(x, y)| (x.round() as i32, y.round() as i32));
        if self.session.quick_bar_hover(at, width, height) {
            self.request_redraw();
        }
    }

    /// A touch for the quick bar island, on a window of `size`: true when the island owns this
    /// finger (it began on the island), so the game never sees it land, move or lift.
    pub(super) fn quick_bar_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        position: (f64, f64),
        size: (u32, u32),
    ) -> bool {
        match phase {
            TouchPhase::Started => {
                // A finger of this id that never lifted (the window lost the focus) is gone.
                self.quick_touches.retain(|touch| *touch != id);
                if !self.quick_bar_press(id, position, size) {
                    return false;
                }
                self.quick_touches.push(id);
                true
            }
            TouchPhase::Moved => {
                if !self.quick_touches.contains(&id) {
                    return false;
                }
                self.quick_bar_move(id, position);
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if !self.quick_touches.contains(&id) {
                    return false;
                }
                self.quick_touches.retain(|touch| *touch != id);
                if self.session.quick_bar_release(id) {
                    self.request_redraw();
                }
                true
            }
        }
    }
}

/// The id the left mouse button holds a button of the quick bar island with: no finger's (a
/// finger's id is small).
const QUICK_MOUSE: u64 = u64::MAX;

/// How long the handle a mouse called up stays after the pointer last moved near the top.
const QUICK_REVEAL: Duration = Duration::from_secs(2);

/// The panel a mouse's side button opens: back the messages, forward "Save anywhere".
fn panel_button(button: MouseButton) -> Option<PlayPanelKind> {
    match button {
        MouseButton::Back => Some(PlayPanelKind::Messages),
        MouseButton::Forward => Some(PlayPanelKind::SaveAnywhere),
        _ => None,
    }
}
