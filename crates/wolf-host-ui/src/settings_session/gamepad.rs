//! The session's side of the gamepad remapping list on the Controls tab: which targets it lists,
//! the bindings the player has made, and the capture that waits for the next controller button.
//!
//! The front end that reads a controller as keys (Android) sets the list up for a game
//! ([`SettingsSession::set_gamepad_remap`]), feeds it the button presses that arrive while a
//! capture waits ([`SettingsSession::capture_gamepad_button`]) and takes the bindings after every
//! change ([`SettingsSession::take_gamepad_bindings`]) to apply and keep them.

use wolf_core::QuickKey;
use wolf_host::custom_controls::{
    ButtonBehavior, ControlTarget, CustomControlsProfile, GamepadBinding, KeyPicker,
    TargetCategory, android_button_name,
};

use super::{SettingsContext, SettingsSession};
use crate::slint_overlay::{GamepadPickerView, GamepadRemapRow, PointerPhase, SlintEvent};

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
    /// The keys the controls scan found: the first tab of the `+ Add Key` picker.
    game_keys: Vec<ControlTarget>,
    /// The `+ Add Key` picker, while it is up.
    picker: Option<KeyPicker>,
    /// The picker's box takes the on-screen keyboard. Read only while the picker is up.
    typing: bool,
    /// The front end types on an on-screen keyboard: only then does the box take it.
    soft_keyboard: bool,
    /// The box was tapped since the keyboard was last asked for.
    keyboard_asked: bool,
}

impl GamepadRemap {
    /// The list for `setup`: the game's own keys first, then the core actions, then whatever else
    /// is bound (so that no binding is out of sight).
    pub(super) fn new(setup: GamepadRemapSetup) -> Self {
        let mut profile = CustomControlsProfile::new();
        profile.gamepad = setup.bindings;
        let profile = profile.sanitized();
        let mut targets: Vec<ControlTarget> = Vec::new();
        let game_keys: Vec<ControlTarget> = setup
            .game_keys
            .into_iter()
            .filter_map(ControlTarget::from_quick_key)
            .collect();
        let listed = game_keys
            .iter()
            .copied()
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
            game_keys,
            picker: None,
            typing: false,
            soft_keyboard: false,
            keyboard_asked: false,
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
                self.picker = None;
                self.changed |= had;
                true
            }
            SlintEvent::GamepadAddKey => {
                self.toggle_picker();
                true
            }
            SlintEvent::GamepadPickerPick(at) => self.pick_chip(at),
            SlintEvent::GamepadPickerQuery => {
                self.keyboard_asked = self.soft_keyboard;
                self.picker_set_typing(self.soft_keyboard)
            }
            SlintEvent::GamepadPickerTab(at) => self
                .picker
                .as_mut()
                .map(|picker| picker.select_tab(at))
                .is_some(),
            _ => false,
        }
    }
}

/// The `+ Add Key` picker.
impl GamepadRemap {
    /// "+ Add Key": opens the picker (the wait for a controller button is given up), or closes it.
    fn toggle_picker(&mut self) {
        self.capture = None;
        self.typing = false;
        self.picker = match self.picker {
            Some(_) => None,
            None => Some(KeyPicker::default()),
        };
    }

    /// What the picker shows; `None` while it is closed.
    pub(super) fn picker_view(&self) -> Option<GamepadPickerView> {
        let picker = self.picker.as_ref()?;
        let games = self.game_keys.as_slice();
        let tabs: Vec<TargetCategory> = picker.tabs(games);
        Some(GamepadPickerView {
            tabs: tabs
                .iter()
                .map(|category| category.short_label().to_owned())
                .collect(),
            tab: picker.open_tab(games),
            query: picker.query().to_owned(),
            typing: self.typing,
            items: picker
                .chips(games)
                .iter()
                .map(ControlTarget::short_label)
                .collect(),
        })
    }

    /// Lists `target` (a target already on the list keeps its line), closes the picker and makes
    /// its line wait for the next controller button.
    fn add_and_capture(&mut self, target: ControlTarget) {
        let at = self
            .targets
            .iter()
            .position(|&listed| listed == target)
            .unwrap_or_else(|| {
                self.targets.push(target);
                self.targets.len().saturating_sub(1)
            });
        self.picker = None;
        self.capture = Some(at);
    }

    /// Chip `at` of the picker.
    fn pick_chip(&mut self, at: usize) -> bool {
        let chip = self
            .picker
            .as_ref()
            .and_then(|picker| picker.chips(&self.game_keys).get(at).copied());
        chip.map(|target| self.add_and_capture(target)).is_some()
    }

    /// Text for the picker's query (the soft keyboard's). True when the picker is up.
    pub(super) fn picker_type(&mut self, text: &str) -> bool {
        self.picker
            .as_mut()
            .map(|picker| picker.type_text(text))
            .is_some()
    }

    /// Backspace in the query. True when it took a character away.
    pub(super) fn picker_backspace(&mut self) -> bool {
        self.picker.as_mut().is_some_and(KeyPicker::backspace)
    }

    /// Enter on the query: picks the first chip. False, the picker staying up, when none matches.
    pub(super) fn picker_submit(&mut self) -> bool {
        self.pick_chip(0)
    }

    /// A physical key (by `DirectInput` code) pressed with the picker up: that key is picked.
    /// True when it was taken.
    pub(super) fn picker_key(&mut self, dik: u8) -> bool {
        let target = ControlTarget::Dik(dik);
        let taken = self.picker.is_some() && target.is_valid();
        if taken {
            self.add_and_capture(target);
        }
        taken
    }

    /// Sets whether the picker's box takes the keyboard. True when the picker is up.
    pub(super) fn picker_set_typing(&mut self, typing: bool) -> bool {
        self.typing = typing;
        self.picker.is_some()
    }

    /// Whether the picker is up and its box takes the keyboard.
    pub(super) fn picker_is_typing(&self) -> bool {
        self.picker.is_some() && self.typing
    }

    /// Gives the picker up. True when it was up.
    pub(super) fn picker_close(&mut self) -> bool {
        self.picker.take().is_some()
    }

    /// Whether a query is typed in the picker.
    pub(super) fn picker_has_query(&self) -> bool {
        self.picker.as_ref().is_some_and(KeyPicker::has_query)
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

/// The key picker the modal shows: the list's, on a game's settings.
pub(super) fn shown_picker(
    remap: Option<&GamepadRemap>,
    context: &SettingsContext,
) -> Option<GamepadPickerView> {
    remap
        .filter(|_| matches!(context, SettingsContext::Game { .. }))
        .and_then(GamepadRemap::picker_view)
}

impl SettingsSession {
    /// Sets up the Gamepad Remapping list of the Controls tab (`None`, the default, takes it
    /// away): the game's keys it lists first and the bindings the player has made. It shows on a
    /// game's settings only: the bindings are the game's. Only a front end that reads a
    /// controller as keys offers it.
    pub fn set_gamepad_remap(&mut self, setup: Option<GamepadRemapSetup>) {
        self.gamepad = setup.map(GamepadRemap::new);
        self.set_soft_keyboard(self.soft_keyboard);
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

    /// Whether the `+ Add Key` picker is up on the open modal. The front end then gives it the
    /// keys: a physical key to [`Self::pick_gamepad_key`], typed text to
    /// [`Self::type_in_gamepad_picker`], Back and Escape to [`Self::close_gamepad_picker`].
    pub fn is_picking_gamepad_key(&self) -> bool {
        self.is_open()
            && self
                .gamepad
                .as_ref()
                .is_some_and(|remap| remap.picker.is_some())
    }

    /// Whether the picker has a query typed in it (Enter then picks the first match, Backspace
    /// edits the query).
    pub fn gamepad_picker_has_query(&self) -> bool {
        self.is_picking_gamepad_key()
            && self
                .gamepad
                .as_ref()
                .is_some_and(GamepadRemap::picker_has_query)
    }

    /// A physical key (its `DirectInput` code) was pressed with the picker up: it is the key
    /// picked, its line is added and waits for a controller button. True when it was taken.
    pub fn pick_gamepad_key(&mut self, dik: u8) -> bool {
        self.edit_picker(|remap| remap.picker_key(dik))
    }

    /// Text typed with the picker up (the soft keyboard's) narrows its chips.
    pub fn type_in_gamepad_picker(&mut self, text: &str) -> bool {
        self.edit_picker(|remap| remap.picker_type(text))
    }

    /// Backspace in the picker's query. True when it took a character away.
    pub fn gamepad_picker_backspace(&mut self) -> bool {
        self.edit_picker(GamepadRemap::picker_backspace)
    }

    /// Enter in the picker: the first match is picked. False when the picker is not up or nothing
    /// matches.
    pub fn submit_gamepad_picker(&mut self) -> bool {
        self.edit_picker(GamepadRemap::picker_submit)
    }

    /// Says that the front end types on an on-screen keyboard: a tap on the picker's box then
    /// asks for it.
    pub fn set_soft_keyboard(&mut self, soft_keyboard: bool) {
        self.soft_keyboard = soft_keyboard;
        if let Some(remap) = &mut self.gamepad {
            remap.soft_keyboard = soft_keyboard;
        }
    }

    /// Whether the picker's box takes the on-screen keyboard.
    pub fn is_typing_gamepad_query(&self) -> bool {
        self.is_open()
            && self
                .gamepad
                .as_ref()
                .is_some_and(GamepadRemap::picker_is_typing)
    }

    /// The picker's box gives the keyboard up.
    pub fn stop_typing_gamepad_query(&mut self) {
        if self.is_typing_gamepad_query() {
            self.edit_picker(|remap| remap.picker_set_typing(false));
        }
    }

    /// Whether the picker's box was tapped since the last call: the keyboard is to be asked for,
    /// whether or not the app believes it is up.
    pub fn take_keyboard_request(&mut self) -> bool {
        self.gamepad
            .as_mut()
            .is_some_and(|remap| std::mem::take(&mut remap.keyboard_asked))
    }

    /// The pointer or finger that pressed the modal came up at window pixel `(x, y)`: a button,
    /// a switch or a tab is activated here. True when the open modal took it.
    pub fn release(&mut self, x: i32, y: i32, width: u32, height: u32) -> bool {
        if self.panel_pointer(x, y, PointerPhase::Release) {
            return true;
        }
        let asked_before = self.take_keyboard_request();
        let taken = self.slint_pointer(x, y, width, height, PointerPhase::Release);
        let asked_now = self.take_keyboard_request();
        // A tap anywhere but on the key picker's box puts the keyboard away.
        if taken && !asked_now {
            self.stop_typing_gamepad_query();
        }
        if let Some(remap) = &mut self.gamepad {
            remap.keyboard_asked = asked_before || asked_now;
        }
        taken
    }

    /// Gives up the picker (Back or Escape). True when it was up.
    pub fn close_gamepad_picker(&mut self) -> bool {
        self.edit_picker(GamepadRemap::picker_close)
    }

    /// Runs `edit` on the list of the open modal and hands the modal what changed.
    fn edit_picker(&mut self, edit: impl FnOnce(&mut GamepadRemap) -> bool) -> bool {
        if !self.is_open() {
            return false;
        }
        let done = self.gamepad.as_mut().is_some_and(edit);
        if done {
            self.push_gamepad();
        }
        done
    }

    /// Hands the open modal the list: on a game's settings, when the front end set one up.
    pub(super) fn push_gamepad(&mut self) {
        let rows = shown_rows(self.gamepad.as_ref(), &self.context);
        let picker = shown_picker(self.gamepad.as_ref(), &self.context);
        if let Some(slint) = &mut self.slint {
            slint.set_gamepad_remap(rows.as_deref());
            slint.set_gamepad_picker(picker.as_ref());
        }
    }

    /// The modal closed: a wait for a controller button and the key picker end with it.
    pub(super) fn end_gamepad_capture_if_closed(&mut self) {
        if !self.is_open()
            && let Some(remap) = &mut self.gamepad
        {
            remap.capture = None;
            remap.picker = None;
        }
    }
}

#[cfg(test)]
mod tests;
