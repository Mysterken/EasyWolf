//! Leaving the screen alone while it shows what a present would put on it: with ticks paced by
//! the timer, a still dialogue or menu is presented once, not at every tick. Only the present is
//! left out; ticks, input, gamepads, audio and haptics run as ever, so what changes is on screen
//! as soon as before.

use wolf_host::VsyncMode;

use crate::pacing_session::PresentTiming;
use crate::wgpu_presenter::ScaleLook;

/// Everything a present would show: two equal states put the same pixels on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PresentState {
    /// [`wolf_host::EngineHost::frame_generation`]: the game's frame.
    pub scene: u64,
    /// Whether the scene renderer holds that frame, rather than the CPU.
    pub gpu: bool,
    /// The window's size.
    pub window: (u32, u32),
    /// How the frame is scaled into the window.
    pub look: ScaleLook,
    /// The player's vsync setting, a change of which rebuilds the swapchain.
    pub vsync: VsyncMode,
    /// The overlay layer's revision and size: the settings modal, the HUD, the quick bar.
    pub overlay: (u64, (u32, u32)),
}

/// Decides which redraws have something new to present.
#[derive(Debug, Default)]
pub(super) struct PresentGate {
    /// What the window shows; `None` before the first present, and after anything that may have
    /// lost it.
    shown: Option<PresentState>,
    /// The tick timer asked for the redraw to come.
    tick_redraw: bool,
}

impl PresentGate {
    /// The tick timer is about to ask for a redraw.
    pub(super) const fn tick_redraw_requested(&mut self) {
        self.tick_redraw = true;
    }

    /// A redraw starts. One the tick timer did not ask for comes from the window system (the
    /// window was uncovered or changed) or from a handler with something to show, and presents.
    pub(super) const fn begin_redraw(&mut self) {
        if !self.tick_redraw {
            self.force_present();
        }
        self.tick_redraw = false;
    }

    /// The window may no longer show the last present: the next redraw presents.
    pub(super) const fn force_present(&mut self) {
        self.shown = None;
    }

    /// Whether presenting `state` would change nothing. Never with frame-locked ticks
    /// (`locked`), where the present is what waits for the display and paces the game.
    pub(super) fn skips(&self, state: &PresentState, locked: bool) -> bool {
        !locked && self.shown.as_ref() == Some(state)
    }

    /// `state` was given to the presenter, which did `timing` with it.
    pub(super) fn record(&mut self, state: PresentState, timing: PresentTiming) {
        self.shown = (timing.shown && !timing.suboptimal).then_some(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> PresentState {
        PresentState {
            scene: 1,
            gpu: true,
            window: (640, 480),
            look: ScaleLook::default(),
            vsync: VsyncMode::default(),
            overlay: (0, (640, 480)),
        }
    }

    const SHOWN: PresentTiming = PresentTiming {
        shown: true,
        acquire: std::time::Duration::ZERO,
        present: std::time::Duration::ZERO,
        suboptimal: false,
    };

    /// A redraw the tick timer asked for: whether it is skipped, presenting it otherwise.
    fn tick(gate: &mut PresentGate, state: PresentState, locked: bool) -> bool {
        gate.tick_redraw_requested();
        gate.begin_redraw();
        let skipped = gate.skips(&state, locked);
        if !skipped {
            gate.record(state, SHOWN);
        }
        skipped
    }

    #[test]
    fn a_still_frame_is_presented_once() {
        let mut gate = PresentGate::default();
        assert!(!tick(&mut gate, state(), false), "the first present");
        for _ in 0..100 {
            assert!(tick(&mut gate, state(), false));
        }
    }

    #[test]
    fn a_scene_that_changes_every_tick_is_never_skipped() {
        let mut gate = PresentGate::default();
        for scene in 0..100 {
            assert!(!tick(&mut gate, PresentState { scene, ..state() }, false));
        }
    }

    #[test]
    fn any_change_of_what_is_shown_presents_at_once() {
        let linear = ScaleLook {
            integer: !ScaleLook::default().integer,
            ..ScaleLook::default()
        };
        let changes = [
            PresentState {
                scene: 2,
                ..state()
            },
            PresentState {
                gpu: false,
                ..state()
            },
            PresentState {
                window: (641, 480),
                ..state()
            },
            PresentState {
                look: linear,
                ..state()
            },
            PresentState {
                vsync: VsyncMode::Immediate,
                ..state()
            },
            PresentState {
                overlay: (1, (640, 480)),
                ..state()
            },
            PresentState {
                overlay: (0, (0, 0)),
                ..state()
            },
        ];
        for change in changes {
            let mut gate = PresentGate::default();
            tick(&mut gate, state(), false);
            assert!(!tick(&mut gate, change, false), "{change:?}");
            assert!(tick(&mut gate, change, false), "{change:?}");
        }
    }

    #[test]
    fn a_window_that_may_have_lost_its_picture_is_presented_again() {
        let mut gate = PresentGate::default();
        tick(&mut gate, state(), false);
        // A resize, a focus, an uncovering.
        gate.force_present();
        assert!(!tick(&mut gate, state(), false));
        // A redraw the timer did not ask for: the window system's own.
        gate.begin_redraw();
        assert!(!gate.skips(&state(), false));
        gate.record(state(), SHOWN);
        assert!(tick(&mut gate, state(), false));
    }

    #[test]
    fn a_present_that_did_not_reach_the_screen_is_tried_again() {
        for timing in [
            PresentTiming::default(),
            PresentTiming {
                suboptimal: true,
                ..SHOWN
            },
        ] {
            let mut gate = PresentGate::default();
            tick(&mut gate, state(), false);
            gate.record(state(), timing);
            assert!(!tick(&mut gate, state(), false), "{timing:?}");
        }
    }

    #[test]
    fn frame_locked_ticks_present_every_redraw() {
        let mut gate = PresentGate::default();
        for _ in 0..10 {
            assert!(!tick(&mut gate, state(), true));
        }
    }
}
