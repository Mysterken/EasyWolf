// crates/wolf-web/src/clock.rs
//! Fixed-rate tick scheduler on `requestAnimationFrame` timestamps, so the
//! game runs at its own rate (60 Hz) whatever the display refreshes at.

use std::time::Duration;

/// Ticks simulated at most per frame; a longer stall (a hidden tab, a
/// debugger pause) drops the backlog instead of fast-forwarding the game.
/// The desktop host uses the same bound.
pub const MAX_CATCH_UP_TICKS: u32 = 5;

/// A millionth of a tick (17 ns at 60 Hz).
const TICK_TOLERANCE: f64 = 1e-6;

/// Counts the ticks due at `fps` since a start time, in milliseconds.
///
/// Ticks are counted from the start (`elapsed * fps / 1000`) rather than by
/// adding up a rounded interval, so the rate does not drift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickClock {
    fps: f64,
    /// The first frame's timestamp; `None` until then.
    start: Option<f64>,
    /// Ticks run since `start`.
    ticks: u64,
}

impl TickClock {
    /// A clock for `fps` ticks a second (0 is treated as 1); the first tick
    /// is due one interval after the first [`Self::advance`].
    pub fn new(fps: u32) -> Self {
        Self {
            fps: f64::from(fps.max(1)),
            start: None,
            ticks: 0,
        }
    }

    /// The time `ticks` ticks take, rounded up to a nanosecond.
    pub fn elapsed(&self, ticks: u32) -> Duration {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let nanos = (f64::from(ticks) * 1e9 / self.fps).ceil() as u64;
        Duration::from_nanos(nanos)
    }

    /// How many ticks are due at `now` (milliseconds); they are counted as
    /// run. After more than [`MAX_CATCH_UP_TICKS`] the clock restarts at
    /// `now`.
    pub fn advance(&mut self, now: f64) -> u32 {
        let Some(start) = self.start else {
            self.start = Some(now);
            return 0;
        };
        // The tolerance absorbs the rounding of `now - start` on large
        // timestamps, which would put a tick due on a boundary a frame late.
        let elapsed = ((now - start) * self.fps / 1000.0 + TICK_TOLERANCE)
            .floor()
            .max(0.0);
        // Saturating: a timestamp past 2^64 ticks is not a real frame.
        #[allow(clippy::cast_possible_truncation)]
        let due = (elapsed as u64).saturating_sub(self.ticks);
        if due > u64::from(MAX_CATCH_UP_TICKS) {
            self.start = Some(now);
            self.ticks = 0;
            return MAX_CATCH_UP_TICKS;
        }
        self.ticks += due;
        // At most MAX_CATCH_UP_TICKS here.
        u32::try_from(due).unwrap_or(MAX_CATCH_UP_TICKS)
    }

    /// How far `now` (milliseconds) is from the last tick run to the next, in `0.0..=1.0`: the
    /// fraction of a step the renderer of a display that refreshes faster than the game ticks
    /// draws the moving things further along. `0.0` before the first frame.
    pub fn alpha(&self, now: f64) -> f32 {
        let Some(start) = self.start else {
            return 0.0;
        };
        #[allow(clippy::cast_precision_loss)]
        let past = (now - start) * self.fps / 1000.0 - self.ticks as f64;
        // In `0.0..=1.0`, which `f32` holds to its own precision.
        #[allow(clippy::cast_possible_truncation)]
        let alpha = past.clamp(0.0, 1.0) as f32;
        alpha
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const INTERVAL: f64 = 1000.0 / 60.0;

    #[test]
    fn the_first_frame_starts_the_clock() {
        let mut clock = TickClock::new(60);
        assert_eq!(clock.advance(5000.0), 0);
        assert_eq!(clock.advance(5000.0 + INTERVAL - 0.01), 0);
        assert_eq!(clock.advance(5000.0 + INTERVAL), 1);
        assert_eq!(clock.advance(5000.0 + INTERVAL), 0, "counted once");
    }

    #[test]
    fn the_alpha_is_the_fraction_of_the_step_since_the_last_tick() {
        let mut clock = TickClock::new(60);
        assert_eq!(clock.alpha(100.0), 0.0, "before the first frame");
        clock.advance(1000.0);
        assert_eq!(clock.alpha(1000.0), 0.0);
        assert!((clock.alpha(1000.0 + INTERVAL / 2.0) - 0.5).abs() < 1e-4);
        // A late tick that has not run yet reads as a whole step.
        assert_eq!(clock.alpha(1000.0 + INTERVAL * 3.0), 1.0);
        // Once the tick ran the fraction starts over.
        assert_eq!(clock.advance(1000.0 + INTERVAL * 1.25), 1);
        assert!((clock.alpha(1000.0 + INTERVAL * 1.25) - 0.25).abs() < 1e-4);
        // Time going backwards is not before the tick.
        assert_eq!(clock.alpha(0.0), 0.0);
    }

    #[test]
    fn runs_exactly_60_ticks_per_second() {
        // Frames at 144 Hz, 60 Hz and 30 Hz all give 60 ticks a second.
        for hz in [144_u32, 60, 30] {
            let mut clock = TickClock::new(60);
            clock.advance(0.0);
            let total: u32 = (1..=hz)
                .map(|frame| clock.advance(1000.0 * f64::from(frame) / f64::from(hz)))
                .sum();
            assert_eq!(total, 60, "{hz} Hz");
        }
    }

    #[test]
    fn keeps_its_rate_over_long_runs() {
        let mut clock = TickClock::new(60);
        clock.advance(0.0);
        let total: u64 = (1..=144 * 600)
            .map(|frame| u64::from(clock.advance(f64::from(frame) * 1000.0 / 144.0)))
            .sum();
        assert_eq!(total, 60 * 600, "ten minutes");
    }

    #[test]
    fn catches_up_after_a_short_stall() {
        let mut clock = TickClock::new(60);
        clock.advance(0.0);
        assert_eq!(clock.advance(INTERVAL * 3.0), 3);
    }

    #[test]
    fn drops_the_backlog_after_a_long_stall() {
        let mut clock = TickClock::new(60);
        clock.advance(0.0);
        assert_eq!(clock.advance(10_000.0), MAX_CATCH_UP_TICKS);
        assert_eq!(clock.advance(10_000.0 + INTERVAL - 0.01), 0);
        assert_eq!(clock.advance(10_000.0 + INTERVAL), 1);
    }

    #[test]
    fn time_going_backwards_runs_nothing() {
        let mut clock = TickClock::new(60);
        clock.advance(1000.0);
        assert_eq!(clock.advance(500.0), 0);
        assert_eq!(clock.advance(1000.0 + INTERVAL), 1);
    }

    #[test]
    fn zero_fps_is_one() {
        let mut clock = TickClock::new(0);
        clock.advance(0.0);
        assert_eq!(clock.advance(999.0), 0);
        assert_eq!(clock.advance(1000.0), 1);
    }
}
