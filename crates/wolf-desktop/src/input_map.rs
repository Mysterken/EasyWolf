//! Keyboard mapping from winit key events to [`InputSnapshot`].
//!
//! | Keys                     | Field    |
//! | ------------------------ | -------- |
//! | Arrow Up / Numpad 8      | `up`     |
//! | Arrow Down / Numpad 2    | `down`   |
//! | Arrow Left / Numpad 4    | `left`   |
//! | Arrow Right / Numpad 6   | `right`  |
//! | Z / Enter / Space        | `action` |
//! | X / Escape / Backspace   | `cancel` |
//! | C / Left / Right Shift   | `sub`    |
//!
//! The Sub key is C: the Base System's key reset writes keyboard code 146
//! (100 + `DIK_C`) into system variable 54, "Sub (Keyboard)", next to 144 (Z)
//! for confirm and 145 (X) for cancel.
//!
//! The letters are not directions: Game.exe walks with the arrows and the numpad's 2, 4, 6 and 8,
//! and a game reads the letters for itself (a game can dash on A held with a direction).
//!
//! Every key with a `DirectInput` code is also held in
//! [`InputSnapshot::keys`], for command 123's keyboard reads.

use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};
use wolf_core::InputSnapshot;
use wolf_host::pack_config::ControlsPolicy;
use wolf_host_ui::PlayPanelKind;
use wolf_render::HudKey;

/// The diagnostic panel key `code` is, if it is one. The function keys are
/// the manual's (`01debug`): `F3` the debug window (the engine tab), `F7` the
/// picture list, `F8` the debug data (the engine tab, which counts what is
/// loaded) and `F9` the variable list; `F1` stays the engine tab. `Tab` the next tab, `Escape` closes, the
/// horizontal arrows page the variables and the vertical ones scroll the lists.
/// `F4` is not one: it is the screen size key ([`SystemKey::ChangeScreenSize`]).
pub fn hud_key(code: KeyCode) -> Option<HudKey> {
    Some(match code {
        KeyCode::F1 | KeyCode::F3 | KeyCode::F8 => HudKey::Engine,
        KeyCode::F7 => HudKey::Pictures,
        KeyCode::F9 => HudKey::Variables,
        KeyCode::Escape => HudKey::Close,
        KeyCode::ArrowLeft => HudKey::PagePrevious,
        KeyCode::ArrowRight => HudKey::PageNext,
        KeyCode::ArrowUp => HudKey::ScrollUp,
        KeyCode::ArrowDown => HudKey::ScrollDown,
        KeyCode::Tab => HudKey::TabNext,
        _ => return None,
    })
}

/// What a player's function key does to the window or the game besides the
/// panel's ([`hud_key`]); the manual's `01control` keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemKey {
    /// `F4`: the window one size larger (1x, 2x, 3x, then 1x again); out of full screen first.
    ChangeScreenSize,
    /// `F11`: the game screen maximized, and back at the next press.
    ToggleFullscreen,
    /// `F12`: back to the title screen.
    ReturnToTitle,
}

/// The panel `code` opens and closes: Page Up the messages, Page Down "Save anywhere".
pub fn panel_key(code: KeyCode) -> Option<PlayPanelKind> {
    match code {
        KeyCode::PageUp => Some(PlayPanelKind::Messages),
        KeyCode::PageDown => Some(PlayPanelKind::SaveAnywhere),
        _ => None,
    }
}

/// The system key `code` is, if it is one.
pub fn system_key(code: KeyCode) -> Option<SystemKey> {
    match code {
        KeyCode::F4 => Some(SystemKey::ChangeScreenSize),
        KeyCode::F11 => Some(SystemKey::ToggleFullscreen),
        KeyCode::F12 => Some(SystemKey::ReturnToTitle),
        _ => None,
    }
}

/// Whether `code` is a developer fast-forward key (`F5` or the backquote), which held runs the
/// game's ticks several at a time while the developer options are unlocked.
pub fn is_fast_forward_key(code: KeyCode) -> bool {
    matches!(code, KeyCode::F5 | KeyCode::Backquote)
}

/// Whether `code` is the developer pause key (`F6`), which stops the game's ticks and starts
/// them again while the developer options are unlocked.
pub fn is_debug_pause_key(code: KeyCode) -> bool {
    code == KeyCode::F6
}

/// Whether `code` is the developer frame-step key (`.`), which runs one tick while paused.
pub fn is_frame_step_key(code: KeyCode) -> bool {
    code == KeyCode::Period
}

/// A developer savestate or bug bundle key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugToolKey {
    /// `Shift+F6`: saves the game as a savestate (`quicksave.ewstate`).
    QuickSave,
    /// `Shift+F7`: loads that savestate back.
    QuickLoad,
    /// `F10`: saves a bug bundle (`.ewbug.zip`).
    BugBundle,
    /// `Shift+F9`: saves in memory and loads at once, the start of the bundle's recording.
    TestStart,
}

/// The developer savestate or bundle key `code` is with Shift held (`shift`) or not. `F6` and
/// `F7` without Shift stay the pause and the Pictures tab.
pub fn debug_tool_key(code: KeyCode, shift: bool) -> Option<DebugToolKey> {
    match (code, shift) {
        (KeyCode::F6, true) => Some(DebugToolKey::QuickSave),
        (KeyCode::F7, true) => Some(DebugToolKey::QuickLoad),
        (KeyCode::F9, true) => Some(DebugToolKey::TestStart),
        (KeyCode::F10, _) => Some(DebugToolKey::BugBundle),
        _ => None,
    }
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
    /// Records `code` going down or up. True when it is a key of the chord; the game still sees
    /// it.
    pub fn key(&mut self, code: KeyCode, pressed: bool) -> bool {
        match code {
            KeyCode::ControlLeft | KeyCode::ControlRight => self.ctrl_held = pressed,
            KeyCode::AltLeft => self.alt_held = pressed,
            _ => return false,
        }
        true
    }

    /// Both keys of the chord are held.
    pub fn held(self) -> bool {
        self.ctrl_held && self.alt_held
    }
}

/// Tracks held keys by physical position, so the layout (QWERTY, AZERTY, ...)
/// does not move the bindings.
///
/// A press is also latched until [`sample_and_clear`](Self::sample_and_clear)
/// reads it, so a tap whose release arrives before the next tick still counts
/// for that tick.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct InputMap {
    /// What is held now.
    pub snapshot: InputSnapshot,
    /// What went down since the last sample, held or not.
    pub latched: InputSnapshot,
}

impl InputMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a key press or release; unbound keys are ignored.
    pub fn handle_key(&mut self, physical_key: PhysicalKey, state: ElementState) {
        let PhysicalKey::Code(code) = physical_key else {
            return;
        };
        let pressed = state.is_pressed();
        let s = &mut self.snapshot;
        let l = &mut self.latched;
        // winit's `KeyCode` names are the DOM `code` names.
        if let Some(dik) = wolf_core::dik_code(&format!("{code:?}")) {
            s.keys.set(dik, pressed);
            if pressed {
                l.keys.set(dik, true);
            }
        }
        let fields = match code {
            KeyCode::ArrowUp | KeyCode::Numpad8 => (&mut s.up, &mut l.up),
            KeyCode::ArrowDown | KeyCode::Numpad2 => (&mut s.down, &mut l.down),
            KeyCode::ArrowLeft | KeyCode::Numpad4 => (&mut s.left, &mut l.left),
            KeyCode::ArrowRight | KeyCode::Numpad6 => (&mut s.right, &mut l.right),
            // The fixed keys; Z, X and C are rebindable (system variables 52..=54), so they only
            // set their `DIK_*` bit above and the core resolves them.
            KeyCode::Enter | KeyCode::Space | KeyCode::NumpadEnter => {
                (&mut s.action, &mut l.action)
            }
            KeyCode::Escape | KeyCode::Backspace | KeyCode::Numpad0 | KeyCode::Insert => {
                (&mut s.cancel, &mut l.cancel)
            }
            KeyCode::ShiftLeft | KeyCode::ShiftRight => (&mut s.sub, &mut l.sub),
            _ => return,
        };
        *fields.0 = pressed;
        // A release never clears the latch: the tick that reads it must still see the tap.
        if pressed {
            *fields.1 = true;
        }
    }

    /// What the next tick sees: the keys held now plus every key that went down since the last
    /// call, even if it has been released again. The latch is emptied.
    pub fn sample_and_clear(&mut self) -> InputSnapshot {
        let (s, l) = (self.snapshot, self.latched);
        self.latched = InputSnapshot::default();
        InputSnapshot {
            up: s.up || l.up,
            down: s.down || l.down,
            left: s.left || l.left,
            right: s.right || l.right,
            action: s.action || l.action,
            cancel: s.cancel || l.cancel,
            sub: s.sub || l.sub,
            keys: s.keys.union(&l.keys),
            ..s
        }
    }

    /// [`Self::sample_and_clear`], then the pack's keyboard rules (`wasd_movement`,
    /// `[controls.keys]`) over the keys the player pressed, before a gamepad or the Quick Actions
    /// island add theirs.
    pub fn sample_with_rules(&mut self, controls: &ControlsPolicy) -> InputSnapshot {
        let mut sampled = self.sample_and_clear();
        if controls.has_key_rules() {
            controls.apply_wasd_and_remaps(&mut sampled);
        }
        sampled
    }

    /// Releases every key, e.g. when the window loses focus and further
    /// release events would not arrive.
    pub fn release_all(&mut self) {
        self.snapshot = InputSnapshot::default();
        self.latched = InputSnapshot::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use winit::keyboard::NativeKeyCode;
    use wolf_core::{Direction, KeyboardKeys};

    fn press(map: &mut InputMap, code: KeyCode) {
        map.handle_key(PhysicalKey::Code(code), ElementState::Pressed);
    }

    fn release(map: &mut InputMap, code: KeyCode) {
        map.handle_key(PhysicalKey::Code(code), ElementState::Released);
    }

    /// `snapshot` without its keyboard keys: the game keys alone.
    fn buttons(snapshot: InputSnapshot) -> InputSnapshot {
        InputSnapshot {
            keys: KeyboardKeys::NONE,
            ..snapshot
        }
    }

    /// The single field each key drives, read back from a fresh snapshot.
    fn field_for(code: KeyCode) -> InputSnapshot {
        let mut map = InputMap::new();
        press(&mut map, code);
        buttons(map.snapshot)
    }

    #[test]
    fn hud_keys_and_the_developer_keys() {
        assert_eq!(hud_key(KeyCode::F1), Some(HudKey::Engine));
        assert_eq!(hud_key(KeyCode::F3), Some(HudKey::Engine));
        assert_eq!(hud_key(KeyCode::F7), Some(HudKey::Pictures));
        assert_eq!(hud_key(KeyCode::F8), Some(HudKey::Engine));
        assert_eq!(system_key(KeyCode::F11), Some(SystemKey::ToggleFullscreen));
        assert_eq!(system_key(KeyCode::F12), Some(SystemKey::ReturnToTitle));
        assert_eq!(system_key(KeyCode::F9), None);
        assert_eq!(hud_key(KeyCode::F11), None);
        assert_eq!(hud_key(KeyCode::F12), None);
        assert_eq!(hud_key(KeyCode::F4), None);
        assert_eq!(system_key(KeyCode::F4), Some(SystemKey::ChangeScreenSize));
        assert_eq!(hud_key(KeyCode::F9), Some(HudKey::Variables));
        assert_eq!(hud_key(KeyCode::Escape), Some(HudKey::Close));
        assert_eq!(hud_key(KeyCode::ArrowLeft), Some(HudKey::PagePrevious));
        assert_eq!(hud_key(KeyCode::ArrowRight), Some(HudKey::PageNext));
        assert_eq!(hud_key(KeyCode::ArrowUp), Some(HudKey::ScrollUp));
        assert_eq!(hud_key(KeyCode::ArrowDown), Some(HudKey::ScrollDown));
        assert_eq!(hud_key(KeyCode::Tab), Some(HudKey::TabNext));
        assert_eq!(hud_key(KeyCode::KeyZ), None);
        assert!(is_fast_forward_key(KeyCode::F5));
        assert!(is_debug_pause_key(KeyCode::F6));
        assert!(!is_debug_pause_key(KeyCode::F5));
        assert!(is_frame_step_key(KeyCode::Period));
        assert!(!is_frame_step_key(KeyCode::Comma));
        assert_eq!(hud_key(KeyCode::F6), None, "F6 is no panel key");
        assert_eq!(system_key(KeyCode::F6), None, "F6 is no system key");
        assert!(is_fast_forward_key(KeyCode::Backquote));
        assert!(!is_fast_forward_key(KeyCode::F4));
    }

    #[test]
    fn shift_turns_f6_and_f7_into_the_savestate_keys_and_f10_is_the_bundle() {
        assert_eq!(
            debug_tool_key(KeyCode::F6, true),
            Some(DebugToolKey::QuickSave)
        );
        assert_eq!(
            debug_tool_key(KeyCode::F7, true),
            Some(DebugToolKey::QuickLoad)
        );
        assert_eq!(debug_tool_key(KeyCode::F6, false), None, "F6 is the pause");
        assert_eq!(debug_tool_key(KeyCode::F7, false), None, "F7 is a tab");
        assert_eq!(
            debug_tool_key(KeyCode::F10, false),
            Some(DebugToolKey::BugBundle)
        );
        assert_eq!(
            debug_tool_key(KeyCode::F10, true),
            Some(DebugToolKey::BugBundle)
        );
        assert_eq!(debug_tool_key(KeyCode::F8, true), None);
        assert_eq!(
            debug_tool_key(KeyCode::F9, true),
            Some(DebugToolKey::TestStart)
        );
        assert_eq!(debug_tool_key(KeyCode::F9, false), None, "F9 is a tab");
        assert_eq!(hud_key(KeyCode::F10), None, "F10 is no panel key");
        assert_eq!(system_key(KeyCode::F10), None, "F10 is no system key");
    }

    #[test]
    fn maps_arrow_keys() {
        let cases = [
            (KeyCode::ArrowUp, Direction::Up),
            (KeyCode::ArrowDown, Direction::Down),
            (KeyCode::ArrowLeft, Direction::Left),
            (KeyCode::ArrowRight, Direction::Right),
        ];
        for (code, direction) in cases {
            let mut map = InputMap::new();
            press(&mut map, code);
            assert_eq!(map.snapshot.direction(), Some(direction), "{code:?}");
            release(&mut map, code);
            assert_eq!(map.snapshot, InputSnapshot::default(), "{code:?} released");
        }
    }

    #[test]
    fn maps_the_numpad_directions() {
        assert_eq!(field_for(KeyCode::Numpad8), field_for(KeyCode::ArrowUp));
        assert_eq!(field_for(KeyCode::Numpad4), field_for(KeyCode::ArrowLeft));
        assert_eq!(field_for(KeyCode::Numpad2), field_for(KeyCode::ArrowDown));
        assert_eq!(field_for(KeyCode::Numpad6), field_for(KeyCode::ArrowRight));
        let mut map = InputMap::new();
        for code in [
            KeyCode::Numpad8,
            KeyCode::Numpad4,
            KeyCode::Numpad2,
            KeyCode::Numpad6,
        ] {
            press(&mut map, code);
        }
        let s = map.snapshot;
        assert!(s.up && s.left && s.down && s.right);
        // The numpad key is still a DirectInput key for command 123.
        assert!(s.keys.is_held(0x48) && s.keys.is_held(0x4B));
    }

    #[test]
    fn the_letters_are_keys_for_the_game_not_directions() {
        // A game can dash on A held with a direction: A must not walk left.
        for code in [KeyCode::KeyW, KeyCode::KeyA, KeyCode::KeyS, KeyCode::KeyD] {
            let mut map = InputMap::new();
            press(&mut map, code);
            assert_eq!(buttons(map.snapshot), InputSnapshot::default(), "{code:?}");
            assert!(map.snapshot.keys.is_held(match code {
                KeyCode::KeyW => 0x11,
                KeyCode::KeyA => 0x1E,
                KeyCode::KeyS => 0x1F,
                _ => 0x20,
            }));
        }
    }

    #[test]
    fn maps_action_cancel_and_sub() {
        for code in [KeyCode::Enter, KeyCode::Space, KeyCode::NumpadEnter] {
            let s = field_for(code);
            assert!(s.action, "{code:?}");
            assert_eq!(
                InputSnapshot { action: false, ..s },
                InputSnapshot::default()
            );
        }
        for code in [
            KeyCode::Escape,
            KeyCode::Backspace,
            KeyCode::Numpad0,
            KeyCode::Insert,
        ] {
            let s = field_for(code);
            assert!(s.cancel, "{code:?}");
            assert_eq!(
                InputSnapshot { cancel: false, ..s },
                InputSnapshot::default()
            );
        }
        for code in [KeyCode::ShiftLeft, KeyCode::ShiftRight] {
            let s = field_for(code);
            assert!(s.sub, "{code:?}");
            assert_eq!(InputSnapshot { sub: false, ..s }, InputSnapshot::default());
        }
    }

    #[test]
    fn z_x_c_only_set_their_dik_bits_for_the_core_to_bind() {
        for (code, dik) in [
            (KeyCode::KeyZ, 0x2C),
            (KeyCode::KeyX, 0x2D),
            (KeyCode::KeyC, 0x2E),
        ] {
            let mut map = InputMap::new();
            press(&mut map, code);
            assert!(map.snapshot.keys.is_held(dik), "{code:?}");
            assert_eq!(buttons(map.snapshot), InputSnapshot::default(), "{code:?}");
            assert!(map.sample_and_clear().keys.is_held(dik), "{code:?}");
        }
    }

    #[test]
    fn release_clears_only_its_field() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::ShiftLeft);
        press(&mut map, KeyCode::Enter);
        press(&mut map, KeyCode::ArrowRight);
        release(&mut map, KeyCode::Enter);
        let s = map.snapshot;
        assert!(s.sub && s.right && !s.action);
        // Either binding releases the shared field.
        press(&mut map, KeyCode::Numpad6);
        release(&mut map, KeyCode::ArrowRight);
        assert!(!map.snapshot.right);
    }

    #[test]
    fn ignores_unbound_and_unidentified_keys() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyQ);
        press(&mut map, KeyCode::F1);
        map.handle_key(
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            ElementState::Pressed,
        );
        assert_eq!(buttons(map.snapshot), InputSnapshot::default());
    }

    #[test]
    fn no_clip_takes_alt_and_ctrl_together_and_never_a_bare_ctrl() {
        for ctrl in [KeyCode::ControlLeft, KeyCode::ControlRight] {
            let mut chord = NoClipChord::default();
            assert!(chord.key(ctrl, true));
            assert!(!chord.held(), "a bare {ctrl:?} is the game's");
            assert!(chord.key(KeyCode::AltLeft, true));
            assert!(chord.held(), "Alt+{ctrl:?}");
            chord.key(ctrl, false);
            assert!(!chord.held(), "Alt alone");
        }
        let mut chord = NoClipChord::default();
        chord.key(KeyCode::ControlLeft, true);
        assert!(!chord.key(KeyCode::AltRight, true), "AltGr");
        assert!(!chord.key(KeyCode::ShiftLeft, true));
        assert!(!chord.held());
    }

    #[test]
    fn every_key_is_held_by_its_directinput_code() {
        // winit's `Debug` names are the DOM codes `dik_code` reads.
        let mut map = InputMap::new();
        let codes = [
            (KeyCode::KeyQ, 0x10),
            (KeyCode::KeyZ, 0x2C),
            (KeyCode::F1, 0x3B),
            (KeyCode::ControlLeft, 0x1D),
            (KeyCode::ControlRight, 0x9D),
            (KeyCode::AltLeft, 0x38),
            (KeyCode::ArrowUp, 0xC8),
            (KeyCode::Numpad5, 0x4C),
            (KeyCode::SuperLeft, 0xDB),
        ];
        for (code, _) in codes {
            press(&mut map, code);
        }
        for (code, dik) in codes {
            assert!(map.snapshot.keys.is_held(dik), "{code:?}");
        }
        release(&mut map, KeyCode::ControlLeft);
        assert!(!map.snapshot.keys.is_held(0x1D));
        map.release_all();
        assert_eq!(map.snapshot.keys, KeyboardKeys::NONE);
    }

    #[test]
    fn release_all_clears_held_keys() {
        let mut map = InputMap::new();
        for code in [KeyCode::ArrowUp, KeyCode::ShiftRight, KeyCode::Space] {
            press(&mut map, code);
        }
        map.release_all();
        assert_eq!(map.snapshot, InputSnapshot::default());
    }

    #[test]
    fn a_tap_between_two_samples_is_not_lost() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::Escape);
        release(&mut map, KeyCode::Escape);
        assert!(!map.snapshot.cancel, "no longer held");
        let first = map.sample_and_clear();
        assert!(first.cancel);
        assert!(first.keys.is_held(0x01), "the DirectInput bit latches too");
        let second = map.sample_and_clear();
        assert!(!second.cancel);
        assert_eq!(second.keys, KeyboardKeys::NONE);
    }

    #[test]
    fn a_held_key_is_sampled_every_time() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::ArrowLeft);
        assert!(map.sample_and_clear().left);
        assert!(map.sample_and_clear().left, "still held");
        release(&mut map, KeyCode::ArrowLeft);
        assert!(!map.sample_and_clear().left);
    }

    #[test]
    fn release_all_drops_the_latch() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::Enter);
        map.release_all();
        assert_eq!(map.sample_and_clear(), InputSnapshot::default());
    }

    fn controls(manifest: &str) -> ControlsPolicy {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        PackConfig::parse(manifest)
            .resolve(TargetPlatform::Desktop)
            .controls()
            .clone()
    }

    #[test]
    fn a_pack_without_key_rules_samples_like_the_plain_map() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyW);
        press(&mut map, KeyCode::KeyE);
        let mut plain = map;
        assert_eq!(
            map.sample_with_rules(&controls("schema = 1\n")),
            plain.sample_and_clear()
        );
    }

    #[test]
    fn wasd_movement_walks_with_w_a_s_d() {
        let policy = controls("[controls]\nwasd_movement = true\n");
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyW);
        press(&mut map, KeyCode::KeyD);
        let sampled = map.sample_with_rules(&policy);
        assert!(sampled.up && sampled.right && !sampled.down && !sampled.left);
        // The letters stay keys the game can read.
        assert!(sampled.keys.is_held(0x11) && sampled.keys.is_held(0x20));
        release(&mut map, KeyCode::KeyW);
        release(&mut map, KeyCode::KeyD);
        assert!(!map.sample_with_rules(&policy).up);
    }

    #[test]
    fn w_a_s_d_do_not_walk_unless_the_pack_asks() {
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyW);
        press(&mut map, KeyCode::KeyA);
        let sampled = map.sample_with_rules(&controls("[controls]\nwasd_movement = false\n"));
        assert!(!sampled.up && !sampled.left);
    }

    #[test]
    fn a_tapped_wasd_key_still_walks_for_the_tick_that_reads_it() {
        let policy = controls("[controls]\nwasd_movement = true\n");
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyS);
        release(&mut map, KeyCode::KeyS);
        assert!(map.sample_with_rules(&policy).down, "the latched tap");
        assert!(!map.sample_with_rules(&policy).down, "gone after one tick");
    }

    #[test]
    fn key_remaps_hold_the_action_or_key_they_name() {
        let policy = controls("[controls.keys]\nE = \"confirm\"\nQ = \"cancel\"\nTab = \"M\"\n");
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyE);
        let sampled = map.sample_with_rules(&policy);
        assert!(sampled.action && !sampled.cancel);
        assert!(sampled.keys.is_held(0x12), "E stays a key too");
        release(&mut map, KeyCode::KeyE);
        assert!(!map.sample_with_rules(&policy).action);

        press(&mut map, KeyCode::KeyQ);
        assert!(map.sample_with_rules(&policy).cancel);
        release(&mut map, KeyCode::KeyQ);

        press(&mut map, KeyCode::Tab);
        let sampled = map.sample_with_rules(&policy);
        assert!(sampled.keys.is_held(0x32), "Tab reads as M");
        assert!(sampled.keys.is_held(0x0F), "and as Tab");
    }

    #[test]
    fn two_keys_for_one_target_do_not_release_each_other() {
        let policy = controls("[controls.keys]\nE = \"confirm\"\nF = \"confirm\"\n");
        let mut map = InputMap::new();
        press(&mut map, KeyCode::KeyE);
        press(&mut map, KeyCode::KeyF);
        release(&mut map, KeyCode::KeyF);
        assert!(
            map.sample_with_rules(&policy).action,
            "E is still held, so confirm is"
        );
    }

    #[test]
    fn a_remap_adds_to_the_keys_own_effect() {
        // Space already confirms; remapping it to cancel adds cancel and keeps confirm.
        let policy = controls("[controls.keys]\nSpace = \"cancel\"\n");
        let mut map = InputMap::new();
        press(&mut map, KeyCode::Space);
        let sampled = map.sample_with_rules(&policy);
        assert!(sampled.action && sampled.cancel);
    }
}
