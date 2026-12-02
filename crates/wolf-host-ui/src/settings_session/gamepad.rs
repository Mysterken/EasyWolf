// crates/wolf-host-ui/src/settings_session/gamepad.rs
//! The session's side of the gamepad remapping list on the Controls tab: which targets it lists,
//! the bindings the player has made, and the capture that waits for the next controller button.
//!
//! The front end that reads a controller as keys (Android) sets the list up for a game
//! ([`SettingsSession::set_gamepad_remap`]), feeds it the button presses that arrive while a
//! capture waits ([`SettingsSession::capture_gamepad_button`]) and takes the bindings after every
//! change ([`SettingsSession::take_gamepad_bindings`]) to apply and keep them.

use wolf_core::QuickKey;
use wolf_host::custom_controls::{
    ButtonBehavior, ControlTarget, CustomControlsProfile, GamepadBinding, android_button_name,
};

use super::{SettingsContext, SettingsSession};
use crate::slint_overlay::{GamepadRemapRow, SlintEvent};

/// What the front end sets the remapping list up with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GamepadRemapSetup {
    /// The keys the controls scan found in the game
    /// ([`wolf_core::KeyRequirements::suggested_quick_keys`]): listed first.
    pub game_keys: Vec<QuickKey>,
    /// The bindings the player has made so far.
    pub bindings: Vec<GamepadBinding>,
}

/// The remapping list: its targets, in the order it shows them, and what is bound.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GamepadRemap {
    targets: Vec<ControlTarget>,
    profile: CustomControlsProfile,
    /// The line that waits for the next controller button.
    capture: Option<usize>,
    /// The bindings changed since [`SettingsSession::take_gamepad_bindings`].
    changed: bool,
}

impl GamepadRemap {
    /// The list for `setup`: the game's own keys first, then the core actions, then whatever else
    /// is bound (so that no binding is out of sight).
    pub(super) fn new(setup: GamepadRemapSetup) -> Self {
        let mut profile = CustomControlsProfile::new();
        profile.gamepad = setup.bindings;
        let profile = profile.sanitized();
        let mut targets: Vec<ControlTarget> = Vec::new();
        let listed = setup
            .game_keys
            .into_iter()
            .filter_map(ControlTarget::from_quick_key)
            .chain(ControlTarget::CORE)
            .chain(profile.gamepad.iter().map(|binding| binding.target));
        for target in listed {
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        Self {
            targets,
            profile,
            capture: None,
            changed: false,
        }
    }

    fn rows(&self) -> Vec<GamepadRemapRow> {
        self.targets
            .iter()
            .enumerate()
            .map(|(at, &target)| {
                let binding = self.profile.binding_for(target);
                GamepadRemapRow {
                    target: target.display_name(),
                    button: binding
                        .map(|binding| android_button_name(binding.code).to_owned())
                        .unwrap_or_default(),
                    bound: binding.is_some(),
                    toggle: binding.is_some_and(|b| b.behavior == ButtonBehavior::Toggle),
                    capturing: self.capture == Some(at),
                }
            })
            .collect()
    }

    /// Binds the button `code` to the target that waits, as a momentary button (the player flips
    /// it with the Hold / Toggle pill; a target that was a toggle stays one). False when nothing
    /// waits or the button is not one a player may remap.
    fn capture_button(&mut self, code: u32) -> bool {
        let Some(&target) = self.capture.and_then(|at| self.targets.get(at)) else {
            return false;
        };
        if !GamepadBinding::is_remappable(code) {
            return false;
        }
        let behavior = self
            .profile
            .binding_for(target)
            .map_or(ButtonBehavior::Momentary, |binding| binding.behavior);
        self.capture = None;
        self.changed |= self.profile.bind(code, target, behavior);
        true
    }

    /// Acts on a press on the list. True when the rows changed.
    pub(super) fn event(&mut self, event: &SlintEvent) -> bool {
        let target_at = |at: usize| self.targets.get(at).copied();
        match *event {
            SlintEvent::GamepadBind(at) if at < self.targets.len() => {
                // A second press on the line that waits gives the wait up.
                self.capture = (self.capture != Some(at)).then_some(at);
                true
            }
            SlintEvent::GamepadMode(at) => {
                let flipped = target_at(at).is_some_and(|t| self.profile.flip_behavior(t));
                self.changed |= flipped;
                flipped
            }
            SlintEvent::GamepadClear(at) => {
                let cleared = target_at(at).is_some_and(|t| self.profile.unbind_target(t));
                self.changed |= cleared;
                cleared
            }
            SlintEvent::GamepadReset => {
                let had = !self.profile.gamepad.is_empty();
                self.profile.gamepad.clear();
                self.capture = None;
                self.changed |= had;
                true
            }
            _ => false,
        }
    }
}

/// The lines the modal shows: the list's, on a game's settings.
pub(super) fn shown_rows(
    remap: Option<&GamepadRemap>,
    context: &SettingsContext,
) -> Option<Vec<GamepadRemapRow>> {
    remap
        .filter(|_| matches!(context, SettingsContext::Game { .. }))
        .map(GamepadRemap::rows)
}

impl SettingsSession {
    /// Sets up the Gamepad Remapping list of the Controls tab (`None`, the default, takes it
    /// away): the game's keys it lists first and the bindings the player has made. It shows on a
    /// game's settings only: the bindings are the game's. Only a front end that reads a
    /// controller as keys offers it.
    pub fn set_gamepad_remap(&mut self, setup: Option<GamepadRemapSetup>) {
        self.gamepad = setup.map(GamepadRemap::new);
        self.push_gamepad();
    }

    /// The bindings the list holds now; empty with no list.
    pub fn gamepad_bindings(&self) -> &[GamepadBinding] {
        self.gamepad
            .as_ref()
            .map_or(&[], |remap| remap.profile.gamepad.as_slice())
    }

    /// The bindings after a change the player made, once per change: the front end then applies
    /// and keeps them.
    pub fn take_gamepad_bindings(&mut self) -> Option<Vec<GamepadBinding>> {
        let remap = self.gamepad.as_mut()?;
        std::mem::take(&mut remap.changed).then(|| remap.profile.gamepad.clone())
    }

    /// Whether a line of the list waits for a controller button on the open modal. The front end
    /// then gives the next button press to [`Self::capture_gamepad_button`] and takes every other
    /// key but Back and Escape away from the modal.
    pub fn is_capturing_gamepad(&self) -> bool {
        self.is_open()
            && self
                .gamepad
                .as_ref()
                .is_some_and(|remap| remap.capture.is_some())
    }

    /// The controller button with Android code `code` went down while a line waits: it is bound
    /// to that line's target. True when it was taken; a button the player may not remap (Start,
    /// the D-pad) is not, and the line keeps waiting.
    pub fn capture_gamepad_button(&mut self, code: u32) -> bool {
        let taken = self.is_open()
            && self
                .gamepad
                .as_mut()
                .is_some_and(|remap| remap.capture_button(code));
        if taken {
            self.push_gamepad();
        }
        taken
    }

    /// Gives up the wait for a controller button (Back or Escape was pressed). True when a line
    /// was waiting.
    pub fn cancel_gamepad_capture(&mut self) -> bool {
        let waiting = self
            .gamepad
            .as_mut()
            .is_some_and(|remap| remap.capture.take().is_some());
        if waiting {
            self.push_gamepad();
        }
        waiting
    }

    /// Hands the open modal the list: on a game's settings, when the front end set one up.
    pub(super) fn push_gamepad(&mut self) {
        let rows = shown_rows(self.gamepad.as_ref(), &self.context);
        if let Some(slint) = &mut self.slint {
            slint.set_gamepad_remap(rows.as_deref());
        }
    }

    /// The modal closed: a wait for a controller button ends with it.
    pub(super) fn end_gamepad_capture_if_closed(&mut self) {
        if !self.is_open()
            && let Some(remap) = &mut self.gamepad
        {
            remap.capture = None;
        }
    }
}
