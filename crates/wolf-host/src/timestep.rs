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
    next_tick: Instant,
}

impl FixedTimestep {
    /// A schedule whose first tick is due one interval after `now`.
    pub fn new(fps: u32, now: Instant) -> Self {
        let interval = Duration::from_secs(1) / fps.max(1);
        Self {
            fps: fps.max(1),
            interval,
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

    #[cfg(test)]
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// When the next tick is due; the event loop sleeps until then.
    pub fn next_tick(&self) -> Instant {
        self.next_tick
    }

    /// Restarts the schedule from `now`, e.g. after the window was created.
    pub fn reset(&mut self, now: Instant) {
        self.next_tick = now + self.interval;
    }

    /// Returns how many ticks are due at `now` and advances the schedule past
    /// them. After more than [`MAX_CATCH_UP_TICKS`] the schedule resynchronises
    /// to `now`.
    pub fn advance(&mut self, now: Instant) -> u32 {
        let mut ticks = 0;
        while self.next_tick <= now {
            if ticks == MAX_CATCH_UP_TICKS {
                self.next_tick = now + self.interval;
                break;
            }
            ticks += 1;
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
}
