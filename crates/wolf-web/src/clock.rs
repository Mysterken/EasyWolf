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
    /// When the last frame was drawn; `None` before the first one and while
    /// the game stands still.
    last_render_ms: Option<f64>,
}

impl TickClock {
    /// A clock for `fps` ticks a second (0 is treated as 1); the first tick
    /// is due one interval after the first [`Self::advance`].
    pub fn new(fps: u32) -> Self {
        Self {
            fps: f64::from(fps.max(1)),
            start: None,
            ticks: 0,
            last_render_ms: None,
        }
    }

    /// How far `now` (milliseconds) is from the latest tick counted towards the
    /// next one, from 0.0 to 1.0: where a frame drawn at `now` sits between two
    /// simulated states. 0.0 before the first [`Self::advance`].
    pub fn alpha(&self, now: f64) -> f32 {
        let Some(start) = self.start else {
            return 0.0;
        };
        #[allow(clippy::cast_precision_loss)]
        let into = (now - start) * self.fps / 1000.0 - self.ticks as f64;
        #[allow(clippy::cast_possible_truncation)]
        let alpha = into.clamp(0.0, 1.0) as f32;
        alpha
    }

    /// Notes that a frame is drawn at `now` and returns the time since the one
    /// before; zero for the first and for the first after [`Self::pause_frames`].
    pub fn frame_interval(&mut self, now: f64) -> Duration {
        let since = self
            .last_render_ms
            .replace(now)
            .map_or(0.0, |last| (now - last).max(0.0));
        Duration::from_secs_f64(since / 1000.0)
    }

    /// The game stands still: the time until the next frame is drawn is not a
    /// frame interval.
    pub fn pause_frames(&mut self) {
        self.last_render_ms = None;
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

    fn assert_alpha(clock: &TickClock, now: f64, want: f64) {
        let got = f64::from(clock.alpha(now));
        assert!((got - want).abs() < 1e-4, "at {now}: {got}, not {want}");
    }

    #[test]
    fn alpha_is_zero_before_the_clock_is_anchored() {
        let clock = TickClock::new(60);
        assert_eq!(clock.alpha(0.0), 0.0);
        assert_eq!(clock.alpha(5000.0), 0.0);
    }

    #[test]
    fn alpha_follows_frames_between_ticks_on_a_144_hz_display() {
        let mut clock = TickClock::new(60);
        clock.advance(0.0);
        for frame in 1..=144_u32 {
            let now = f64::from(frame) * 1000.0 / 144.0;
            clock.advance(now);
            // 60 ticks over 144 frames: each frame is 5/12 of a tick on.
            assert_alpha(&clock, now, f64::from(frame * 5 % 12) / 12.0);
        }
    }

    #[test]
    fn alpha_on_a_60_hz_display_is_how_late_the_frame_is() {
        let mut clock = TickClock::new(60);
        clock.advance(0.0);
        for frame in 1..=60_u32 {
            let now = f64::from(frame) * INTERVAL;
            assert_eq!(clock.advance(now), 1, "frame {frame}");
            assert_alpha(&clock, now, 0.0);
            assert_alpha(&clock, now + INTERVAL / 2.0, 0.5);
        }
    }

    #[test]
    fn alpha_halves_a_30_fps_game_on_a_60_hz_display() {
        let mut clock = TickClock::new(30);
        clock.advance(0.0);
        for frame in 1..=60_u32 {
            let now = f64::from(frame) * INTERVAL;
            clock.advance(now);
            assert_alpha(&clock, now, if frame % 2 == 0 { 0.0 } else { 0.5 });
        }
    }

    #[test]
    fn alpha_stays_within_one_tick() {
        let mut clock = TickClock::new(60);
        clock.advance(1000.0);
        assert_alpha(&clock, 500.0, 0.0);
        assert_alpha(&clock, 1000.0 + INTERVAL * 3.0, 1.0);
        // A long stall restarts the clock at its frame.
        clock.advance(10_000.0);
        assert_alpha(&clock, 10_000.0, 0.0);
    }

    #[test]
    fn frame_intervals_leave_out_the_time_stood_still() {
        let mut clock = TickClock::new(60);
        assert_eq!(clock.frame_interval(100.0), Duration::ZERO);
        assert_eq!(clock.frame_interval(108.0), Duration::from_millis(8));
        clock.pause_frames();
        assert_eq!(clock.frame_interval(9000.0), Duration::ZERO);
        assert_eq!(clock.frame_interval(8000.0), Duration::ZERO);
    }

    #[test]
    fn zero_fps_is_one() {
        let mut clock = TickClock::new(0);
        clock.advance(0.0);
        assert_eq!(clock.advance(999.0), 0);
        assert_eq!(clock.advance(1000.0), 1);
    }
}
