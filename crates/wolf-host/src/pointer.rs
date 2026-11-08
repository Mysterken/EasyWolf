//! The pointer of a frontend as the game's mouse ([`MouseState`]): where the
//! game's screen sits in the window ([`ViewRect`]), which finger or button
//! drives the pointer ([`PointerInput`]), and a press that is kept for the
//! frame that follows it ([`Pointer`]).
//!
//! Nothing here knows winit, a canvas or Android: the frontend gives pixel
//! positions of its window (or canvas) and the rectangle its presenter drew
//! the game into.

use std::time::Duration;

use wolf_core::MouseState;

/// `PointerEvent.buttons` bits, which the frontends use for their buttons
/// too.
pub const POINTER_LEFT: u16 = 1;
pub const POINTER_RIGHT: u16 = 2;
pub const POINTER_MIDDLE: u16 = 4;

/// Where the game's screen is drawn in a window or canvas, in the window's
/// pixels. The rectangle may reach past the window (a presenter that crops).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// A window position on the game's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedPoint {
    /// In game pixels, held inside the screen: a point in the black bars or
    /// beyond the window is the nearest edge pixel.
    pub position: (i32, i32),
    /// The point is on the drawn game, not in a margin around it. Only such
    /// a point may start a click.
    pub inside: bool,
}

impl ViewRect {
    /// The rectangle of whole pixels.
    pub fn from_pixels(x: i64, y: i64, width: u32, height: u32) -> Self {
        #[allow(clippy::cast_precision_loss)]
        Self {
            left: x as f64,
            top: y as f64,
            width: f64::from(width),
            height: f64::from(height),
        }
    }

    /// Where `point` (window pixels) is on a game `screen` of this many
    /// pixels, not held to it: negative or past the size outside the
    /// rectangle. Fractions fall to the pixel below. `None` for a rectangle
    /// with no area (before the window has a size) or a point that is not a
    /// number.
    #[allow(clippy::cast_possible_truncation)]
    pub fn logical(&self, point: (f64, f64), screen: (u32, u32)) -> Option<(i32, i32)> {
        if !(self.width > 0.0 && self.height > 0.0 && point.0.is_finite() && point.1.is_finite()) {
            return None;
        }
        let x = (point.0 - self.left) * f64::from(screen.0) / self.width;
        let y = (point.1 - self.top) * f64::from(screen.1) / self.height;
        Some((x.floor() as i32, y.floor() as i32))
    }

    /// [`Self::map`] for a frame that shows more than the game's screen ("Extend Map"): this
    /// rectangle holds a `scene` of pixels, the game's `screen` is in the middle of it, and
    /// the position is given in the game's own pixels, so one in the margins of the screen is
    /// negative or past its size. That is what lets a tap on the extended map find its tile
    /// (`EngineHost::map_tile_at`). `inside` is whether the point is on the drawn scene; the
    /// position is held to the scene. With a `scene` that is the `screen`, it is [`Self::map`].
    pub fn map_extended(
        &self,
        point: (f64, f64),
        scene: (u32, u32),
        screen: (u32, u32),
    ) -> Option<MappedPoint> {
        if scene.0 == 0 || scene.1 == 0 {
            return None;
        }
        let mapped = self.map(point, scene)?;
        // Where the screen's corner is in the scene, as the frame is composed.
        let shift = |scene: u32, screen: u32| to_i32(scene.saturating_sub(screen) / 2);
        Some(MappedPoint {
            position: (
                mapped.position.0 - shift(scene.0, screen.0),
                mapped.position.1 - shift(scene.1, screen.1),
            ),
            inside: mapped.inside,
        })
    }

    /// [`Self::logical`] held to the screen, with whether it was on it.
    pub fn map(&self, point: (f64, f64), screen: (u32, u32)) -> Option<MappedPoint> {
        let (x, y) = self.logical(point, screen)?;
        let (w, h) = (to_i32(screen.0), to_i32(screen.1));
        Some(MappedPoint {
            position: (x.clamp(0, (w - 1).max(0)), y.clamp(0, (h - 1).max(0))),
            inside: (0..w).contains(&x) && (0..h).contains(&y),
        })
    }
}

/// `value` in thousandths, saturating.
fn milli(value: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let thousandths = (value * 1000.0).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    thousandths
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The pointer and the buttons it holds, with the presses a frame has not
/// seen yet: a click shorter than a frame is still one press.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    held: MouseState,
    /// The buttons that went down since the last frame ran.
    pressed: MouseState,
}

impl Pointer {
    /// Records where the pointer is on the game's screen and which buttons
    /// it holds ([`POINTER_LEFT`], [`POINTER_RIGHT`], [`POINTER_MIDDLE`]).
    pub fn set(&mut self, (x, y): (i32, i32), buttons: u16) {
        let held = |bit| buttons & bit != 0;
        let before = self.held;
        self.held = MouseState {
            x,
            y,
            left: held(POINTER_LEFT),
            right: held(POINTER_RIGHT),
            middle: held(POINTER_MIDDLE),
            wheel: before.wheel,
            dx: before.dx,
            dy: before.dy,
            inside: before.inside,
        };
        self.pressed.left |= self.held.left && !before.left;
        self.pressed.right |= self.held.right && !before.right;
        self.pressed.middle |= self.held.middle && !before.middle;
    }

    /// The mouse the next tick sees: a button is down while held, and for
    /// the frame after a press that ended before the frame ran.
    pub fn mouse(&self) -> MouseState {
        let (held, pressed) = (self.held, self.pressed);
        MouseState {
            left: held.left || pressed.left,
            right: held.right || pressed.right,
            middle: held.middle || pressed.middle,
            ..held
        }
    }

    /// Whether the pointer is over the game ([`MouseState::inside`]).
    pub fn set_inside(&mut self, inside: bool) {
        self.held.inside = inside;
    }

    /// The pointer moved by `(dx, dy)`; the next frame's mouse carries the moves it has not
    /// seen yet, added up ([`Self::mouse`]).
    pub fn add_move(&mut self, dx: i32, dy: i32) {
        self.held.dx = self.held.dx.saturating_add(dx);
        self.held.dy = self.held.dy.saturating_add(dy);
    }

    /// The wheel turned `ticks` notches (positive up); the next frame's mouse
    /// carries them ([`Self::mouse`]).
    pub fn add_wheel(&mut self, ticks: i32) {
        self.held.wheel = self.held.wheel.saturating_add(ticks);
    }

    /// Forgets the presses, wheel notches and moves a frame has now seen; call after a
    /// frame ran its ticks.
    pub fn end_frame(&mut self) {
        self.pressed = MouseState::NONE;
        self.held.wheel = 0;
        self.held.dx = 0;
        self.held.dy = 0;
    }
}

/// How long a finger rests on the game before the touch turns into a right
/// click. A host default, not Game.exe's (the vendor's touch
/// to mouse conversion does the same; its threshold is not confirmed).
pub const LONG_PRESS: Duration = Duration::from_millis(500);
/// The shortest and the longest long press the settings allow, in milliseconds.
const MIN_LONG_PRESS_MS: u32 = 200;
const MAX_LONG_PRESS_MS: u32 = 2000;

/// How far, in game pixels, a finger may wander and still be a tap. A host
/// default.
pub const TAP_SLOP: i32 = 20;

/// How far, in millimetres on the device, a finger drags for one swipe press
/// ([`PointerInput::swipe_step`]). An `EASYWolf` host default, the same on every
/// phone and for every game resolution: about the height of a menu row held on
/// a phone. The player settings (P4) will make it a setting.
pub const SWIPE_STEP_MM: f32 = 8.0;

/// Window pixels per millimetre assumed until a front end says
/// ([`PointerInput::set_pixels_per_mm`]): a 96 dpi screen.
pub const DEFAULT_PIXELS_PER_MM: f32 = 96.0 / 25.4;

/// Fingers a gesture tracks; more than that is no tap.
const GESTURE_FINGERS: usize = 3;

/// A touch that was lifted soon and stayed put, which a host may read as a
/// press of its own ([`PointerInput::take_tap`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// One finger, lifted at this pixel of the game's screen.
    One((i32, i32)),
    /// Two fingers on the game together.
    Two,
}

/// One press of a direction key a drag made ([`PointerInput::take_swipes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swipe {
    Up,
    Down,
    Left,
    Right,
}

/// A mouse and fingers driving one [`Pointer`].
///
/// The mouse's left button is a finger of its own for the host's
/// conveniences: lifted without having wandered past [`TAP_SLOP`] it makes a
/// [`Tap::One`] (the right button a [`Tap::Two`]), held and moved it drags
/// ([`Self::dragging`], [`Self::take_swipes`]), and moving it with no button
/// down hovers ([`Self::hover_point`]). A game that polls the mouse itself
/// reads [`Self::mouse`] either way.
///
/// A button or finger counts only if it went down on the drawn game
/// ([`MappedPoint::inside`]): a press in a margin never becomes a click,
/// even if the pointer slides onto the game while it is held. A button held
/// on the game keeps its click when the pointer leaves it, so a drag is not
/// cut off; the position stays at the nearest edge pixel.
///
/// The first finger that goes down on the game drives the pointer, as the
/// left button: a tap is a left click, pressed when the finger lands and
/// released when it lifts. A finger that stays down and still for [`LONG_PRESS`]
/// ([`Self::advance`]) turns into the right button instead, once: the left
/// button lets go, the right one goes down where the finger is, and
/// whatever the finger does after that fires nothing more. The other
/// fingers are ignored: they neither move it nor click, and a finger that
/// lands while another one drives it is not picked up when that one lifts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PointerInput {
    pointer: Pointer,
    position: (i32, i32),
    /// The mouse buttons that went down on the game and are still down.
    buttons: u16,
    /// The finger driving the pointer.
    finger: Option<u64>,
    /// How long that finger has been down.
    finger_down: Duration,
    /// The finger has been down for [`LONG_PRESS`]: its button is the right
    /// one.
    long_pressed: bool,
    /// The game turned the touch-to-mouse conversion off (system variable 163 at 0): a
    /// finger stays the left button however long it rests.
    conversion_off: bool,
    /// How long a still touch must last to be a long press, when the player has changed it
    /// ([`Self::set_long_press_ms`]); [`LONG_PRESS`] while `None`.
    long_press: Option<Duration>,
    /// Every finger on the game and where it landed, for [`Tap`].
    fingers: [Option<(u64, (i32, i32))>; GESTURE_FINGERS],
    /// The most fingers down together in this gesture.
    peak: usize,
    /// How long since the gesture's first finger landed.
    gesture_time: Duration,
    /// A finger of the gesture wandered past [`TAP_SLOP`].
    drifted: bool,
    /// The gesture ended without a tap: a finger was cancelled.
    cancelled: bool,
    /// The last gesture was a tap and nobody has taken it.
    tap: Option<Tap>,
    /// Where the driving finger's drag has been counted up to
    /// ([`Self::take_swipes`]).
    swipe_from: (i32, i32),
    /// Window pixels per millimetre of the device, in thousandths; 0 until a front end
    /// says ([`Self::set_pixels_per_mm`]).
    pixels_per_mm_milli: u32,
    /// Window pixels per game pixel, in thousandths; 0 until a front end says
    /// ([`Self::set_view`]).
    window_per_game_milli: u32,
    /// The last mouse position was on the drawn game.
    cursor_inside: bool,
    /// Where the left button went down on the game, while it is down.
    mouse_down_at: Option<(i32, i32)>,
    /// The mouse wandered past [`TAP_SLOP`] with the left button down.
    mouse_drifted: bool,
    /// Where the right button went down on the game, while it is down.
    right_down_at: Option<(i32, i32)>,
    /// The mouse wandered past [`TAP_SLOP`] with the right button down.
    right_drifted: bool,
}

impl PointerInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how long a still touch lasts before it turns into the right button, in milliseconds,
    /// held to `200..=2000` (the settings' range).
    pub fn set_long_press_ms(&mut self, ms: u32) {
        self.long_press = Some(Duration::from_millis(u64::from(
            ms.clamp(MIN_LONG_PRESS_MS, MAX_LONG_PRESS_MS),
        )));
    }

    /// Whether the game has the touch-to-mouse conversion on (system variable 163, 1 at boot).
    /// Off, a finger is the left button for as long as it is down and never turns into the
    /// right one: what is left of the conversion is the touch itself, which the device
    /// delivers. A game that never writes the variable keeps the conversion.
    pub fn set_touch_conversion(&mut self, on: bool) {
        self.conversion_off = !on;
    }

    /// The wheel turned `ticks` notches, positive up ([`Pointer::add_wheel`]).
    pub fn add_wheel(&mut self, ticks: i32) {
        self.pointer.add_wheel(ticks);
    }

    /// The long press time in milliseconds ([`Self::set_long_press_ms`]).
    pub fn long_press_ms(&self) -> u32 {
        u32::try_from(self.long_press_time().as_millis()).unwrap_or(MAX_LONG_PRESS_MS)
    }

    fn long_press_time(&self) -> Duration {
        self.long_press.unwrap_or(LONG_PRESS)
    }

    /// The mouse moved. `None` (no usable position) leaves it where it was.
    pub fn cursor(&mut self, at: Option<MappedPoint>) {
        self.cursor_inside = at.is_some_and(|at| at.inside);
        if let Some(at) = at {
            self.position = at.position;
            self.note_mouse_drift();
        }
        self.apply();
    }

    /// A mouse button (`bit` is one of [`POINTER_LEFT`], [`POINTER_RIGHT`],
    /// [`POINTER_MIDDLE`]) went down or up with the pointer at `at`.
    pub fn button(&mut self, bit: u16, pressed: bool, at: Option<MappedPoint>) {
        if let Some(at) = at {
            self.position = at.position;
            self.cursor_inside = at.inside;
            self.note_mouse_drift();
        }
        let was_down = self.buttons & bit != 0;
        if !pressed {
            self.buttons &= !bit;
        } else if at.is_some_and(|at| at.inside) {
            self.buttons |= bit;
        }
        let down = self.buttons & bit != 0;
        match bit {
            POINTER_LEFT if down && !was_down => {
                self.mouse_down_at = Some(self.position);
                self.mouse_drifted = false;
                if self.finger.is_none() {
                    self.swipe_from = self.position;
                }
            }
            POINTER_LEFT if !down && was_down => {
                if self.mouse_down_at.take().is_some()
                    && !self.mouse_drifted
                    && self.finger.is_none()
                {
                    self.tap = Some(Tap::One(self.position));
                }
                self.mouse_drifted = false;
            }
            POINTER_RIGHT if down && !was_down => {
                self.right_down_at = Some(self.position);
                self.right_drifted = false;
            }
            POINTER_RIGHT if !down && was_down => {
                if self.right_down_at.take().is_some()
                    && !self.right_drifted
                    && self.finger.is_none()
                {
                    self.tap = Some(Tap::Two);
                }
                self.right_drifted = false;
            }
            _ => {}
        }
        self.apply();
    }

    /// A finger landed at `at`. True if it now drives the pointer.
    pub fn touch_start(&mut self, id: u64, at: Option<MappedPoint>) -> bool {
        let Some(at) = at.filter(|at| at.inside) else {
            return false;
        };
        self.note_finger(id, at.position);
        if self.finger.is_some_and(|driver| driver != id) {
            return false;
        }
        if self.finger != Some(id) {
            self.finger_down = Duration::ZERO;
            self.long_pressed = false;
        }
        if self.finger != Some(id) {
            self.swipe_from = at.position;
        }
        self.finger = Some(id);
        self.position = at.position;
        // A finger down is no hover, and a mouse that was over the game is not known to be now.
        self.cursor_inside = false;
        self.apply();
        true
    }

    /// `elapsed` time has passed (a frame's, or a tick's): a finger down for
    /// [`LONG_PRESS`] turns into the right button, unless it has moved past [`TAP_SLOP`] at any
    /// time since it landed: a long press needs a still finger, and a drag stays a drag.
    pub fn advance(&mut self, elapsed: Duration) {
        if self.fingers.iter().any(Option::is_some) {
            self.gesture_time = self.gesture_time.saturating_add(elapsed);
        }
        if self.finger.is_none() || self.long_pressed {
            return;
        }
        self.finger_down = self.finger_down.saturating_add(elapsed);
        if self.finger_down >= self.long_press_time() && !self.drifted && !self.conversion_off {
            self.long_pressed = true;
            self.apply();
        }
    }

    /// A finger slid to `at`; only the one driving the pointer counts.
    pub fn touch_move(&mut self, id: u64, at: Option<MappedPoint>) {
        if let Some(at) = at {
            self.note_drift(id, at.position);
        }
        if self.finger != Some(id) {
            return;
        }
        if let Some(at) = at {
            self.position = at.position;
        }
        self.apply();
    }

    /// A finger lifted, or the system took the touch away.
    pub fn touch_end(&mut self, id: u64) {
        self.end_finger(id);
        if self.finger == Some(id) {
            self.release_finger();
            self.apply();
        }
    }

    /// The system took the touch away: it lets go as a lift does, but the
    /// gesture it belonged to is no tap.
    pub fn touch_cancel(&mut self, id: u64) {
        self.cancelled = true;
        self.touch_end(id);
    }

    /// The tap the last gesture made, once: one finger lifted soon and
    /// still ([`Tap::One`]), or two that landed and lifted so
    /// ([`Tap::Two`]). The mouse makes them too: its left button released
    /// without having wandered ([`Tap::One`]), its right button
    /// ([`Tap::Two`]). A gesture of three fingers is the developer HUD's.
    pub fn take_tap(&mut self) -> Option<Tap> {
        self.tap.take()
    }

    /// How many window pixels the device has to the millimetre (from the display's density, or
    /// the CSS pixel's size). A front end that cannot tell leaves the default
    /// ([`DEFAULT_PIXELS_PER_MM`]). Not a number or not above 0 is ignored.
    pub fn set_pixels_per_mm(&mut self, pixels_per_mm: f32) {
        if pixels_per_mm.is_finite() && pixels_per_mm > 0.0 {
            self.pixels_per_mm_milli = milli(f64::from(pixels_per_mm));
        }
    }

    /// Where the game's screen is drawn in the window: `screen` game pixels across `view`. A
    /// front end calls this whenever the view changes (a resize, a new presentation).
    pub fn set_view(&mut self, view: &ViewRect, screen: (u32, u32)) {
        if view.width > 0.0 && screen.0 > 0 {
            self.window_per_game_milli = milli(view.width / f64::from(screen.0));
        }
    }

    /// The drag, in game pixels, that is one swipe press: [`SWIPE_STEP_MM`] on the device, taken
    /// through the window-to-game mapping, so a swipe feels the same on every phone and at every
    /// game resolution. Never under a tap's wander ([`TAP_SLOP`]), so a tap's jitter never presses.
    pub fn swipe_step(&self) -> i32 {
        let per_mm = match self.pixels_per_mm_milli {
            0 => f64::from(DEFAULT_PIXELS_PER_MM),
            milli => f64::from(milli) / 1000.0,
        };
        let window_per_game = match self.window_per_game_milli {
            0 => 1.0,
            milli => f64::from(milli) / 1000.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let step = (f64::from(SWIPE_STEP_MM) * per_mm / window_per_game).round() as i32;
        step.max(TAP_SLOP + 1)
    }

    /// Where the driving finger is while it drags: a single finger that has wandered past
    /// [`TAP_SLOP`] and has not long-pressed, or the mouse with its left button down that has
    /// wandered so. `None` for a tap in the making, a long press or two fingers.
    pub fn dragging(&self) -> Option<(i32, i32)> {
        let finger = self.finger.is_some() && self.drifted && !self.long_pressed && self.peak == 1;
        let mouse = self.finger.is_none() && self.left_held() && self.mouse_drifted;
        (finger || mouse).then_some(self.position)
    }

    /// Where the driving finger is, or the mouse with its left button down, from the moment it
    /// lands (a tap in the making included): the place a menu is read by. `None` for a long
    /// press, two fingers, or nothing down.
    pub fn touch_point(&self) -> Option<(i32, i32)> {
        self.touching().then_some(self.position)
    }

    /// Where the mouse is while it moves over the game with no button down. `None` for a finger
    /// or button down, or a mouse that is off the drawn game.
    pub fn hover_point(&self) -> Option<(i32, i32)> {
        (self.finger.is_none() && self.buttons == 0 && self.cursor_inside).then_some(self.position)
    }

    /// Makes the gesture under way no tap: lifting the finger or the left button after it
    /// slid from one menu row to another leaves the new row selected without pressing it.
    pub fn cancel_tap(&mut self) {
        self.drifted = true;
        self.mouse_drifted = true;
    }

    fn left_held(&self) -> bool {
        self.buttons & POINTER_LEFT != 0
    }

    /// A single finger that has not long-pressed is down, or the left button is.
    fn touching(&self) -> bool {
        if self.finger.is_some() {
            !self.long_pressed && self.peak == 1
        } else {
            self.left_held()
        }
    }

    /// Notes the mouse wandering past [`TAP_SLOP`] from where a button went down.
    fn note_mouse_drift(&mut self) {
        let far = |(x, y): (i32, i32)| {
            (self.position.0 - x).abs() > TAP_SLOP || (self.position.1 - y).abs() > TAP_SLOP
        };
        if self.mouse_down_at.is_some_and(far) {
            self.mouse_drifted = true;
        }
        if self.right_down_at.is_some_and(far) {
            self.right_drifted = true;
        }
    }

    /// The direction presses the driving finger's drag has made since the
    /// last call, oldest first: one for every `step` pixels of movement
    /// along the axis it moved most. The remainder carries over, so a long
    /// drag repeats, and one that turns a corner presses the new direction
    /// once it has gone `step` that way.
    ///
    /// Only a single finger that has not long-pressed swipes (a second
    /// finger is the two-finger tap, a long press a right click), or the
    /// mouse with its left button down. A host calls this after every move
    /// and ignores the result when swipes mean nothing, which also drops the
    /// drag.
    pub fn take_swipes(&mut self, step: i32) -> Vec<Swipe> {
        let mut swipes = Vec::new();
        if !self.touching() || step <= 0 {
            self.swipe_from = self.position;
            return swipes;
        }
        loop {
            let dx = self.position.0 - self.swipe_from.0;
            let dy = self.position.1 - self.swipe_from.1;
            if dx.abs().max(dy.abs()) < step {
                return swipes;
            }
            if dx.abs() >= dy.abs() {
                let sign = dx.signum();
                self.swipe_from.0 += sign * step;
                swipes.push(if sign > 0 { Swipe::Right } else { Swipe::Left });
            } else {
                let sign = dy.signum();
                self.swipe_from.1 += sign * step;
                swipes.push(if sign > 0 { Swipe::Down } else { Swipe::Up });
            }
        }
    }

    /// Forgets the travel the driving finger has made since the last swipe press: the next press
    /// is one `step` from where the finger is now. A host calls this while the finger is over
    /// something that is read by place and not by distance (a row of a menu), so the distance
    /// counts from where the finger leaves it.
    pub fn restart_swipes(&mut self) {
        self.swipe_from = self.position;
    }

    /// The finger driving the pointer, if any.
    pub fn finger(&self) -> Option<u64> {
        self.finger
    }

    /// Lets go of every button and finger, e.g. when the window loses focus
    /// and no release events will arrive. The position stays.
    pub fn release_all(&mut self) {
        self.buttons = 0;
        self.mouse_down_at = None;
        self.mouse_drifted = false;
        self.right_down_at = None;
        self.right_drifted = false;
        self.release_finger();
        self.fingers = [None; GESTURE_FINGERS];
        self.tap = None;
        self.apply();
        self.pointer.end_frame();
    }

    /// Notes a finger of the gesture landing at `position`.
    fn note_finger(&mut self, id: u64, position: (i32, i32)) {
        if self.fingers.iter().all(Option::is_none) {
            self.peak = 0;
            self.gesture_time = Duration::ZERO;
            self.drifted = false;
            self.cancelled = false;
        }
        if self.fingers.iter().flatten().any(|(known, _)| *known == id) {
            return;
        }
        match self.fingers.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => *slot = Some((id, position)),
            // More fingers than a tap has.
            None => self.peak = GESTURE_FINGERS + 1,
        }
        let down = self.fingers.iter().flatten().count();
        self.peak = self.peak.max(down);
    }

    /// Notes a finger of the gesture at `position`: past [`TAP_SLOP`] from
    /// where it landed, the gesture is a drag.
    fn note_drift(&mut self, id: u64, position: (i32, i32)) {
        let landed = self
            .fingers
            .iter()
            .flatten()
            .find(|(known, _)| *known == id);
        if let Some((_, (x, y))) = landed
            && ((position.0 - x).abs() > TAP_SLOP || (position.1 - y).abs() > TAP_SLOP)
        {
            self.drifted = true;
        }
    }

    /// Notes a finger of the gesture lifting; the last one makes the tap.
    fn end_finger(&mut self, id: u64) {
        let Some(slot) = self
            .fingers
            .iter_mut()
            .find(|slot| slot.is_some_and(|(known, _)| known == id))
        else {
            return;
        };
        *slot = None;
        if self.fingers.iter().any(Option::is_some) {
            return;
        }
        let still = !self.drifted && !self.cancelled && self.gesture_time < self.long_press_time();
        self.tap = match (still, self.peak) {
            (true, 1) => Some(Tap::One(self.position)),
            (true, 2) => Some(Tap::Two),
            _ => None,
        };
    }

    fn release_finger(&mut self) {
        self.finger = None;
        self.finger_down = Duration::ZERO;
        self.long_pressed = false;
    }

    /// The mouse the next tick sees ([`Pointer::mouse`]).
    pub fn mouse(&self) -> MouseState {
        self.pointer.mouse()
    }

    /// Call after a frame ran its ticks ([`Pointer::end_frame`]).
    pub fn end_frame(&mut self) {
        self.pointer.end_frame();
    }

    fn apply(&mut self) {
        let touch = match (self.finger, self.long_pressed) {
            (None, _) => 0,
            (Some(_), false) => POINTER_LEFT,
            (Some(_), true) => POINTER_RIGHT,
        };
        let inside = self.cursor_inside || self.finger.is_some();
        let before = self.pointer.mouse();
        self.pointer.set(self.position, self.buttons | touch);
        // A move counts when the pointer was over the game before and is now: one that comes
        // from or goes to the margin has no place to be measured from.
        if before.inside && inside {
            self.pointer
                .add_move(self.position.0 - before.x, self.position.1 - before.y);
        }
        self.pointer.set_inside(inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A 320 x 240 game drawn 3x in a 1280 x 720 window: 960 x 720, centred.
    fn pillarboxed() -> ViewRect {
        ViewRect::from_pixels(160, 0, 960, 720)
    }

    const SCREEN: (u32, u32) = (320, 240);
    /// A step in game pixels for the drags below.
    const SWIPE_STEP: i32 = 24;

    fn on_game(x: i32, y: i32) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    fn in_margin(x: i32, y: i32) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: false,
        })
    }

    #[test]
    fn the_corners_and_centre_of_the_view_map_to_the_game_screen() {
        let view = pillarboxed();
        let at = |x, y| view.logical((x, y), SCREEN);
        assert_eq!(at(160.0, 0.0), Some((0, 0)), "top-left pixel");
        assert_eq!(at(640.0, 360.0), Some((160, 120)), "centre");
        assert_eq!(at(1119.0, 719.0), Some((319, 239)), "bottom-right pixel");
        // One pixel past each edge of the view is one pixel past the screen.
        assert_eq!(at(1120.0, 720.0), Some((320, 240)));
        assert_eq!(at(159.0, -1.0), Some((-1, -1)));
        // Three window pixels are one game pixel; fractions fall below.
        assert_eq!(at(162.9, 2.9), Some((0, 0)));
        assert_eq!(at(163.0, 3.0), Some((1, 1)));
    }

    #[test]
    fn a_point_in_the_bars_is_held_to_the_edge_and_is_not_inside() {
        let view = pillarboxed();
        let map = |x, y| view.map((x, y), SCREEN).unwrap();
        let bar = map(10.0, 360.0);
        assert_eq!((bar.position, bar.inside), ((0, 120), false), "left bar");
        let bar = map(1270.0, 700.0);
        assert_eq!((bar.position, bar.inside), ((319, 233), false), "right bar");
        let on = map(160.0, 0.0);
        assert_eq!((on.position, on.inside), ((0, 0), true), "the corner");
        let past = map(1119.9, 719.9);
        assert_eq!((past.position, past.inside), ((319, 239), true));
        let beyond = map(1120.0, 720.0);
        assert_eq!((beyond.position, beyond.inside), ((319, 239), false));
        // A letterboxed window: bars above and below.
        let wide = ViewRect::from_pixels(0, 120, 640, 480);
        let above = wide.map((100.0, 60.0), (640, 480)).unwrap();
        assert_eq!((above.position, above.inside), ((100, 0), false));
    }

    #[test]
    fn odd_window_sizes_and_fractional_views_stay_inside_the_screen() {
        // 1001 x 777 window, a 4:3 view of 1000 x 750 plus a rounding margin.
        let view = ViewRect {
            left: 0.5,
            top: 13.5,
            width: 1000.0,
            height: 750.0,
        };
        let at = |x, y| view.map((x, y), (640, 480)).unwrap();
        assert_eq!(at(0.5, 13.5).position, (0, 0));
        assert_eq!(at(1000.4, 763.4).position, (639, 479));
        assert!(at(1000.4, 763.4).inside);
        assert!(!at(1000.6, 763.4).inside);
        // The middle of the window is the middle of the screen.
        assert_eq!(at(500.5, 388.5).position, (320, 240));
    }

    #[test]
    fn a_cropped_view_wider_than_the_window_maps_through_its_origin() {
        // A 2 x 2 window showing the middle of a 4 x 4 frame at 1x: the
        // view starts one pixel to the left of and above the window.
        let view = ViewRect::from_pixels(-1, -1, 4, 4);
        assert_eq!(view.logical((0.0, 0.0), (4, 4)), Some((1, 1)));
        assert_eq!(view.logical((1.0, 1.0), (4, 4)), Some((2, 2)));
    }

    #[test]
    fn a_hidpi_window_maps_in_physical_pixels() {
        // The window reports physical pixels for its size and the pointer
        // alike, so a 2x display is the same view twice as large.
        let one = ViewRect::from_pixels(160, 0, 960, 720);
        let two = ViewRect::from_pixels(320, 0, 1920, 1440);
        for (x, y) in [(160.0, 0.0), (640.0, 360.0), (1100.0, 700.0)] {
            assert_eq!(
                one.logical((x, y), SCREEN),
                two.logical((x * 2.0, y * 2.0), SCREEN)
            );
        }
    }

    #[test]
    fn a_view_with_no_area_or_a_point_that_is_not_a_number_maps_nowhere() {
        let empty = ViewRect::from_pixels(0, 0, 0, 0);
        assert_eq!(empty.logical((1.0, 1.0), SCREEN), None);
        assert_eq!(empty.map((1.0, 1.0), SCREEN), None);
        let view = pillarboxed();
        assert_eq!(view.logical((f64::NAN, 1.0), SCREEN), None);
        assert_eq!(view.logical((1.0, f64::INFINITY), SCREEN), None);
    }

    #[test]
    fn a_pointer_reports_its_position_and_buttons() {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.mouse(), MouseState::NONE);
        pointer.set((40, 50), POINTER_LEFT);
        let mouse = pointer.mouse();
        assert_eq!((mouse.x, mouse.y), (40, 50));
        assert_eq!(
            (mouse.left, mouse.right, mouse.middle),
            (true, false, false)
        );
        pointer.end_frame();
        pointer.set((41, 51), POINTER_RIGHT | POINTER_MIDDLE);
        let mouse = pointer.mouse();
        assert_eq!((mouse.left, mouse.right, mouse.middle), (false, true, true));
    }

    #[test]
    fn a_click_shorter_than_a_frame_is_still_seen_once() {
        let mut pointer = Pointer::default();
        pointer.set((8, 9), POINTER_LEFT);
        pointer.set((8, 9), 0);
        assert!(pointer.mouse().left, "the press is kept for one frame");
        pointer.end_frame();
        assert!(!pointer.mouse().left, "and only that one");
        // A button still held stays held after the frame.
        pointer.set((8, 9), POINTER_LEFT);
        pointer.end_frame();
        assert!(pointer.mouse().left);
    }

    #[test]
    fn a_mouse_click_on_the_game_is_a_press_then_a_release() {
        let mut input = PointerInput::new();
        input.cursor(on_game(10, 20));
        assert_eq!(
            input.mouse(),
            MouseState {
                x: 10,
                y: 20,
                inside: true,
                ..MouseState::NONE
            }
        );
        input.button(POINTER_LEFT, true, on_game(10, 20));
        assert!(input.mouse().left);
        input.end_frame();
        assert!(input.mouse().left, "held");
        input.button(POINTER_LEFT, false, on_game(10, 20));
        assert!(!input.mouse().left);
        input.button(POINTER_RIGHT, true, on_game(10, 20));
        input.button(POINTER_MIDDLE, true, on_game(10, 20));
        let mouse = input.mouse();
        assert_eq!((mouse.right, mouse.middle), (true, true));
    }

    #[test]
    fn a_click_that_starts_in_a_margin_never_reaches_the_game() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, in_margin(0, 120));
        assert!(!input.mouse().left, "no press from the bar");
        // Sliding onto the game with the button still down is not a click.
        input.cursor(on_game(5, 120));
        assert!(!input.mouse().left);
        assert_eq!(input.mouse().x, 5, "but the pointer follows");
        input.button(POINTER_LEFT, false, on_game(5, 120));
        assert!(!input.mouse().left);
        // The press was never seen, so the release left no latched click.
        assert_eq!(
            input.mouse(),
            MouseState {
                x: 5,
                y: 120,
                inside: true,
                ..MouseState::NONE
            }
        );
    }

    #[test]
    fn a_drag_off_the_game_keeps_its_button_and_the_edge_position() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(300, 100));
        input.end_frame();
        input.cursor(in_margin(319, 100));
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x, mouse.y), (true, 319, 100));
        // A release in the margin still lets go.
        input.button(POINTER_LEFT, false, in_margin(319, 100));
        assert!(!input.mouse().left);
    }

    #[test]
    fn a_button_with_no_usable_position_still_changes() {
        let mut input = PointerInput::new();
        input.cursor(on_game(7, 8));
        input.button(POINTER_LEFT, true, None);
        assert!(!input.mouse().left, "unknown where: not on the game");
        input.button(POINTER_LEFT, true, on_game(7, 8));
        input.button(POINTER_LEFT, false, None);
        input.end_frame();
        assert!(!input.mouse().left, "a release always lets go");
        assert_eq!((input.mouse().x, input.mouse().y), (7, 8));
    }

    #[test]
    fn the_first_finger_on_the_game_is_the_left_button() {
        let mut input = PointerInput::new();
        assert!(input.touch_start(7, on_game(100, 50)));
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x, mouse.y), (true, 100, 50));
        input.touch_move(7, on_game(110, 60));
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x, mouse.y), (true, 110, 60));
        input.touch_end(7);
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x, mouse.y), (true, 110, 60), "latched");
        input.end_frame();
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x, mouse.y), (false, 110, 60), "lifted");
    }

    #[test]
    fn a_tap_shorter_than_a_frame_still_clicks_once() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(20, 30));
        input.touch_end(1);
        assert!(input.mouse().left);
        input.end_frame();
        assert!(!input.mouse().left);
    }

    #[test]
    fn other_fingers_are_ignored_while_the_first_drives_the_pointer() {
        let mut input = PointerInput::new();
        assert!(input.touch_start(1, on_game(10, 10)));
        assert!(!input.touch_start(2, on_game(200, 200)), "a second finger");
        input.touch_move(2, on_game(210, 210));
        assert_eq!((input.mouse().x, input.mouse().y), (10, 10));
        input.touch_end(2);
        assert!(input.mouse().left, "lifting it changes nothing");
        // Lifting the first lets go, though the second is still down: it
        // does not take over.
        input.touch_start(3, on_game(1, 1));
        input.touch_end(1);
        input.end_frame();
        assert!(!input.mouse().left);
        input.touch_move(3, on_game(5, 5));
        assert!(!input.mouse().left);
        assert_eq!(input.finger(), None);
    }

    #[test]
    fn a_finger_that_lands_in_a_margin_does_not_drive_the_pointer() {
        let mut input = PointerInput::new();
        assert!(!input.touch_start(1, in_margin(0, 100)));
        assert!(!input.touch_start(2, None));
        assert_eq!(input.mouse(), MouseState::NONE);
        // The next finger on the game may.
        assert!(input.touch_start(3, on_game(4, 4)));
        // The same finger landing again keeps the pointer.
        assert!(input.touch_start(3, on_game(6, 6)));
        assert_eq!((input.mouse().x, input.mouse().y), (6, 6));
    }

    #[test]
    fn a_finger_that_slides_off_the_game_keeps_the_edge_position() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(318, 100));
        input.end_frame();
        input.touch_move(1, in_margin(319, 100));
        let mouse = input.mouse();
        assert_eq!((mouse.left, mouse.x), (true, 319));
    }

    /// What the game sees in one frame of `input`, which then ends it, as
    /// a frontend's tick does.
    fn frame(input: &mut PointerInput) -> MouseState {
        let seen = input.mouse();
        input.end_frame();
        seen
    }

    /// How often each button went down across `frames`: `(left, right)`.
    fn press_edges(frames: &[MouseState]) -> (usize, usize) {
        let edges = |button: fn(&MouseState) -> bool| {
            let mut was = false;
            frames
                .iter()
                .filter(|mouse| {
                    let edge = button(mouse) && !was;
                    was = button(mouse);
                    edge
                })
                .count()
        };
        (edges(|m| m.left), edges(|m| m.right))
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn a_tap_is_one_left_press_at_the_touched_pixel() {
        let mut input = PointerInput::new();
        let mut frames = vec![frame(&mut input)];
        input.touch_start(1, on_game(40, 60));
        frames.push(frame(&mut input));
        input.advance(MS(80));
        input.touch_end(1);
        frames.push(frame(&mut input));
        frames.push(frame(&mut input));
        assert_eq!(press_edges(&frames), (1, 0));
        assert_eq!((frames[1].x, frames[1].y), (40, 60));
        assert!(!frames[3].left, "lifted");
    }

    #[test]
    fn a_touch_held_for_the_long_press_is_one_right_press() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(40, 60));
        let mut frames = vec![frame(&mut input)];
        input.advance(LONG_PRESS - MS(1));
        frames.push(frame(&mut input));
        assert_eq!(press_edges(&frames), (1, 0), "not yet");
        input.advance(MS(1));
        frames.push(frame(&mut input));
        frames.push(frame(&mut input));
        assert_eq!(press_edges(&frames), (1, 1));
        assert!(frames[2].right && !frames[2].left, "the touch turned right");
        input.touch_end(1);
        frames.push(frame(&mut input));
        assert!(!frames[4].right && !frames[4].left);
        assert_eq!(press_edges(&frames), (1, 1));
    }

    #[test]
    fn with_the_conversion_off_a_resting_touch_stays_the_left_button() {
        let mut input = PointerInput::new();
        input.set_touch_conversion(false);
        input.touch_start(1, on_game(40, 60));
        input.advance(LONG_PRESS * 3);
        let mouse = frame(&mut input);
        assert!(mouse.left && !mouse.right, "no right click, however long");
        // The game turns it back on: a rested touch converts at the next tick.
        input.set_touch_conversion(true);
        input.advance(MS(1));
        let mouse = frame(&mut input);
        assert!(mouse.right && !mouse.left, "right again");
    }

    #[test]
    fn the_mouse_reports_its_moves_and_whether_it_is_over_the_game() {
        let mut input = PointerInput::new();
        assert!(!input.mouse().inside, "no mouse seen yet");
        // Entering the game moves from nowhere: no delta, then the moves add up.
        input.cursor(on_game(10, 20));
        let seen = frame(&mut input);
        assert_eq!((seen.inside, seen.dx, seen.dy), (true, 0, 0));
        input.cursor(on_game(15, 18));
        input.cursor(on_game(25, 30));
        let seen = frame(&mut input);
        assert_eq!((seen.x, seen.y, seen.dx, seen.dy), (25, 30, 15, 10));
        let seen = frame(&mut input);
        assert_eq!((seen.dx, seen.dy), (0, 0), "seen once");
        // In the margin of the window the pointer is not over the game; coming back
        // starts no jump.
        input.cursor(in_margin(400, 400));
        assert!(!input.mouse().inside);
        input.cursor(None);
        assert!(!input.mouse().inside);
        input.cursor(on_game(30, 30));
        let seen = frame(&mut input);
        assert_eq!((seen.inside, seen.dx, seen.dy), (true, 0, 0));
        // A finger is over the game as well.
        input.cursor(None);
        input.touch_start(1, on_game(40, 60));
        assert!(input.mouse().inside);
    }

    #[test]
    fn wheel_notches_reach_one_frame_and_add_up() {
        let mut input = PointerInput::new();
        input.add_wheel(1);
        input.add_wheel(2);
        assert_eq!(frame(&mut input).wheel, 3);
        assert_eq!(frame(&mut input).wheel, 0, "seen once");
        input.add_wheel(-1);
        input.touch_start(1, on_game(5, 5));
        assert_eq!(input.mouse().wheel, -1, "a pointer move keeps them");
        let mut pointer = Pointer::default();
        pointer.add_wheel(i32::MAX);
        pointer.add_wheel(1);
        assert_eq!(pointer.mouse().wheel, i32::MAX, "saturates");
    }

    #[test]
    fn a_custom_long_press_time_moves_the_threshold_and_is_held_to_the_range() {
        let mut input = PointerInput::new();
        assert_eq!(input.long_press_ms(), 500);
        input.set_long_press_ms(1200);
        assert_eq!(input.long_press_ms(), 1200);
        input.touch_start(1, on_game(40, 60));
        let mut frames = vec![frame(&mut input)];
        input.advance(MS(1199));
        frames.push(frame(&mut input));
        assert_eq!(press_edges(&frames), (1, 0), "500 ms no longer turns it");
        input.advance(MS(1));
        frames.push(frame(&mut input));
        frames.push(frame(&mut input));
        assert_eq!(press_edges(&frames), (1, 1));
        input.set_long_press_ms(10);
        assert_eq!(input.long_press_ms(), 200);
        input.set_long_press_ms(99_999);
        assert_eq!(input.long_press_ms(), 2000);
    }

    #[test]
    fn a_tap_must_be_shorter_than_the_custom_long_press_time() {
        let mut input = PointerInput::new();
        input.set_long_press_ms(1000);
        input.touch_start(1, on_game(5, 5));
        input.advance(MS(700));
        input.touch_end(1);
        assert_eq!(input.take_tap(), Some(Tap::One((5, 5))));
        let mut input = PointerInput::new();
        input.set_long_press_ms(200);
        input.touch_start(1, on_game(5, 5));
        input.advance(MS(300));
        input.touch_end(1);
        assert_eq!(input.take_tap(), None, "held past the shorter time");
    }

    #[test]
    fn an_extended_frame_maps_the_margins_to_positions_outside_the_game_screen() {
        // A 320 x 240 game in the middle of a 533 x 240 scene, drawn twice as large.
        let view = ViewRect::from_pixels(0, 0, 1066, 480);
        let map = |x, y| view.map_extended((x, y), (533, 240), (320, 240)).unwrap();
        // The scene's left edge is 106 columns left of the game's.
        assert_eq!(map(0.0, 0.0).position, (-106, 0));
        assert!(map(0.0, 0.0).inside);
        // The game's own corner is where the middle starts.
        assert_eq!(map(212.0, 0.0).position, (0, 0));
        assert_eq!(map(212.0 + 640.0 - 1.0, 479.0).position, (319, 239));
        // The right margin is past the game's width.
        assert_eq!(map(1065.0, 100.0).position, (426, 50));
        // Beyond the frame: held to the scene, not inside.
        let outside = map(-20.0, 600.0);
        assert_eq!(outside.position, (-106, 239));
        assert!(!outside.inside);
        // A scene that is the screen maps as `map` does.
        let plain = ViewRect::from_pixels(10, 5, 640, 480);
        assert_eq!(
            plain.map_extended((330.0, 245.0), (320, 240), (320, 240)),
            plain.map((330.0, 245.0), (320, 240))
        );
        assert_eq!(view.map_extended((1.0, 1.0), (0, 0), (320, 240)), None);
    }

    #[test]
    fn a_touch_lifted_before_the_long_press_never_turns_right() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(5, 5));
        input.advance(MS(300));
        input.touch_end(1);
        input.advance(MS(300));
        input.touch_start(1, on_game(5, 5));
        input.advance(MS(300));
        let frames = [frame(&mut input), frame(&mut input)];
        assert_eq!(press_edges(&frames), (1, 0), "the clock restarted");
        assert!(!frames[0].right);
    }

    fn drag_to(input: &mut PointerInput, points: &[(i32, i32)]) -> Vec<Swipe> {
        let mut swipes = Vec::new();
        for &(x, y) in points {
            input.touch_move(1, on_game(x, y));
            swipes.extend(input.take_swipes(SWIPE_STEP));
        }
        swipes
    }

    #[test]
    fn a_drag_presses_once_per_step_along_its_dominant_axis() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        // Under a step: nothing. Then a step down, a little right.
        assert_eq!(drag_to(&mut input, &[(105, 120)]), []);
        assert_eq!(drag_to(&mut input, &[(110, 124)]), [Swipe::Down]);
        // Back up two and a half steps: two presses, half a step kept.
        assert_eq!(
            drag_to(&mut input, &[(110, 76), (110, 64)]),
            [Swipe::Up, Swipe::Up]
        );
    }

    #[test]
    fn the_remainder_of_a_drag_carries_over() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        // 20 + 20 pixels right: no press at 20, one at 40 (step 24), and
        // 16 pixels are left over.
        assert_eq!(drag_to(&mut input, &[(120, 100)]), []);
        assert_eq!(drag_to(&mut input, &[(140, 100)]), [Swipe::Right]);
        assert_eq!(drag_to(&mut input, &[(147, 100)]), []);
        assert_eq!(drag_to(&mut input, &[(148, 100)]), [Swipe::Right]);
        // One long move is the same presses as many small ones.
        assert_eq!(
            drag_to(&mut input, &[(100, 100)]),
            [Swipe::Left, Swipe::Left]
        );
    }

    #[test]
    fn a_drag_that_turns_a_corner_presses_the_new_direction_after_a_step() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        assert_eq!(drag_to(&mut input, &[(124, 100)]), [Swipe::Right]);
        assert_eq!(drag_to(&mut input, &[(124, 110)]), []);
        assert_eq!(drag_to(&mut input, &[(124, 124)]), [Swipe::Down]);
    }

    #[test]
    fn a_tap_makes_no_swipe() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        // The slop of a tap is under a step: a tap never presses a direction.
        let edge = (100 + TAP_SLOP, 100 - TAP_SLOP);
        assert_eq!(drag_to(&mut input, &[edge]), []);
        input.touch_end(1);
        assert_eq!(input.take_tap(), Some(Tap::One(edge)));
        // A drag past the slop is no tap, and a step of it is a press.
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        assert_eq!(
            drag_to(&mut input, &[(100 + SWIPE_STEP, 100)]),
            [Swipe::Right]
        );
        input.touch_end(1);
        assert_eq!(input.take_tap(), None);
    }

    #[test]
    fn a_long_press_and_a_second_finger_make_no_swipe() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        input.advance(LONG_PRESS);
        assert_eq!(drag_to(&mut input, &[(200, 100)]), []);
        // Two fingers together are the two-finger tap, not a drag.
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        input.touch_start(2, on_game(140, 100));
        assert_eq!(drag_to(&mut input, &[(200, 100)]), []);
        // A mouse that moves with no button down is no drag either.
        let mut input = PointerInput::new();
        input.cursor(on_game(100, 100));
        input.cursor(on_game(200, 100));
        assert_eq!(input.take_swipes(SWIPE_STEP), []);
        // Nor is a right-button drag.
        let mut input = PointerInput::new();
        input.button(POINTER_RIGHT, true, on_game(100, 100));
        input.cursor(on_game(200, 100));
        assert_eq!(input.take_swipes(SWIPE_STEP), []);
        assert_eq!(input.dragging(), None);
    }

    #[test]
    fn a_left_mouse_drag_swipes_like_a_finger() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(100, 100));
        input.cursor(on_game(150, 100));
        assert_eq!(
            input.take_swipes(SWIPE_STEP),
            [Swipe::Right, Swipe::Right],
            "50 px is two 24 px steps"
        );
        input.cursor(on_game(150, 160));
        assert_eq!(input.take_swipes(SWIPE_STEP), [Swipe::Down, Swipe::Down]);
        input.button(POINTER_LEFT, false, on_game(150, 160));
        input.cursor(on_game(250, 160));
        assert_eq!(input.take_swipes(SWIPE_STEP), [], "released: no drag");
    }

    #[test]
    fn a_drag_nobody_asked_about_is_dropped() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        input.touch_move(1, on_game(190, 100));
        // A host that has no use for swipes still calls it: a script screen
        // that opens later does not get the old drag.
        assert_eq!(input.take_swipes(0), []);
        assert_eq!(input.take_swipes(SWIPE_STEP), []);
        assert_eq!(drag_to(&mut input, &[(214, 100)]), [Swipe::Right]);
    }

    #[test]
    fn a_drag_after_the_long_press_fires_nothing_more() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(10, 10));
        let mut frames = vec![frame(&mut input)];
        input.touch_move(1, on_game(20, 25));
        input.advance(LONG_PRESS);
        frames.push(frame(&mut input));
        // The right click is made where the finger is.
        assert_eq!((frames[1].x, frames[1].y, frames[1].right), (20, 25, true));
        for (x, y) in [(30, 40), (60, 90), (100, 20)] {
            input.touch_move(1, on_game(x, y));
            input.advance(MS(100));
            frames.push(frame(&mut input));
        }
        assert_eq!(press_edges(&frames), (1, 1));
        assert!(frames[1..].iter().all(|mouse| mouse.right && !mouse.left));
        assert_eq!(
            (frames[4].x, frames[4].y),
            (100, 20),
            "the position follows"
        );
    }

    #[test]
    fn a_tap_in_the_letterbox_is_no_click() {
        let mut input = PointerInput::new();
        assert!(!input.touch_start(1, in_margin(0, 100)));
        input.advance(LONG_PRESS * 2);
        let frames = [frame(&mut input), frame(&mut input)];
        assert_eq!(press_edges(&frames), (0, 0));
        assert_eq!(input.mouse(), MouseState::NONE);
    }

    #[test]
    fn time_without_a_finger_or_with_a_second_finger_does_not_press() {
        let mut input = PointerInput::new();
        input.advance(LONG_PRESS * 2);
        input.touch_start(1, on_game(1, 1));
        input.touch_end(1);
        input.end_frame();
        input.touch_start(2, on_game(2, 2));
        input.advance(MS(400));
        input.touch_start(3, on_game(3, 3));
        input.advance(MS(99));
        assert!(!input.mouse().right, "the clock is the first finger's");
    }

    #[test]
    fn a_finger_lifted_soon_and_still_is_one_tap_where_it_lifted() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(40, 60));
        input.advance(MS(120));
        input.touch_move(1, on_game(44, 63));
        input.touch_end(1);
        assert_eq!(input.take_tap(), Some(Tap::One((44, 63))));
        assert_eq!(input.take_tap(), None, "taken once");
    }

    #[test]
    fn a_long_press_a_drag_a_cancel_or_a_letterbox_touch_is_no_tap() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(40, 60));
        input.advance(LONG_PRESS);
        input.touch_end(1);
        assert_eq!(input.take_tap(), None, "long press");

        input.touch_start(1, on_game(40, 60));
        input.touch_move(1, on_game(40 + TAP_SLOP + 1, 60));
        input.touch_end(1);
        assert_eq!(input.take_tap(), None, "dragged");

        input.touch_start(1, on_game(40, 60));
        input.touch_move(1, on_game(40 + TAP_SLOP, 60 - TAP_SLOP));
        input.touch_end(1);
        assert_eq!(
            input.take_tap(),
            Some(Tap::One((60, 40))),
            "within the slop"
        );

        input.touch_start(1, on_game(40, 60));
        input.touch_cancel(1);
        assert_eq!(input.take_tap(), None, "taken over by the system");

        input.touch_start(1, in_margin(0, 60));
        input.touch_end(1);
        assert_eq!(input.take_tap(), None, "in the letterbox");
        input.release_all();
        assert_eq!(input.take_tap(), None);
    }

    #[test]
    fn two_fingers_down_together_and_lifted_soon_are_a_two_finger_tap() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(40, 60));
        input.advance(MS(30));
        input.touch_start(2, on_game(200, 100));
        input.advance(MS(60));
        input.touch_end(1);
        assert_eq!(input.take_tap(), None, "one is still down");
        input.touch_end(2);
        assert_eq!(input.take_tap(), Some(Tap::Two));
        // Two fingers resting, dragging, or a third are no tap.
        input.touch_start(1, on_game(40, 60));
        input.touch_start(2, on_game(200, 100));
        input.advance(LONG_PRESS);
        input.touch_end(1);
        input.touch_end(2);
        assert_eq!(input.take_tap(), None, "resting");
        input.touch_start(1, on_game(40, 60));
        input.touch_start(2, on_game(200, 100));
        input.touch_move(2, on_game(200, 100 + TAP_SLOP + 1));
        input.touch_end(1);
        input.touch_end(2);
        assert_eq!(input.take_tap(), None, "dragged");
        for id in 1..=3 {
            input.touch_start(id, on_game(40 + 30 * i32::try_from(id).unwrap(), 60));
        }
        for id in 1..=3 {
            input.touch_end(id);
        }
        assert_eq!(input.take_tap(), None, "three fingers are the HUD's");
    }

    #[test]
    fn a_second_finger_does_not_take_the_pointer_from_the_first() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(40, 60));
        input.touch_start(2, on_game(200, 100));
        assert_eq!((input.mouse().x, input.mouse().y), (40, 60));
        assert_eq!(input.finger(), Some(1));
    }

    #[test]
    fn a_stationary_left_click_makes_a_tap() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(5, 5));
        assert_eq!(input.take_tap(), None, "nothing until it lifts");
        input.button(POINTER_LEFT, false, on_game(5, 5));
        assert_eq!(input.take_tap(), Some(Tap::One((5, 5))));
        assert_eq!(input.take_tap(), None, "once");
        // A little jitter inside the slop is still a click, made where it lifted.
        input.button(POINTER_LEFT, true, on_game(50, 50));
        input.cursor(on_game(50 + TAP_SLOP, 50));
        input.button(POINTER_LEFT, false, on_game(50 + TAP_SLOP, 50));
        assert_eq!(input.take_tap(), Some(Tap::One((50 + TAP_SLOP, 50))));
    }

    #[test]
    fn a_stationary_right_click_makes_a_two_finger_tap() {
        let mut input = PointerInput::new();
        input.button(POINTER_RIGHT, true, on_game(5, 5));
        input.button(POINTER_RIGHT, false, on_game(5, 5));
        assert_eq!(input.take_tap(), Some(Tap::Two));
        input.button(POINTER_RIGHT, true, on_game(5, 5));
        input.cursor(on_game(5 + TAP_SLOP + 1, 5));
        input.button(POINTER_RIGHT, false, on_game(5 + TAP_SLOP + 1, 5));
        assert_eq!(input.take_tap(), None, "a drag is no click");
        // The middle button makes none.
        input.button(POINTER_MIDDLE, true, on_game(5, 5));
        input.button(POINTER_MIDDLE, false, on_game(5, 5));
        assert_eq!(input.take_tap(), None);
    }

    #[test]
    fn a_click_that_starts_in_a_margin_or_drags_or_is_cancelled_makes_no_tap() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, in_margin(0, 5));
        input.cursor(on_game(1, 5));
        input.button(POINTER_LEFT, false, on_game(1, 5));
        assert_eq!(input.take_tap(), None, "pressed in the margin");
        input.button(POINTER_LEFT, true, on_game(100, 100));
        input.cursor(on_game(100 + TAP_SLOP + 1, 100));
        input.button(POINTER_LEFT, false, on_game(100 + TAP_SLOP + 1, 100));
        assert_eq!(input.take_tap(), None, "dragged");
        input.button(POINTER_LEFT, true, on_game(100, 100));
        input.cancel_tap();
        input.button(POINTER_LEFT, false, on_game(100, 100));
        assert_eq!(input.take_tap(), None, "cancelled by the host");
        // A mouse click while a finger drives the pointer is the finger's.
        input.touch_start(1, on_game(10, 10));
        input.button(POINTER_LEFT, true, on_game(100, 100));
        input.button(POINTER_LEFT, false, on_game(100, 100));
        assert_eq!(input.take_tap(), None);
        // Focus lost with the button down: no phantom click afterwards.
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(9, 9));
        input.release_all();
        input.button(POINTER_LEFT, false, on_game(9, 9));
        assert_eq!(input.take_tap(), None);
    }

    #[test]
    fn a_mouse_over_the_game_hovers_until_a_button_or_finger_goes_down() {
        let mut input = PointerInput::new();
        assert_eq!(input.hover_point(), None, "no mouse seen yet");
        input.cursor(on_game(30, 40));
        assert_eq!(input.hover_point(), Some((30, 40)));
        assert_eq!(input.touch_point(), None);
        assert_eq!(input.dragging(), None);
        input.cursor(in_margin(0, 40));
        assert_eq!(input.hover_point(), None, "off the drawn game");
        input.cursor(on_game(60, 70));
        input.button(POINTER_LEFT, true, on_game(60, 70));
        assert_eq!(input.hover_point(), None, "a button is down");
        assert_eq!(
            input.touch_point(),
            Some((60, 70)),
            "from the moment it lands"
        );
        assert_eq!(input.dragging(), None, "a click in the making");
        input.button(POINTER_LEFT, false, on_game(60, 70));
        assert_eq!(input.hover_point(), Some((60, 70)));
        assert_eq!(input.touch_point(), None);
        input.touch_start(1, on_game(5, 5));
        assert_eq!(input.hover_point(), None, "a finger is down");
        assert_eq!(input.touch_point(), Some((5, 5)));
    }

    #[test]
    fn a_left_mouse_drag_past_the_slop_is_dragging() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(100, 100));
        input.cursor(on_game(100 + TAP_SLOP, 100));
        assert_eq!(input.dragging(), None, "still a click in the making");
        input.cursor(on_game(100 + TAP_SLOP + 4, 100));
        assert_eq!(input.dragging(), Some((100 + TAP_SLOP + 4, 100)));
        input.button(POINTER_LEFT, false, on_game(100 + TAP_SLOP + 4, 100));
        assert_eq!(input.dragging(), None);
        assert_eq!(input.take_tap(), None);
        input.button(POINTER_LEFT, true, on_game(10, 10));
        assert_eq!(input.dragging(), None, "a new press starts afresh");
    }

    #[test]
    fn a_touch_point_follows_a_finger_until_it_long_presses_or_a_second_lands() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(10, 10));
        assert_eq!(input.touch_point(), Some((10, 10)));
        input.touch_start(2, on_game(50, 50));
        assert_eq!(input.touch_point(), None, "two fingers");
        input.touch_end(2);
        input.touch_end(1);
        input.touch_start(3, on_game(20, 20));
        input.advance(LONG_PRESS);
        assert_eq!(input.touch_point(), None, "a long press");
        input.touch_end(3);
        input.touch_start(4, on_game(30, 30));
        input.cancel_tap();
        input.touch_end(4);
        assert_eq!(input.take_tap(), None, "cancelled by the host");
    }

    #[test]
    fn releasing_everything_lets_go_without_a_phantom_click() {
        let mut input = PointerInput::new();
        input.button(POINTER_LEFT, true, on_game(9, 9));
        input.touch_start(4, on_game(9, 9));
        input.release_all();
        assert_eq!(
            input.mouse(),
            MouseState {
                x: 9,
                y: 9,
                ..MouseState::NONE
            }
        );
        assert_eq!(input.finger(), None);
        // The mouse and a finger hold the left button together.
        input.button(POINTER_LEFT, true, on_game(9, 9));
        input.touch_start(4, on_game(9, 9));
        input.button(POINTER_LEFT, false, on_game(9, 9));
        input.end_frame();
        assert!(input.mouse().left, "the finger still holds it");
    }

    /// A phone: `pixels_per_mm` window pixels to the millimetre, a game of `screen` pixels drawn
    /// `view_width` window pixels wide (the height keeps the shape).
    fn phone(pixels_per_mm: f32, screen: (u32, u32), view_width: u32) -> PointerInput {
        let mut input = PointerInput::new();
        input.set_pixels_per_mm(pixels_per_mm);
        let view_height = view_width * screen.1 / screen.0;
        input.set_view(
            &ViewRect::from_pixels(0, 0, view_width, view_height),
            screen,
        );
        input
    }

    /// The presses a straight drag to the right of `mm` millimetres makes, in moves of 5 game
    /// pixels, as a host reads them.
    fn presses_for(
        input: &mut PointerInput,
        screen: (u32, u32),
        view_width: u32,
        mm: f64,
    ) -> usize {
        let per_game = f64::from(view_width) / f64::from(screen.0);
        let per_mm = f64::from(input.pixels_per_mm_milli) / 1000.0;
        #[allow(clippy::cast_possible_truncation)]
        let total = (mm * per_mm / per_game).round() as i32;
        input.touch_start(1, on_game(20, 20));
        let mut presses = 0;
        let mut moved = 0;
        while moved < total {
            moved = (moved + 5).min(total);
            input.touch_move(1, on_game(20 + moved, 20));
            presses += input.take_swipes(input.swipe_step()).len();
        }
        presses
    }

    #[test]
    fn a_swipe_step_is_eight_millimetres_whatever_the_density_and_the_game_size() {
        // 420 dpi (16.5 px/mm), a 320 x 240 game drawn 1080 wide: 3.375 window pixels a game pixel.
        assert_eq!(phone(16.5, (320, 240), 1080).swipe_step(), 39);
        // 305 dpi (12 px/mm), a 640 x 480 game drawn 1440 wide: 2.25 window pixels a game pixel.
        assert_eq!(phone(12.0, (640, 480), 1440).swipe_step(), 43);
        // Nothing told: the CSS pixel's size, 96 dpi, and the window the size of the game.
        assert_eq!(PointerInput::new().swipe_step(), 30);
    }

    #[test]
    fn the_same_physical_drag_presses_the_same_count_on_two_densities_and_two_resolutions() {
        // 44 mm is five steps and a half.
        let mut small = phone(16.5, (320, 240), 1080);
        assert_eq!(presses_for(&mut small, (320, 240), 1080, 44.0), 5);
        let mut large = phone(12.0, (640, 480), 1440);
        assert_eq!(presses_for(&mut large, (640, 480), 1440, 44.0), 5);
        // And 28 mm is three and a half.
        let mut small = phone(16.5, (320, 240), 1080);
        assert_eq!(presses_for(&mut small, (320, 240), 1080, 28.0), 3);
        let mut large = phone(12.0, (640, 480), 1440);
        assert_eq!(presses_for(&mut large, (640, 480), 1440, 28.0), 3);
    }

    #[test]
    fn the_part_of_a_step_a_move_left_over_carries_to_the_next_move() {
        let mut input = phone(16.5, (320, 240), 1080);
        assert_eq!(input.swipe_step(), 39);
        input.touch_start(1, on_game(20, 20));
        let mut press = |x: i32| {
            input.touch_move(1, on_game(x, 20));
            input.take_swipes(39)
        };
        // 100 pixels are two steps and 22 over; 17 more complete the third.
        assert_eq!(press(60), [Swipe::Right]);
        assert_eq!(press(120), [Swipe::Right]);
        assert_eq!(press(136), []);
        assert_eq!(press(137), [Swipe::Right]);
    }

    #[test]
    fn a_swipe_step_is_never_under_a_taps_wander() {
        // A low density and a big game on a small view: 8 mm would be 8 game pixels.
        assert_eq!(phone(1.0, (320, 240), 320).swipe_step(), TAP_SLOP + 1);
    }

    #[test]
    fn a_density_that_is_not_a_number_above_zero_is_ignored() {
        let mut input = PointerInput::new();
        for bad in [0.0, -3.0, f32::NAN, f32::INFINITY] {
            input.set_pixels_per_mm(bad);
            assert_eq!(input.swipe_step(), 30, "{bad}");
        }
    }

    #[test]
    fn a_finger_is_dragging_once_it_has_wandered_past_a_taps_slop() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        assert_eq!(input.dragging(), None);
        input.touch_move(1, on_game(100 + TAP_SLOP, 100));
        assert_eq!(input.dragging(), None, "still a tap in the making");
        input.touch_move(1, on_game(100 + TAP_SLOP + 4, 100));
        assert_eq!(input.dragging(), Some((100 + TAP_SLOP + 4, 100)));
        input.touch_end(1);
        assert_eq!(input.dragging(), None);
        // Two fingers and a long press are no drag.
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        input.touch_start(2, on_game(140, 100));
        input.touch_move(1, on_game(200, 100));
        assert_eq!(input.dragging(), None);
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 100));
        input.advance(LONG_PRESS);
        input.touch_move(1, on_game(200, 100));
        assert_eq!(input.dragging(), None);
    }
    /// A finger moved one `px` per frame for `frames` 60 Hz frames, the way a front end feeds it:
    /// a move, then the frame's time.
    fn drag_right(input: &mut PointerInput, from: i32, px: i32, frames: i32) {
        for frame in 1..=frames {
            input.touch_move(1, on_game(from + px * frame, 100));
            input.advance(Duration::from_micros(16_700));
        }
    }

    #[test]
    fn a_drag_that_lasts_past_the_long_press_time_keeps_dragging_and_swiping() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(0, 100));
        drag_right(&mut input, 0, 2, 120);
        assert!(input.dragging().is_some(), "2 s of drag is still a drag");
        assert!(!input.mouse().right, "a moving finger is no right click");
        let swipes = input.take_swipes(24);
        assert_eq!(
            swipes,
            vec![Swipe::Right; 10],
            "240 px of travel, 24 px a press"
        );
    }

    #[test]
    fn a_slow_drag_whose_first_step_takes_over_half_a_second_still_presses() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(0, 100));
        // 1 px a frame: the 48 px step takes 0.8 s.
        drag_right(&mut input, 0, 1, 60);
        assert_eq!(input.take_swipes(48), vec![Swipe::Right]);
    }

    #[test]
    fn a_drift_cancels_the_long_press_for_the_whole_gesture() {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(0, 100));
        input.touch_move(1, on_game(TAP_SLOP + 1, 100));
        input.advance(LONG_PRESS * 3);
        input.touch_move(1, on_game(0, 100));
        input.advance(LONG_PRESS * 3);
        assert!(
            !input.mouse().right,
            "back on the landing point, still no long press"
        );
        input.touch_end(1);
        // The next gesture starts clean: a still finger long-presses again.
        input.touch_start(1, on_game(0, 100));
        input.advance(LONG_PRESS);
        assert!(input.mouse().right);
    }
}
