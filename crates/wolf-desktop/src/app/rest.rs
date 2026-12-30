//! Ticks that follow the display present every refresh, because presenting is what keeps their
//! time. While nothing moves, that draws the same picture over and over, so the ticks go to the
//! timer, where only a frame that differs from the one shown is presented, and come back to the
//! display with the first tick that moves. Both hand-overs happen right after a tick, so the next
//! tick is one tick away either way.

use std::time::Instant;

use wolf_host::vsync_steps::VsyncSteps;

use super::DesktopApp;

/// The ticks in a row without movement before the ticks leave the display.
const REST_AFTER: u32 = 8;

#[derive(Debug, Default)]
pub(super) struct StillWatch {
    /// The frame-locked schedule set aside while nothing moves.
    pub(super) parked: Option<VsyncSteps>,
    quiet: u32,
    /// The frame generation at the last look.
    generation: u64,
}

impl StillWatch {
    /// Takes `ticks` ticks, after which the picture moves or not; whether it has been still long
    /// enough to stop following the display.
    fn observe(&mut self, ticks: u32, moving: bool) -> bool {
        self.quiet = if moving {
            0
        } else {
            self.quiet.saturating_add(ticks)
        };
        self.quiet >= REST_AFTER
    }
}

impl DesktopApp {
    /// Settles where the next tick comes from, after the ticks run since the last call.
    pub(super) fn settle_rest(&mut self) {
        let ticks = std::mem::take(&mut self.ticks_run);
        if ticks == 0 {
            return;
        }
        let Some(steps) = self.vsync.or(self.still.parked) else {
            return;
        };
        let generation = self.host.frame_generation();
        let changed = std::mem::replace(&mut self.still.generation, generation) != generation;
        // On a display with one refresh per tick, a timer drifts against the refresh and would
        // show a changing picture unevenly: any change keeps the ticks on the display. With
        // several refreshes per tick, only movement between ticks needs them all.
        let moving = !self.holds_game_still()
            && (self.host.has_visual_motion() || (changed && steps.frames_per_tick() == 1));
        let rest = self.still.observe(ticks, moving);
        if moving && self.still.parked.is_some() {
            let mut steps = steps;
            steps.reset();
            // The tick just run is where the display's schedule counts from.
            steps.frame(Instant::now());
            self.hand_over_ticks(Some(steps));
        } else if rest && self.vsync.is_some() {
            self.hand_over_ticks(None);
            self.still.parked = Some(steps);
        }
    }

    fn hand_over_ticks(&mut self, vsync: Option<VsyncSteps>) {
        // The measurements in a row against a driver that ignores vsync outlive the rest.
        let mut watchdog = self.vsync_watchdog;
        watchdog.interrupt();
        self.pace_ticks(vsync);
        self.vsync_watchdog = watchdog;
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_host::vsync_steps::VsyncSteps;

    use super::*;
    use crate::app::tests::rig;

    #[test]
    fn a_still_picture_rests_after_a_few_ticks_and_movement_starts_over() {
        let mut watch = StillWatch::default();
        for _ in 1..REST_AFTER {
            assert!(!watch.observe(1, false));
        }
        assert!(watch.observe(1, false));
        assert!(!watch.observe(1, true));
        assert!(!watch.observe(REST_AFTER - 1, false));
        assert!(watch.observe(1, false));
    }

    #[test]
    fn a_still_scene_takes_the_ticks_off_the_display() {
        let mut rig = rig("rest-still");
        let app = &mut rig.app;
        app.vsync = Some(VsyncSteps::new(4, 60));
        for _ in 0..REST_AFTER {
            app.run_ticks(1, Instant::now());
            app.settle_rest();
        }
        assert_eq!(app.vsync, None);
        assert_eq!(
            app.still.parked.map(|steps| steps.frames_per_tick()),
            Some(4)
        );
    }
}
