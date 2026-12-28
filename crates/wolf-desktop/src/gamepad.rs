//! Physical gamepads on the desktop, read through `gilrs`: `Windows.Gaming.Input` (`XInput` pads
//! included) on Windows, `IOKit` on macOS, and evdev on Linux when the `linux-gamepad` feature is
//! on (the default; it links the udev library). Every pad is mapped to the W3C standard layout and
//! read as the web player reads one ([`wolf_host::gamepad::standard_snapshot`]); the keys of all
//! connected pads are held together. Without a backend, or when the system refuses one, no pad is
//! read and the keyboard plays alone.
//!
//! The pads that can rumble give the haptic ticks the Android vibrator gives
//! ([`wolf_host::EngineHost::take_haptics`], while the player's haptics setting is on) as a short
//! pulse of both motors ([`Pads::rumble`]); a pad without force feedback does nothing. The same
//! pads feel the launcher's and the settings modal's cues ([`PadState::ui_cues`]): a light tick
//! for a focus step, a firmer pulse for a launched game ([`Pulse::of`]).

use wolf_core::InputSnapshot;
use wolf_host::ui_feedback::UiCue;

/// One pulse of the pad's two motors: how long, and how hard each motor turns (of `u16::MAX`).
///
/// The strong motor is the low, heavy one and the weak motor the high, light one, so a light tick
/// uses the weak motor alone and a thud leans on the strong one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    not(any(
        target_os = "windows",
        target_os = "macos",
        all(target_os = "linux", feature = "linux-gamepad")
    )),
    allow(dead_code, reason = "a build without a gamepad backend plays no pulse")
)]
pub struct Pulse {
    /// How long the motors turn, in milliseconds.
    pub millis: u32,
    /// The strength of the strong (low) motor; `0` leaves it still.
    pub strong: u16,
    /// The strength of the weak (high) motor; `0` leaves it still.
    pub weak: u16,
}

impl Pulse {
    /// The haptic tick of a touch selection and of the game's own haptics: a light pulse of both
    /// motors.
    #[cfg_attr(
        not(any(
            target_os = "windows",
            target_os = "macos",
            all(target_os = "linux", feature = "linux-gamepad")
        )),
        allow(dead_code, reason = "a build without a gamepad backend plays no pulse")
    )]
    pub const TICK: Self = Self {
        millis: 25,
        strong: 0x6000,
        weak: 0x6000,
    };

    /// The pulse a UI cue is felt as, from the lightest to the firmest, as the sounds go.
    pub const fn of(cue: UiCue) -> Self {
        match cue {
            UiCue::FocusTick => Self {
                millis: 15,
                strong: 0,
                weak: 0x3000,
            },
            UiCue::ToggleLatch => Self {
                millis: 20,
                strong: 0x2000,
                weak: 0x4000,
            },
            UiCue::SheetThud => Self {
                millis: 30,
                strong: 0x6000,
                weak: 0x2000,
            },
            UiCue::LaunchChime => Self {
                millis: 60,
                strong: 0xA000,
                weak: 0x8000,
            },
        }
    }
}

/// The pulse a frame's `cues` are worth, or `None`: the player turned haptics off (`enabled`), or
/// the frame raised no cue. Several cues in one frame are one pulse, the strongest
/// ([`UiCue::strongest`]), as the motors would run over each other.
pub fn pulse_for(cues: &[UiCue], enabled: bool) -> Option<Pulse> {
    if !enabled {
        return None;
    }
    UiCue::strongest(cues).map(Pulse::of)
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", feature = "linux-gamepad")
))]
mod pads {
    use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Repeat, Replay, Ticks};
    use gilrs::{Axis, Button, GamepadId, Gilrs};
    use std::collections::HashMap;
    use wolf_core::InputSnapshot;
    use wolf_host::gamepad::{self, PAD_BUTTONS};

    use super::Pulse;

    /// The connected gamepads.
    pub struct Pads {
        gilrs: Option<Gilrs>,
        /// The pads that can rumble, and the effects made for them, one per pulse played so far
        /// (made again when the pads change).
        rumbling: Vec<GamepadId>,
        effects: HashMap<Pulse, Effect>,
    }

    impl Pads {
        /// Opens the system's gamepad backend; a system that refuses it reads no pad.
        pub fn new() -> Self {
            let gilrs = Gilrs::new()
                .map_err(|error| log::warn!("gamepads unavailable: {error}"))
                .ok();
            Self {
                gilrs,
                rumbling: Vec::new(),
                effects: HashMap::new(),
            }
        }

        /// Rumbles every connected pad that has force feedback once, shortly; nothing when none
        /// has it or the system refuses the effect.
        pub fn rumble(&mut self) {
            self.rumble_pulse(Pulse::TICK);
        }

        /// Plays `pulse` on every connected pad that has force feedback; nothing when none has it
        /// or the system refuses the effect.
        pub fn rumble_pulse(&mut self, pulse: Pulse) {
            let Some(gilrs) = &mut self.gilrs else {
                return;
            };
            // A pad plugged in since the last poll is known to the backend only once its events
            // are read, as the shelf (which reads no pad) needs.
            while gilrs.next_event().is_some() {}
            let rumbling: Vec<GamepadId> = gilrs
                .gamepads()
                .filter(|(_, pad)| pad.is_ff_supported())
                .map(|(id, _)| id)
                .collect();
            if rumbling != self.rumbling {
                self.effects.clear();
                self.rumbling = rumbling;
            }
            if self.rumbling.is_empty() {
                return;
            }
            if !self.effects.contains_key(&pulse)
                && let Some(effect) = effect_of(gilrs, &self.rumbling, pulse)
            {
                self.effects.insert(pulse, effect);
            }
            if let Some(effect) = self.effects.get(&pulse)
                && let Err(error) = effect.play()
            {
                log::debug!("gamepad rumble refused: {error}");
            }
        }

        /// The game keys the connected pads hold now.
        pub fn poll(&mut self) -> InputSnapshot {
            let Some(gilrs) = &mut self.gilrs else {
                return InputSnapshot::default();
            };
            // The events move the pads' state on; the state is what is read.
            while gilrs.next_event().is_some() {}
            gilrs
                .gamepads()
                .map(|(_, pad)| held_by(&pad))
                .fold(InputSnapshot::default(), gamepad::either)
        }
    }

    /// `pulse` on `pads`, played once per `play`. gilrs runs its force feedback in 50 ms ticks, so
    /// a pulse shorter than that lasts one of them. A motor of strength `0` is left out.
    fn effect_of(gilrs: &mut Gilrs, pads: &[GamepadId], pulse: Pulse) -> Option<Effect> {
        let scheduling = Replay {
            play_for: Ticks::from_ms(pulse.millis),
            ..Replay::default()
        };
        let motor = |kind| BaseEffect {
            kind,
            scheduling,
            envelope: gilrs::ff::Envelope::default(),
        };
        let mut builder = EffectBuilder::new();
        if pulse.strong > 0 {
            builder.add_effect(motor(BaseEffectType::Strong {
                magnitude: pulse.strong,
            }));
        }
        if pulse.weak > 0 {
            builder.add_effect(motor(BaseEffectType::Weak {
                magnitude: pulse.weak,
            }));
        }
        builder
            .gamepads(pads)
            .repeat(Repeat::For(scheduling.play_for))
            .finish(gilrs)
            .map_err(|error| log::debug!("gamepad rumble unavailable: {error}"))
            .ok()
    }

    /// The game keys `pad` holds, its buttons placed in the standard layout.
    fn held_by(pad: &gilrs::Gamepad<'_>) -> InputSnapshot {
        let mut buttons = [false; PAD_BUTTONS];
        for (button, index) in STANDARD {
            if let Some(slot) = buttons.get_mut(index) {
                *slot = pad.is_pressed(button);
            }
        }
        // gilrs counts the stick's Y up from the centre; the standard layout counts it down.
        let axes = [
            f64::from(pad.value(Axis::LeftStickX)),
            -f64::from(pad.value(Axis::LeftStickY)),
        ];
        gamepad::standard_snapshot(&buttons, &axes)
    }

    /// gilrs's buttons at their standard-layout index.
    const STANDARD: [(Button, usize); PAD_BUTTONS] = [
        (Button::South, gamepad::PAD_A),
        (Button::East, gamepad::PAD_B),
        (Button::West, gamepad::PAD_X),
        (Button::North, gamepad::PAD_Y),
        (Button::LeftTrigger, gamepad::PAD_L1),
        (Button::RightTrigger, gamepad::PAD_R1),
        (Button::LeftTrigger2, gamepad::PAD_L2),
        (Button::RightTrigger2, gamepad::PAD_R2),
        (Button::Select, gamepad::PAD_SELECT),
        (Button::Start, gamepad::PAD_START),
        (Button::LeftThumb, gamepad::PAD_L3),
        (Button::RightThumb, gamepad::PAD_R3),
        (Button::DPadUp, gamepad::PAD_UP),
        (Button::DPadDown, gamepad::PAD_DOWN),
        (Button::DPadLeft, gamepad::PAD_LEFT),
        (Button::DPadRight, gamepad::PAD_RIGHT),
        (Button::Mode, gamepad::PAD_HOME),
    ];

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_standard_index_is_mapped_once() {
            let mut indices: Vec<usize> = STANDARD.iter().map(|&(_, index)| index).collect();
            indices.sort_unstable();
            assert_eq!(indices, (0..PAD_BUTTONS).collect::<Vec<_>>());
        }
    }
}

/// No gamepad backend on this build: no pad is read.
#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", feature = "linux-gamepad")
)))]
mod pads {
    use super::Pulse;
    use wolf_core::InputSnapshot;

    /// No gamepads.
    pub struct Pads;

    impl Pads {
        /// Nothing to open.
        pub fn new() -> Self {
            Self
        }

        /// Nothing held.
        #[allow(
            clippy::unused_self,
            reason = "the same call as the build that reads pads"
        )]
        pub fn poll(&mut self) -> InputSnapshot {
            InputSnapshot::default()
        }

        /// Nothing to rumble.
        #[allow(
            clippy::unused_self,
            reason = "the same call as the build that reads pads"
        )]
        pub fn rumble(&mut self) {}

        /// Nothing to rumble.
        #[allow(
            clippy::unused_self,
            reason = "the same call as the build that reads pads"
        )]
        pub fn rumble_pulse(&mut self, _pulse: Pulse) {}
    }
}

pub use pads::Pads;

/// What the pads held at the last poll.
pub struct PadState {
    /// The system's gamepad backend; `None` until [`PadState::open`] (a window opens it once its
    /// first frame is on screen, as listing the pads can take a while on some systems).
    pads: Option<Pads>,
    held: InputSnapshot,
    /// A panel or the settings were up: the game reads nothing until everything is let go, so the
    /// button that closed them is not the game's too.
    muted: bool,
    /// The numbered buttons the app keeps for itself.
    taken: u16,
}

/// What a poll of the pads asks of the settings modal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadPoll {
    /// Start went down: the settings open or close, as with `F2`.
    pub toggle_settings: bool,
    /// A direction, Confirm or Back went down: the modal's input, while it is open.
    pub nav: Option<wolf_host::SettingsNav>,
    /// Select went down: the message history.
    pub messages: bool,
    /// The right stick went down: "Save anywhere".
    pub save_anywhere: bool,
}

/// Start's bit among the numbered pad buttons: the app takes it, to open the settings.
const START_BIT: u16 = 1 << wolf_host::gamepad::PAD_START;
/// Select's bit: the app takes it where there is a message history.
pub const SELECT_BIT: u16 = 1 << wolf_host::gamepad::PAD_SELECT;
/// The right stick's: the app takes it where the game can be saved anywhere.
pub const R3_BIT: u16 = 1 << wolf_host::gamepad::PAD_R3;

impl PadState {
    /// The pads, none held yet.
    pub fn new() -> Self {
        Self {
            pads: Some(Pads::new()),
            ..Self::unopened()
        }
    }

    /// The pads with the system's gamepad backend not opened yet: they read nothing and rumble
    /// nothing until [`Self::open`].
    pub fn unopened() -> Self {
        Self {
            pads: None,
            held: InputSnapshot::default(),
            muted: false,
            taken: 0,
        }
    }

    /// Opens the system's gamepad backend, unless it is open already.
    pub fn open(&mut self) {
        if self.pads.is_none() {
            self.pads = Some(Pads::new());
        }
    }

    /// Whether the gamepad backend is open ([`Self::open`]).
    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.pads.is_some()
    }

    /// Reads the pads. `swap` is the Nintendo layout (the setting `pad_confirm_cancel_swap`): B
    /// confirms and A cancels, for the game and the modal alike.
    pub fn poll(&mut self, swap: bool, modal_up: bool) -> PadPoll {
        let read = self
            .pads
            .as_mut()
            .map_or_else(InputSnapshot::default, Pads::poll);
        self.take(arranged(read, swap), modal_up)
    }

    /// Takes `now` as what the pads hold, and tells what went down since the last time.
    fn take(&mut self, now: InputSnapshot, modal_up: bool) -> PadPoll {
        let down = |bit: u16| now.pad_buttons & bit != 0 && self.held.pad_buttons & bit == 0;
        let poll = PadPoll {
            toggle_settings: down(START_BIT),
            nav: wolf_host::gamepad::settings_nav(&self.held, &now),
            messages: down(SELECT_BIT),
            save_anywhere: down(R3_BIT),
        };
        self.muted = modal_up || (self.muted && now != InputSnapshot::default());
        self.held = now;
        poll
    }

    /// Gives the frame's haptic `ticks` ([`wolf_host::EngineHost::take_haptics`]) to the pads
    /// that rumble, as one pulse, while the player's haptics setting (`enabled`) is on.
    pub fn haptics(&mut self, ticks: u32, enabled: bool) {
        if wants_rumble(ticks, enabled)
            && let Some(pads) = &mut self.pads
        {
            pads.rumble();
        }
    }

    /// Gives the frame's UI `cues` ([`wolf_host::ui_feedback::UiCue`]) to the pads that rumble, as
    /// the one pulse of the strongest ([`pulse_for`]), while the player's haptics setting
    /// (`enabled`) is on. A pad without force feedback, and a machine without pads, feel nothing.
    pub fn ui_cues(&mut self, cues: &[UiCue], enabled: bool) {
        if let Some(pulse) = pulse_for(cues, enabled)
            && let Some(pads) = &mut self.pads
        {
            pads.rumble_pulse(pulse);
        }
    }

    /// The buttons of `bits` are the app's from now on: the game does not read them.
    pub fn keep(&mut self, bits: u16) {
        self.taken = bits;
    }

    /// The game keys the pads held at the last poll, Start and the app's buttons left out;
    /// nothing while what was held over a panel or the settings is still down.
    pub fn held(&self) -> InputSnapshot {
        if self.muted {
            return InputSnapshot::default();
        }
        InputSnapshot {
            pad_buttons: self.held.pad_buttons & !(START_BIT | self.taken),
            ..self.held
        }
    }
}

/// Whether a frame's haptic `ticks` rumble the pads: some happened and the setting is on. A frame
/// with several ticks rumbles once, as the Android vibrator buzzes once.
fn wants_rumble(ticks: u32, enabled: bool) -> bool {
    ticks > 0 && enabled
}

/// `held` in the button layout the player chose: with `swap`, Confirm and Cancel trade places.
fn arranged(held: InputSnapshot, swap: bool) -> InputSnapshot {
    if swap {
        InputSnapshot {
            action: held.cancel,
            cancel: held.action,
            ..held
        }
    } else {
        held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_host::gamepad::{PAD_A, PAD_BUTTONS, PAD_START, standard_snapshot};

    fn pad(indices: &[usize]) -> InputSnapshot {
        let buttons: Vec<bool> = (0..PAD_BUTTONS).map(|i| indices.contains(&i)).collect();
        standard_snapshot(&buttons, &[])
    }

    #[test]
    fn the_button_that_closed_a_panel_is_not_the_games_until_let_go() {
        let b = pad(&[wolf_host::gamepad::PAD_B]);
        let mut state = PadState::unopened();
        // B goes down with the panel up: it closes it.
        assert_eq!(state.take(b, true).nav, Some(wolf_host::SettingsNav::Back));
        assert_eq!(state.held(), InputSnapshot::default());
        // Still down with the panel gone.
        state.take(b, false);
        assert_eq!(state.held(), InputSnapshot::default());
        state.take(InputSnapshot::default(), false);
        state.take(b, false);
        assert!(state.held().cancel);
    }

    #[test]
    fn a_button_the_app_keeps_is_not_the_games() {
        let select = pad(&[wolf_host::gamepad::PAD_SELECT]);
        let mut state = PadState::unopened();
        assert!(state.take(select, false).messages);
        assert_eq!(state.held().pad_buttons & SELECT_BIT, SELECT_BIT);
        state.keep(SELECT_BIT);
        assert_eq!(state.held().pad_buttons & SELECT_BIT, 0);
    }

    #[test]
    fn the_nintendo_layout_trades_confirm_and_cancel() {
        let a = pad(&[PAD_A]);
        assert!(arranged(a, false).action && !arranged(a, false).cancel);
        assert!(arranged(a, true).cancel && !arranged(a, true).action);
        // The numbered buttons command 123 reads are the pad's own.
        assert_eq!(arranged(a, true).pad_buttons, a.pad_buttons);
    }

    #[test]
    fn haptic_ticks_rumble_once_and_only_with_the_setting_on() {
        assert!(wants_rumble(1, true));
        assert!(wants_rumble(3, true));
        assert!(!wants_rumble(0, true));
        assert!(!wants_rumble(2, false));
        // A pad state with no pad that rumbles takes the ticks without failing.
        PadState::new().haptics(2, true);
    }

    #[test]
    fn a_cue_is_felt_as_its_own_pulse_and_only_with_haptics_on() {
        let cue = UiCue::LaunchChime;
        assert_eq!(pulse_for(&[cue], true), Some(Pulse::of(cue)));
        assert_eq!(pulse_for(&[cue], false), None, "the player turned it off");
        assert_eq!(pulse_for(&[], true), None, "nothing happened");
        // A pad state with no pad that rumbles takes the cues without failing.
        PadState::new().ui_cues(&[UiCue::FocusTick, cue], true);
        PadState::new().ui_cues(&[cue], false);
    }

    #[test]
    fn a_frame_with_several_cues_is_the_strongest_one_pulse() {
        let frame = [UiCue::FocusTick, UiCue::SheetThud, UiCue::ToggleLatch];
        assert_eq!(pulse_for(&frame, true), Some(Pulse::of(UiCue::SheetThud)));
        let launch = [UiCue::LaunchChime, UiCue::SheetThud];
        assert_eq!(
            pulse_for(&launch, true),
            Some(Pulse::of(UiCue::LaunchChime))
        );
    }

    #[test]
    fn the_pulses_grow_with_the_cue_and_a_tick_is_the_lightest() {
        let strength = |cue| {
            let pulse = Pulse::of(cue);
            (
                pulse.millis,
                u32::from(pulse.strong) + u32::from(pulse.weak),
            )
        };
        for pair in UiCue::ALL.windows(2) {
            let (lighter, firmer) = (strength(pair[0]), strength(pair[1]));
            assert!(lighter.0 <= firmer.0, "{pair:?} lasts longer as it grows");
            assert!(lighter.1 < firmer.1, "{pair:?} turns harder as it grows");
        }
        // The light tick leaves the heavy motor still; every pulse turns some motor.
        assert_eq!(Pulse::of(UiCue::FocusTick).strong, 0);
        for cue in UiCue::ALL {
            let pulse = Pulse::of(cue);
            assert!(pulse.strong > 0 || pulse.weak > 0, "{cue:?} is felt");
            assert!(pulse.millis <= 100, "{cue:?} is a pulse, not a shake");
        }
    }

    #[test]
    fn unopened_pads_read_and_rumble_nothing_until_opened() {
        let mut state = PadState::unopened();
        assert!(!state.is_open());
        assert_eq!(state.poll(false, false), PadPoll::default());
        assert_eq!(state.held(), InputSnapshot::default());
        state.haptics(3, true);
        state.ui_cues(&[UiCue::LaunchChime], true);
        state.open();
        assert!(state.is_open());
        // Opening again keeps the backend already open.
        state.open();
        assert!(state.is_open());
        assert!(PadState::new().is_open());
    }

    #[test]
    fn start_toggles_the_settings_once_and_never_reaches_the_game() {
        let mut state = PadState::new();
        state.held = pad(&[PAD_START, PAD_A]);
        assert_eq!(state.held().pad_buttons, 1 << PAD_A);
        assert!(state.held().action);
    }
}
