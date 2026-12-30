//! Browser keyboard events, the page's touch gamepad and connected
//! gamepads to [`InputSnapshot`], and keys to input box edits.
//!
//! Game keys are matched on the DOM `KeyboardEvent.code` (the physical key,
//! so AZERTY and QWERTY play alike), with the desktop's bindings:
//!
//! | `code`                       | Field    |
//! | ---------------------------- | -------- |
//! | `ArrowUp` / `Numpad8`        | `up`     |
//! | `ArrowDown` / `Numpad2`      | `down`   |
//! | `ArrowLeft` / `Numpad4`      | `left`   |
//! | `ArrowRight` / `Numpad6`     | `right`  |
//! | `Enter` / `NumpadEnter` / `Space` | `action` |
//! | `Escape`                     | `cancel` |
//! | `ShiftLeft` / `ShiftRight`   | `sub`    |
//!
//! `KeyZ`, `KeyX` and `KeyC` are the default, rebindable Confirm / Cancel /
//! Sub keys (system variables 52..=54): they only set their `DIK_*` bit in
//! [`InputSnapshot::keys`] and `wolf-core` resolves the binding.
//!
//! The touch gamepad (`index.html`) names its buttons: `up`, `down`,
//! `left`, `right`, `confirm` (Z), `cancel` (X), `sub` (C) and `dash`
//! (Shift).
//!
//! Gamepads with the W3C "standard" mapping are polled each frame
//! ([`gamepad_snapshot`]):
//!
//! | Standard button / axis                  | Field    |
//! | --------------------------------------- | -------- |
//! | 12 / 13 / 14 / 15 (D-pad), left stick   | `up` / `down` / `left` / `right` |
//! | 0 (A, Cross)                            | `action` |
//! | 1 (B, Circle)                           | `cancel` |
//! | 2 (X, Square), 4 / 6 (L1 / L2)          | `sub`    |
//!
//! The left stick (axes 0 and 1) holds a direction past
//! [`STICK_DEAD_ZONE`]. A game key is held while a key, a touch button or
//! a gamepad holds it.
//!
//! Command 123's keyboard reads see every key with a `DirectInput` code
//! ([`wolf_core::dik_code`]); its pad reads see standard buttons 0..=11 as
//! pad buttons 1..=12 (provisional: how Game.exe (`DxLib`) numbers a pad's
//! buttons is not confirmed).
//!
//! The input box (command 122 source 3) reads `KeyboardEvent.key`, the
//! character the layout types.

use std::time::Duration;

use wolf_core::InputSnapshot;
use wolf_host::pack_config::ControlsPolicy;
use wolf_host::{
    EngineHost, EntryKey, MappedPoint, Pointer, PointerInput, SettingsNav, Tap, ViewRect,
};
use wolf_host_ui::PlayPanelKind;
use wolf_render::HudKey;

/// CSS pixels to the millimetre: a CSS pixel is 1/96 inch, an inch is 25.4 mm. Real screens differ
/// a little (a phone's CSS pixel is often a little smaller); the step is a feel, not a ruler.
pub const CSS_PIXELS_PER_MM: f32 = 96.0 / 25.4;

/// How far the left stick must lean (of 1.0) to hold a direction.
pub use wolf_host::gamepad::STICK_DEAD_ZONE;

/// `PointerEvent.buttons` bits.
pub use wolf_host::{POINTER_LEFT, POINTER_MIDDLE, POINTER_RIGHT};

/// Where a pointer at `client` (CSS pixels of the page) is on the game's
/// screen, for a canvas whose bounding box is `rect` (`left, top, width,
/// height`) and a game `screen` of this many pixels. `None` before the page
/// has laid the canvas out. Points outside the canvas fall outside the
/// screen.
pub fn screen_point(
    client: (f64, f64),
    rect: (f64, f64, f64, f64),
    screen: (u32, u32),
) -> Option<(i32, i32)> {
    view_rect(rect).logical(client, screen)
}

/// [`screen_point`] held to the screen, with whether it was on it: only a
/// finger that lands on the game is a click.
pub fn mapped_point(
    client: (f64, f64),
    rect: (f64, f64, f64, f64),
    screen: (u32, u32),
) -> Option<MappedPoint> {
    view_rect(rect).map(client, screen)
}

/// [`mapped_point`] for a canvas that shows a `scene` of pixels with the game's `screen` in the
/// middle of it ("Extend Map"): the position is in the game's pixels, negative or past its size
/// in the margins.
pub fn mapped_point_extended(
    client: (f64, f64),
    rect: (f64, f64, f64, f64),
    scene: (u32, u32),
    screen: (u32, u32),
) -> Option<MappedPoint> {
    view_rect(rect).map_extended(client, scene, screen)
}

fn view_rect((left, top, width, height): (f64, f64, f64, f64)) -> ViewRect {
    ViewRect {
        left,
        top,
        width,
        height,
    }
}

/// The panel the key `code` opens and closes: Page Up the messages, Page Down "Save anywhere".
pub fn panel_key(code: &str) -> Option<PlayPanelKind> {
    match code {
        "PageUp" => Some(PlayPanelKind::Messages),
        "PageDown" => Some(PlayPanelKind::SaveAnywhere),
        _ => None,
    }
}

/// The game keys a standard-mapping gamepad holds: `buttons` are the
/// `pressed` flags of `Gamepad.buttons`, `axes` its `axes` (left stick x,
/// y first, -1 left / up). Missing buttons and axes are released.
pub fn gamepad_snapshot(buttons: &[bool], axes: &[f64]) -> InputSnapshot {
    wolf_host::gamepad::standard_snapshot(buttons, axes)
}

/// The `PointerEvent.buttons` bit of DOM `MouseEvent.button` `button` (0 main, 1 auxiliary, 2
/// secondary); `None` for the back and forward buttons and `-1` (no button changed).
pub fn button_bit(button: i16) -> Option<u16> {
    match button {
        0 => Some(POINTER_LEFT),
        1 => Some(POINTER_MIDDLE),
        2 => Some(POINTER_RIGHT),
        _ => None,
    }
}

/// The settings modal's input a gamepad made between two polls: the first direction, then
/// Confirm (A), then Back (B), that went down in `now` and was not down in `before`. A held
/// button repeats nothing, and one held when the modal opened is not a press.
pub fn gamepad_settings_nav(before: &InputSnapshot, now: &InputSnapshot) -> Option<SettingsNav> {
    wolf_host::gamepad::settings_nav(before, now)
}

/// The game keys held in `a` or in `b`.
pub fn either(a: InputSnapshot, b: InputSnapshot) -> InputSnapshot {
    wolf_host::gamepad::either(a, b)
}

/// Tracks held game keys, from the keyboard, the touch gamepad and the
/// connected gamepads.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    keys: InputSnapshot,
    touch: InputSnapshot,
    pad: InputSnapshot,
    /// The mouse or pen on the canvas, in the game's screen pixels.
    pointer: Pointer,
    /// The first finger on the canvas: a tap is the left button, a long
    /// press the right one ([`PointerInput`]).
    finger: PointerInput,
    /// The last pointer event came from a finger or the mouse through [`PointerInput`].
    touched: bool,
    /// The mouse buttons [`Self::mouse_button`] has pressed and not released.
    mouse_held: u16,
}

impl KeyMap {
    /// Creates a key map with its default bindings.
    pub fn new() -> Self {
        Self::default()
    }

    /// The game keys held by the keyboard, the touch gamepad or a gamepad.
    pub fn snapshot(&self) -> InputSnapshot {
        self.merged(self.keys)
    }

    /// [`Self::snapshot`] with the pack's keyboard rules (`wasd_movement`, `[controls.keys]`)
    /// over the keys of the keyboard alone: the touch gamepad and the gamepads are not remapped,
    /// and a key released this frame lets go of what it was remapped to.
    pub fn snapshot_with_rules(&self, controls: &ControlsPolicy) -> InputSnapshot {
        let mut keyboard = self.keys;
        if controls.has_key_rules() {
            controls.apply_wasd_and_remaps(&mut keyboard);
        }
        self.merged(keyboard)
    }

    /// [`wolf_host::gamepad::walk_release_stops`] over the touch gamepad and, against it,
    /// the keyboard and the gamepads.
    pub fn walk_release_stops(&self, before: bool) -> bool {
        wolf_host::gamepad::walk_release_stops(before, &self.touch, &either(self.keys, self.pad))
    }

    /// The keys of `keyboard`, the touch gamepad and the gamepads together, with the pointer.
    fn merged(&self, keyboard: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            mouse: if self.touched {
                self.finger.mouse()
            } else {
                self.pointer.mouse()
            },
            ..either(either(keyboard, self.touch), self.pad)
        }
    }

    /// Records where the pointer is on the game's screen and which buttons
    /// it holds (DOM `PointerEvent.buttons`: [`POINTER_LEFT`],
    /// [`POINTER_RIGHT`], [`POINTER_MIDDLE`]). A touch holds the left one.
    pub fn set_pointer(&mut self, position: (i32, i32), buttons: u16) {
        self.touched = false;
        self.pointer.set(position, buttons);
    }

    /// The mouse or pen moved over the canvas to `at` (`None`: out of the page's reach). With
    /// [`Self::mouse_button`], it drives the same [`PointerInput`] as a finger: a click is a tap,
    /// a drag with the left button down drags, and moving with no button hovers.
    pub fn mouse_move(&mut self, at: Option<MappedPoint>) {
        self.touched = true;
        self.finger.cursor(at);
    }

    /// The mouse button `bit` ([`POINTER_LEFT`], [`POINTER_RIGHT`], [`POINTER_MIDDLE`]) went
    /// down or up with the pointer at `at`.
    pub fn mouse_button(&mut self, bit: u16, pressed: bool, at: Option<MappedPoint>) {
        self.touched = true;
        if pressed {
            self.mouse_held |= bit;
        } else {
            self.mouse_held &= !bit;
        }
        self.finger.button(bit, pressed, at);
    }

    /// The mouse event says `buttons` (DOM `PointerEvent.buttons`) are down: a button held here
    /// and missing there was let go where no event reached the page (outside the window), and
    /// is released at `at`. The click it would have made is dropped: it lifted unseen.
    pub fn mouse_sync_buttons(&mut self, buttons: u16, at: Option<MappedPoint>) {
        for bit in [POINTER_LEFT, POINTER_RIGHT, POINTER_MIDDLE] {
            if self.mouse_held & bit != 0 && buttons & bit == 0 {
                self.mouse_button(bit, false, at);
                self.finger.take_tap();
            }
        }
    }

    /// The browser took the mouse's buttons away: every one lets go, with no click.
    pub fn mouse_cancel(&mut self) {
        self.mouse_held = 0;
        self.finger.release_all();
    }

    /// A finger landed on the canvas at `at`.
    pub fn touch_start(&mut self, id: u64, at: Option<MappedPoint>) {
        if self.finger.touch_start(id, at) {
            self.touched = true;
        }
    }

    /// A finger slid to `at`.
    pub fn touch_move(&mut self, id: u64, at: Option<MappedPoint>) {
        let wheel = self.finger.mouse().wheel;
        self.finger.touch_move(id, at);
        // Two fingers turn the wheel from the canvas's margins too, where neither drives the
        // pointer: the next frame still reads the fingers' mouse, which holds the notches.
        if self.finger.mouse().wheel != wheel {
            self.touched = true;
        }
    }

    /// Whether three fingers have swiped down since the last call, which opens the settings
    /// ([`PointerInput::take_settings_gesture`]).
    pub fn take_settings_gesture(&mut self) -> bool {
        self.finger.take_settings_gesture()
    }

    /// A finger lifted.
    pub fn touch_end(&mut self, id: u64) {
        self.finger.touch_end(id);
    }

    /// The browser took the touch away: a lift, but no tap.
    pub fn touch_cancel(&mut self, id: u64) {
        self.finger.touch_cancel(id);
    }

    /// Hands the finger's drag to the host ([`EngineHost::assist_drag`]): a selection that
    /// follows the finger on a script screen, or direction presses; dropped elsewhere. Call after
    /// every move and every lift.
    pub fn assist_drag(&mut self, host: &mut EngineHost) -> bool {
        host.assist_drag(&mut self.finger)
    }

    /// Tells the finger where the game is drawn in the page and how big a millimetre is, so a
    /// swipe step is the same distance on every device and at every game resolution
    /// ([`PointerInput::swipe_step`]). Positions are the page's client (CSS) pixels, so a
    /// millimetre is the CSS pixel's nominal 96 to the inch: the device pixel ratio cancels, as
    /// the browser already counts in CSS pixels.
    pub fn set_pointer_scale(&mut self, rect: (f64, f64, f64, f64), screen: (u32, u32)) {
        self.finger.set_view(&view_rect(rect), screen);
        self.finger.set_pixels_per_mm(CSS_PIXELS_PER_MM);
    }

    /// Sets how long a still touch lasts before it is the right button, in milliseconds
    /// ([`PointerInput::set_long_press_ms`]).
    pub fn set_long_press_ms(&mut self, ms: u32) {
        self.finger.set_long_press_ms(ms);
    }

    /// Sets how far a finger drags for one swipe press, in millimetres
    /// ([`PointerInput::set_swipe_step_mm`]).
    pub fn set_swipe_step_mm(&mut self, mm: f32) {
        self.finger.set_swipe_step_mm(mm);
    }

    /// Whether a clean two-finger tap is a right click (the "Two-Finger Cancel" setting,
    /// [`PointerInput::set_two_finger_cancel`]).
    pub fn set_two_finger_cancel(&mut self, on: bool) {
        self.finger.set_two_finger_cancel(on);
    }

    /// Whether the game has the touch-to-mouse conversion on (system variable 163,
    /// [`PointerInput::set_touch_conversion`]).
    pub fn set_touch_conversion(&mut self, on: bool) {
        self.finger.set_touch_conversion(on);
    }

    /// The wheel turned `ticks` notches, positive up; the next frame's mouse carries them.
    pub fn add_wheel(&mut self, ticks: i32) {
        self.pointer.add_wheel(ticks);
        self.finger.add_wheel(ticks);
    }

    /// The long press time in milliseconds.
    pub fn long_press_ms(&self) -> u32 {
        self.finger.long_press_ms()
    }

    /// The tap the last touch made, once ([`PointerInput::take_tap`]).
    pub fn take_tap(&mut self) -> Option<Tap> {
        self.finger.take_tap()
    }

    /// `elapsed` time has passed since the last call: a finger resting on
    /// the canvas turns into the right button after
    /// [`wolf_host::LONG_PRESS`].
    pub fn advance_pointer(&mut self, elapsed: Duration) {
        self.finger.advance(elapsed);
    }

    /// Forgets the presses a frame has now seen; call after a frame ran its
    /// ticks.
    pub fn end_frame(&mut self) {
        self.pointer.end_frame();
        self.finger.end_frame();
    }

    /// Records a press or release of the key at DOM `code`; true when the
    /// key is bound (the page then keeps the browser from scrolling with it).
    pub fn handle(&mut self, code: &str, pressed: bool) -> bool {
        let s = &mut self.keys;
        if let Some(dik) = wolf_core::dik_code(code) {
            s.keys.set(dik, pressed);
        }
        let field = match code {
            "ArrowUp" | "Numpad8" => &mut s.up,
            "ArrowDown" | "Numpad2" => &mut s.down,
            "ArrowLeft" | "Numpad4" => &mut s.left,
            "ArrowRight" | "Numpad6" => &mut s.right,
            "Enter" | "NumpadEnter" | "Space" => &mut s.action,
            "Escape" => &mut s.cancel,
            "ShiftLeft" | "ShiftRight" => &mut s.sub,
            _ => return false,
        };
        *field = pressed;
        true
    }

    /// Whether the pack's keyboard rules (`wasd_movement`, `[controls.keys]`) give the key at DOM
    /// `code` a job, so the page keeps the browser from using it (Tab moving the focus) as it does
    /// for the keys [`Self::handle`] binds.
    pub fn is_remapped(controls: &ControlsPolicy, code: &str) -> bool {
        let Some(dik) = wolf_core::dik_code(code) else {
            return false;
        };
        controls
            .key_remaps()
            .iter()
            .any(|&(physical, _)| physical == dik)
            || (controls.wasd_movement() && matches!(dik, 0x11 | 0x1E | 0x1F | 0x20))
    }

    /// Records a press or release of the touch gamepad's `button`; false
    /// for a name it does not have.
    pub fn touch(&mut self, button: &str, pressed: bool) -> bool {
        let t = &mut self.touch;
        let field = match button {
            "up" => &mut t.up,
            "down" => &mut t.down,
            "left" => &mut t.left,
            "right" => &mut t.right,
            "confirm" => &mut t.action,
            "cancel" => &mut t.cancel,
            "sub" => &mut t.sub,
            "dash" => &mut t.sub,
            _ => return false,
        };
        *field = pressed;
        true
    }

    /// Sets the keys the connected gamepads hold, as last polled; it
    /// replaces the previous poll and leaves keyboard and touch holds alone.
    pub fn set_gamepad(&mut self, held: InputSnapshot) {
        self.pad = held;
    }

    /// Releases every key and button, e.g. when the page loses focus and
    /// further release events would not arrive.
    pub fn release_all(&mut self) {
        *self = Self::default();
    }
}

/// The diagnostic panel key at DOM `code`, if it is one: `F1` the engine tab,
/// `F3` the pictures, `F4` / `F9` the variables, `Tab` the next tab, `Escape`
/// closes, the horizontal arrows page the variables and the vertical ones scroll
/// the lists.
pub fn hud_key(code: &str) -> Option<HudKey> {
    Some(match code {
        "F1" => HudKey::Engine,
        "F3" => HudKey::Pictures,
        "F4" | "F9" => HudKey::Variables,
        "Escape" => HudKey::Close,
        "ArrowLeft" => HudKey::PagePrevious,
        "ArrowRight" => HudKey::PageNext,
        "ArrowUp" => HudKey::ScrollUp,
        "ArrowDown" => HudKey::ScrollDown,
        "Tab" => HudKey::TabNext,
        _ => return None,
    })
}

/// The developer no-clip chord, `Alt+Ctrl`, which held walks through walls. A bare Ctrl is the
/// game's own key (many games skip messages with it) and never counts. Only the left Alt does:
/// the right one is `AltGr` on many layouts, which Windows reports together with a left Ctrl.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NoClipChord {
    ctrl_held: bool,
    alt_held: bool,
}

impl NoClipChord {
    /// Records the key at DOM `code` going down or up. True when it is a key of the chord; the
    /// game still sees it.
    pub fn key(&mut self, code: &str, pressed: bool) -> bool {
        match code {
            "ControlLeft" | "ControlRight" => self.ctrl_held = pressed,
            "AltLeft" => self.alt_held = pressed,
            _ => return false,
        }
        true
    }

    /// Both keys of the chord are held.
    pub fn held(self) -> bool {
        self.ctrl_held && self.alt_held
    }
}

/// Whether the key at DOM `code` is a developer fast-forward key (`F5` or the backquote),
/// which held runs the game's ticks several at a time while the developer options are unlocked.
pub fn is_fast_forward_key(code: &str) -> bool {
    matches!(code, "F5" | "Backquote")
}

/// The edit a pressed key (DOM `KeyboardEvent.key`) makes to the input
/// box: Enter / Escape (not their repeats, so a key held from the message
/// before does not end the input), the editing keys, else the one character
/// the key types. Named keys (`Shift`, `F1`, ...) make none.
pub fn entry_key(key: &str, repeat: bool) -> Option<EntryKey> {
    match key {
        "Enter" => (!repeat).then_some(EntryKey::Submit),
        "Escape" => (!repeat).then_some(EntryKey::Cancel),
        "Backspace" => Some(EntryKey::Backspace),
        "Delete" => Some(EntryKey::Delete),
        "ArrowLeft" => Some(EntryKey::Left),
        "ArrowRight" => Some(EntryKey::Right),
        "Home" => Some(EntryKey::Home),
        "End" => Some(EntryKey::End),
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => Some(EntryKey::Text(key.to_owned())),
                _ => None,
            }
        }
    }
}

/// The edit a DOM `input` event (`inputType`, `data`) makes to the input
/// box: what a mobile soft keyboard sends instead of key presses. None while
/// an IME composition is in flight (its text arrives at `compositionend`,
/// see [`composition_end_edit`]) and for input types the box has no edit for.
pub fn input_event_edit(
    input_type: &str,
    data: Option<&str>,
    is_composing: bool,
) -> Option<EntryKey> {
    if is_composing {
        return None;
    }
    match input_type {
        "insertText" => data
            .filter(|text| !text.is_empty())
            .map(|text| EntryKey::Text(text.to_owned())),
        "deleteContentBackward" => Some(EntryKey::Backspace),
        "deleteContentForward" => Some(EntryKey::Delete),
        "insertLineBreak" | "insertParagraph" => Some(EntryKey::Submit),
        _ => None,
    }
}

/// The edit a DOM `compositionend` event makes: the text the IME committed,
/// if any.
pub fn composition_end_edit(data: Option<&str>) -> Option<EntryKey> {
    data.filter(|text| !text.is_empty())
        .map(|text| EntryKey::Text(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::Direction;
    use wolf_core::MouseState;

    /// `snapshot`'s game keys alone, without the keyboard keys and pad
    /// buttons command 123 reads.
    fn buttons(snapshot: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            keys: wolf_core::KeyboardKeys::NONE,
            pad_buttons: 0,
            ..snapshot
        }
    }

    /// The game key `code` holds.
    fn field_for(code: &str) -> InputSnapshot {
        let mut map = KeyMap::new();
        assert!(map.handle(code, true), "{code} is bound");
        buttons(map.snapshot())
    }

    #[test]
    fn hud_keys_and_the_developer_keys() {
        assert_eq!(hud_key("F1"), Some(HudKey::Engine));
        assert_eq!(hud_key("F3"), Some(HudKey::Pictures));
        assert_eq!(hud_key("F4"), Some(HudKey::Variables));
        assert_eq!(hud_key("F9"), Some(HudKey::Variables));
        assert_eq!(hud_key("Escape"), Some(HudKey::Close));
        assert_eq!(hud_key("ArrowLeft"), Some(HudKey::PagePrevious));
        assert_eq!(hud_key("ArrowRight"), Some(HudKey::PageNext));
        assert_eq!(hud_key("ArrowUp"), Some(HudKey::ScrollUp));
        assert_eq!(hud_key("ArrowDown"), Some(HudKey::ScrollDown));
        assert_eq!(hud_key("Tab"), Some(HudKey::TabNext));
        assert_eq!(hud_key("KeyZ"), None);
        assert!(is_fast_forward_key("F5") && is_fast_forward_key("Backquote"));
        assert!(!is_fast_forward_key("F4"));
    }

    #[test]
    fn no_clip_takes_alt_and_ctrl_together_and_never_a_bare_ctrl() {
        for ctrl in ["ControlLeft", "ControlRight"] {
            let mut chord = NoClipChord::default();
            assert!(chord.key(ctrl, true));
            assert!(!chord.held(), "a bare {ctrl} is the game's");
            assert!(chord.key("AltLeft", true));
            assert!(chord.held(), "Alt+{ctrl}");
            chord.key(ctrl, false);
            assert!(!chord.held(), "Alt alone");
        }
        let mut chord = NoClipChord::default();
        chord.key("ControlLeft", true);
        assert!(!chord.key("AltRight", true), "AltGr");
        assert!(!chord.key("ShiftLeft", true));
        assert!(!chord.held());
    }

    #[test]
    fn a_ctrl_key_still_reaches_the_game() {
        let mut map = KeyMap::new();
        for (code, dik) in [("ControlLeft", 0x1D), ("ControlRight", 0x9D)] {
            map.handle(code, true);
            assert!(map.snapshot().keys.is_held(dik), "{code}");
            map.handle(code, false);
        }
    }

    #[test]
    fn the_long_press_time_follows_the_setting() {
        let mut map = KeyMap::new();
        assert_eq!(map.long_press_ms(), 500);
        map.set_long_press_ms(1500);
        assert_eq!(map.long_press_ms(), 1500);
    }

    #[test]
    fn an_extended_canvas_maps_its_margins_outside_the_game_screen() {
        // A 320 x 240 game in the middle of a 533 x 240 scene on a 1066 x 480 canvas at (10, 20).
        let rect = (10.0, 20.0, 1066.0, 480.0);
        let at = |x, y| mapped_point_extended((x, y), rect, (533, 240), (320, 240)).unwrap();
        assert_eq!(at(10.0, 20.0).position, (-106, 0));
        assert_eq!(at(10.0 + 212.0, 20.0).position, (0, 0));
        assert!(at(500.0, 300.0).inside);
        assert!(!at(5.0, 300.0).inside);
    }

    #[test]
    fn maps_arrow_and_numpad_codes() {
        let cases = [
            ("ArrowUp", "Numpad8", Direction::Up),
            ("ArrowDown", "Numpad2", Direction::Down),
            ("ArrowLeft", "Numpad4", Direction::Left),
            ("ArrowRight", "Numpad6", Direction::Right),
        ];
        for (arrow, numpad, direction) in cases {
            assert_eq!(field_for(arrow).direction(), Some(direction), "{arrow}");
            assert_eq!(field_for(numpad).direction(), Some(direction), "{numpad}");
            let mut map = KeyMap::new();
            map.handle(arrow, true);
            map.handle(arrow, false);
            assert_eq!(map.snapshot(), InputSnapshot::default(), "{arrow} released");
        }
    }

    #[test]
    fn the_letters_are_keys_for_the_game_not_directions() {
        // A game can dash on A held with a direction: A must not walk left.
        for (code, dik) in [
            ("KeyW", 0x11),
            ("KeyA", 0x1E),
            ("KeyS", 0x1F),
            ("KeyD", 0x20),
        ] {
            let mut map = KeyMap::new();
            assert!(!map.handle(code, true), "{code}");
            let s = map.snapshot();
            assert_eq!(s.direction(), None, "{code}");
            assert!(s.keys.is_held(dik), "{code}");
        }
    }

    #[test]
    fn maps_action_cancel_and_sub() {
        for code in ["Enter", "NumpadEnter", "Space"] {
            let s = field_for(code);
            assert_eq!(
                InputSnapshot { action: false, ..s },
                InputSnapshot::default()
            );
            assert!(s.action, "{code}");
        }
        {
            let code = "Escape";
            let s = field_for(code);
            assert_eq!(
                InputSnapshot { cancel: false, ..s },
                InputSnapshot::default()
            );
            assert!(s.cancel, "{code}");
        }
        for code in ["ShiftLeft", "ShiftRight"] {
            let s = field_for(code);
            assert_eq!(InputSnapshot { sub: false, ..s }, InputSnapshot::default());
            assert!(s.sub, "{code}");
        }
    }

    #[test]
    fn z_x_c_only_set_their_dik_bits_for_the_core_to_bind() {
        for (code, dik) in [("KeyZ", 0x2C), ("KeyX", 0x2D), ("KeyC", 0x2E)] {
            let mut map = KeyMap::new();
            assert!(!map.handle(code, true), "{code} is left to the page");
            let s = map.snapshot();
            assert!(s.keys.is_held(dik), "{code}");
            assert_eq!(buttons(s), InputSnapshot::default(), "{code}");
        }
    }

    #[test]
    fn unbound_codes_are_left_to_the_browser() {
        let mut map = KeyMap::new();
        for code in ["KeyQ", "F5", "Tab", "ControlLeft", ""] {
            assert!(!map.handle(code, true), "{code}");
        }
        assert_eq!(buttons(map.snapshot()), InputSnapshot::default());
        // Command 123 still sees them: Left Ctrl is DIK_LCONTROL.
        assert!(map.snapshot().keys.is_held(0x1D));
        map.handle("ControlLeft", false);
        assert!(!map.snapshot().keys.is_held(0x1D));
    }

    #[test]
    fn release_all_clears_held_keys() {
        let mut map = KeyMap::new();
        for code in ["ArrowUp", "ShiftRight", "Space"] {
            map.handle(code, true);
        }
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn a_pointer_maps_from_the_canvas_to_the_game_screen() {
        // A 320 x 240 game on a canvas scaled to 640 x 480 at (10, 20).
        let rect = (10.0, 20.0, 640.0, 480.0);
        let at = |x, y| screen_point((x, y), rect, (320, 240));
        assert_eq!(at(10.0, 20.0), Some((0, 0)));
        assert_eq!(at(330.0, 260.0), Some((160, 120)));
        assert_eq!(at(649.9, 499.9), Some((319, 239)));
        // Fractions fall to the pixel below; outside the canvas stays outside.
        assert_eq!(at(11.9, 21.9), Some((0, 0)));
        assert_eq!(at(0.0, 0.0), Some((-5, -10)));
        // A canvas the page has not laid out (no size) has no point.
        assert_eq!(
            screen_point((5.0, 5.0), (0.0, 0.0, 0.0, 0.0), (320, 240)),
            None
        );
        assert_eq!(screen_point((f64::NAN, 5.0), rect, (320, 240)), None);
    }

    #[test]
    fn the_pointer_reaches_the_snapshot_with_its_buttons() {
        let mut map = KeyMap::new();
        assert_eq!(map.snapshot().mouse, MouseState::NONE);
        map.set_pointer((40, 50), POINTER_LEFT);
        let mouse = map.snapshot().mouse;
        assert_eq!((mouse.x, mouse.y), (40, 50));
        assert_eq!(
            (mouse.left, mouse.right, mouse.middle),
            (true, false, false)
        );
        map.end_frame();
        map.set_pointer((41, 51), POINTER_RIGHT | POINTER_MIDDLE);
        let mouse = map.snapshot().mouse;
        assert_eq!((mouse.left, mouse.right, mouse.middle), (false, true, true));
        // Moving it releases nothing else: the keys are left alone.
        map.handle("Enter", true);
        map.set_pointer((0, 0), 0);
        map.end_frame();
        assert!(map.snapshot().action);
        assert_eq!(map.snapshot().mouse, MouseState::NONE);
    }

    #[test]
    fn a_click_shorter_than_a_frame_is_still_seen_once() {
        let mut map = KeyMap::new();
        // Down and up before the frame polls.
        map.set_pointer((8, 9), POINTER_LEFT);
        map.set_pointer((8, 9), 0);
        assert!(map.snapshot().mouse.left, "the press is kept for one frame");
        map.end_frame();
        assert!(!map.snapshot().mouse.left, "and only that one");
        // A button still held stays held after the frame.
        map.set_pointer((8, 9), POINTER_LEFT);
        map.end_frame();
        assert!(map.snapshot().mouse.left);
        // Losing the page's focus lets it go.
        map.release_all();
        assert_eq!(map.snapshot().mouse, MouseState::NONE);
    }

    fn on_canvas(x: i32, y: i32) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    /// What the game sees in a frame of `map`, which then ends it.
    fn frame(map: &mut KeyMap) -> MouseState {
        let seen = map.snapshot().mouse;
        map.end_frame();
        seen
    }

    #[test]
    fn dom_mouse_buttons_map_to_pointer_bits() {
        assert_eq!(button_bit(0), Some(POINTER_LEFT));
        assert_eq!(button_bit(1), Some(POINTER_MIDDLE));
        assert_eq!(button_bit(2), Some(POINTER_RIGHT));
        assert_eq!(
            (button_bit(-1), button_bit(3), button_bit(4)),
            (None, None, None)
        );
    }

    #[test]
    fn a_mouse_click_is_the_games_left_click_and_a_tap_for_the_host() {
        let mut map = KeyMap::new();
        map.mouse_move(on_canvas(40, 60));
        let moved = frame(&mut map);
        assert_eq!((moved.x, moved.y, moved.left), (40, 60, false));
        map.mouse_button(POINTER_LEFT, true, on_canvas(40, 60));
        let down = frame(&mut map);
        assert_eq!(
            (down.x, down.y, down.left, down.right),
            (40, 60, true, false)
        );
        assert_eq!(map.take_tap(), None, "nothing until the button lifts");
        map.mouse_button(POINTER_LEFT, false, on_canvas(40, 60));
        assert_eq!(map.take_tap(), Some(Tap::One((40, 60))));
        assert!(!frame(&mut map).left);
        // The right button is a two-finger tap, the middle one nothing.
        map.mouse_button(POINTER_RIGHT, true, on_canvas(40, 60));
        assert!(frame(&mut map).right);
        map.mouse_button(POINTER_RIGHT, false, on_canvas(40, 60));
        assert_eq!(map.take_tap(), Some(Tap::Two));
        map.mouse_button(POINTER_MIDDLE, true, on_canvas(40, 60));
        map.mouse_button(POINTER_MIDDLE, false, on_canvas(40, 60));
        assert_eq!(map.take_tap(), None);
    }

    #[test]
    fn a_mouse_drag_is_no_click_and_a_hover_is_the_mouse_alone() {
        let mut map = KeyMap::new();
        map.mouse_button(POINTER_LEFT, true, on_canvas(10, 10));
        assert!(frame(&mut map).left);
        map.mouse_move(on_canvas(100, 10));
        map.mouse_button(POINTER_LEFT, false, on_canvas(100, 10));
        assert_eq!(map.take_tap(), None, "it travelled past a tap's slop");
        // A mouse that is still over the canvas hovers; the game reads it as it is.
        map.mouse_move(on_canvas(60, 70));
        let seen = frame(&mut map);
        assert_eq!((seen.x, seen.y, seen.left), (60, 70, false));
    }

    #[test]
    fn a_button_let_go_outside_the_window_is_released_without_a_click() {
        let mut map = KeyMap::new();
        map.mouse_button(POINTER_LEFT, true, on_canvas(10, 10));
        assert!(frame(&mut map).left);
        // The next move says no button is down any more.
        map.mouse_sync_buttons(0, on_canvas(11, 10));
        map.mouse_move(on_canvas(11, 10));
        assert!(!frame(&mut map).left);
        assert_eq!(map.take_tap(), None);
        // A button that is still down stays down.
        map.mouse_button(POINTER_LEFT, true, on_canvas(10, 10));
        map.mouse_sync_buttons(POINTER_LEFT, on_canvas(12, 10));
        assert!(frame(&mut map).left);
        map.mouse_cancel();
        assert!(!frame(&mut map).left);
        assert_eq!(map.take_tap(), None);
    }

    #[test]
    fn the_mouse_and_a_finger_share_the_pointer() {
        let mut map = KeyMap::new();
        map.mouse_move(on_canvas(5, 5));
        map.touch_start(1, on_canvas(40, 60));
        let seen = frame(&mut map);
        assert_eq!((seen.x, seen.y, seen.left), (40, 60, false));
        map.advance_pointer(wolf_host::TOUCH_HOLD_DELAY);
        let held = frame(&mut map);
        assert_eq!((held.x, held.y, held.left), (40, 60, true));
    }

    #[test]
    fn a_two_finger_tap_is_a_right_click_unless_the_setting_is_off() {
        for on in [true, false] {
            let mut map = KeyMap::new();
            map.set_two_finger_cancel(on);
            map.touch_start(1, on_canvas(40, 60));
            map.touch_start(2, on_canvas(80, 60));
            map.touch_end(1);
            map.touch_end(2);
            let right = [frame(&mut map), frame(&mut map), frame(&mut map)].map(|m| m.right);
            assert_eq!(right, [on, on, false], "setting {on}");
            assert_eq!(map.take_tap(), Some(Tap::Two));
        }
    }

    #[test]
    fn a_gamepad_navigates_the_settings_modal_by_new_presses() {
        let none = InputSnapshot::default();
        let nav = |before: &InputSnapshot, now: &InputSnapshot| gamepad_settings_nav(before, now);
        for (pressed, expected) in [
            (InputSnapshot { up: true, ..none }, SettingsNav::Up),
            (InputSnapshot { down: true, ..none }, SettingsNav::Down),
            (InputSnapshot { left: true, ..none }, SettingsNav::Left),
            (
                InputSnapshot {
                    right: true,
                    ..none
                },
                SettingsNav::Right,
            ),
            (
                InputSnapshot {
                    action: true,
                    ..none
                },
                SettingsNav::Confirm,
            ),
            (
                InputSnapshot {
                    cancel: true,
                    ..none
                },
                SettingsNav::Back,
            ),
        ] {
            assert_eq!(nav(&none, &pressed), Some(expected));
            assert_eq!(nav(&pressed, &pressed), None, "held: no repeat");
            assert_eq!(nav(&pressed, &none), None, "released: no input");
        }
        // The stick and the D-pad are the same direction to the modal.
        let stick = gamepad_snapshot(&[], &[0.0, 1.0]);
        assert_eq!(nav(&none, &stick), Some(SettingsNav::Down));
        // Another direction pressed while one is held is a new press; a button held when the
        // modal opened is not one.
        let both = InputSnapshot {
            up: true,
            right: true,
            ..none
        };
        let up = InputSnapshot { up: true, ..none };
        assert_eq!(nav(&up, &both), Some(SettingsNav::Right));
        let confirm_held = InputSnapshot {
            action: true,
            ..none
        };
        assert_eq!(nav(&confirm_held, &confirm_held), None);
    }

    #[test]
    fn a_tap_on_the_canvas_is_a_left_click_at_the_touched_pixel() {
        let mut map = KeyMap::new();
        map.touch_start(5, on_canvas(40, 60));
        let down = frame(&mut map);
        assert_eq!(
            (down.x, down.y, down.left, down.right),
            (40, 60, false, false)
        );
        map.advance_pointer(Duration::from_millis(100));
        map.touch_end(5);
        for n in 0..wolf_host::TAP_CLICK_FRAMES {
            let clicked = frame(&mut map);
            assert_eq!(
                (clicked.x, clicked.y, clicked.left, clicked.right),
                (40, 60, true, false),
                "frame {n}"
            );
            assert!(clicked.inside, "frame {n}");
        }
        assert!(!frame(&mut map).left, "lifted");
    }

    #[test]
    fn a_touch_held_for_half_a_second_is_one_right_click() {
        let mut map = KeyMap::new();
        map.touch_start(5, on_canvas(40, 60));
        frame(&mut map);
        map.advance_pointer(wolf_host::LONG_PRESS);
        map.touch_move(5, on_canvas(70, 80));
        let held = frame(&mut map);
        assert_eq!(
            (held.x, held.y, held.left, held.right),
            (70, 80, false, true)
        );
        map.touch_move(5, on_canvas(90, 90));
        map.advance_pointer(Duration::from_millis(200));
        let dragged = frame(&mut map);
        assert_eq!((dragged.x, dragged.right, dragged.left), (90, true, false));
        map.touch_end(5);
        assert_eq!(frame(&mut map).right, false);
    }

    #[test]
    fn a_touch_that_lands_off_the_game_is_no_click() {
        let mut map = KeyMap::new();
        map.touch_start(
            5,
            Some(MappedPoint {
                position: (0, 10),
                inside: false,
            }),
        );
        map.advance_pointer(wolf_host::LONG_PRESS * 2);
        let seen = frame(&mut map);
        assert_eq!((seen.left, seen.right), (false, false));
    }

    /// A point in the margin beside the game, at height `y` of its screen.
    fn in_margin(x: i32, y: i32) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: false,
        })
    }

    /// Drags a finger in the margin at each of `columns` from height `from` to `to`.
    fn drag_in_margins(map: &mut KeyMap, columns: &[i32], from: i32, to: i32) {
        for (id, &x) in (1..).zip(columns) {
            map.touch_start(id, in_margin(x, from));
        }
        for (id, &x) in (1..).zip(columns) {
            map.touch_move(id, in_margin(x, to));
        }
    }

    #[test]
    fn two_fingers_dragged_in_the_margins_turn_the_wheel_before_any_touch_on_the_game() {
        for (from, to, up) in [(300, 100, true), (100, 300, false)] {
            let mut map = KeyMap::new();
            drag_in_margins(&mut map, &[0, 639], from, to);
            let mouse = frame(&mut map);
            assert_eq!(mouse.wheel > 0, up, "{}", mouse.wheel);
            assert_ne!(mouse.wheel, 0);
            assert!(!mouse.left && !mouse.right && !mouse.inside);
            assert_eq!(frame(&mut map).wheel, 0, "seen once");
        }
    }

    #[test]
    fn a_wheel_turn_in_the_margins_is_read_after_the_mouse_was_set_directly() {
        let mut map = KeyMap::new();
        map.set_pointer((100, 110), 0);
        drag_in_margins(&mut map, &[0, 639], 300, 100);
        assert!(frame(&mut map).wheel > 0);
    }

    #[test]
    fn three_fingers_swiped_down_are_the_settings_gesture_once() {
        let mut map = KeyMap::new();
        drag_in_margins(&mut map, &[0, 320, 639], 100, 300);
        assert!(map.take_settings_gesture());
        assert!(!map.take_settings_gesture(), "taken once");
        assert_eq!(frame(&mut map).wheel, 0);
        for id in 1..=3 {
            map.touch_end(id);
        }
        assert_eq!(map.take_tap(), None);
        // Swiped up is nothing.
        drag_in_margins(&mut map, &[0, 320, 639], 300, 100);
        assert!(!map.take_settings_gesture());
    }

    #[test]
    fn the_mouse_takes_the_pointer_back_from_a_finger() {
        let mut map = KeyMap::new();
        map.touch_start(5, on_canvas(40, 60));
        map.touch_end(5);
        frame(&mut map);
        map.set_pointer((100, 110), 0);
        let mouse = map.snapshot().mouse;
        assert_eq!((mouse.x, mouse.y, mouse.left), (100, 110, false));
    }

    #[test]
    fn touch_buttons_map_like_their_keys() {
        for (button, code) in [
            ("up", "ArrowUp"),
            ("down", "ArrowDown"),
            ("left", "ArrowLeft"),
            ("right", "ArrowRight"),
            ("confirm", "Enter"),
            ("cancel", "Escape"),
            ("sub", "ShiftRight"),
            ("dash", "ShiftLeft"),
        ] {
            let mut map = KeyMap::new();
            assert!(map.touch(button, true), "{button}");
            assert_eq!(map.snapshot(), field_for(code), "{button}");
            map.touch(button, false);
            assert_eq!(map.snapshot(), InputSnapshot::default(), "{button}");
        }
        let mut map = KeyMap::new();
        for unknown in ["Up", "z", "start", ""] {
            assert!(!map.touch(unknown, true), "{unknown:?}");
        }
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn keys_and_buttons_hold_a_game_key_independently() {
        let mut map = KeyMap::new();
        map.handle("Enter", true);
        map.touch("confirm", true);
        map.touch("confirm", false);
        assert!(map.snapshot().action, "the key still holds it");
        map.touch("confirm", true);
        map.handle("Enter", false);
        assert!(map.snapshot().action, "the button still holds it");
        map.touch("left", true);
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    fn pad(pressed: &[usize]) -> Vec<bool> {
        (0..17).map(|i| pressed.contains(&i)).collect()
    }

    #[test]
    fn gamepad_buttons_map_like_their_keys() {
        for (button, code) in [
            (12, "ArrowUp"),
            (13, "ArrowDown"),
            (14, "ArrowLeft"),
            (15, "ArrowRight"),
            (0, "Enter"),
            (1, "Escape"),
            (2, "ShiftRight"),
            (4, "ShiftLeft"),
            (6, "ShiftLeft"),
        ] {
            assert_eq!(
                buttons(gamepad_snapshot(&pad(&[button]), &[0.0; 4])),
                field_for(code),
                "button {button}"
            );
        }
        for unbound in [3, 5, 7, 8, 9, 10, 11, 16] {
            assert_eq!(
                buttons(gamepad_snapshot(&pad(&[unbound]), &[])),
                InputSnapshot::default(),
                "button {unbound}"
            );
        }
        assert_eq!(gamepad_snapshot(&[], &[]), InputSnapshot::default());
    }

    #[test]
    fn gamepad_buttons_are_numbered_for_command_123() {
        let numbered = |pressed: &[usize]| gamepad_snapshot(&pad(pressed), &[]).pad_buttons;
        assert_eq!(numbered(&[0]), 0b1, "A is button 1");
        assert_eq!(numbered(&[3, 11]), 1 << 3 | 1 << 11);
        assert_eq!(numbered(&[12, 13, 14, 15, 16]), 0, "D-pad and home");
        let mut map = KeyMap::new();
        map.set_gamepad(gamepad_snapshot(&pad(&[2]), &[]));
        map.set_gamepad(either(
            gamepad_snapshot(&pad(&[2]), &[]),
            gamepad_snapshot(&pad(&[5]), &[]),
        ));
        assert_eq!(map.snapshot().pad_buttons, 1 << 2 | 1 << 5, "pads merge");
    }

    #[test]
    fn the_left_stick_leans_past_the_dead_zone() {
        let stick = |x: f64, y: f64| gamepad_snapshot(&[], &[x, y, 0.0, 0.0]);
        assert_eq!(stick(-1.0, 0.0), field_for("ArrowLeft"));
        assert_eq!(stick(0.31, 0.0), field_for("ArrowRight"));
        assert_eq!(stick(0.0, -0.5), field_for("ArrowUp"));
        assert_eq!(stick(0.0, 0.9), field_for("ArrowDown"));
        for rest in [(0.3, 0.0), (-0.3, 0.3), (0.29, -0.29), (f64::NAN, 0.0)] {
            assert_eq!(stick(rest.0, rest.1), InputSnapshot::default(), "{rest:?}");
        }
        let diagonal = stick(0.7, 0.7);
        assert!(diagonal.right && diagonal.down && !diagonal.up && !diagonal.left);
        // The right stick (axes 2, 3) holds nothing.
        let right_stick = gamepad_snapshot(&[], &[0.0, 0.0, 1.0, 1.0]);
        assert_eq!(right_stick, InputSnapshot::default());
    }

    #[test]
    fn gamepad_holds_merge_with_keys_and_touch() {
        let mut map = KeyMap::new();
        map.set_gamepad(gamepad_snapshot(&pad(&[0, 14]), &[]));
        map.handle("Enter", true);
        map.touch("left", true);
        map.handle("Enter", false);
        map.touch("left", false);
        let held = map.snapshot();
        assert!(held.action && held.left, "the gamepad still holds them");
        map.handle("Escape", true);
        map.set_gamepad(InputSnapshot::default());
        assert_eq!(
            buttons(map.snapshot()),
            field_for("Escape"),
            "the key still holds it"
        );
        map.set_gamepad(gamepad_snapshot(&pad(&[1]), &[]));
        map.release_all();
        assert_eq!(map.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn keys_map_to_edits() {
        let typed = |text: &str| Some(EntryKey::Text(text.to_owned()));
        assert_eq!(entry_key("Enter", false), Some(EntryKey::Submit));
        assert_eq!(entry_key("Enter", true), None);
        assert_eq!(entry_key("Escape", false), Some(EntryKey::Cancel));
        assert_eq!(entry_key("Escape", true), None);
        assert_eq!(entry_key("Backspace", true), Some(EntryKey::Backspace));
        assert_eq!(entry_key("Delete", false), Some(EntryKey::Delete));
        assert_eq!(entry_key("ArrowLeft", false), Some(EntryKey::Left));
        assert_eq!(entry_key("ArrowRight", false), Some(EntryKey::Right));
        assert_eq!(entry_key("Home", false), Some(EntryKey::Home));
        assert_eq!(entry_key("End", false), Some(EntryKey::End));
        assert_eq!(entry_key("a", false), typed("a"));
        assert_eq!(entry_key(" ", false), typed(" "));
        assert_eq!(entry_key("あ", false), typed("あ"));
        for named in ["Shift", "F1", "Tab", "Dead", "Unidentified", ""] {
            assert_eq!(entry_key(named, false), None, "{named}");
        }
    }

    #[test]
    fn input_event_edit_handles_text_backspace_and_submit() {
        let typed = |text: &str| Some(EntryKey::Text(text.to_owned()));
        assert_eq!(
            input_event_edit("insertText", Some("Taro"), false),
            typed("Taro")
        );
        assert_eq!(input_event_edit("insertText", Some(""), false), None);
        assert_eq!(input_event_edit("insertText", None, false), None);
        assert_eq!(
            input_event_edit("deleteContentBackward", None, false),
            Some(EntryKey::Backspace)
        );
        assert_eq!(
            input_event_edit("deleteContentForward", None, false),
            Some(EntryKey::Delete)
        );
        for submit in ["insertLineBreak", "insertParagraph"] {
            assert_eq!(
                input_event_edit(submit, None, false),
                Some(EntryKey::Submit),
                "{submit}"
            );
        }
        assert_eq!(input_event_edit("historyUndo", None, false), None);
    }

    #[test]
    fn input_events_wait_for_the_composition_to_end() {
        for (input_type, data) in [
            ("insertText", Some("a")),
            ("insertCompositionText", Some("あ")),
            ("deleteContentBackward", None),
            ("deleteContentForward", None),
            ("insertLineBreak", None),
            ("insertParagraph", None),
        ] {
            assert_eq!(
                input_event_edit(input_type, data, true),
                None,
                "{input_type}"
            );
        }
    }

    #[test]
    fn composition_end_edit_commits_text() {
        assert_eq!(
            composition_end_edit(Some("勇者")),
            Some(EntryKey::Text("勇者".to_owned()))
        );
        assert_eq!(composition_end_edit(Some("")), None);
        assert_eq!(composition_end_edit(None), None);
    }

    fn controls(manifest: &str) -> ControlsPolicy {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        PackConfig::parse(manifest)
            .resolve(TargetPlatform::Web)
            .controls()
            .clone()
    }

    #[test]
    fn a_pack_without_key_rules_changes_nothing() {
        let mut map = KeyMap::new();
        map.handle("KeyW", true);
        map.handle("KeyE", true);
        let none = controls("schema = 1\n");
        assert_eq!(map.snapshot_with_rules(&none), map.snapshot());
        assert!(!KeyMap::is_remapped(&none, "KeyW"));
    }

    #[test]
    fn wasd_movement_walks_with_w_a_s_d_on_the_web() {
        let policy = controls("[controls]\nwasd_movement = true\n");
        let mut map = KeyMap::new();
        map.handle("KeyW", true);
        map.handle("KeyA", true);
        let held = map.snapshot_with_rules(&policy);
        assert!(held.up && held.left && !held.down && !held.right);
        assert!(held.keys.is_held(0x11), "W stays a key the game reads");
        assert!(!map.snapshot().up, "the plain snapshot is unchanged");
        map.handle("KeyW", false);
        map.handle("KeyA", false);
        assert_eq!(map.snapshot_with_rules(&policy), map.snapshot());
        for code in ["KeyW", "KeyA", "KeyS", "KeyD"] {
            assert!(KeyMap::is_remapped(&policy, code), "{code}");
        }
        assert!(!KeyMap::is_remapped(&policy, "KeyQ"));
    }

    #[test]
    fn key_remaps_hold_their_target_on_the_web() {
        let policy = controls("[controls.keys]\nE = \"confirm\"\nQ = \"cancel\"\nTab = \"M\"\n");
        let mut map = KeyMap::new();
        map.handle("KeyE", true);
        let held = map.snapshot_with_rules(&policy);
        assert!(held.action && !held.cancel);
        map.handle("KeyE", false);
        assert!(!map.snapshot_with_rules(&policy).action);
        map.handle("KeyQ", true);
        assert!(map.snapshot_with_rules(&policy).cancel);
        map.handle("KeyQ", false);
        map.handle("Tab", true);
        let held = map.snapshot_with_rules(&policy);
        assert!(
            held.keys.is_held(0x32) && held.keys.is_held(0x0F),
            "Tab reads as M too"
        );
        assert!(
            KeyMap::is_remapped(&policy, "Tab"),
            "the browser keeps its Tab"
        );
        assert!(!KeyMap::is_remapped(&policy, "KeyM"));
    }

    #[test]
    fn two_keys_for_one_target_hold_it_until_both_are_up() {
        let policy = controls("[controls.keys]\nE = \"confirm\"\nF = \"confirm\"\n");
        let mut map = KeyMap::new();
        map.handle("KeyE", true);
        map.handle("KeyF", true);
        map.handle("KeyF", false);
        assert!(map.snapshot_with_rules(&policy).action);
        map.handle("KeyE", false);
        assert!(!map.snapshot_with_rules(&policy).action);
    }

    #[test]
    fn the_rules_never_remap_the_touch_pad_or_a_gamepad() {
        let policy = controls("[controls.keys]\nE = \"cancel\"\n");
        let mut map = KeyMap::new();
        map.touch("confirm", true);
        map.set_gamepad(InputSnapshot {
            sub: true,
            ..InputSnapshot::default()
        });
        let held = map.snapshot_with_rules(&policy);
        assert!(held.action && held.sub && !held.cancel);
    }

    #[test]
    fn the_web_table_wins_over_the_base_for_the_keys() {
        let policy = controls(
            "[controls]\nwasd_movement = false\n[platform.web.controls]\nwasd_movement = true\n",
        );
        assert!(policy.wasd_movement());
        let desktop_only = controls("[platform.desktop.controls]\nwasd_movement = true\n");
        assert!(!desktop_only.has_key_rules());
    }
}
