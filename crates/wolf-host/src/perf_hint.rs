//! Telling the operating system's scheduler how long a frame's work took against how long it may
//! take, so that it keeps the game's thread on a fast enough core at a high enough clock before
//! a heavy frame comes, instead of after (Android's Dynamic Performance Framework,
//! `APerformanceHint`). A front end whose platform has no such service reports into [`NoHint`].
//!
//! The work of a frame is what the game's thread did for it, without the waits: the engine's
//! phases ([`wolf_render::PhaseTimes`]: the ticks, the scene, the render, the overlays) and the
//! time the frame took to present ([`frame_work`]).

use std::time::Duration;

use wolf_render::PhaseTimes;

/// A scheduler that takes the target and the actual duration of each frame's work.
pub trait PerformanceHint {
    /// The time a frame's work may take (a 60 Hz game's frame: 16.67 ms).
    fn update_target(&mut self, target: Duration);

    /// The time the last frame's work took.
    fn report_actual(&mut self, actual: Duration);

    /// Whether the reports reach a scheduler: `false` for [`NoHint`] and for a platform service
    /// that did not open (an Android before 13).
    fn is_active(&self) -> bool;
}

/// No scheduler to tell: every report is dropped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoHint;

impl PerformanceHint for NoHint {
    fn update_target(&mut self, _target: Duration) {}

    fn report_actual(&mut self, _actual: Duration) {}

    fn is_active(&self) -> bool {
        false
    }
}

/// The work of a frame: its engine phases (`None` where the engine has no clock, which counts
/// nothing) and the time it took to present.
pub fn frame_work(phases: Option<PhaseTimes>, present: Duration) -> Duration {
    let engine = phases.map_or(0, PhaseTimes::total_us);
    Duration::from_micros(engine).saturating_add(present)
}

/// The target a frame's work is reported against, for `fps` frames per second: the whole frame
/// (a scheduler that keeps the work inside it keeps the game at its rate).
pub fn frame_target(fps: u32) -> Duration {
    Duration::from_secs(1) / fps.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_frames_work_is_its_phases_and_its_present() {
        let phases = PhaseTimes {
            vm_us: 1_000,
            scene_prep_us: 100,
            render_us: 2_500,
            ui_us: 400,
        };
        let present = Duration::from_micros(600);
        assert_eq!(
            frame_work(Some(phases), present),
            Duration::from_micros(4_600)
        );
        assert_eq!(frame_work(None, present), present);
        assert_eq!(frame_target(60), Duration::from_nanos(16_666_666));
        assert_eq!(frame_target(0), Duration::from_secs(1));
    }

    #[test]
    fn no_hint_takes_every_report_and_tells_nobody() {
        let mut hint = NoHint;
        hint.update_target(frame_target(60));
        hint.report_actual(Duration::from_millis(5));
        assert!(!hint.is_active());
    }
}
