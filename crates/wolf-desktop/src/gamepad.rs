//! Physical gamepads on the desktop, read through `gilrs`: `Windows.Gaming.Input` (`XInput` pads
//! included) on Windows, `IOKit` on macOS, and evdev on Linux when the `linux-gamepad` feature is
//! on (the default; it links the udev library). Every pad is mapped to the W3C standard layout and
//! read as the web player reads one ([`wolf_host::gamepad::standard_snapshot`]); the keys of all
//! connected pads are held together. Without a backend, or when the system refuses one, no pad is
//! read and the keyboard plays alone.
//!
//! The pads that can rumble give the haptic ticks the Android vibrator gives
//! ([`wolf_host::EngineHost::take_haptics`], while the player's haptics setting is on) as a short
//! pulse of both motors ([`Pads::rumble`]); a pad without force feedback does nothing.

use wolf_core::InputSnapshot;

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", feature = "linux-gamepad")
))]
mod pads {
    use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Repeat, Replay, Ticks};
    use gilrs::{Axis, Button, GamepadId, Gilrs};
    use wolf_core::InputSnapshot;
    use wolf_host::gamepad::{self, PAD_BUTTONS};

    /// How long a haptic tick rumbles. gilrs runs its force feedback in 50 ms ticks, so the pulse
    /// lasts one of them.
    const PULSE_MS: u32 = 25;
    /// The strength of both motors during a pulse (of `u16::MAX`): a light tick, not a shake.
    const PULSE_MAGNITUDE: u16 = 0x6000;

    /// The connected gamepads.
    pub struct Pads {
        gilrs: Option<Gilrs>,
        /// The pulse of the pads that can rumble, with those pads (made again when they change).
        pulse: Option<(Vec<GamepadId>, Effect)>,
    }

    impl Pads {
        /// Opens the system's gamepad backend; a system that refuses it reads no pad.
        pub fn new() -> Self {
            let gilrs = Gilrs::new()
                .map_err(|error| log::warn!("gamepads unavailable: {error}"))
                .ok();
            Self { gilrs, pulse: None }
        }

        /// Rumbles every connected pad that has force feedback once, shortly; nothing when none
        /// has it or the system refuses the effect.
        pub fn rumble(&mut self) {
            let Some(gilrs) = &mut self.gilrs else {
                return;
            };
            let rumbling: Vec<GamepadId> = gilrs
                .gamepads()
                .filter(|(_, pad)| pad.is_ff_supported())
                .map(|(id, _)| id)
                .collect();
            if rumbling.is_empty() {
                self.pulse = None;
                return;
            }
            if self
                .pulse
                .as_ref()
                .is_none_or(|(pads, _)| *pads != rumbling)
            {
                self.pulse = pulse(gilrs, &rumbling).map(|effect| (rumbling, effect));
            }
            if let Some((_, effect)) = &self.pulse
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

    /// One pulse of both motors on `pads`, played once per `play`.
    fn pulse(gilrs: &mut Gilrs, pads: &[GamepadId]) -> Option<Effect> {
        let scheduling = Replay {
            play_for: Ticks::from_ms(PULSE_MS),
            ..Replay::default()
        };
        let motor = |kind| BaseEffect {
            kind,
            scheduling,
            envelope: gilrs::ff::Envelope::default(),
        };
        EffectBuilder::new()
            .add_effect(motor(BaseEffectType::Strong {
                magnitude: PULSE_MAGNITUDE,
            }))
            .add_effect(motor(BaseEffectType::Weak {
                magnitude: PULSE_MAGNITUDE,
            }))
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
    }
}

pub use pads::Pads;

/// What the pads held at the last poll.
pub struct PadState {
    pads: Pads,
    held: InputSnapshot,
}

/// What a poll of the pads asks of the settings modal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadPoll {
    /// Start went down: the settings open or close, as with `F2`.
    pub toggle_settings: bool,
    /// A direction, Confirm or Back went down: the modal's input, while it is open.
    pub nav: Option<wolf_host::SettingsNav>,
}

/// Start's bit among the numbered pad buttons: the app takes it, to open the settings.
const START_BIT: u16 = 1 << wolf_host::gamepad::PAD_START;

impl PadState {
    /// The pads, none held yet.
    pub fn new() -> Self {
        Self {
            pads: Pads::new(),
            held: InputSnapshot::default(),
        }
    }

    /// Reads the pads. `swap` is the Nintendo layout (the setting `pad_confirm_cancel_swap`): B
    /// confirms and A cancels, for the game and the modal alike.
    pub fn poll(&mut self, swap: bool) -> PadPoll {
        let now = arranged(self.pads.poll(), swap);
        let poll = PadPoll {
            toggle_settings: now.pad_buttons & START_BIT != 0
                && self.held.pad_buttons & START_BIT == 0,
            nav: wolf_host::gamepad::settings_nav(&self.held, &now),
        };
        self.held = now;
        poll
    }

    /// Gives the frame's haptic `ticks` ([`wolf_host::EngineHost::take_haptics`]) to the pads
    /// that rumble, as one pulse, while the player's haptics setting (`enabled`) is on.
    pub fn haptics(&mut self, ticks: u32, enabled: bool) {
        if wants_rumble(ticks, enabled) {
            self.pads.rumble();
        }
    }

    /// The game keys the pads held at the last poll, Start left out.
    pub fn held(&self) -> InputSnapshot {
        InputSnapshot {
            pad_buttons: self.held.pad_buttons & !START_BIT,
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
    fn start_toggles_the_settings_once_and_never_reaches_the_game() {
        let mut state = PadState::new();
        state.held = pad(&[PAD_START, PAD_A]);
        assert_eq!(state.held().pad_buttons, 1 << PAD_A);
        assert!(state.held().action);
    }
}
