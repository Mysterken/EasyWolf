//! Touch, pointer, stick, wheel and key input: the touch gamepad, the settings panel gestures, the
//! library's keys and the hardware keyboard.

use super::*;
/// How long two fingers rest on the game before it returns to the library.
pub(super) const LONG_PRESS_SECONDS: u32 = 2;

/// How far a finger may drift on the diagnostic panel and still tap, as a share of the screen's
/// short side.
pub(super) const PANEL_TAP_SLOP: f64 = 0.04;

/// The one finger on the game that may steer the hero as an invisible joystick while the gamepad
/// is hidden. An `EasyWolf` host rule, not Game.exe behaviour.
#[derive(Debug, Clone, Copy)]
pub(super) struct MapStick {
    /// The finger, which also drives the pointer.
    finger: u64,
    /// Where it landed, in window pixels: the joystick's center.
    anchor: (f64, f64),
    /// It has dragged past a tap's wander, so it steers.
    steering: bool,
}

/// A finger on the diagnostic panel: a tap that stays put presses what is under where it
/// landed when it lifts, a drag scrolls the list.
#[derive(Debug, Clone, Copy)]
pub(super) struct PanelFinger {
    /// Where the finger landed.
    pub(super) start: (f64, f64),
    /// The y the last scrolled line was measured from.
    pub(super) anchor_y: f64,
    /// Where the finger last panned the rows sideways from.
    pub(super) anchor_x: f64,
    /// The finger scrolled: its lift is not a tap.
    pub(super) scrolled: bool,
}

/// What the settings modal does for `key`, as a hardware keyboard, a controller or the Back button
/// sends it. The arrows of a keyboard are named keys, but the D-pad of a controller arrives as
/// `KEYCODE_DPAD_*` ([`pad::DPAD_UP`] to [`pad::DPAD_CENTER`]). With `swapped` (the right button
/// confirms) A goes back and B confirms.
pub(super) fn settings_nav(key: &Key, swapped: bool) -> Option<SettingsNav> {
    let (confirm, back) = if swapped {
        (pad::B, pad::A)
    } else {
        (pad::A, pad::B)
    };
    match key {
        Key::Unidentified(NativeKey::Android(code)) if *code == confirm => {
            Some(SettingsNav::Confirm)
        }
        Key::Unidentified(NativeKey::Android(code)) if *code == back => Some(SettingsNav::Back),
        Key::Unidentified(NativeKey::Android(pad::L1)) => Some(SettingsNav::PrevTab),
        Key::Unidentified(NativeKey::Android(pad::R1)) => Some(SettingsNav::NextTab),
        Key::Unidentified(NativeKey::Android(pad::SELECT)) => Some(SettingsNav::ResetDefaults),
        Key::Unidentified(NativeKey::Android(pad::DPAD_UP)) => Some(SettingsNav::Up),
        Key::Unidentified(NativeKey::Android(pad::DPAD_DOWN)) => Some(SettingsNav::Down),
        Key::Unidentified(NativeKey::Android(pad::DPAD_LEFT)) => Some(SettingsNav::Left),
        Key::Unidentified(NativeKey::Android(pad::DPAD_RIGHT)) => Some(SettingsNav::Right),
        Key::Unidentified(NativeKey::Android(pad::DPAD_CENTER)) => Some(SettingsNav::Confirm),
        Key::Named(NamedKey::ArrowUp) => Some(SettingsNav::Up),
        Key::Named(NamedKey::ArrowDown) => Some(SettingsNav::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(SettingsNav::Left),
        Key::Named(NamedKey::ArrowRight) => Some(SettingsNav::Right),
        Key::Named(NamedKey::Enter | NamedKey::Space) => Some(SettingsNav::Confirm),
        Key::Named(NamedKey::BrowserBack | NamedKey::Escape) => Some(SettingsNav::Back),
        Key::Named(NamedKey::Tab | NamedKey::PageDown) => Some(SettingsNav::NextTab),
        Key::Named(NamedKey::PageUp) => Some(SettingsNav::PrevTab),
        Key::Named(NamedKey::Delete) => Some(SettingsNav::ResetDefaults),
        _ => None,
    }
}

/// The key the game sees for the Back button when there is no settings modal for it to open
/// (`settings_menu` off in the pack's manifest): `Escape`, the game's cancel key, so a packaged
/// game without Settings is still backed out of its menus. `None` for any other key, or when the
/// modal exists.
pub(super) fn back_as_cancel(logical: &Key, settings_menu: bool) -> Option<Key> {
    (!settings_menu && matches!(logical, Key::Named(NamedKey::BrowserBack)))
        .then_some(Key::Named(NamedKey::Escape))
}

/// A touch that is the left stick of a controller, as the position the stick is at: winit hands
/// the stick over as a touch whose position is the stick's axes, each from -1 to 1 (y is positive
/// downward), and which never lands, so it is a move of a finger the screen has not seen land, or a
/// move that jumps from where the finger was. Its release is a lift of such a finger. `known` is
/// where the finger `id` last was, if the screen has seen it land.
pub(super) fn stick_event(
    known: Option<(f64, f64)>,
    phase: TouchPhase,
    x: f64,
    y: f64,
) -> Option<(f64, f64)> {
    /// A finger cannot move this far between two events of the screen's pixels.
    const TELEPORT: f64 = 4.0;
    match phase {
        TouchPhase::Moved if x.abs() <= 1.0 && y.abs() <= 1.0 => {
            let far = known.is_none_or(|(kx, ky)| (kx - x).hypot(ky - y) > TELEPORT);
            far.then_some((x, y))
        }
        TouchPhase::Ended | TouchPhase::Cancelled if known.is_none() => Some((0.0, 0.0)),
        _ => None,
    }
}

/// What a key does on the library screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LauncherKey {
    /// Moves the focus: the D-pad, the arrows.
    Focus(i32, i32),
    /// A, Enter: starts the game under the focus, or answers the sheet that is up.
    Confirm,
    /// B, Escape: closes the sheet or the search.
    Cancel,
    /// X: the search row.
    Search,
    /// Y: the sheet of the game under the focus.
    Details,
    /// Select: the shelf or the list.
    Layout,
    /// L1 and R1: the order of the games (`true` steps on).
    Sort(bool),
}

/// The side a D-pad key (`KEYCODE_DPAD_*`) or an arrow key points to.
fn dpad_direction(key: &Key) -> Option<StickDirection> {
    match key {
        Key::Named(NamedKey::ArrowUp) | Key::Unidentified(NativeKey::Android(pad::DPAD_UP)) => {
            Some(StickDirection::Up)
        }
        Key::Named(NamedKey::ArrowDown) | Key::Unidentified(NativeKey::Android(pad::DPAD_DOWN)) => {
            Some(StickDirection::Down)
        }
        Key::Named(NamedKey::ArrowLeft) | Key::Unidentified(NativeKey::Android(pad::DPAD_LEFT)) => {
            Some(StickDirection::Left)
        }
        Key::Named(NamedKey::ArrowRight)
        | Key::Unidentified(NativeKey::Android(pad::DPAD_RIGHT)) => Some(StickDirection::Right),
        _ => None,
    }
}

/// What `key` does on the library screen. The arrows of a keyboard are named keys, but the D-pad of
/// a controller arrives as `KEYCODE_DPAD_*` ([`pad::DPAD_UP`] to [`pad::DPAD_CENTER`]). With
/// `swapped` (the right button confirms) B confirms and A cancels.
pub(super) fn launcher_key(key: &Key, swapped: bool) -> Option<LauncherKey> {
    let (confirm, cancel) = if swapped {
        (pad::B, pad::A)
    } else {
        (pad::A, pad::B)
    };
    match key {
        Key::Named(NamedKey::ArrowLeft) => Some(LauncherKey::Focus(-1, 0)),
        Key::Named(NamedKey::ArrowRight) => Some(LauncherKey::Focus(1, 0)),
        Key::Named(NamedKey::ArrowUp) => Some(LauncherKey::Focus(0, -1)),
        Key::Named(NamedKey::ArrowDown) => Some(LauncherKey::Focus(0, 1)),
        Key::Named(NamedKey::Enter) => Some(LauncherKey::Confirm),
        Key::Named(NamedKey::Escape) => Some(LauncherKey::Cancel),
        Key::Unidentified(NativeKey::Android(code)) if *code == confirm => {
            Some(LauncherKey::Confirm)
        }
        Key::Unidentified(NativeKey::Android(code)) if *code == cancel => Some(LauncherKey::Cancel),
        Key::Unidentified(NativeKey::Android(pad::DPAD_LEFT)) => Some(LauncherKey::Focus(-1, 0)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_RIGHT)) => Some(LauncherKey::Focus(1, 0)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_UP)) => Some(LauncherKey::Focus(0, -1)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_DOWN)) => Some(LauncherKey::Focus(0, 1)),
        Key::Unidentified(NativeKey::Android(pad::DPAD_CENTER)) => Some(LauncherKey::Confirm),
        Key::Unidentified(NativeKey::Android(pad::X)) => Some(LauncherKey::Search),
        Key::Unidentified(NativeKey::Android(pad::Y)) => Some(LauncherKey::Details),
        Key::Unidentified(NativeKey::Android(pad::SELECT)) => Some(LauncherKey::Layout),
        Key::Unidentified(NativeKey::Android(pad::L1)) => Some(LauncherKey::Sort(false)),
        Key::Unidentified(NativeKey::Android(pad::R1)) => Some(LauncherKey::Sort(true)),
        _ => None,
    }
}

/// The hints the library shows once `key` is pressed: the keys of a keyboard hint at the keyboard
/// bindings, the buttons of a controller (which Android reports as unidentified keys with their
/// `KEYCODE_BUTTON_*` code) at the controller's, and so does its D-pad (`KEYCODE_DPAD_*`). The
/// system's keys (Back, the volume) say nothing of what the player holds.
pub(super) fn hint_mode_for(key: &Key) -> Option<InputHintMode> {
    /// `KEYCODE_BUTTON_A` to `KEYCODE_BUTTON_MODE`.
    const GAMEPAD_BUTTONS: std::ops::RangeInclusive<u32> = 96..=110;
    /// `KEYCODE_DPAD_UP` to `KEYCODE_DPAD_CENTER`.
    const GAMEPAD_DPAD: std::ops::RangeInclusive<u32> = pad::DPAD_UP..=pad::DPAD_CENTER;
    match key {
        Key::Named(
            NamedKey::BrowserBack
            | NamedKey::AudioVolumeUp
            | NamedKey::AudioVolumeDown
            | NamedKey::AudioVolumeMute,
        ) => None,
        Key::Unidentified(NativeKey::Android(code))
            if GAMEPAD_BUTTONS.contains(code) || GAMEPAD_DPAD.contains(code) =>
        {
            Some(InputHintMode::Controller)
        }
        Key::Unidentified(_) => None,
        Key::Named(_) | Key::Character(_) | Key::Dead(_) => Some(InputHintMode::Keyboard),
    }
}

/// Android's density-independent pixel is 1/160 inch; an inch is 25.4 mm.
pub(super) const DP_PER_INCH: f64 = 160.0;

pub(super) const MM_PER_INCH: f64 = 25.4;

impl MobileApp {
    /// A touch for the settings: true when the settings own this finger (it began on the gear or
    /// on the modal), so the game never sees it.
    pub(super) fn settings_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> bool {
        let (width, height) = self.screen;
        #[allow(clippy::cast_possible_truncation)]
        let (px, py) = (x.round() as i32, y.round() as i32);
        // Every phase of a touch on the open modal draws it again, whether or not it changed
        // anything: on the library screen no tick comes to do it, and a frame the pointer
        // changed (a pressed tint, a lifted finger) must reach the glass.
        if self.session.freezes_game() || self.modal_fingers.contains(&id) {
            self.overlay_dirty = true;
        }
        match phase {
            TouchPhase::Started => {
                let was_open = self.session.freezes_game();
                if !self.session.press(px, py, width, height) {
                    return false;
                }
                // The finger stays the settings' until it lifts, even when this press closed the
                // modal, so the game never sees half a touch.
                self.modal_fingers.insert(id);
                self.settings_touched(was_open);
                true
            }
            TouchPhase::Moved if self.modal_fingers.contains(&id) => {
                // A drag over a slider sets it where the finger is and edits nothing else; once the
                // modal is closed the finger does nothing.
                if self.session.drag(px, py, width, height) {
                    self.settings_touched(true);
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled if self.modal_fingers.remove(&id) => {
                // Lifting is what activates a button, a switch or a tab; a finger the system took
                // back activates nothing.
                if phase == TouchPhase::Ended {
                    self.session.release(px, py, width, height);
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

    /// A touch for the quick bar island: true when the island owns this finger (it landed on the
    /// island), so the game never sees it land, move or lift. The handle opens and closes it,
    /// SET opens the settings drawer, FF latches Fast-Forward, and a key's button holds its key
    /// ([`Self::input`]) until the finger lifts.
    pub(super) fn quick_bar_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) -> bool {
        match phase {
            TouchPhase::Started => {
                // A finger of this id that never lifted (the window lost the focus) is gone.
                self.quick_fingers.remove(&id);
                self.sync_quick_bar();
                let (width, height) = self.screen;
                #[allow(clippy::cast_possible_truncation)]
                let (px, py) = (x.round() as i32, y.round() as i32);
                let was_open = self.session.freezes_game();
                if !self.session.quick_bar_press(id, px, py, width, height) {
                    return false;
                }
                self.quick_fingers.insert(id);
                self.overlay_dirty = true;
                if self.session.freezes_game() != was_open {
                    self.settings_touched(was_open);
                }
                true
            }
            TouchPhase::Moved => {
                if !self.quick_fingers.contains(&id) {
                    return false;
                }
                #[allow(clippy::cast_possible_truncation)]
                let (px, py) = (x.round() as i32, y.round() as i32);
                if self.session.quick_bar_move(id, px, py) {
                    self.overlay_dirty = true;
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if !self.quick_fingers.remove(&id) {
                    return false;
                }
                if self.session.quick_bar_release(id) {
                    self.overlay_dirty = true;
                }
                true
            }
        }
    }

    /// A touch for the open diagnostic panel. A finger that lands while it is open is the panel's
    /// until it lifts: it scrolls the list by dragging, and a tap that stays put presses a tab,
    /// the close box or a page button when it lifts. The fingers still count toward the
    /// three-finger tap, which steps the panel to its next tab, so a tap of three never presses
    /// anything.
    pub(super) fn panel_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        self.overlay_dirty = true;
        match phase {
            TouchPhase::Started => {
                self.tracker.press(id, x, y);
                self.panel_fingers.insert(
                    id,
                    PanelFinger {
                        start: (x, y),
                        anchor_y: y,
                        anchor_x: x,
                        scrolled: false,
                    },
                );
                if self.tracker.is_hud_gesture() {
                    self.pointer.release_all();
                }
            }
            TouchPhase::Moved => {
                self.tracker.moved(id, x, y);
                let Some(finger) = self.panel_fingers.get(&id).copied() else {
                    return;
                };
                #[allow(clippy::cast_possible_truncation)]
                let (dx, dy) = (
                    (x - finger.anchor_x).round() as i32,
                    (y - finger.anchor_y).round() as i32,
                );
                if self.tracker.is_hud_gesture() {
                    return;
                }
                // The stronger of the two drags is the one that moves the panel, so a finger
                // going down a list is not also panning it by its wobble sideways.
                let max_pan = self.session.hud_max_pan();
                let moved = if dx.abs() > dy.abs() {
                    self.host.hud_pan(dx, max_pan).then_some(true)
                } else {
                    self.host.hud_drag(dy).then_some(false)
                };
                if let (Some(sideways), Some(finger)) = (moved, self.panel_fingers.get_mut(&id)) {
                    if sideways {
                        finger.anchor_x = x;
                    } else {
                        finger.anchor_y = y;
                    }
                    finger.scrolled = true;
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(finger) = self.panel_fingers.remove(&id) else {
                    return;
                };
                let gesture = self.tracker.is_hud_gesture();
                self.tracker.release(id);
                if self.tracker.take_hud_tap() {
                    self.host.hud.cycle();
                    self.pointer.release_all();
                    return;
                }
                let (width, height) = self.screen;
                let slop = f64::from(width.min(height)) * PANEL_TAP_SLOP;
                let drift = (x - finger.start.0).hypot(y - finger.start.1);
                if phase == TouchPhase::Ended && !gesture && !finger.scrolled && drift <= slop {
                    #[allow(clippy::cast_possible_truncation)]
                    let (px, py) = (finger.start.0.round() as i32, finger.start.1.round() as i32);
                    self.host.hud.handle_click(px, py, width, height);
                }
            }
        }
    }

    /// A turn of the mouse wheel (or a trackpad scroll): the open settings' page under the
    /// pointer scrolls, else the library's list (a line is 48 pixels), else it is the game's
    /// ([`Self::game_wheel`]).
    pub(super) fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * 48.0, y * 48.0),
            #[allow(clippy::cast_possible_truncation)]
            MouseScrollDelta::PixelDelta(position) => (position.x as f32, position.y as f32),
        };
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (
            self.pointer_at.0.round() as i32,
            self.pointer_at.1.round() as i32,
        );
        let (width, height) = self.screen;
        let took = if self.session.freezes_game() {
            self.session.scroll(x, y, dx, dy, width, height)
        } else if let Mode::Launcher(scene) = &mut self.mode {
            scene.scroll(x, y, dx, dy)
        } else {
            self.game_wheel(delta)
        };
        if took {
            self.overlay_dirty = true;
        }
    }

    /// A wheel turn over the running game: the open diagnostic panel scrolls, else the game gets
    /// the notches (system variable 76 collects them). A pixel delta is 20 to the notch, as on
    /// the desktop. True when the overlay changed.
    fn game_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        let notches = match delta {
            MouseScrollDelta::LineDelta(_, y) => f64::from(y),
            MouseScrollDelta::PixelDelta(position) => position.y / 20.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let notches = notches.round() as i32;
        if notches != 0 && self.host.hud.is_open() {
            // A notch up is toward the top of the list.
            self.host.hud_scroll(-notches)
        } else {
            self.pointer.add_wheel(notches);
            false
        }
    }

    /// Lets go of every finger and key held: their lifts will not come, or
    /// belong to what was on screen before.
    pub(super) fn release_touches(&mut self) {
        self.tracker.release_all();
        self.pointer.release_all();
        self.hardware_keys.release_all();
        self.stick_steps.release();
        self.dpad_steps.release();
        self.touch_positions.clear();
        self.game_fingers.clear();
        self.map_stick = None;
        self.long_press_ticks = 0;
        if let Some(editor) = &mut self.editor {
            editor.release();
        }
        // The island lets go of its keys; its fingers stay its own until they lift.
        self.session.quick_bar_release_all();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.release();
        }
    }

    /// Returns the touch tracker that turns touches into game keys.
    pub fn tracker(&self) -> &TouchTracker {
        &self.tracker
    }

    /// A touch event: fingers landing, sliding and lifting. A cancelled touch
    /// (the system took it over) is a lift. While the input box is open, the
    /// Confirm and Cancel buttons submit and cancel it (with the gamepad hidden,
    /// the lower quarters of the screen stand in for them), so hiding
    /// the soft keyboard never leaves the player stuck; other touches do nothing.
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        // The left stick of a controller is not a finger.
        if let Some((stick_x, stick_y)) =
            stick_event(self.touch_positions.get(&id).copied(), phase, x, y)
        {
            self.on_stick(stick_x, stick_y);
            return;
        }
        match phase {
            TouchPhase::Started | TouchPhase::Moved => {
                self.touch_positions.insert(id, (x, y));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touch_positions.remove(&id);
            }
        }
        if matches!(self.mode, Mode::Launcher(_)) {
            self.launcher_touch(id, phase, x, y);
            return;
        }
        // A finger that opened the settings from a button of the player's layout is theirs until
        // it lifts.
        if self.spent_fingers.contains(&id) {
            if phase != TouchPhase::Started && phase != TouchPhase::Moved {
                self.spent_fingers.remove(&id);
            }
            return;
        }
        if self.editor.is_some() {
            self.editor_touch(id, phase, x, y);
            return;
        }
        if self.host.text_entry.is_some() {
            if phase == TouchPhase::Started {
                match self.entry_touch(x, y) {
                    Some(key) => self.host.text_entry_key(key),
                    // A tap beside the buttons brings back a keyboard the player hid.
                    None => self.entry_keyboard_asked = true,
                }
            }
            return;
        }
        // The modal covers the panel; a finger that lands on the open panel is its own.
        if !self.session.freezes_game()
            && ((phase == TouchPhase::Started && self.host.hud.is_open())
                || self.panel_fingers.contains_key(&id))
        {
            self.panel_touch(id, phase, x, y);
            return;
        }
        if self.settings_touch(id, phase, x, y) {
            return;
        }
        if self.quick_bar_touch(id, phase, x, y) {
            return;
        }
        match phase {
            TouchPhase::Started => self.game_finger_down(id, x, y),
            TouchPhase::Moved => {
                self.feed_pointer_scale();
                let at = self.map_point(x, y);
                self.pointer.touch_move(id, at);
                // Three fingers swiped down open the settings. Opening them lets go of every
                // finger, so the lifts that follow are no HUD tap.
                if self.pointer.take_settings_gesture() {
                    self.open_game_drawer();
                    return;
                }
                self.update_map_stick();
                // A drag on a script screen waiting for the keys moves the selection with the
                // finger, or presses directions; anywhere else it is dropped.
                self.host.assist_drag(&mut self.pointer);
                self.tracker.moved(id, x, y);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.game_finger_up(id, phase == TouchPhase::Cancelled);
            }
        }
    }

    /// What a finger landing at `(x, y)` does to the open input box: the gamepad's Confirm and
    /// Cancel buttons submit and cancel it. With the gamepad hidden there are none to find, so
    /// the lower half of the screen stands in: the quarter on the side the buttons would be on
    /// (the right, or the left for the left-handed) submits, the other one cancels. A box that
    /// cannot be cancelled ignores the cancel.
    fn entry_touch(&self, x: f64, y: f64) -> Option<EntryKey> {
        if self.tracker.shows_controls() {
            return match self.tracker.entry_button_at(x, y) {
                Some(EntryButton::Confirm) => Some(EntryKey::Submit),
                Some(EntryButton::Cancel) => Some(EntryKey::Cancel),
                None => None,
            };
        }
        let (width, height) = self.screen;
        if y < f64::from(height) * 0.5 {
            return None;
        }
        let left_handed = self.tracker.options().left_handed;
        Some(if HudLayout::in_directional_half(x, width, left_handed) {
            EntryKey::Cancel
        } else {
            EntryKey::Submit
        })
    }

    /// A touch on the library: a finger on the screen takes the keyboard's and the
    /// controller's hints down; the settings modal covers the library while it is open (its
    /// fingers are its own); the rest is the library's.
    fn launcher_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        if let (TouchPhase::Started, Mode::Launcher(scene)) = (phase, &mut self.mode) {
            scene.set_input_hint_mode(InputHintMode::Touch);
        }
        if (self.session.freezes_game() || self.modal_fingers.contains(&id))
            && self.settings_touch(id, phase, x, y)
        {
            return;
        }
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.on_touch(id, phase, x, y);
        }
        self.run_launcher_events();
    }

    /// A finger lands on the game. The tracker takes it first: under the dynamic joystick a
    /// finger in the directional half holds the joystick, which no drawn control says before
    /// it lands. Only a finger that lands on the game drives the mouse; one that lands on a
    /// control of the gamepad holds that control. Three fingers are the HUD gesture, not a
    /// click: [`Self::input`] holds the mouse back, while the pointer still follows them for
    /// the swipe down that opens the settings.
    fn game_finger_down(&mut self, id: u64, x: f64, y: f64) {
        self.feed_pointer_scale();
        self.tracker.press(id, x, y);
        if self.custom_settings_press(id) {
            return;
        }
        if self
            .tracker
            .control_of(id)
            .is_none_or(|control| control == TouchControl::GameArea)
        {
            let at = self.map_point(x, y);
            self.pointer.touch_start(id, at);
            // Touching a choice row highlights it at once.
            self.host.assist_drag(&mut self.pointer);
            self.game_fingers.insert(id);
            // Alone on the game, it may become the invisible joystick; a second one ends that.
            self.map_stick = (self.pointer.finger() == Some(id)).then_some(MapStick {
                finger: id,
                anchor: (x, y),
                steering: false,
            });
            self.update_map_stick();
        }
    }

    /// A button of the player's layout bound to the settings was just pressed: the settings open
    /// (a pack with no settings modal ignores it), and the finger is let go of for the game. True
    /// when the press was that button's.
    fn custom_settings_press(&mut self, id: u64) -> bool {
        if !self.tracker.take_settings_request() || !self.settings_menu_enabled() {
            return false;
        }
        let was_open = self.session.freezes_game();
        self.session.toggle();
        self.settings_touched(was_open);
        self.spent_fingers.insert(id);
        true
    }

    /// Whether a drag on the game may be the invisible joystick: the gamepad is hidden, one
    /// finger is on the game, and the hero is on the free map, with no input box, script screen,
    /// message, choice window or game that reads the mouse in the way.
    fn map_stick_applies(&self) -> bool {
        !self.tracker.shows_controls()
            && self.game_fingers.len() == 1
            && self.host.text_entry.is_none()
            && !self.host.script_ui_active()
            && self.host.events.shown_message().is_none()
            && self.host.events.shown_choices().is_none()
            && !self.host.events.world.mouse_polled
    }

    /// Follows the invisible joystick, after a finger moved and before a tick. Whatever takes
    /// the drag's place (a second finger, a menu, a message) ends it for as long as the finger
    /// stays down: it does not walk the hero off once that is gone. A finger that starts to
    /// steer cancels the tap walk its landing began.
    pub(super) fn update_map_stick(&mut self) {
        if !self.map_stick_applies() {
            self.map_stick = None;
            return;
        }
        if let Some(stick) = &mut self.map_stick
            && !stick.steering
            && self.pointer.dragging().is_some()
        {
            stick.steering = true;
            self.host.cancel_tap_to_walk();
        }
    }

    /// The arrows the invisible joystick holds, while it steers: those of the way the finger
    /// has been pulled from where it landed.
    fn map_stick_directions(&self) -> DpadDirections {
        let Some(stick) = self.map_stick.filter(|stick| {
            stick.steering && self.map_stick_applies() && self.pointer.dragging().is_some()
        }) else {
            return DpadDirections::NONE;
        };
        let Some(&(x, y)) = self.touch_positions.get(&stick.finger) else {
            return DpadDirections::NONE;
        };
        DpadDirections::eight_way(
            x - stick.anchor.0,
            y - stick.anchor.1,
            self.tracker.stick_dead_zone(),
        )
    }

    /// A finger lifts from the game (or the system took it over: `cancelled`). The drag is
    /// over: the selection stays where the finger left it. Three fingers tapped together
    /// are the developer HUD's next tab. A tap while a message is shown or on a choice row,
    /// or two fingers, answers for a game whose windows ignore the mouse.
    fn game_finger_up(&mut self, id: u64, cancelled: bool) {
        if cancelled {
            self.pointer.touch_cancel(id);
        } else {
            self.pointer.touch_end(id);
        }
        self.host.assist_drag(&mut self.pointer);
        self.tracker.release(id);
        self.game_fingers.remove(&id);
        if self.map_stick.is_some_and(|stick| stick.finger == id) {
            self.map_stick = None;
        }
        if self.tracker.take_hud_tap() {
            self.host.hud.cycle();
            self.pointer.release_all();
        }
        if let Some(tap) = self.pointer.take_tap() {
            self.host.assist_tap(tap);
        }
    }

    /// The left stick of a controller is at `(x, y)`. In the game it walks the hero like the
    /// D-pad does; on the library and in the settings drawer it steps the focus, then again
    /// while it is held.
    pub(super) fn on_stick(&mut self, x: f64, y: f64) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_input_hint_mode(InputHintMode::Controller);
        }
        if self.stick_navigates() {
            let now = self.now_ms();
            if let Some(direction) = self.stick_steps.set(x, y, now) {
                self.step_with_stick(direction);
            }
            return;
        }
        self.stick_steps.release();
        if self.host.text_entry.is_none() && !self.host.hud.is_open() && self.editor.is_none() {
            self.hardware_keys.set_stick(x, y);
        }
    }

    /// Whether the stick steps a focus (the library, the settings drawer) and does not walk.
    pub(super) fn stick_navigates(&self) -> bool {
        matches!(self.mode, Mode::Launcher(_)) || self.session.freezes_game()
    }

    /// Milliseconds since the app began.
    pub(super) fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Takes the steps a held stick is due, as the clock goes on.
    pub(super) fn repeat_stick(&mut self) {
        if !self.stick_navigates() {
            self.dpad_steps.release();
            return;
        }
        let now = self.now_ms();
        if let Some(direction) = self.stick_steps.repeat(now) {
            self.step_with_stick(direction);
        }
        if let Some(direction) = self.dpad_steps.repeat(now) {
            self.step_with_stick(direction);
        }
    }

    /// One step of the focus toward `direction`.
    pub(super) fn step_with_stick(&mut self, direction: StickDirection) {
        if self.session.freezes_game() {
            let was_open = true;
            let nav = match direction {
                StickDirection::Up => SettingsNav::Up,
                StickDirection::Down => SettingsNav::Down,
                StickDirection::Left => SettingsNav::Left,
                StickDirection::Right => SettingsNav::Right,
            };
            self.session.nav(nav);
            self.settings_touched(was_open);
        } else if let Mode::Launcher(scene) = &mut self.mode {
            let (dx, dy) = match direction {
                StickDirection::Up => (0, -1),
                StickDirection::Down => (0, 1),
                StickDirection::Left => (-1, 0),
                StickDirection::Right => (1, 0),
            };
            scene.move_focus(dx, dy);
        }
    }

    /// Tells the pointer how big a millimetre is in window pixels and where the game is drawn, so
    /// a swipe step is the same distance on every phone and at every game resolution. winit's
    /// scale factor on Android is the display's density over 160 (a dp is 1/160 inch), which is
    /// where the pixels per millimetre come from; before a window exists the pointer keeps its
    /// default (a 96 dpi screen).
    pub(super) fn feed_pointer_scale(&mut self) {
        let viewport = self.game_viewport();
        self.pointer
            .set_view(&viewport.rect(), self.host.scene_size());
        if let Some(presenter) = &self.presenter {
            #[allow(clippy::cast_possible_truncation)]
            let per_mm = (presenter.window.scale_factor() * DP_PER_INCH / MM_PER_INCH) as f32;
            self.pointer.set_pixels_per_mm(per_mm);
        }
    }

    /// A screen position on the game's screen, through the viewport the
    /// surface is presented in (the margins around it are not the game).
    pub(super) fn map_point(&self, x: f64, y: f64) -> Option<MappedPoint> {
        self.game_viewport().rect().map_extended(
            (x, y),
            self.host.scene_size(),
            self.host.resolution(),
        )
    }

    /// A key press or release. The Back button opens the settings while the
    /// game runs, and cancels the input box while it is open; an input box
    /// that cannot be cancelled is submitted instead, as Back is how the soft
    /// keyboard is dismissed and the player must not be stuck behind it. A
    /// packaged game whose manifest has no settings modal takes Back as its
    /// cancel key instead (`back_as_cancel`).
    pub fn on_key(&mut self, logical: &Key, text: Option<&str>, state: ElementState, repeat: bool) {
        if self.dpad_repeat_key(logical, state, repeat) {
            return;
        }
        let back = matches!(logical, Key::Named(NamedKey::BrowserBack));
        if matches!(self.mode, Mode::Launcher(_)) {
            self.on_launcher_key(logical, text, state, repeat);
            return;
        }
        if self.editor.is_some() {
            self.editor_key(logical, text, state.is_pressed() && !(repeat && back));
            return;
        }
        if self.settings_key(logical, state, repeat) {
            return;
        }
        // Back closes the open diagnostic panel before it is the game's cancel key.
        if back && self.host.hud.is_open() {
            if state.is_pressed() && !repeat {
                self.host.hud.close();
                self.overlay_dirty = true;
            }
            return;
        }
        // The input box has the keyboard while it is open; a release always lets go.
        let typing = self.host.text_entry.is_some();
        if !typing && state.is_pressed() && self.app_key(logical, repeat) {
            return;
        }
        // A repeat adds nothing to a key held: without its press, it is the button that closed
        // the settings or a panel, still down.
        if !state.is_pressed() || (!typing && !repeat) {
            let routed = back_as_cancel(logical, self.settings_menu_enabled());
            self.hardware_keys
                .key(routed.as_ref().unwrap_or(logical), state);
            // A button the player bound to the settings opens them like F2.
            if self.hardware_keys.take_settings_request() && self.settings_menu_enabled() {
                let was_open = self.session.freezes_game();
                self.session.toggle();
                self.settings_touched(was_open);
                return;
            }
        }
        if typing {
            if state.is_pressed() {
                self.entry_key_press(logical, text, repeat);
            }
        } else if back && state.is_pressed() && !repeat {
            self.game_back();
        }
    }

    /// A key the app takes from the game: the developer's, and a panel's. True when it did.
    fn app_key(&mut self, logical: &Key, repeat: bool) -> bool {
        self.developer_key(logical, repeat) || !repeat && self.open_panel_key(logical)
    }

    /// Hold-repeat of the D-pad and the arrows on the library and in the settings drawer, where
    /// Android sends no repeats for them. A first press arms [`Self::dpad_steps`] and goes on to
    /// move the focus once; a release of the held direction stops it; an OS repeat of the
    /// held direction is dropped, as [`Self::repeat_stick`] steps instead. True when the key was
    /// such a repeat.
    fn dpad_repeat_key(&mut self, logical: &Key, state: ElementState, repeat: bool) -> bool {
        let Some(direction) = dpad_direction(logical) else {
            return false;
        };
        if !self.stick_navigates() {
            self.dpad_steps.release();
            return false;
        }
        let held = self.dpad_steps.direction() == Some(direction);
        if !state.is_pressed() {
            if held {
                self.dpad_steps.release();
            }
            return false;
        }
        if held && repeat {
            return true;
        }
        if !repeat && !self.stick_is_typing() {
            let now = self.now_ms();
            self.dpad_steps.press(direction, now);
        }
        false
    }

    /// Whether the library's search field has the keyboard (the arrows then belong to it).
    fn stick_is_typing(&self) -> bool {
        matches!(&self.mode, Mode::Launcher(scene) if scene.wants_text_input())
    }

    /// A key pressed while the input box is open: Back cancels it (or submits one that cannot
    /// be cancelled), the other keys type.
    fn entry_key_press(&mut self, logical: &Key, text: Option<&str>, repeat: bool) {
        let Some(entry) = &self.host.text_entry else {
            return;
        };
        if matches!(logical, Key::Named(NamedKey::BrowserBack)) {
            if !repeat {
                let key = if entry.is_cancellable() {
                    EntryKey::Cancel
                } else {
                    EntryKey::Submit
                };
                self.host.text_entry_key(key);
            }
        } else if let Some(key) = entry_key(logical, text, repeat) {
            self.host.text_entry_key(key);
        }
    }

    /// Back pressed in the game opens the game's settings, on its title menu as during play. Back
    /// again closes them, and their button leaves the game for the library. A policy with no
    /// settings modal leaves the press to the game, as its cancel key.
    fn game_back(&mut self) {
        if self.settings_menu_enabled() {
            self.open_game_drawer();
        }
    }

    /// The developer keys of a hardware keyboard, as the desktop and the browser have them: `F1`,
    /// `F3` and `F4` / `F9` open and close the diagnostic panel's tabs (engine, pictures,
    /// variables), and while it is open the arrows, `PageUp` / `PageDown` and `Tab` scroll and
    /// page it and `Escape` closes it. `F12` returns the game to its title. True when the key was
    /// one of these, so the game must not see it.
    pub(super) fn developer_key(&mut self, logical: &Key, repeat: bool) -> bool {
        let open = self.host.hud.is_open();
        let key = match logical {
            Key::Named(NamedKey::F12) => {
                if !repeat {
                    self.host.return_to_title();
                }
                return true;
            }
            Key::Named(NamedKey::F1) => HudKey::Engine,
            Key::Named(NamedKey::F3) => HudKey::Pictures,
            Key::Named(NamedKey::F4 | NamedKey::F9) => HudKey::Variables,
            Key::Named(NamedKey::Escape) if open => HudKey::Close,
            Key::Named(NamedKey::ArrowLeft | NamedKey::PageUp) if open => HudKey::PagePrevious,
            Key::Named(NamedKey::ArrowRight | NamedKey::PageDown) if open => HudKey::PageNext,
            Key::Named(NamedKey::ArrowUp) if open => HudKey::ScrollUp,
            Key::Named(NamedKey::ArrowDown) if open => HudKey::ScrollDown,
            Key::Named(NamedKey::Tab) if open => HudKey::TabNext,
            _ => return false,
        };
        // A pack with no Developer HUD has no key to open the panel: the press is the game's.
        let opens = matches!(key, HudKey::Engine | HudKey::Pictures | HudKey::Variables);
        if opens && !open && !self.session.hud_allowed() {
            return false;
        }
        // Holding an arrow pages or scrolls on; the other keys act once per press.
        let paging = matches!(
            key,
            HudKey::PageNext | HudKey::PagePrevious | HudKey::ScrollUp | HudKey::ScrollDown
        );
        if paging || !repeat {
            self.host.hud_key(key);
            self.overlay_dirty = true;
        }
        true
    }

    /// A key on the library screen. The settings modal, when open, has the keys first. Back then
    /// closes a sheet or cancels the import, and on the bare list it leaves; the search field
    /// takes the typed text.
    pub(super) fn on_launcher_key(
        &mut self,
        logical: &Key,
        text: Option<&str>,
        state: ElementState,
        repeat: bool,
    ) {
        if let (true, Some(mode), Mode::Launcher(scene)) =
            (state.is_pressed(), hint_mode_for(logical), &mut self.mode)
        {
            scene.set_input_hint_mode(mode);
        }
        if self.session.freezes_game() && self.settings_key(logical, state, repeat) {
            return;
        }
        if !state.is_pressed() {
            return;
        }
        // A game being read takes the screen: Back is swallowed by the bar, the rest waits.
        if self.start_job.is_some() && !matches!(logical, Key::Named(NamedKey::BrowserBack)) {
            return;
        }
        let typing = matches!(&self.mode, Mode::Launcher(scene) if scene.wants_text_input());
        // F2 and the Start button of a controller open the settings.
        let start = matches!(logical, Key::Named(NamedKey::F2)) || is_pad_start(logical);
        if start && !typing {
            if !repeat {
                self.open_settings();
            }
            return;
        }
        let swapped = self.hardware_keys.confirm_cancel_swapped();
        let key = launcher_key(logical, swapped);
        if !self.launcher_text_key((key, logical), text, typing, repeat) {
            self.launcher_nav_key(key, repeat);
        }
    }

    /// The keys of the library that come before its navigation: B and Escape close the
    /// search row (with its keyboard), Back closes a sheet or leaves the bare list, and the
    /// search field takes Backspace and the typed text. `true` when the key was taken.
    fn launcher_text_key(
        &mut self,
        (key, logical): (Option<LauncherKey>, &Key),
        text: Option<&str>,
        typing: bool,
        repeat: bool,
    ) -> bool {
        let Mode::Launcher(scene) = &mut self.mode else {
            return true;
        };
        if typing && key == Some(LauncherKey::Cancel) {
            if !repeat {
                scene.cancel();
            }
            return true;
        }
        if matches!(logical, Key::Named(NamedKey::BrowserBack)) && !repeat {
            if scene.back() {
                self.run_launcher_events();
            } else {
                self.exit_requested = true;
            }
            return true;
        }
        if !typing {
            return false;
        }
        if matches!(logical, Key::Named(NamedKey::Backspace)) {
            scene.backspace();
        } else if let Some(text) = text.filter(|text| text.chars().all(|c| !c.is_control())) {
            scene.type_text(text);
        }
        true
    }

    /// A navigation key of the library: the focus follows a held arrow; the other buttons
    /// act once.
    fn launcher_nav_key(&mut self, key: Option<LauncherKey>, repeat: bool) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match key {
            Some(LauncherKey::Focus(dx, dy)) => scene.move_focus(dx, dy),
            Some(_) if repeat => {}
            Some(LauncherKey::Confirm) => {
                scene.press_primary();
                self.run_launcher_events();
            }
            Some(LauncherKey::Cancel) => {
                scene.cancel();
                self.run_launcher_events();
            }
            Some(LauncherKey::Search) => scene.toggle_search(),
            Some(LauncherKey::Details) => {
                scene.open_focused_actions();
            }
            Some(LauncherKey::Layout) => scene.toggle_layout(),
            Some(LauncherKey::Sort(forward)) => scene.step_sort(forward),
            None => {}
        }
    }

    /// A key for the settings modal: F2 opens and closes it, and while it is open Back closes it
    /// and the arrows, Enter, Tab and Delete of a hardware keyboard edit it. True when the key was
    /// taken; a release is never taken, so no key stays held.
    pub(super) fn settings_key(
        &mut self,
        logical: &Key,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if !state.is_pressed() {
            return false;
        }
        let was_open = self.session.freezes_game();
        // A line of the gamepad list waits for a controller button: it takes the key.
        if self.gamepad_capture_key(logical) {
            self.settings_touched(was_open);
            return true;
        }
        // F2, or the Start button of a controller, opens the settings and closes them.
        let toggle = matches!(logical, Key::Named(NamedKey::F2)) || is_pad_start(logical);
        if !was_open && (!toggle || self.host.text_entry.is_some()) {
            return false;
        }
        if let Some(panel) = self.session.panel()
            && self.panel_key(logical) == Some(panel)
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
        if let Some(nav) = settings_nav(logical, self.hardware_keys.confirm_cancel_swapped()) {
            self.session.nav(nav);
            self.settings_touched(was_open);
        }
        true
    }

    /// The panel `logical` opens and closes: Page Up and Select the messages, Page Down and
    /// the right stick "Save anywhere". A button the player rebound keeps its own job.
    fn panel_key(&self, logical: &Key) -> Option<PlayPanelKind> {
        if self.hardware_keys.is_bound(logical) {
            return None;
        }
        match logical {
            Key::Named(NamedKey::PageUp) | Key::Unidentified(NativeKey::Android(pad::SELECT)) => {
                Some(PlayPanelKind::Messages)
            }
            Key::Named(NamedKey::PageDown) | Key::Unidentified(NativeKey::Android(pad::THUMBR)) => {
                Some(PlayPanelKind::SaveAnywhere)
            }
            _ => None,
        }
    }

    /// A panel's key over the game. False where the press is the game's.
    fn open_panel_key(&mut self, logical: &Key) -> bool {
        let opened = !self.host.hud.is_open()
            && self
                .panel_key(logical)
                .is_some_and(|panel| self.session.toggle_panel(panel));
        if opened {
            self.settings_touched(false);
        }
        opened
    }

    /// Text the input method committed. Soft keyboards send their Enter / Done
    /// action as a newline in the commit: that submits instead of typing.
    pub(super) fn on_ime_commit(&mut self, text: String) {
        if self.gamepad_picker_text(&text) {
            return;
        }
        if let Mode::Launcher(scene) = &mut self.mode {
            // The search field takes the text; a newline is the keyboard's Done.
            if scene.wants_text_input() {
                let typed = text.replace(['\n', '\r'], "");
                scene.type_text(&typed);
            }
            return;
        }
        if self.editor.is_some() {
            self.editor_text(&text);
            return;
        }
        if !text.contains(['\n', '\r']) {
            self.host.text_entry_key(EntryKey::Text(text));
            return;
        }
        let typed = text.trim_matches(['\n', '\r']);
        if !typed.is_empty() {
            self.host.text_entry_key(EntryKey::Text(typed.to_owned()));
        }
        self.host.text_entry_key(EntryKey::Submit);
    }

    /// The gamepad state for the next tick: the touches (the invisible joystick's among them),
    /// the keys the quick bar island holds, and the keys of a hardware keyboard or controller.
    pub(super) fn input(&self) -> wolf_core::InputSnapshot {
        // The open panel is a modal: fingers on it are not the game's.
        if self.host.hud.is_open() {
            return wolf_core::InputSnapshot::default();
        }
        let mut snapshot = self.tracker.snapshot();
        snapshot.mouse = if self.tracker.is_hud_gesture() {
            wolf_core::MouseState::default()
        } else {
            self.pointer.mouse()
        };
        let snapshot = merge(snapshot, &self.map_stick_directions().snapshot());
        let snapshot = merge(snapshot, &self.session.quick_bar_input());
        merge(snapshot, &self.hardware_keys.snapshot())
    }

    /// Tells the game whether letting go of the direction held now stops the walk: it does
    /// for the on-screen controls, not for a hardware keyboard or controller.
    pub(super) fn follow_walk_release(&mut self) {
        let on_screen = merge(
            self.tracker.snapshot(),
            &self.map_stick_directions().snapshot(),
        );
        let stops = &mut self.host.events.walk_release_stops;
        *stops = wolf_host::gamepad::walk_release_stops(
            *stops,
            &on_screen,
            &self.hardware_keys.snapshot(),
        );
    }

    /// The gamepad lets go of every finger when an input box opened since
    /// `was_open` or closed (its touches belong to the box meanwhile: see
    /// [`Self::on_touch`]). Returns the new state if it changed.
    pub(super) fn follow_text_entry(&mut self, was_open: bool) -> Option<bool> {
        let open = self.host.text_entry.is_some();
        if open == was_open {
            return None;
        }
        self.release_touches();
        // The island hides while the input box is open, and comes back once it closes.
        self.sync_quick_bar();
        Some(open)
    }
}
