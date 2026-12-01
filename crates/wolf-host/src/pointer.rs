//! The pointer of a frontend as the game's mouse ([`MouseState`]): where the
//! game's screen sits in the window ([`ViewRect`]), which finger or button
//! drives the pointer ([`PointerInput`]), and a press that is kept for the
//! frame that follows it ([`Pointer`]).
//!
//! Nothing here knows winit, a canvas or Android: the frontend gives pixel
//! positions of its window (or canvas) and the rectangle its presenter drew
//! the game into.

use std::time::Duration;

use crate::settings::{SWIPE_STEP_MAX_MM, SWIPE_STEP_MIN_MM};
use wolf_core::MouseState;

/// `PointerEvent.buttons` bits, which the frontends use for their buttons
/// too.
pub const POINTER_LEFT: u16 = 1;
/// `PointerEvent.buttons` bit of the right button.
pub const POINTER_RIGHT: u16 = 2;
/// `PointerEvent.buttons` bit of the middle button.
pub const POINTER_MIDDLE: u16 = 4;

/// Where the game's screen is drawn in a window or canvas, in the window's
/// pixels. The rectangle may reach past the window (a presenter that crops).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewRect {
    /// The left edge, in window pixels.
    pub left: f64,
    /// The top edge, in window pixels.
    pub top: f64,
    /// The width, in window pixels.
    pub width: f64,
    /// The height, in window pixels.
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
    /// The buttons that went down since the last frame ran, and in `inside` whether a tap
    /// that has already lifted clicked the game since then.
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
            inside: held.inside || pressed.inside,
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

/// How far, in millimetres on the device, a finger may wander and still be a tap
/// ([`PointerInput::tap_slop`]), so a tap is as forgiving at every game resolution. A host
/// default.
pub const TAP_SLOP_MM: f32 = 4.0;

/// The least a tap may wander, in game pixels, however few of them [`TAP_SLOP_MM`] covers (a
/// small game drawn large, or a mouse). A host default.
pub const TAP_SLOP: i32 = 20;

/// How far, in millimetres on the device, a finger drags for one swipe press
/// ([`PointerInput::swipe_step`]). An `EASYWolf` host default, the same on every
/// phone and for every game resolution: about the height of a menu row held on
/// a phone. The player's "Swipe Sensitivity" setting changes it
/// ([`PointerInput::set_swipe_step_mm`]).
pub const SWIPE_STEP_MM: f32 = 8.0;

/// Window pixels per millimetre assumed until a front end says
/// ([`PointerInput::set_pixels_per_mm`]): a 96 dpi screen.
pub const DEFAULT_PIXELS_PER_MM: f32 = 96.0 / 25.4;

/// Fingers a gesture tracks; more than that is no tap and no gesture.
const GESTURE_FINGERS: usize = 3;

/// A finger of the gesture under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GestureFinger {
    id: u64,
    /// Where it landed.
    landed: (i32, i32),
    /// Where it is now.
    at: (i32, i32),
    /// It landed in a margin around the drawn game: it never drives the pointer.
    margin: bool,
}

/// A touch that was lifted soon and stayed put, which a host may read as a
/// press of its own ([`PointerInput::take_tap`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// One finger, lifted at this pixel of the game's screen.
    One((i32, i32)),
    /// Two fingers together, on the game or in the margins around it.
    Two,
    /// One finger that landed in a margin around the drawn game (a letterbox or pillarbox bar).
    /// It holds no position: it names no pixel of the game.
    Margin,
}

/// One press of a direction key a drag made ([`PointerInput::take_swipes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swipe {
    /// An Up key press.
    Up,
    /// A Down key press.
    Down,
    /// A Left key press.
    Left,
    /// A Right key press.
    Right,
}

/// A mouse and fingers driving one [`Pointer`].
///
/// The mouse's left button is a finger of its own for the host's
/// conveniences: lifted without having wandered past [`Self::tap_slop`] it makes a
/// [`Tap::One`] (the right button a [`Tap::Two`]), held and moved it drags
/// ([`Self::dragging`], [`Self::take_swipes`]), and moving it with no button
/// down hovers ([`Self::hover_point`]). A game that polls the mouse itself
/// reads [`Self::mouse`] either way.
///
/// A button or finger clicks only if it went down on the drawn game
/// ([`MappedPoint::inside`]): a press in a margin never becomes a click,
/// even if the pointer slides onto the game while it is held. A button held
/// on the game keeps its click when the pointer leaves it, so a drag is not
/// cut off; the position stays at the nearest edge pixel.
///
/// A finger in a margin never drives the pointer, but it is a finger of the gestures: alone it
/// makes a [`Tap::Margin`], and it counts toward the two-finger tap, the two-finger wheel drag
/// and the three-finger swipe down ([`Self::touch_move`]). So that a hand holding the device
/// does not get in the way, it takes no part when it lands while the driving finger has
/// already dragged or rested for the long press time, and one left resting that long on its
/// own is forgotten when the next finger lands.
///
/// The first finger that goes down on the game drives the pointer. By default
/// it is the left button itself, pressed when the finger lands and held until
/// it lifts. With [`Self::set_touch_hover`] on (and the touch conversion on),
/// it hovers instead: it moves the pointer with no button down, and lifting it
/// as a clean tap is a left click seen for one frame. A
/// finger that stays down and still for [`LONG_PRESS`]
/// ([`Self::advance`]) turns into the right button instead, once: a left
/// button it holds lets go, the right one goes down where the finger is, and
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
    /// A finger hovers before it clicks ([`Self::set_touch_hover`]); off by default.
    touch_hover: bool,
    /// How long a still touch must last to be a long press, when the player has changed it
    /// ([`Self::set_long_press_ms`]); [`LONG_PRESS`] while `None`.
    long_press: Option<Duration>,
    /// The drag of one swipe press in thousandths of a millimetre, when the player has changed
    /// it ([`Self::set_swipe_step_mm`]); [`SWIPE_STEP_MM`] while 0. Thousandths, not a float, so
    /// the state stays `Eq`.
    swipe_step_milli_mm: u32,
    /// Every finger of the gesture, on the game or in a margin, for [`Tap`] and the
    /// multi-finger drags.
    fingers: [Option<GestureFinger>; GESTURE_FINGERS],
    /// The sum of the fingers' positions when one last landed, moved on as the wheel turns:
    /// where a multi-finger drag is measured from. A sum, so that no average is rounded.
    gesture_anchor: (i64, i64),
    /// This gesture has made its three-finger swipe down.
    settings_swiped: bool,
    /// A three-finger swipe down nobody has taken ([`Self::take_settings_gesture`]).
    settings_gesture: bool,
    /// The most fingers down together in this gesture.
    peak: usize,
    /// How long since the gesture's first finger landed.
    gesture_time: Duration,
    /// A finger of the gesture wandered past [`Self::tap_slop`].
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
    /// The mouse wandered past [`Self::tap_slop`] with the left button down.
    mouse_drifted: bool,
    /// Where the right button went down on the game, while it is down.
    right_down_at: Option<(i32, i32)>,
    /// The mouse wandered past [`Self::tap_slop`] with the right button down.
    right_drifted: bool,
}

impl PointerInput {
    /// Creates the state of a pointer at rest.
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

    /// Sets how far a finger drags for one swipe press, in millimetres on the device, held to
    /// `4.0..=16.0` (the settings' range); a number that is not finite gives back
    /// [`SWIPE_STEP_MM`].
    pub fn set_swipe_step_mm(&mut self, mm: f32) {
        let mm = if mm.is_finite() {
            mm.clamp(SWIPE_STEP_MIN_MM, SWIPE_STEP_MAX_MM)
        } else {
            SWIPE_STEP_MM
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let milli = (mm * 1000.0).round() as u32; // Finite and within 4000..=16000 just above.
        self.swipe_step_milli_mm = milli;
    }

    /// The drag of one swipe press in millimetres ([`Self::set_swipe_step_mm`]).
    pub fn swipe_step_mm(&self) -> f32 {
        match self.swipe_step_milli_mm {
            0 => SWIPE_STEP_MM,
            #[allow(clippy::cast_precision_loss)]
            milli => milli as f32 / 1000.0,
        }
    }

    /// Whether a finger hovers before it clicks (off by default). On, a finger on the game
    /// only moves the pointer, and lifting it as a clean one-finger tap ([`Tap::One`]) is a
    /// left press seen for one frame; a drag, a long press and a gesture of more fingers
    /// never press the left button. Off, the left button is down as soon as the finger is.
    /// With the touch conversion off ([`Self::set_touch_conversion`]) it is always as off.
    pub fn set_touch_hover(&mut self, on: bool) {
        self.touch_hover = on;
    }

    fn hovers(&self) -> bool {
        self.touch_hover && !self.conversion_off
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

    /// A finger landed at `at`. True if it now drives the pointer; one in a margin never does,
    /// and is only a finger of the gesture.
    pub fn touch_start(&mut self, id: u64, at: Option<MappedPoint>) -> bool {
        let Some(at) = at else {
            return false;
        };
        self.forget_resting_margin_fingers(id);
        if !at.inside {
            if !self.driver_committed() {
                self.note_finger(id, at.position, true);
            }
            return false;
        }
        self.note_finger(id, at.position, false);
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
    /// [`LONG_PRESS`] turns into the right button, unless it has moved past [`Self::tap_slop`]
    /// at any time since it landed: a long press needs a still finger, and a drag stays a drag.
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

    /// A finger slid to `at`. Only the one driving the pointer moves it; every finger of the
    /// gesture counts toward the drags of several, measured on their average position:
    /// - two fingers dragged up or down turn the wheel, one notch for each
    ///   [`Self::swipe_step`]. **Dragging up is positive (wheel up), dragging down negative**,
    ///   as a finger rolls a mouse wheel; it is not the "natural" scrolling that drags the
    ///   content along. The lift is then no [`Tap::Two`];
    /// - three fingers dragged down by two swipe steps ask for the settings, once a gesture
    ///   ([`Self::take_settings_gesture`]).
    ///
    /// Either needs the drag to be more vertical than horizontal, and exactly that many
    /// fingers, with never more of them down in the gesture. A position in a margin is held to
    /// the screen's edge ([`ViewRect::map`]), so these drags work over the game and in the
    /// side bars, but a finger that stays in a top or bottom bar shows no vertical travel.
    /// (For the same reason a swipe along an axis held that way still reads as a tap.)
    pub fn touch_move(&mut self, id: u64, at: Option<MappedPoint>) {
        if let Some(at) = at
            && self.note_finger_move(id, at.position)
        {
            self.drag_gesture();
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
        let tap = self.end_finger(id);
        if self.finger == Some(id) {
            if self.hovers()
                && let Some(Tap::One(position)) = tap
            {
                // Pressed and let go at once: [`Pointer`] keeps the press for the frame.
                self.pointer.set(position, self.buttons | POINTER_LEFT);
                self.pointer.set(position, self.buttons);
                // That frame's click is on the game, though the finger is gone.
                self.pointer.pressed.inside = true;
            }
            self.release_finger();
            self.apply();
        }
    }

    /// The system took the touch away: it lets go as a lift does, but the
    /// gesture it belonged to is no tap.
    pub fn touch_cancel(&mut self, id: u64) {
        // A finger that is no part of the gesture (a palm in a margin) does not spoil it.
        if self.tracks(id) {
            self.cancelled = true;
        }
        self.touch_end(id);
    }

    /// The tap the last gesture made, once: one finger lifted soon and
    /// still ([`Tap::One`], or [`Tap::Margin`] if it landed in a margin), or
    /// two that landed and lifted so ([`Tap::Two`]). The mouse makes the
    /// first two too: its left button released without having wandered
    /// ([`Tap::One`]), its right button ([`Tap::Two`]). A tap of three
    /// fingers is the developer HUD's.
    pub fn take_tap(&mut self) -> Option<Tap> {
        self.tap.take()
    }

    /// Whether three fingers have swiped down since the last call ([`Self::touch_move`]): the
    /// gesture that opens the settings, for a device with no key or button for them.
    pub fn take_settings_gesture(&mut self) -> bool {
        std::mem::take(&mut self.settings_gesture)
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

    /// The drag, in game pixels, that is one swipe press: [`Self::swipe_step_mm`] on the device
    /// ([`SWIPE_STEP_MM`] unless the player changed it), taken
    /// through the window-to-game mapping, so a swipe feels the same on every phone and at every
    /// game resolution. Never within a tap's wander ([`Self::tap_slop`]), so a tap's jitter never
    /// presses.
    pub fn swipe_step(&self) -> i32 {
        self.game_pixels(self.swipe_step_mm())
            .max(self.tap_slop().saturating_add(1))
    }

    /// How far, in game pixels along either axis, a finger or a held mouse button may wander and
    /// still be a tap: [`TAP_SLOP_MM`] on the device, and never under [`TAP_SLOP`].
    pub fn tap_slop(&self) -> i32 {
        self.game_pixels(TAP_SLOP_MM).max(TAP_SLOP)
    }

    /// The game pixels that cover `mm` millimetres of the device where the game is drawn.
    fn game_pixels(&self, mm: f32) -> i32 {
        let per_mm = match self.pixels_per_mm_milli {
            0 => f64::from(DEFAULT_PIXELS_PER_MM),
            milli => f64::from(milli) / 1000.0,
        };
        let window_per_game = match self.window_per_game_milli {
            0 => 1.0,
            milli => f64::from(milli) / 1000.0,
        };
        #[allow(clippy::cast_possible_truncation)]
        let pixels = (f64::from(mm) * per_mm / window_per_game).round() as i32;
        pixels
    }

    /// Where the driving finger is while it drags: a single finger that has wandered past
    /// [`Self::tap_slop`] and has not long-pressed, or the mouse with its left button down that
    /// has wandered so. `None` for a tap in the making, a long press or two fingers.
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

    /// Notes the mouse wandering past [`Self::tap_slop`] from where a button went down.
    fn note_mouse_drift(&mut self) {
        let slop = self.tap_slop();
        let position = self.position;
        let far =
            |(x, y): (i32, i32)| (position.0 - x).abs() > slop || (position.1 - y).abs() > slop;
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
        self.settings_gesture = false;
        self.apply();
        self.pointer.end_frame();
    }

    /// Notes a finger of the gesture landing at `position`, on the game or in a `margin`.
    fn note_finger(&mut self, id: u64, position: (i32, i32), margin: bool) {
        if self.fingers.iter().all(Option::is_none) {
            self.peak = 0;
            self.gesture_time = Duration::ZERO;
            self.drifted = false;
            self.cancelled = false;
            self.settings_swiped = false;
        }
        if self.tracks(id) {
            return;
        }
        match self.fingers.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => {
                *slot = Some(GestureFinger {
                    id,
                    landed: position,
                    at: position,
                    margin,
                });
            }
            // More fingers than a tap has.
            None => self.peak = GESTURE_FINGERS + 1,
        }
        let down = self.fingers_down();
        self.peak = self.peak.max(down);
        self.gesture_anchor = self.position_sum();
    }

    /// Whether finger `id` is one of the gesture's.
    fn tracks(&self, id: u64) -> bool {
        self.fingers.iter().flatten().any(|finger| finger.id == id)
    }

    fn fingers_down(&self) -> usize {
        self.fingers.iter().flatten().count()
    }

    fn position_sum(&self) -> (i64, i64) {
        self.fingers
            .iter()
            .flatten()
            .fold((0, 0), |(x, y), finger| {
                (x + i64::from(finger.at.0), y + i64::from(finger.at.1))
            })
    }

    /// Whether the driving finger's gesture is under way for good: it has dragged, or rested
    /// for the long press time. A finger landing in a margin then is the hand holding the
    /// device, not a second finger.
    fn driver_committed(&self) -> bool {
        self.finger.is_some() && (self.drifted || self.gesture_time >= self.long_press_time())
    }

    /// Before finger `id` lands: forgets fingers that are only in the margins and have been for
    /// the long press time, too long to start a gesture with it. Kept, a thumb resting beside
    /// the game would turn every tap into part of one long gesture, which is no tap.
    fn forget_resting_margin_fingers(&mut self, id: u64) {
        if self.gesture_time >= self.long_press_time()
            && !self.tracks(id)
            && self.fingers.iter().flatten().all(|finger| finger.margin)
        {
            self.fingers = [None; GESTURE_FINGERS];
        }
    }

    /// Notes a finger of the gesture at `position`: past [`Self::tap_slop`] from
    /// where it landed, the gesture is a drag. False for a finger that is no part of it.
    fn note_finger_move(&mut self, id: u64, position: (i32, i32)) -> bool {
        let slop = self.tap_slop();
        let Some(finger) = self
            .fingers
            .iter_mut()
            .flatten()
            .find(|finger| finger.id == id)
        else {
            return false;
        };
        finger.at = position;
        let (x, y) = finger.landed;
        if (position.0 - x).abs() > slop || (position.1 - y).abs() > slop {
            self.drifted = true;
        }
        true
    }

    /// What two or three fingers down together have dragged out since the anchor
    /// ([`Self::touch_move`]).
    fn drag_gesture(&mut self) {
        let down = self.fingers_down();
        if down != self.peak || self.cancelled {
            return;
        }
        let (x, y) = self.position_sum();
        let (dx, dy) = (x - self.gesture_anchor.0, y - self.gesture_anchor.1);
        if dy.abs() <= dx.abs() {
            return;
        }
        // One swipe step of the average is one step of every finger in the sum.
        let step = i64::from(self.swipe_step()) * if down == 2 { 2 } else { 3 };
        match down {
            2 => {
                let steps = dy / step;
                if steps != 0 {
                    // Dragging up (a falling y) is the wheel turned up.
                    self.pointer
                        .add_wheel(i32::try_from(-steps).unwrap_or_default());
                    self.gesture_anchor = (x, self.gesture_anchor.1 + steps * step);
                    self.drifted = true;
                }
            }
            3 if !self.settings_swiped && dy >= 2 * step => {
                self.settings_swiped = true;
                self.settings_gesture = true;
                self.drifted = true;
            }
            _ => {}
        }
    }

    /// Notes a finger of the gesture lifting; the last one makes the tap.
    fn end_finger(&mut self, id: u64) -> Option<Tap> {
        let lifted = self
            .fingers
            .iter_mut()
            .find(|slot| slot.is_some_and(|finger| finger.id == id))
            .and_then(Option::take)?;
        if self.fingers.iter().any(Option::is_some) {
            return None;
        }
        let still = !self.drifted && !self.cancelled && self.gesture_time < self.long_press_time();
        self.tap = match (still, self.peak) {
            (true, 1) if lifted.margin => Some(Tap::Margin),
            (true, 1) => Some(Tap::One(self.position)),
            (true, 2) => Some(Tap::Two),
            _ => None,
        };
        self.tap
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
            (Some(_), false) if self.hovers() => 0,
            (Some(_), false) => POINTER_LEFT,
            (Some(_), true) => POINTER_RIGHT,
        };
        let inside = self.cursor_inside || self.finger.is_some();
        // What is held, not [`Pointer::mouse`]: a tap's one frame is no place to move from.
        let before = self.pointer.held;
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
mod tests;
