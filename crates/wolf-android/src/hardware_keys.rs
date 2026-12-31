//! The keys of a hardware keyboard or gamepad (a controller that Android reports as keys)
//! while a game runs: the arrows or D-pad, the confirm, cancel and sub keys, Ctrl, and the
//! developer's `Alt+Ctrl` (no-clip).
//! They join the on-screen gamepad's input for the game ([`HardwareKeys::snapshot`]), so a
//! controller plays the game without a touch.
//!
//! | Key                         | Game key                        |
//! | --------------------------- | ------------------------------- |
//! | arrows                      | `up` / `down` / `left` / `right` |
//! | `Enter`, `Space`, `Z`       | `action` (pad button 1)         |
//! | `Escape`, `X`               | `cancel` (pad button 2)         |
//! | `Shift`, `C`                | `sub` (pad button 3)            |
//! | `Ctrl`                      | the game's keyboard reads only (a skip key in many games) |
//! | `Alt+Ctrl`                  | developer no-clip while held    |
//! | `F5`, `` ` `` (`KEYCODE_F5`, `KEYCODE_GRAVE`) | developer fast-forward while held |
//! | pad A (`KEYCODE_BUTTON_A`, 96) | `action` (`cancel` with the layout swapped) |
//! | pad B (`KEYCODE_BUTTON_B`, 97) | `cancel` (`action` with the layout swapped) |
//! | pad X (`KEYCODE_BUTTON_X`, 99) | `sub` (pad button 3)           |
//! | pad Y (`KEYCODE_BUTTON_Y`, 100) | pad button 4                 |
//! | pad L1 (`KEYCODE_BUTTON_L1`, 102) | pad button 5               |
//! | pad R1 (`KEYCODE_BUTTON_R1`, 103) | pad button 6 and the developer fast-forward |
//! | pad L2 (`KEYCODE_BUTTON_L2`, 104) | pad button 7              |
//! | pad R2 (`KEYCODE_BUTTON_R2`, 105) | pad button 8              |
//! | pad Select (`KEYCODE_BUTTON_SELECT`, 109) | pad button 9      |
//! | right stick pressed (`KEYCODE_BUTTON_THUMBR`, 107) | pad button 12 |
//! | pad Start (`KEYCODE_BUTTON_START`, 108) | `Escape` (the app takes it first, to open the settings) |
//! | D-pad (`KEYCODE_DPAD_UP` .. `KEYCODE_DPAD_RIGHT`, 19 to 22) | `up` / `down` / `left` / `right` |
//! | D-pad centre (`KEYCODE_DPAD_CENTER`, 23) | `action` (pad button 1) |
//! | left stick ([`HardwareKeys::set_stick`]) | `up` / `down` / `left` / `right` |
//!
//! A keyboard's arrows arrive as the arrow keys, but the D-pad of a controller does not: Android
//! sends it as `KEYCODE_DPAD_*`, which winit reports as unidentified keys, so it has codes of its
//! own here (`pad`). The left stick arrives as a touch (see `MobileApp::on_touch`).
//!
//! The Back button is not here: it is the cancel key through the app's own hold.
//!
//! A player's own bindings ([`HardwareKeys::set_bindings`], from the game's `controls.toml`)
//! override the table above for the controller buttons they name: a bound button presses its
//! [`ControlTarget`] (a game action, a pad button, any keyboard key, the fast-forward or the
//! settings) held while it is down or latched by each press, and its default job is gone. The
//! buttons it does not name keep theirs.

use winit::event::ElementState;
use winit::keyboard::{Key, NamedKey, NativeKey};
use wolf_core::{InputSnapshot, KeyboardKeys, dik_code};
use wolf_host::custom_controls::{ButtonLatch, ControlTarget, GamepadBinding};
use wolf_host::pack_config::KeyTarget;

/// The `KEYCODE_BUTTON_*` codes of an Android controller, which winit reports as unidentified keys.
pub(crate) mod pad {
    pub const A: u32 = 96;
    pub const B: u32 = 97;
    pub const X: u32 = 99;
    pub const Y: u32 = 100;
    pub const L1: u32 = 102;
    pub const R1: u32 = 103;
    pub const L2: u32 = 104;
    pub const R2: u32 = 105;
    pub const START: u32 = 108;
    pub const SELECT: u32 = 109;
    /// The right stick pressed (`KEYCODE_BUTTON_THUMBR`).
    pub const THUMBR: u32 = 107;
    /// The D-pad of a controller, which Android reports as `KEYCODE_DPAD_*` (not as arrow keys).
    pub const DPAD_UP: u32 = 19;
    pub const DPAD_DOWN: u32 = 20;
    pub const DPAD_LEFT: u32 = 21;
    pub const DPAD_RIGHT: u32 = 22;
    pub const DPAD_CENTER: u32 = 23;
}

/// A stick axis past this holds its direction.
const STICK_PRESS: f64 = 0.35;
/// A held stick axis lets go below this: between the two it keeps what it held, so a stick
/// resting near the edge of a direction does not flutter.
const STICK_RELEASE: f64 = 0.25;

/// Whether `key` is the Start button of a controller.
pub fn is_pad_start(key: &Key) -> bool {
    matches!(key, Key::Unidentified(NativeKey::Android(pad::START)))
}

/// One physical key the game reads. Each is a bit of [`HardwareKeys`], so two keys of one game
/// key (`Enter` and `Z`) hold it until both are up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Space,
    Z,
    Escape,
    X,
    Shift,
    C,
    Control,
    Alt,
    F5,
    Backquote,
    PadA,
    PadB,
    PadX,
    PadY,
    PadL1,
    PadR1,
    PadStart,
    PadL2,
    PadR2,
    PadSelect,
    PadR3,
    StickUp,
    StickDown,
    StickLeft,
    StickRight,
}

impl Held {
    const ALL: [Self; 30] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Enter,
        Self::Space,
        Self::Z,
        Self::Escape,
        Self::X,
        Self::Shift,
        Self::C,
        Self::Control,
        Self::Alt,
        Self::F5,
        Self::Backquote,
        Self::PadA,
        Self::PadB,
        Self::PadX,
        Self::PadY,
        Self::PadL1,
        Self::PadR1,
        Self::PadStart,
        Self::PadL2,
        Self::PadR2,
        Self::PadSelect,
        Self::PadR3,
        Self::StickUp,
        Self::StickDown,
        Self::StickLeft,
        Self::StickRight,
    ];

    // lint-complexity: allow(reason = "flat table: one arm per key and gamepad code")
    fn of(key: &Key) -> Option<Self> {
        match key {
            Key::Named(NamedKey::ArrowUp) => Some(Self::Up),
            Key::Named(NamedKey::ArrowDown) => Some(Self::Down),
            Key::Named(NamedKey::ArrowLeft) => Some(Self::Left),
            Key::Named(NamedKey::ArrowRight) => Some(Self::Right),
            Key::Named(NamedKey::Enter) => Some(Self::Enter),
            Key::Named(NamedKey::Space) => Some(Self::Space),
            Key::Named(NamedKey::Escape) => Some(Self::Escape),
            Key::Named(NamedKey::Shift) => Some(Self::Shift),
            Key::Named(NamedKey::Control) => Some(Self::Control),
            // `AltGr` is a key of its own (`NamedKey::AltGraph`), so it never makes the chord.
            Key::Named(NamedKey::Alt) => Some(Self::Alt),
            Key::Named(NamedKey::F5) => Some(Self::F5),
            Key::Unidentified(NativeKey::Android(code)) => match *code {
                pad::DPAD_UP => Some(Self::Up),
                pad::DPAD_DOWN => Some(Self::Down),
                pad::DPAD_LEFT => Some(Self::Left),
                pad::DPAD_RIGHT => Some(Self::Right),
                pad::DPAD_CENTER => Some(Self::Enter),
                pad::A => Some(Self::PadA),
                pad::B => Some(Self::PadB),
                pad::X => Some(Self::PadX),
                pad::Y => Some(Self::PadY),
                pad::L1 => Some(Self::PadL1),
                pad::R1 => Some(Self::PadR1),
                pad::L2 => Some(Self::PadL2),
                pad::R2 => Some(Self::PadR2),
                pad::SELECT => Some(Self::PadSelect),
                pad::START => Some(Self::PadStart),
                pad::THUMBR => Some(Self::PadR3),
                _ => None,
            },
            Key::Character(text) if text.as_str() == "`" => Some(Self::Backquote),
            Key::Character(text) if text.eq_ignore_ascii_case("z") => Some(Self::Z),
            Key::Character(text) if text.eq_ignore_ascii_case("x") => Some(Self::X),
            Key::Character(text) if text.eq_ignore_ascii_case("c") => Some(Self::C),
            _ => None,
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// The DOM `code` whose `DirectInput` key command 123's keyboard reads see; empty for a
    /// controller button, which the game reads as a pad button.
    const fn code(self) -> &'static str {
        match self {
            Self::Up => "ArrowUp",
            Self::Down => "ArrowDown",
            Self::Left => "ArrowLeft",
            Self::Right => "ArrowRight",
            Self::Enter => "Enter",
            Self::Space => "Space",
            Self::Z => "KeyZ",
            Self::Escape => "Escape",
            Self::X => "KeyX",
            Self::Shift => "ShiftLeft",
            Self::C => "KeyC",
            Self::Control => "ControlLeft",
            Self::Alt => "AltLeft",
            Self::F5 => "F5",
            Self::Backquote => "Backquote",
            Self::PadStart => "Escape",
            Self::PadA
            | Self::PadB
            | Self::PadX
            | Self::PadY
            | Self::PadL1
            | Self::PadR1
            | Self::PadL2
            | Self::PadR2
            | Self::PadSelect
            | Self::PadR3
            | Self::StickUp
            | Self::StickDown
            | Self::StickLeft
            | Self::StickRight => "",
        }
    }
}

/// A controller button the player rebound, with its hold or latch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BoundButton {
    binding: GamepadBinding,
    latch: ButtonLatch,
}

impl BoundButton {
    /// Whether the button presses its target now (down, or latched).
    fn active(&self) -> bool {
        self.latch.is_active(self.binding.behavior)
    }
}

/// The game keys held on a hardware keyboard or controller.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HardwareKeys {
    held: u32,
    /// The controller's layout is the Nintendo one: the right-hand button (B) confirms and the
    /// bottom one (A) cancels.
    swap_confirm_cancel: bool,
    /// The buttons the player rebound; they do not take part in `held`.
    bound: Vec<BoundButton>,
    /// A bound button asked for the settings since the last [`Self::take_settings_request`].
    settings_requested: bool,
}

impl HardwareKeys {
    /// Records `key` going down or up. True when it is one the game reads (the caller then keeps
    /// it from anything else); a key it does not know changes nothing. A controller button the
    /// player rebound is the game's whatever it was before.
    pub fn key(&mut self, key: &Key, state: ElementState) -> bool {
        if let Key::Unidentified(NativeKey::Android(code)) = key
            && let Some(button) = self.bound.iter_mut().find(|b| b.binding.code == *code)
        {
            if !state.is_pressed() {
                button.latch.release();
            } else if button.latch.press(button.binding.behavior)
                && button.binding.target == ControlTarget::Settings
            {
                self.settings_requested = true;
            }
            return true;
        }
        let Some(held) = Held::of(key) else {
            return false;
        };
        if state.is_pressed() {
            self.held |= held.bit();
        } else {
            self.held &= !held.bit();
        }
        true
    }

    /// Whether the player gave the controller button `key` a job of their own.
    pub fn is_bound(&self, key: &Key) -> bool {
        matches!(key, Key::Unidentified(NativeKey::Android(code))
            if self.bound.iter().any(|button| button.binding.code == *code))
    }

    /// Takes the player's bindings for the controller buttons (the other buttons keep their usual
    /// jobs). Nothing is held afterwards, and the toggles are unlatched; the same bindings again
    /// change nothing.
    pub fn set_bindings(&mut self, bindings: &[GamepadBinding]) {
        let same = self.bound.len() == bindings.len()
            && self
                .bound
                .iter()
                .zip(bindings)
                .all(|(b, new)| b.binding == *new);
        if same {
            return;
        }
        self.release_all();
        self.bound = bindings
            .iter()
            .map(|&binding| BoundButton {
                binding,
                latch: ButtonLatch::default(),
            })
            .collect();
    }

    /// Whether a bound button asked for the settings since the last call: a press (each press of
    /// a toggle too) is one request.
    pub fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    /// Chooses the controller layout: `true` swaps the confirm and cancel buttons (A cancels, B
    /// confirms). Keys already held keep their place.
    pub fn set_confirm_cancel_swap(&mut self, swap: bool) {
        self.swap_confirm_cancel = swap;
    }

    /// The layout is the Nintendo one: the right-hand button confirms and the bottom one cancels.
    pub fn confirm_cancel_swapped(&self) -> bool {
        self.swap_confirm_cancel
    }

    /// The left stick is at `(x, y)`, each from -1 to 1 (y is positive downward, as on the
    /// screen): an axis past 35% holds its direction until it comes back under 25%. Lets go of
    /// the direction when the stick is released.
    pub fn set_stick(&mut self, x: f64, y: f64) {
        let axis = |value: f64, negative: Held, positive: Held, held: &mut u32| {
            for (key, toward) in [(negative, -value), (positive, value)] {
                let on = *held & key.bit() != 0;
                let now = if on {
                    toward > STICK_RELEASE
                } else {
                    toward > STICK_PRESS
                };
                if now {
                    *held |= key.bit();
                } else {
                    *held &= !key.bit();
                }
            }
        };
        // An axis that is no number (a broken driver) is a stick at rest.
        let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
        let (x, y) = (finite(x), finite(y));
        let mut held = self.held;
        axis(x, Held::StickLeft, Held::StickRight, &mut held);
        axis(y, Held::StickUp, Held::StickDown, &mut held);
        self.held = held;
    }

    /// Lets go of the stick: its directions are up, whatever else is held.
    pub fn release_stick(&mut self) {
        self.set_stick(0.0, 0.0);
    }

    /// Lets go of every key: their releases will not come (the window lost the focus, or a modal
    /// took the keyboard).
    pub fn release_all(&mut self) {
        self.held = 0;
        for button in &mut self.bound {
            button.latch.clear();
        }
        self.settings_requested = false;
    }

    /// Whether any key is held.
    pub fn any(&self) -> bool {
        self.held != 0 || self.bound.iter().any(BoundButton::active)
    }

    /// The developer no-clip chord, `Alt+Ctrl`, is held: the hero walks through walls. A bare
    /// Ctrl is the game's own key and never counts.
    pub fn no_clip(&self) -> bool {
        self.is(Held::Control) && self.is(Held::Alt)
    }

    /// A fast-forward key (`F5`, the backquote or the controller's R1) is held, or a button the
    /// player bound to the fast-forward is down or latched.
    pub fn fast_forward_held(&self) -> bool {
        self.is(Held::F5)
            || self.is(Held::Backquote)
            || self.is(Held::PadR1)
            || self.bound_active(ControlTarget::FastForward)
    }

    fn bound_active(&self, target: ControlTarget) -> bool {
        self.bound
            .iter()
            .any(|button| button.binding.target == target && button.active())
    }

    fn is(&self, key: Held) -> bool {
        self.held & key.bit() != 0
    }

    /// The game keys held, for the next tick.
    pub fn snapshot(&self) -> InputSnapshot {
        let any = |keys: &[Held]| keys.iter().any(|&key| self.is(key));
        let (confirm_pad, cancel_pad) = if self.swap_confirm_cancel {
            (Held::PadB, Held::PadA)
        } else {
            (Held::PadA, Held::PadB)
        };
        let action = any(&[Held::Enter, Held::Space, Held::Z, confirm_pad]);
        let cancel = any(&[Held::Escape, Held::X, Held::PadStart, cancel_pad]);
        let sub = any(&[Held::Shift, Held::C, Held::PadX]);
        let mut keys = KeyboardKeys::NONE;
        for key in Held::ALL.into_iter().filter(|&key| self.is(key)) {
            if let Some(dik) = dik_code(key.code()) {
                keys.set(dik, true);
            }
        }
        let mut snapshot = InputSnapshot {
            up: self.is(Held::Up) || self.is(Held::StickUp),
            down: self.is(Held::Down) || self.is(Held::StickDown),
            left: self.is(Held::Left) || self.is(Held::StickLeft),
            right: self.is(Held::Right) || self.is(Held::StickRight),
            action,
            cancel,
            sub,
            keys,
            pad_buttons: u16::from(self.is(Held::PadY)) << 3
                | u16::from(self.is(Held::PadL1)) << 4
                | u16::from(self.is(Held::PadR1)) << 5
                | u16::from(self.is(Held::PadL2)) << 6
                | u16::from(self.is(Held::PadR2)) << 7
                | u16::from(self.is(Held::PadSelect)) << 8
                | u16::from(self.is(Held::PadR3)) << 11,
            ..InputSnapshot::default()
        };
        for button in self.bound.iter().filter(|button| button.active()) {
            hold_target(button.binding.target, &mut snapshot);
        }
        // Pad buttons 1 to 3 are the confirm, cancel and sub keys, however they were pressed.
        let beside = u16::from(snapshot.action)
            | u16::from(snapshot.cancel) << 1
            | u16::from(snapshot.sub) << 2;
        snapshot.pad_buttons |= beside;
        // What a controller's own buttons hold is theirs; the rest came with a key.
        let pressed = u16::from(self.is(confirm_pad))
            | u16::from(self.is(cancel_pad) || self.is(Held::PadStart)) << 1
            | u16::from(self.is(Held::PadX)) << 2;
        snapshot.keyed_pad_buttons = beside & !pressed;
        snapshot
    }
}

/// Holds `target` in `snapshot`, as pressing it does: Dash is Left Shift (the Sub key as well),
/// and a key that is also a core action's holds that action too. The fast-forward and the
/// settings are not game keys.
pub(crate) fn hold_target(target: ControlTarget, snapshot: &mut InputSnapshot) {
    match target {
        ControlTarget::Confirm => KeyTarget::Confirm.apply(true, snapshot),
        ControlTarget::Cancel => KeyTarget::Cancel.apply(true, snapshot),
        ControlTarget::Sub => KeyTarget::Sub.apply(true, snapshot),
        ControlTarget::Dash => KeyTarget::Dik(ControlTarget::DASH_DIK).apply(true, snapshot),
        ControlTarget::Up => KeyTarget::Up.apply(true, snapshot),
        ControlTarget::Down => KeyTarget::Down.apply(true, snapshot),
        ControlTarget::Left => KeyTarget::Left.apply(true, snapshot),
        ControlTarget::Right => KeyTarget::Right.apply(true, snapshot),
        ControlTarget::Dik(dik) => KeyTarget::Dik(dik).apply(true, snapshot),
        ControlTarget::Pad(1) => snapshot.action = true,
        ControlTarget::Pad(2) => snapshot.cancel = true,
        ControlTarget::Pad(3) => snapshot.sub = true,
        ControlTarget::Pad(n @ 4..=15) => snapshot.pad_buttons |= 1 << (n - 1),
        ControlTarget::Pad(_) | ControlTarget::FastForward | ControlTarget::Settings => {}
    }
}

/// `own` with the keys `other` holds as well.
pub fn merge(own: InputSnapshot, other: &InputSnapshot) -> InputSnapshot {
    InputSnapshot {
        up: own.up || other.up,
        down: own.down || other.down,
        left: own.left || other.left,
        right: own.right || other.right,
        action: own.action || other.action,
        cancel: own.cancel || other.cancel,
        run: own.run || other.run,
        sub: own.sub || other.sub,
        keys: own.keys.union(&other.keys),
        pad_buttons: own.pad_buttons | other.pad_buttons,
        keyed_pad_buttons: (own.keyed_pad_buttons | other.keyed_pad_buttons)
            & !(own.pad_buttons & !own.keyed_pad_buttons)
            & !(other.pad_buttons & !other.keyed_pad_buttons),
        mouse: own.mouse,
    }
}

/// A way the focus of the library steps with the left stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickDirection {
    /// Toward the top of the screen.
    Up,
    /// Toward the bottom of the screen.
    Down,
    /// Toward the left of the screen.
    Left,
    /// Toward the right of the screen.
    Right,
}

impl StickDirection {
    /// How far the stick leans this way, from -1 to 1 (y is positive downward).
    fn lean(self, x: f64, y: f64) -> f64 {
        match self {
            Self::Up => -y,
            Self::Down => y,
            Self::Left => -x,
            Self::Right => x,
        }
    }
}

/// Milliseconds before a stick held to one side steps again, and between the steps after that.
const STICK_FIRST_REPEAT_MS: u64 = 350;
const STICK_REPEAT_MS: u64 = 180;

/// The left stick as steps of the library's focus: one step when the stick leans to a side, then
/// more while it is held. A stick sends a position when it moves and nothing while it rests, so
/// the repeats come from [`Self::repeat`], asked every frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StickSteps {
    direction: Option<StickDirection>,
    next_ms: u64,
}

impl StickSteps {
    /// The stick is at `(x, y)` at time `now_ms`. The step to take now, when it just leaned to a
    /// new side.
    pub fn set(&mut self, x: f64, y: f64, now_ms: u64) -> Option<StickDirection> {
        let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
        let (x, y) = (finite(x), finite(y));
        // The side the stick leans to most, if it leans past 35%; a side already held is kept
        // until the stick is back under 25%.
        let leaning = if x.abs() >= y.abs() {
            if x > 0.0 {
                StickDirection::Right
            } else {
                StickDirection::Left
            }
        } else if y > 0.0 {
            StickDirection::Down
        } else {
            StickDirection::Up
        };
        let held = self
            .direction
            .filter(|direction| direction.lean(x, y) > STICK_RELEASE);
        let next = if leaning.lean(x, y) > STICK_PRESS {
            Some(leaning)
        } else {
            held
        };
        if next == self.direction {
            return None;
        }
        self.direction = next;
        self.next_ms = now_ms.saturating_add(STICK_FIRST_REPEAT_MS);
        next
    }

    /// The step to take at `now_ms` for a stick held to one side.
    pub fn repeat(&mut self, now_ms: u64) -> Option<StickDirection> {
        let direction = self.direction.filter(|_| now_ms >= self.next_ms)?;
        self.next_ms = now_ms.saturating_add(STICK_REPEAT_MS);
        Some(direction)
    }

    /// The stick is let go.
    pub fn release(&mut self) {
        self.direction = None;
    }

    /// Whether the stick leans to a side now.
    pub fn is_held(&self) -> bool {
        self.direction.is_some()
    }

    /// The side held now, if any.
    pub fn direction(&self) -> Option<StickDirection> {
        self.direction
    }

    /// A D-pad or arrow key of `direction` goes down at `now_ms`: it arms the repeat, as a stick
    /// leaned fully to that side does. A key already held in that direction changes nothing.
    pub fn press(&mut self, direction: StickDirection, now_ms: u64) {
        let (x, y) = match direction {
            StickDirection::Up => (0.0, -1.0),
            StickDirection::Down => (0.0, 1.0),
            StickDirection::Left => (-1.0, 0.0),
            StickDirection::Right => (1.0, 0.0),
        };
        self.set(x, y, now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::custom_controls::ButtonBehavior;

    fn press(keys: &mut HardwareKeys, key: &Key) -> bool {
        keys.key(key, ElementState::Pressed)
    }

    fn release(keys: &mut HardwareKeys, key: &Key) -> bool {
        keys.key(key, ElementState::Released)
    }

    fn named(key: NamedKey) -> Key {
        Key::Named(key)
    }

    fn character(text: &str) -> Key {
        Key::Character(text.into())
    }

    #[test]
    fn the_arrows_are_the_directions() {
        let mut keys = HardwareKeys::default();
        for (key, expected) in [
            (NamedKey::ArrowUp, (true, false, false, false)),
            (NamedKey::ArrowDown, (false, true, false, false)),
            (NamedKey::ArrowLeft, (false, false, true, false)),
            (NamedKey::ArrowRight, (false, false, false, true)),
        ] {
            assert!(press(&mut keys, &named(key)));
            let seen = keys.snapshot();
            assert_eq!((seen.up, seen.down, seen.left, seen.right), expected);
            release(&mut keys, &named(key));
        }
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        assert!(!keys.any());
    }

    #[test]
    fn the_controller_dpad_is_the_directions_and_its_centre_is_the_action() {
        let mut keys = HardwareKeys::default();
        for (code, expected) in [
            (pad::DPAD_UP, (true, false, false, false)),
            (pad::DPAD_DOWN, (false, true, false, false)),
            (pad::DPAD_LEFT, (false, false, true, false)),
            (pad::DPAD_RIGHT, (false, false, false, true)),
        ] {
            assert!(press(&mut keys, &pad(code)), "code {code}");
            let seen = keys.snapshot();
            assert_eq!((seen.up, seen.down, seen.left, seen.right), expected);
            assert!(release(&mut keys, &pad(code)));
        }
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        assert!(press(&mut keys, &pad(pad::DPAD_CENTER)));
        let seen = keys.snapshot();
        assert_eq!(
            (seen.action, seen.cancel, seen.pad_buttons),
            (true, false, 0b001)
        );
        release(&mut keys, &pad(pad::DPAD_CENTER));
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        assert!(!keys.any());
    }

    #[test]
    fn confirm_cancel_and_sub_have_their_keys_and_pad_buttons() {
        let cases = [
            (named(NamedKey::Enter), (true, false, false), 0b001),
            (named(NamedKey::Space), (true, false, false), 0b001),
            (character("z"), (true, false, false), 0b001),
            (character("Z"), (true, false, false), 0b001),
            (named(NamedKey::Escape), (false, true, false), 0b010),
            (character("x"), (false, true, false), 0b010),
            (named(NamedKey::Shift), (false, false, true), 0b100),
            (character("c"), (false, false, true), 0b100),
        ];
        for (key, (action, cancel, sub), pad) in cases {
            let mut keys = HardwareKeys::default();
            assert!(press(&mut keys, &key), "{key:?}");
            let seen = keys.snapshot();
            assert_eq!(
                (seen.action, seen.cancel, seen.sub, seen.pad_buttons),
                (action, cancel, sub, pad),
                "{key:?}"
            );
            assert_eq!(seen.keyed_pad_buttons, pad, "{key:?}: sent beside a key");
            release(&mut keys, &key);
            assert_eq!(keys.snapshot(), InputSnapshot::default(), "{key:?}");
        }
    }

    #[test]
    fn command_123_reads_the_keys_as_directinput_codes() {
        let mut keys = HardwareKeys::default();
        for key in [
            named(NamedKey::ArrowUp),
            named(NamedKey::Enter),
            character("x"),
            named(NamedKey::Shift),
            named(NamedKey::Control),
        ] {
            press(&mut keys, &key);
        }
        let seen = keys.snapshot().keys;
        for code in ["ArrowUp", "Enter", "KeyX", "ShiftLeft", "ControlLeft"] {
            assert!(seen.is_held(dik_code(code).unwrap()), "{code}");
        }
        assert!(!seen.is_held(dik_code("ArrowDown").unwrap()));
    }

    #[test]
    fn two_keys_of_one_game_key_hold_it_until_both_are_up() {
        let mut keys = HardwareKeys::default();
        press(&mut keys, &named(NamedKey::Enter));
        press(&mut keys, &character("z"));
        release(&mut keys, &named(NamedKey::Enter));
        assert!(keys.snapshot().action, "Z still holds it");
        release(&mut keys, &character("z"));
        assert!(!keys.snapshot().action);
    }

    #[test]
    fn no_clip_takes_alt_and_ctrl_and_the_game_still_sees_a_bare_ctrl() {
        let mut keys = HardwareKeys::default();
        assert!(!keys.no_clip());
        assert!(press(&mut keys, &named(NamedKey::Control)));
        assert!(!keys.no_clip(), "a bare Ctrl is the game's");
        let ctrl = dik_code("ControlLeft").unwrap();
        assert!(keys.snapshot().keys.is_held(ctrl));
        assert!(!press(&mut keys, &named(NamedKey::AltGraph)));
        assert!(!keys.no_clip(), "AltGr");
        assert!(press(&mut keys, &named(NamedKey::Alt)));
        assert!(keys.no_clip());
        assert!(keys.snapshot().keys.is_held(ctrl), "still the game's");
        release(&mut keys, &named(NamedKey::Control));
        assert!(!keys.no_clip(), "Alt alone");
        assert!(!keys.snapshot().keys.is_held(ctrl));
    }

    #[test]
    fn f5_and_the_backquote_are_the_fast_forward_and_the_game_still_sees_them() {
        let mut keys = HardwareKeys::default();
        assert!(!keys.fast_forward_held());
        assert!(press(&mut keys, &named(NamedKey::F5)));
        assert!(keys.fast_forward_held());
        assert!(press(&mut keys, &character("`")));
        release(&mut keys, &named(NamedKey::F5));
        assert!(keys.fast_forward_held(), "the backquote still holds it");
        let seen = keys.snapshot().keys;
        assert!(seen.is_held(dik_code("Backquote").unwrap()));
        release(&mut keys, &character("`"));
        assert!(!keys.fast_forward_held());
        press(&mut keys, &named(NamedKey::F5));
        keys.release_all();
        assert!(!keys.fast_forward_held());
    }

    fn pad(code: u32) -> Key {
        Key::Unidentified(NativeKey::Android(code))
    }

    #[test]
    fn the_controller_buttons_are_the_game_buttons() {
        let mut keys = HardwareKeys::default();
        assert!(press(&mut keys, &pad(96)));
        let snapshot = keys.snapshot();
        assert!(snapshot.action && !snapshot.cancel, "A confirms");
        assert_eq!(snapshot.keyed_pad_buttons, 0, "A is its own button");
        release(&mut keys, &pad(96));
        press(&mut keys, &pad(97));
        let snapshot = keys.snapshot();
        assert!(snapshot.cancel && !snapshot.action, "B cancels");
        release(&mut keys, &pad(97));
        press(&mut keys, &pad(99));
        let snapshot = keys.snapshot();
        assert!(snapshot.sub);
        assert_eq!(snapshot.pad_buttons, 0b100, "X is pad button 3");
        release(&mut keys, &pad(99));
        for (code, bit) in [(100, 3), (102, 4), (103, 5)] {
            press(&mut keys, &pad(code));
            assert_eq!(keys.snapshot().pad_buttons, 1 << bit, "code {code}");
            release(&mut keys, &pad(code));
        }
        assert!(!keys.any());
        assert_eq!(keys.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn the_nintendo_layout_swaps_confirm_and_cancel() {
        let mut keys = HardwareKeys::default();
        keys.set_confirm_cancel_swap(true);
        press(&mut keys, &pad(96));
        let snapshot = keys.snapshot();
        assert!(snapshot.cancel && !snapshot.action, "A cancels");
        assert_eq!(snapshot.pad_buttons, 0b10);
        release(&mut keys, &pad(96));
        press(&mut keys, &pad(97));
        let snapshot = keys.snapshot();
        assert!(snapshot.action && !snapshot.cancel, "B confirms");
        assert_eq!(snapshot.pad_buttons, 0b1);
        // A swap while a button is held moves it at once; nothing is left stuck on release.
        keys.set_confirm_cancel_swap(false);
        release(&mut keys, &pad(97));
        assert_eq!(keys.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn r1_is_the_fast_forward_and_pad_button_six_and_start_is_the_escape() {
        let mut keys = HardwareKeys::default();
        assert!(press(&mut keys, &pad(103)));
        assert!(keys.fast_forward_held());
        release(&mut keys, &pad(103));
        assert!(!keys.fast_forward_held());
        assert!(press(&mut keys, &pad(108)));
        let snapshot = keys.snapshot();
        assert!(snapshot.cancel);
        assert!(snapshot.keys.is_held(dik_code("Escape").unwrap()));
        assert!(is_pad_start(&pad(108)));
        assert!(!is_pad_start(&pad(96)));
        assert!(!is_pad_start(&named(NamedKey::Escape)));
    }

    #[test]
    fn the_triggers_and_select_are_the_pad_buttons_seven_to_nine() {
        let mut keys = HardwareKeys::default();
        for (code, bit) in [(104, 6), (105, 7), (109, 8)] {
            assert!(press(&mut keys, &pad(code)), "code {code}");
            assert_eq!(keys.snapshot().pad_buttons, 1 << bit, "code {code}");
            release(&mut keys, &pad(code));
        }
        assert!(!keys.any());
        assert_eq!(keys.snapshot(), InputSnapshot::default());
    }

    #[test]
    fn the_stick_holds_a_direction_past_35_percent_and_lets_go_under_25() {
        let mut keys = HardwareKeys::default();
        let held = |keys: &HardwareKeys| {
            let seen = keys.snapshot();
            (seen.up, seen.down, seen.left, seen.right)
        };
        // Inside the dead zone nothing is held.
        keys.set_stick(0.30, -0.34);
        assert_eq!(held(&keys), (false, false, false, false));
        keys.set_stick(0.36, 0.0);
        assert_eq!(held(&keys), (false, false, false, true));
        // Easing back between the two limits keeps the direction ...
        keys.set_stick(0.30, 0.0);
        assert_eq!(held(&keys), (false, false, false, true));
        // ... and under 25% lets go.
        keys.set_stick(0.20, 0.0);
        assert_eq!(held(&keys), (false, false, false, false));
        // Diagonals hold both axes; y is down on the screen.
        keys.set_stick(-0.9, -0.9);
        assert_eq!(held(&keys), (true, false, true, false));
        keys.set_stick(0.9, 0.9);
        assert_eq!(held(&keys), (false, true, false, true));
        keys.release_stick();
        assert_eq!(held(&keys), (false, false, false, false));
        assert!(!keys.any());
    }

    #[test]
    fn the_stick_joins_the_keys_without_taking_theirs() {
        let mut keys = HardwareKeys::default();
        press(&mut keys, &named(NamedKey::ArrowUp));
        keys.set_stick(0.0, 1.0);
        let seen = keys.snapshot();
        assert!(seen.up && seen.down);
        keys.release_stick();
        assert!(keys.snapshot().up, "the arrow is still held");
        // A stick direction is not a keyboard key of command 123.
        keys.set_stick(1.0, 0.0);
        assert!(
            !keys
                .snapshot()
                .keys
                .is_held(dik_code("ArrowRight").unwrap())
        );
        keys.release_all();
        assert!(!keys.any());
        // Axes that are no number hold nothing.
        keys.set_stick(f64::NAN, f64::INFINITY);
        assert!(!keys.any());
    }

    #[test]
    fn the_other_controller_codes_are_not_the_games() {
        let mut keys = HardwareKeys::default();
        // The left thumb and Mode are not mapped.
        for code in [106, 110, 0, 4] {
            assert!(!press(&mut keys, &pad(code)), "code {code}");
        }
        assert!(!keys.any());
    }

    #[test]
    fn other_keys_are_not_the_games_and_release_all_lets_go() {
        let mut keys = HardwareKeys::default();
        assert!(!press(&mut keys, &named(NamedKey::F6)));
        assert!(!press(&mut keys, &character("q")));
        assert!(!press(&mut keys, &named(NamedKey::BrowserBack)));
        assert_eq!(keys, HardwareKeys::default());
        press(&mut keys, &named(NamedKey::ArrowLeft));
        press(&mut keys, &named(NamedKey::Control));
        press(&mut keys, &named(NamedKey::Alt));
        keys.release_all();
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        assert!(!keys.no_clip());
    }

    #[test]
    fn merging_unions_the_keys_and_keeps_the_owners_mouse() {
        let own = InputSnapshot {
            up: true,
            pad_buttons: 0b1000,
            mouse: wolf_core::MouseState {
                x: 4,
                ..wolf_core::MouseState::NONE
            },
            ..InputSnapshot::default()
        };
        let mut keys = HardwareKeys::default();
        press(&mut keys, &named(NamedKey::Enter));
        let merged = merge(own, &keys.snapshot());
        assert!(merged.up && merged.action);
        assert_eq!(merged.pad_buttons, 0b1001);
        assert_eq!(merged.mouse.x, 4);
    }

    #[test]
    fn the_launcher_steps_once_when_the_stick_leans_and_again_while_it_is_held() {
        let mut steps = StickSteps::default();
        assert_eq!(steps.set(0.2, 0.1, 0), None, "inside the dead zone");
        assert_eq!(steps.set(0.8, 0.1, 100), Some(StickDirection::Right));
        assert_eq!(
            steps.set(0.9, 0.0, 120),
            None,
            "the same side is not a new step"
        );
        assert_eq!(steps.repeat(300), None, "the first repeat waits");
        assert_eq!(steps.repeat(450), Some(StickDirection::Right));
        assert_eq!(steps.repeat(500), None);
        assert_eq!(steps.repeat(630), Some(StickDirection::Right));
        // Easing off between 25% and 35% keeps the side; under 25% lets go.
        assert_eq!(steps.set(0.3, 0.0, 640), None);
        assert!(steps.is_held());
        assert_eq!(steps.set(0.2, 0.0, 650), None);
        assert!(!steps.is_held());
        assert_eq!(steps.repeat(10_000), None);
        // A new side steps at once, with the long wait again.
        assert_eq!(steps.set(0.0, -0.9, 700), Some(StickDirection::Up));
        assert_eq!(steps.set(0.0, 0.9, 710), Some(StickDirection::Down));
        assert_eq!(steps.repeat(760), None);
        steps.release();
        assert_eq!(steps.repeat(10_000), None);
        // The stronger axis decides; an axis that is no number is a stick at rest.
        assert_eq!(steps.set(-0.6, 0.5, 0), Some(StickDirection::Left));
        steps.release();
        assert_eq!(steps.set(f64::NAN, f64::NAN, 0), None);
    }

    fn bound(bindings: &[(u32, ControlTarget, ButtonBehavior)]) -> HardwareKeys {
        let mut keys = HardwareKeys::default();
        let bindings: Vec<GamepadBinding> = bindings
            .iter()
            .map(|&(code, target, behavior)| GamepadBinding {
                code,
                target,
                behavior,
            })
            .collect();
        keys.set_bindings(&bindings);
        keys
    }

    const HOLD: ButtonBehavior = ButtonBehavior::Momentary;
    const TOGGLE: ButtonBehavior = ButtonBehavior::Toggle;

    #[test]
    fn a_button_bound_to_a_key_holds_that_key_instead_of_its_own_job() {
        let q = dik_code("KeyQ").unwrap();
        let mut keys = bound(&[(pad::X, ControlTarget::Dik(q), HOLD)]);
        assert!(press(&mut keys, &pad(pad::X)));
        let seen = keys.snapshot();
        assert!(seen.keys.is_held(q), "X presses Q");
        assert!(!seen.sub, "X is no longer Sub");
        assert_eq!(seen.pad_buttons, 0);
        assert!(keys.any());
        release(&mut keys, &pad(pad::X));
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        assert!(!keys.any());
    }

    #[test]
    fn a_key_that_is_also_an_action_holds_the_action() {
        let mut keys = bound(&[(pad::Y, ControlTarget::Dik(dik_code("Enter").unwrap()), HOLD)]);
        press(&mut keys, &pad(pad::Y));
        let seen = keys.snapshot();
        assert!(seen.action && seen.keys.is_held(dik_code("Enter").unwrap()));
        assert_eq!(seen.pad_buttons, 0b1, "the action is pad button 1");
    }

    #[test]
    fn a_toggling_dash_stays_held_until_the_next_press() {
        let shift = dik_code("ShiftLeft").unwrap();
        let mut keys = bound(&[(pad::L1, ControlTarget::Dash, TOGGLE)]);
        assert!(press(&mut keys, &pad(pad::L1)));
        let seen = keys.snapshot();
        assert!(seen.keys.is_held(shift) && seen.sub, "Dash is Left Shift");
        // An OS repeat of the held button is not a second press.
        press(&mut keys, &pad(pad::L1));
        release(&mut keys, &pad(pad::L1));
        assert!(
            keys.snapshot().keys.is_held(shift),
            "latched after the release"
        );
        assert!(keys.any());
        press(&mut keys, &pad(pad::L1));
        release(&mut keys, &pad(pad::L1));
        assert_eq!(
            keys.snapshot(),
            InputSnapshot::default(),
            "the second press lets go"
        );
        // The button no longer presses pad button 5 either way.
        press(&mut keys, &pad(pad::L1));
        assert_eq!(keys.snapshot().pad_buttons & (1 << 4), 0);
    }

    #[test]
    fn release_all_unlatches_the_toggles() {
        let mut keys = bound(&[(pad::L1, ControlTarget::Dash, TOGGLE)]);
        press(&mut keys, &pad(pad::L1));
        release(&mut keys, &pad(pad::L1));
        assert!(keys.any());
        keys.release_all();
        assert!(!keys.any());
        assert_eq!(keys.snapshot(), InputSnapshot::default());
        // The release of a button held through the reset changes nothing, and a new press latches.
        release(&mut keys, &pad(pad::L1));
        press(&mut keys, &pad(pad::L1));
        assert!(keys.snapshot().sub);
    }

    #[test]
    fn a_pad_button_target_sets_its_bit() {
        let mut keys = bound(&[
            (pad::A, ControlTarget::Pad(5), HOLD),
            (pad::B, ControlTarget::Pad(2), HOLD),
            (pad::X, ControlTarget::Pad(15), HOLD),
        ]);
        press(&mut keys, &pad(pad::A));
        let seen = keys.snapshot();
        assert_eq!(seen.pad_buttons, 1 << 4, "pad button 5");
        assert!(!seen.action, "A no longer confirms");
        release(&mut keys, &pad(pad::A));
        press(&mut keys, &pad(pad::B));
        let seen = keys.snapshot();
        assert!(seen.cancel && !seen.action);
        assert_eq!(seen.pad_buttons, 0b10);
        release(&mut keys, &pad(pad::B));
        press(&mut keys, &pad(pad::X));
        assert_eq!(keys.snapshot().pad_buttons, 1 << 14);
    }

    #[test]
    fn the_core_actions_and_directions_can_be_bound() {
        let cases = [
            (ControlTarget::Confirm, (true, false, false)),
            (ControlTarget::Cancel, (false, true, false)),
            (ControlTarget::Sub, (false, false, true)),
        ];
        for (target, (action, cancel, sub)) in cases {
            let mut keys = bound(&[(pad::L2, target, HOLD)]);
            press(&mut keys, &pad(pad::L2));
            let seen = keys.snapshot();
            assert_eq!(
                (seen.action, seen.cancel, seen.sub),
                (action, cancel, sub),
                "{target:?}"
            );
        }
        let mut keys = bound(&[(pad::R2, ControlTarget::Left, HOLD)]);
        press(&mut keys, &pad(pad::R2));
        let seen = keys.snapshot();
        assert!(seen.left && !seen.right);
        assert_eq!(seen.pad_buttons, 0, "R2 is no longer pad button 8");
    }

    #[test]
    fn a_button_bound_to_fast_forward_holds_it_and_the_default_r1_gives_it_up() {
        let mut keys = bound(&[(pad::R2, ControlTarget::FastForward, HOLD)]);
        assert!(!keys.fast_forward_held());
        press(&mut keys, &pad(pad::R2));
        assert!(keys.fast_forward_held());
        assert_eq!(keys.snapshot(), InputSnapshot::default(), "not a game key");
        release(&mut keys, &pad(pad::R2));
        assert!(!keys.fast_forward_held());
        // R1 is rebound to something else: it no longer fast-forwards.
        let mut keys = bound(&[(pad::R1, ControlTarget::Confirm, HOLD)]);
        press(&mut keys, &pad(pad::R1));
        assert!(!keys.fast_forward_held());
        assert!(keys.snapshot().action);
        // A latched fast-forward stays on.
        let mut keys = bound(&[(pad::L2, ControlTarget::FastForward, TOGGLE)]);
        press(&mut keys, &pad(pad::L2));
        release(&mut keys, &pad(pad::L2));
        assert!(keys.fast_forward_held());
    }

    #[test]
    fn a_button_bound_to_the_settings_asks_once_per_press() {
        let mut keys = bound(&[(pad::SELECT, ControlTarget::Settings, HOLD)]);
        assert!(!keys.take_settings_request());
        assert!(press(&mut keys, &pad(pad::SELECT)));
        press(&mut keys, &pad(pad::SELECT));
        assert!(keys.take_settings_request());
        assert!(!keys.take_settings_request(), "taken");
        assert_eq!(keys.snapshot(), InputSnapshot::default(), "not a game key");
        release(&mut keys, &pad(pad::SELECT));
        press(&mut keys, &pad(pad::SELECT));
        assert!(keys.take_settings_request());
        // A toggle asks on each press, not on each release.
        let mut keys = bound(&[(pad::SELECT, ControlTarget::Settings, TOGGLE)]);
        press(&mut keys, &pad(pad::SELECT));
        release(&mut keys, &pad(pad::SELECT));
        assert!(keys.take_settings_request());
        assert!(!keys.take_settings_request());
        // A reset forgets a request nobody took.
        press(&mut keys, &pad(pad::SELECT));
        keys.release_all();
        assert!(!keys.take_settings_request());
    }

    #[test]
    fn the_buttons_without_a_binding_keep_their_jobs() {
        let mut keys = bound(&[(pad::X, ControlTarget::Dik(0x10), HOLD)]);
        press(&mut keys, &pad(pad::A));
        assert!(keys.snapshot().action, "A still confirms");
        release(&mut keys, &pad(pad::A));
        press(&mut keys, &pad(pad::R1));
        assert!(keys.fast_forward_held());
        assert_eq!(keys.snapshot().pad_buttons, 1 << 5);
        release(&mut keys, &pad(pad::R1));
        press(&mut keys, &pad(pad::DPAD_UP));
        assert!(keys.snapshot().up);
        release(&mut keys, &pad(pad::DPAD_UP));
        press(&mut keys, &named(NamedKey::Enter));
        assert!(keys.snapshot().action, "the keyboard is untouched");
        // The left thumb's click was nobody's; bound, it is.
        let mut keys = bound(&[(106, ControlTarget::Cancel, HOLD)]);
        assert!(press(&mut keys, &pad(106)));
        assert!(keys.snapshot().cancel);
        assert!(press(&mut keys, &pad(pad::THUMBR)));
        assert_eq!(
            keys.snapshot().pad_buttons & (1 << 11),
            1 << 11,
            "the right thumb keeps its number"
        );
    }

    #[test]
    fn new_bindings_let_go_of_everything_and_the_same_ones_change_nothing() {
        let mut keys = bound(&[(pad::L1, ControlTarget::Dash, TOGGLE)]);
        press(&mut keys, &pad(pad::L1));
        let same = [GamepadBinding {
            code: pad::L1,
            target: ControlTarget::Dash,
            behavior: TOGGLE,
        }];
        keys.set_bindings(&same);
        assert!(keys.snapshot().sub, "the latch survives the same bindings");
        keys.set_bindings(&[]);
        assert!(!keys.any(), "no bindings, nothing latched");
        // Without a binding the button is its old self again.
        press(&mut keys, &pad(pad::L1));
        assert_eq!(keys.snapshot().pad_buttons, 1 << 4);
    }
}
