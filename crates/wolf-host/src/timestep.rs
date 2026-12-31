//! Fixed-rate tick scheduler, independent of the display's refresh rate.

use std::time::{Duration, Instant};

/// Ticks simulated at most per wake-up; a longer stall drops the backlog
/// instead of fast-forwarding the game (the "spiral of death").
pub const MAX_CATCH_UP_TICKS: u32 = 5;

/// Schedules simulation ticks at a fixed `fps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedTimestep {
    fps: u32,
    interval: Duration,
    /// When the latest tick counted by [`Self::advance`] was due, or when the
    /// schedule started.
    last_tick: Instant,
    next_tick: Instant,
}

impl FixedTimestep {
    /// A schedule whose first tick is due one interval after `now`.
    pub fn new(fps: u32, now: Instant) -> Self {
        let interval = Duration::from_secs(1) / fps.max(1);
        Self {
            fps: fps.max(1),
            interval,
            last_tick: now,
            next_tick: now + interval,
        }
    }

    /// The time `ticks` ticks take, rounded up to a nanosecond: 30 ticks at
    /// 60 fps are half a second, and so are 30 calls with one tick (the sum
    /// of rounded-down intervals would fall short of it).
    pub fn elapsed(&self, ticks: u32) -> Duration {
        let nanos = (u64::from(ticks) * 1_000_000_000).div_ceil(u64::from(self.fps));
        Duration::from_nanos(nanos)
    }

    /// The time between two ticks.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// The scheduled instant of the latest tick, which may be a little before
    /// the wake-up that ran it. Before the first tick, and after a dropped
    /// backlog, the instant the schedule restarted from.
    pub fn last_tick(&self) -> Instant {
        self.last_tick
    }

    /// How far `now` is from the latest tick towards the next one, from 0.0 to
    /// 1.0: where a frame drawn at `now` sits between two simulated states.
    pub fn alpha(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.last_tick)
            .div_duration_f32(self.interval)
            .clamp(0.0, 1.0)
    }

    /// When the next tick is due; the event loop sleeps until then.
    pub fn next_tick(&self) -> Instant {
        self.next_tick
    }

    /// Restarts the schedule from `now`, e.g. after the window was created.
    pub fn reset(&mut self, now: Instant) {
        self.last_tick = now;
        self.next_tick = now + self.interval;
    }

    /// Returns how many ticks are due at `now` and advances the schedule past
    /// them. After more than [`MAX_CATCH_UP_TICKS`] the schedule resynchronises
    /// to `now`.
    pub fn advance(&mut self, now: Instant) -> u32 {
        self.advance_at(now, |due| due)
    }

    /// [`Self::advance`] for ticks run a little before or after they are due:
    /// `run_at` says when the one due at a given instant is to run. The schedule
    /// stays where it is.
    pub fn advance_at(&mut self, now: Instant, run_at: impl Fn(Instant) -> Instant) -> u32 {
        let mut ticks = 0;
        while run_at(self.next_tick) <= now {
            if ticks == MAX_CATCH_UP_TICKS {
                self.last_tick = now;
                self.next_tick = now + self.interval;
                break;
            }
            ticks += 1;
            self.last_tick = self.next_tick;
            self.next_tick += self.interval;
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn elapsed_ticks_add_up_exactly() {
        let start = Instant::now();
        let steps = FixedTimestep::new(60, start);
        assert_eq!(steps.elapsed(30), Duration::from_millis(500));
        assert_eq!(steps.elapsed(0), Duration::ZERO);
        let thirty: Duration = (0..30).map(|_| steps.elapsed(1)).sum();
        assert!(thirty >= Duration::from_millis(500), "{thirty:?}");
        assert_eq!(
            FixedTimestep::new(0, start).elapsed(2),
            Duration::from_secs(2)
        );
    }

    #[test]
    fn interval_matches_fps() {
        let start = Instant::now();
        assert_eq!(
            FixedTimestep::new(60, start).interval(),
            Duration::from_nanos(16_666_666)
        );
        assert_eq!(
            FixedTimestep::new(30, start).interval(),
            Duration::from_nanos(33_333_333)
        );
        // 0 fps is treated as 1.
        assert_eq!(
            FixedTimestep::new(0, start).interval(),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn ticks_once_per_interval() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        let step = ts.interval();
        assert_eq!(ts.advance(start), 0);
        assert_eq!(ts.advance(start + step - Duration::from_nanos(1)), 0);
        assert_eq!(ts.advance(start + step), 1);
        assert_eq!(ts.advance(start + step), 0, "a tick is only counted once");
        assert_eq!(ts.next_tick(), start + step * 2);
    }

    #[test]
    fn runs_exactly_60_ticks_per_second() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        // Woken at an irregular ~144 Hz; the tick count still follows wall time.
        let total: u32 = (1..=144)
            .map(|frame| ts.advance(start + Duration::from_secs(1) * frame / 144))
            .sum();
        assert_eq!(total, 60);
    }

    #[test]
    fn catches_up_after_a_short_stall() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        assert_eq!(ts.advance(start + ts.interval() * 3), 3);
    }

    #[test]
    fn drops_the_backlog_after_a_long_stall() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        let later = start + Duration::from_secs(10);
        assert_eq!(ts.advance(later), MAX_CATCH_UP_TICKS);
        assert_eq!(ts.next_tick(), later + ts.interval());
        assert_eq!(ts.advance(later + ts.interval()), 1);
    }

    #[test]
    fn reset_restarts_the_schedule() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        let later = start + Duration::from_secs(3);
        ts.reset(later);
        assert_eq!(ts.advance(later), 0);
        assert_eq!(ts.next_tick(), later + ts.interval());
    }

    #[test]
    fn last_tick_is_the_scheduled_instant_of_the_latest_tick() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(60, start);
        let step = ts.interval();
        assert_eq!(ts.last_tick(), start, "the schedule's start");
        ts.advance(start + step / 2);
        assert_eq!(ts.last_tick(), start, "no tick was due");
        ts.advance(start + step + Duration::from_millis(3));
        assert_eq!(ts.last_tick(), start + step, "not the late wake-up");
        ts.advance(start + step * 4);
        assert_eq!(ts.last_tick(), start + step * 4, "the last of a catch-up");
        let later = start + Duration::from_secs(10);
        ts.advance(later);
        assert_eq!(ts.last_tick(), later, "a dropped backlog resynchronises");
        let again = later + Duration::from_secs(1);
        ts.reset(again);
        assert_eq!(ts.last_tick(), again);
    }

    #[test]
    fn alpha_runs_from_one_tick_to_the_next() {
        let start = Instant::now();
        let mut ts = FixedTimestep::new(50, start);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(ts.alpha(at(0)), 0.0);
        assert_eq!(ts.alpha(at(5)), 0.25);
        assert_eq!(ts.alpha(at(15)), 0.75);
        assert_eq!(ts.alpha(at(20)), 1.0);
        assert_eq!(
            ts.alpha(at(45)),
            1.0,
            "an overdue tick does not extrapolate"
        );
        ts.advance(at(25));
        assert_eq!(
            ts.alpha(at(25)),
            0.25,
            "measured from the tick's own instant"
        );
        assert_eq!(ts.alpha(at(0)), 0.0, "an earlier instant saturates");
    }
}
