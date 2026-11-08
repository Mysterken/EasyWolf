// crates/wolf-host/src/vsync_steps.rs
//! Ticks locked to presented frames: when the display's refresh rate is a whole
//! multiple `k` of the game's frame rate (240 Hz for a 60 fps game, `k` = 4),
//! one tick runs on every `k`-th presented frame, so ticks and displayed frames
//! never drift against each other the way two free-running clocks do.
//!
//! [`FixedTimestep`](crate::FixedTimestep) stays the scheduler of the free-running
//! (timer) mode and keeps deciding how many ticks are due there; this is a
//! separate, much smaller scheduler for the locked mode. A front end calls
//! [`VsyncSteps::frame`] once per presented frame and runs the ticks it returns.
//!
//! Frames are counted, not timed, so one late frame never becomes two ticks:
//! the next tick is simply one frame later. Time only enters as a backstop. A
//! frame that arrives at least one and a half tick intervals after the last
//! tick means the compositor dropped frames, and the ticks that owes are run
//! (at most [`MAX_CATCH_UP_TICKS`], like the timer mode); a frame that arrives
//! sooner than half an interval after the last tick is not a vblank-paced frame
//! (the present did not wait) and never ticks.

use std::time::{Duration, Instant};

use crate::timestep::MAX_CATCH_UP_TICKS;

/// How far the refresh rate may be from `k` times the game's frame rate for the
/// locked mode to apply, as a fraction (1 %).
const TOLERANCE: f64 = 0.01;

/// What [`plan`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VsyncPlan {
    /// One tick per this many presented frames.
    Locked { frames_per_tick: u32 },
    /// The ticks stay on the timer; the text says why, for the player.
    Fallback { notice: String },
}

/// Whether a display refreshing at `refresh_millihertz` (`None`: unknown) can
/// be locked to a game of `fps` frames per second.
pub fn plan(refresh_millihertz: Option<u32>, fps: u32) -> VsyncPlan {
    let fallback = |why: String| VsyncPlan::Fallback {
        notice: format!("--tick-source vsync: {why}; ticks stay on the timer"),
    };
    let Some(refresh) = refresh_millihertz.filter(|&mhz| mhz > 0) else {
        return fallback("the monitor's refresh rate is unknown".to_owned());
    };
    if fps == 0 {
        return fallback("the game's frame rate is zero".to_owned());
    }
    let hz = f64::from(refresh) / 1000.0;
    let game = f64::from(fps);
    let k = (hz / game).round();
    if k >= 1.0 && (hz - k * game).abs() <= TOLERANCE * k * game {
        // `k` is a small positive whole number here.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        return VsyncPlan::Locked {
            frames_per_tick: k as u32,
        };
    }
    fallback(format!(
        "the display refreshes at {hz} Hz, which is not within 1% of a whole multiple of the game's {fps} fps"
    ))
}

/// Schedules ticks on presented frames; see the module documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VsyncSteps {
    frames_per_tick: u32,
    interval: Duration,
    frames_since_tick: u32,
    last_tick: Option<Instant>,
}

impl VsyncSteps {
    /// A schedule of one tick per `frames_per_tick` frames (at least 1) for a
    /// game of `fps` frames per second.
    pub fn new(frames_per_tick: u32, fps: u32) -> Self {
        Self {
            frames_per_tick: frames_per_tick.max(1),
            interval: Duration::from_secs(1) / fps.max(1),
            frames_since_tick: 0,
            last_tick: None,
        }
    }

    pub fn frames_per_tick(&self) -> u32 {
        self.frames_per_tick
    }

    /// When the next tick is nominally due: one interval after the last one.
    /// `None` before the first frame has anchored the schedule. Lateness is
    /// measured against it.
    pub fn next_due(&self) -> Option<Instant> {
        self.last_tick.map(|last| last + self.interval)
    }

    /// How far the frame just presented is from the last tick to the next, in `0.0..=1.0`: `0.0`
    /// on the frame that ran a tick, and `k / n` on the `k`-th of the `n` frames a tick spans (a
    /// 120 Hz display of a 60 fps game: `0.0`, `0.5`). Always `0.0` when a tick takes one frame.
    /// The renderer draws the moving things that fraction of a step further along.
    #[allow(clippy::cast_precision_loss)] // a handful of frames
    pub fn alpha(&self) -> f32 {
        if self.frames_per_tick <= 1 {
            0.0
        } else {
            (self.frames_since_tick as f32 / self.frames_per_tick as f32).clamp(0.0, 1.0)
        }
    }

    /// Forgets the frames seen, e.g. after the window was created: the next
    /// frame only anchors the schedule.
    pub fn reset(&mut self) {
        self.frames_since_tick = 0;
        self.last_tick = None;
    }

    /// A frame was presented at `now`: how many ticks to run for it.
    pub fn frame(&mut self, now: Instant) -> u32 {
        let Some(last) = self.last_tick else {
            self.last_tick = Some(now);
            return 0;
        };
        self.frames_since_tick = self.frames_since_tick.saturating_add(1);
        let elapsed = now.saturating_duration_since(last);
        // The intervals elapsed since the last tick, to the nearest whole one.
        let owed = (elapsed.as_nanos() * 2 + self.interval.as_nanos())
            / (self.interval.as_nanos() * 2).max(1);
        let owed = u32::try_from(owed).unwrap_or(u32::MAX);
        let on_cadence =
            self.frames_since_tick >= self.frames_per_tick && elapsed * 2 >= self.interval;
        if !on_cadence && owed < 2 {
            return 0;
        }
        self.frames_since_tick = 0;
        self.last_tick = Some(now);
        owed.clamp(1, MAX_CATCH_UP_TICKS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn vsync_steps_alpha_interpolates_subframes() {
        let start = Instant::now();
        let frame = Duration::from_secs(1) / 240;
        let mut steps = VsyncSteps::new(4, 60);
        assert_eq!(steps.alpha(), 0.0, "before the first frame");
        assert_eq!(steps.frame(start), 0, "anchors the schedule");
        assert_eq!(steps.alpha(), 0.0);
        let mut seen = Vec::new();
        for n in 1..=8 {
            let ticks = steps.frame(start + frame * n);
            seen.push((ticks, steps.alpha()));
        }
        assert_eq!(
            seen,
            [
                (0, 0.25),
                (0, 0.5),
                (0, 0.75),
                (1, 0.0),
                (0, 0.25),
                (0, 0.5),
                (0, 0.75),
                (1, 0.0),
            ]
        );
        // Two frames to a tick (a 120 Hz display): even frames at 0.0, odd frames at 0.5.
        let mut steps = VsyncSteps::new(2, 60);
        steps.frame(start);
        let frame = Duration::from_secs(1) / 120;
        let alphas: Vec<f32> = (1..=4)
            .map(|n| {
                steps.frame(start + frame * n);
                steps.alpha()
            })
            .collect();
        assert_eq!(alphas, [0.5, 0.0, 0.5, 0.0]);
        // One frame to a tick: nothing between the ticks to interpolate.
        let mut steps = VsyncSteps::new(1, 60);
        steps.frame(start);
        steps.frame(start + Duration::from_secs(1) / 60);
        assert_eq!(steps.alpha(), 0.0);
    }

    fn locked(refresh_millihertz: u32, fps: u32) -> Option<u32> {
        match plan(Some(refresh_millihertz), fps) {
            VsyncPlan::Locked { frames_per_tick } => Some(frames_per_tick),
            VsyncPlan::Fallback { .. } => None,
        }
    }

    #[test]
    fn whole_multiples_within_one_percent_are_locked() {
        assert_eq!(locked(240_000, 60), Some(4));
        assert_eq!(locked(120_000, 60), Some(2));
        assert_eq!(locked(60_000, 60), Some(1));
        assert_eq!(locked(59_940, 60), Some(1));
        assert_eq!(locked(239_760, 60), Some(4));
        assert_eq!(locked(180_000, 60), Some(3));
        assert_eq!(locked(240_000, 30), Some(8));
        assert_eq!(locked(60_500, 60), Some(1), "0.83% over");
        assert_eq!(locked(59_500, 60), Some(1), "0.83% under");
    }

    #[test]
    fn other_refresh_rates_fall_back_with_a_notice() {
        for refresh in [144_000, 75_000, 165_000, 90_000, 59_000, 61_000] {
            let VsyncPlan::Fallback { notice } = plan(Some(refresh), 60) else {
                panic!("{refresh} mHz should not lock");
            };
            assert!(notice.contains("timer"), "{notice}");
            assert!(
                notice.contains(&format!("{}", f64::from(refresh) / 1000.0)),
                "{notice}"
            );
        }
        assert_eq!(locked(30_000, 60), None, "slower than the game");
    }

    #[test]
    fn an_unknown_refresh_rate_falls_back() {
        let VsyncPlan::Fallback { notice } = plan(None, 60) else {
            panic!("no refresh rate");
        };
        assert!(notice.contains("refresh rate"), "{notice}");
        assert!(matches!(plan(Some(0), 60), VsyncPlan::Fallback { .. }));
        assert!(matches!(plan(Some(240_000), 0), VsyncPlan::Fallback { .. }));
    }

    /// The instants of presented frames of a display at `refresh_millihertz`.
    fn frames(start: Instant, refresh_millihertz: u64, count: u64) -> Vec<Instant> {
        (0..=count)
            .map(|n| start + Duration::from_nanos(n * 1_000_000_000_000 / refresh_millihertz))
            .collect()
    }

    /// The indices of the frames that ticked, and the most ticks one frame ran.
    fn run(steps: &mut VsyncSteps, frames: &[Instant]) -> (Vec<usize>, u32) {
        let mut ticked = Vec::new();
        let mut most = 0;
        for (index, &at) in frames.iter().enumerate() {
            let ticks = steps.frame(at);
            most = most.max(ticks);
            ticked.extend(std::iter::repeat_n(index, ticks as usize));
        }
        (ticked, most)
    }

    #[test]
    fn a_240_hz_display_runs_60_ticks_a_second_on_every_fourth_frame() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        let (ticked, most) = run(&mut steps, &frames(start, 240_000, 240));
        assert_eq!(ticked.len(), 60);
        assert_eq!(most, 1);
        let expected: Vec<usize> = (1..=60).map(|n| n * 4).collect();
        assert_eq!(ticked, expected, "evenly spaced, every 4th frame");
    }

    #[test]
    fn the_other_locked_displays_run_one_tick_per_k_frames() {
        for (refresh, k, ticks) in [
            (120_000u64, 2u32, 60usize),
            (60_000, 1, 60),
            (180_000, 3, 60),
            (300_000, 5, 60),
        ] {
            let start = Instant::now();
            let mut steps = VsyncSteps::new(k, 60);
            let count = refresh / 1000;
            let (ticked, most) = run(&mut steps, &frames(start, refresh, count));
            assert_eq!(ticked.len(), ticks, "{refresh} mHz");
            assert_eq!(most, 1, "{refresh} mHz");
            assert!(
                ticked.windows(2).all(|w| w[1] - w[0] == k as usize),
                "{refresh} mHz: {ticked:?}"
            );
        }
    }

    #[test]
    fn a_59_94_hz_display_ticks_once_per_frame() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(1, 60);
        let (ticked, most) = run(&mut steps, &frames(start, 59_940, 60));
        assert_eq!(most, 1);
        assert_eq!(ticked, (1..=60).collect::<Vec<_>>());
    }

    #[test]
    fn the_first_frame_only_anchors_the_schedule() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(1, 60);
        assert_eq!(steps.frame(start), 0);
        assert_eq!(steps.frame(start + Duration::from_nanos(16_683_000)), 1);
    }

    #[test]
    fn a_late_frame_does_not_become_a_double_tick() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        // The vblank of frame slot 4 is missed: frames arrive in slots 0-3, 5, 6, ...
        let period = |slot: u64| start + Duration::from_nanos(slot * 1_000_000_000 / 240);
        let slots: Vec<u64> = (0..=240).filter(|&slot| slot != 4).collect();
        let mut ticked = Vec::new();
        for slot in slots {
            let ticks = steps.frame(period(slot));
            assert!(ticks <= 1, "slot {slot} ran {ticks} ticks");
            ticked.extend(std::iter::repeat_n(slot, ticks as usize));
        }
        assert_eq!(
            &ticked[..3],
            &[5, 9, 13],
            "the cadence shifts by one frame, nothing is made up"
        );
        assert_eq!(ticked.len(), 59);
    }

    #[test]
    fn a_stall_of_a_tick_and_a_half_owes_the_backlog() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        let t = |ms: u64| start + Duration::from_millis(ms);
        steps.frame(t(0));
        // 40 ms is 2.4 intervals: two ticks, though only one frame arrived.
        assert_eq!(steps.frame(t(40)), 2);
        // The schedule restarts from there.
        assert_eq!(steps.frame(t(44)), 0);
        // Exactly one and a half intervals (25 ms) rounds to two as well.
        let mut steps = VsyncSteps::new(4, 60);
        steps.frame(t(0));
        assert_eq!(steps.frame(t(25)), 2);
        // Just under it is one frame late: no backlog (4 frames in: due).
        let mut steps = VsyncSteps::new(4, 60);
        steps.frame(t(0));
        steps.frame(t(4));
        steps.frame(t(8));
        steps.frame(t(12));
        assert_eq!(steps.frame(t(24)), 1);
    }

    #[test]
    fn a_long_stall_runs_at_most_the_catch_up_limit() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        steps.frame(start);
        let later = start + Duration::from_secs(10);
        assert_eq!(steps.frame(later), MAX_CATCH_UP_TICKS);
        // The backlog is dropped: the next frames tick on the usual cadence.
        let ticks: Vec<u32> = (1..=4)
            .map(|n| steps.frame(later + Duration::from_nanos(n * 1_000_000_000 / 240)))
            .collect();
        assert_eq!(ticks, vec![0, 0, 0, 1]);
    }

    #[test]
    fn frames_that_do_not_wait_for_the_display_never_tick_early() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        steps.frame(start);
        // A hot loop presenting every millisecond: no tick before half an interval
        // (8.33 ms), though the fourth frame is in.
        let ticks: Vec<u32> = (1..=9)
            .map(|ms| steps.frame(start + Duration::from_millis(ms)))
            .collect();
        assert_eq!(ticks, vec![0, 0, 0, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn the_next_tick_is_nominally_due_an_interval_after_the_last() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(4, 60);
        assert_eq!(steps.next_due(), None);
        steps.frame(start);
        let interval = Duration::from_nanos(16_666_666);
        assert_eq!(steps.next_due(), Some(start + interval));
        // Frames that do not tick leave it alone; a tick moves it to that frame.
        let tick_at = start + Duration::from_nanos(4 * 1_000_000_000 / 240);
        for n in 1..=4 {
            steps.frame(start + Duration::from_nanos(n * 1_000_000_000 / 240));
        }
        assert_eq!(steps.next_due(), Some(tick_at + interval));
        steps.reset();
        assert_eq!(steps.next_due(), None);
    }

    #[test]
    fn reset_makes_the_next_frame_an_anchor() {
        let start = Instant::now();
        let mut steps = VsyncSteps::new(1, 60);
        steps.frame(start);
        assert_eq!(steps.frame(start + Duration::from_millis(17)), 1);
        steps.reset();
        let much_later = start + Duration::from_secs(5);
        assert_eq!(steps.frame(much_later), 0);
        assert_eq!(steps.frame(much_later + Duration::from_millis(17)), 1);
        assert_eq!(steps.frames_per_tick(), 1);
    }
}
