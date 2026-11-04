// crates/wolf-android/src/hardware_keys.rs
//! The keys of a hardware keyboard or gamepad (a controller that Android reports as keys)
//! while a game runs: the arrows or D-pad, the confirm, cancel and sub keys, and Ctrl (no-clip).
//! They join the on-screen gamepad's input for the game ([`HardwareKeys::snapshot`]), so a
//! controller plays the game without a touch.
//!
//! | Key                         | Game key                        |
//! | --------------------------- | ------------------------------- |
//! | arrows                      | `up` / `down` / `left` / `right` |
//! | `Enter`, `Space`, `Z`       | `action` (pad button 1)         |
//! | `Escape`, `X`               | `cancel` (pad button 2)         |
//! | `Shift`, `C`                | `sub` (pad button 3)            |
//! | `Ctrl`                      | no-clip while held              |
//! | `F5`, `` ` `` (`KEYCODE_F5`, `KEYCODE_GRAVE`) | developer fast-forward while held |
//!
//! The Back button is not here: it is the cancel key through the app's own hold.

use winit::event::ElementState;
use winit::keyboard::{Key, NamedKey};
use wolf_core::{InputSnapshot, KeyboardKeys, dik_code};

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
    F5,
    Backquote,
}

impl Held {
    const ALL: [Self; 14] = [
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
        Self::F5,
        Self::Backquote,
    ];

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
            Key::Named(NamedKey::F5) => Some(Self::F5),
            Key::Character(text) if text.as_str() == "`" => Some(Self::Backquote),
            Key::Character(text) if text.eq_ignore_ascii_case("z") => Some(Self::Z),
            Key::Character(text) if text.eq_ignore_ascii_case("x") => Some(Self::X),
            Key::Character(text) if text.eq_ignore_ascii_case("c") => Some(Self::C),
            _ => None,
        }
    }

    const fn bit(self) -> u16 {
        1 << self as u16
    }

    /// The DOM `code` whose `DirectInput` key command 123's keyboard reads see.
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
            Self::F5 => "F5",
            Self::Backquote => "Backquote",
        }
    }
}

/// The game keys held on a hardware keyboard or controller.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HardwareKeys {
    held: u16,
}

impl HardwareKeys {
    /// Records `key` going down or up. True when it is one the game reads (the caller then keeps
    /// it from anything else); a key it does not know changes nothing.
    pub fn key(&mut self, key: &Key, state: ElementState) -> bool {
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

    /// Lets go of every key: their releases will not come (the window lost the focus, or a modal
    /// took the keyboard).
    pub fn release_all(&mut self) {
        self.held = 0;
    }

    /// Whether any key is held.
    pub fn any(&self) -> bool {
        self.held != 0
    }

    /// Ctrl is held: the hero walks through walls.
    pub fn no_clip(&self) -> bool {
        self.is(Held::Control)
    }

    /// A developer fast-forward key (`F5` or the backquote) is held.
    pub fn fast_forward_held(&self) -> bool {
        self.is(Held::F5) || self.is(Held::Backquote)
    }

    fn is(&self, key: Held) -> bool {
        self.held & key.bit() != 0
    }

    /// The game keys held, for the next tick.
    pub fn snapshot(&self) -> InputSnapshot {
        let any = |keys: &[Held]| keys.iter().any(|&key| self.is(key));
        let action = any(&[Held::Enter, Held::Space, Held::Z]);
        let cancel = any(&[Held::Escape, Held::X]);
        let sub = any(&[Held::Shift, Held::C]);
        let mut keys = KeyboardKeys::NONE;
        for key in Held::ALL.into_iter().filter(|&key| self.is(key)) {
            if let Some(dik) = dik_code(key.code()) {
                keys.set(dik, true);
            }
        }
        InputSnapshot {
            up: self.is(Held::Up),
            down: self.is(Held::Down),
            left: self.is(Held::Left),
            right: self.is(Held::Right),
            action,
            cancel,
            sub,
            keys,
            pad_buttons: u16::from(action) | u16::from(cancel) << 1 | u16::from(sub) << 2,
            ..InputSnapshot::default()
        }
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
        mouse: own.mouse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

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
    fn control_is_no_clip_and_the_game_still_sees_it() {
        let mut keys = HardwareKeys::default();
        assert!(!keys.no_clip());
        press(&mut keys, &named(NamedKey::Control));
        assert!(keys.no_clip());
        release(&mut keys, &named(NamedKey::Control));
        assert!(!keys.no_clip());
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

    #[test]
    fn other_keys_are_not_the_games_and_release_all_lets_go() {
        let mut keys = HardwareKeys::default();
        assert!(!press(&mut keys, &named(NamedKey::F6)));
        assert!(!press(&mut keys, &character("q")));
        assert!(!press(&mut keys, &named(NamedKey::BrowserBack)));
        assert_eq!(keys, HardwareKeys::default());
        press(&mut keys, &named(NamedKey::ArrowLeft));
        press(&mut keys, &named(NamedKey::Control));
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
}
