//! Keeps the game's ticks at a steady place in the display's refresh cycle.
//!
//! A compositor shows, at each refresh, the newest picture queued before its
//! deadline. Ticks on a timer of their own drift across that deadline (60 ticks a
//! second against 120.75 refreshes, say), and for as long as they sit next to it,
//! the timer's and the processor's small delays decide whether a picture makes
//! it: one is shown for three refreshes and the next for one. [`PhaseLock`] moves
//! each tick's wake-up by at most half a refresh, so that its picture is queued
//! well clear of a deadline. The schedule itself is not moved: there are exactly
//! as many ticks as before.

use std::time::{Duration, Instant};

/// How long before the deadline a picture is to be queued, as a part of the
/// refresh period: a little over half, because a picture is more often late
/// than early.
const MARGIN: f64 = 0.6;

/// How long an observation of the display is trusted.
const STALE: Duration = Duration::from_secs(2);

/// The refresh periods ticks are moved for: 80 to 250 Hz. A 60 Hz display's refresh is as
/// long as a tick, and moving ticks by half of it would run two at once.
const PERIODS: std::ops::RangeInclusive<Duration> =
    Duration::from_millis(4)..=Duration::from_micros(12_500);

/// Pictures over which a backlog is counted: a second of a 60 fps game.
const WINDOW: u32 = 60;

/// A window in which this many pictures found the one before unfinished lets the ticks go.
const BEHIND: u32 = WINDOW / 4;

/// A window with no more than this many is a calm one. Between the two, nothing changes.
const CALM: u32 = WINDOW / 10;

/// Calm windows in a row before the ticks are locked again after the first backlog; each later
/// one doubles it, up to [`MOST_CALM`], so a scene on the edge does not switch back and forth.
const FIRST_CALM: u32 = 5;
const MOST_CALM: u32 = 64;

/// Counts the pictures that back up behind the graphics chip. Moving a tick cannot help those:
/// they wait for the chip, not for the display.
#[derive(Debug, Clone, Copy, Default)]
struct Backlog {
    pictures: u32,
    behind: u32,
    /// The ticks are let go.
    released: bool,
    calm: u32,
    needed: u32,
}

impl Backlog {
    fn observe(&mut self, behind: bool) {
        self.pictures += 1;
        self.behind += u32::from(behind);
        if self.pictures < WINDOW {
            return;
        }
        if !self.released && self.behind >= BEHIND {
            self.released = true;
            self.calm = 0;
            self.needed = (self.needed * 2).clamp(FIRST_CALM, MOST_CALM);
        } else if self.released {
            self.calm = if self.behind <= CALM {
                self.calm + 1
            } else {
                0
            };
            self.released = self.calm < self.needed;
        }
        self.pictures = 0;
        self.behind = 0;
    }
}

/// What is known of the display's refreshes and of the work of a tick.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseLock {
    /// A deadline, the refresh period and when both were seen.
    seen: Option<(Instant, Duration, Instant)>,
    /// From a tick's wake-up to its picture being queued, averaged.
    work: Duration,
    backlog: Backlog,
}

impl PhaseLock {
    /// The display takes a picture at `deadline` and every `period` around it.
    pub fn observe(&mut self, deadline: Instant, period: Duration, now: Instant) {
        self.seen = PERIODS.contains(&period).then_some((deadline, period, now));
    }

    /// A tick's picture was queued `work` after its wake-up.
    pub fn observe_work(&mut self, work: Duration) {
        self.work = if self.work.is_zero() {
            work
        } else {
            (self.work * 15 + work) / 16
        };
    }

    /// A tick's picture was queued while the graphics chip was, or was not, still drawing the
    /// one before it.
    pub fn observe_backlog(&mut self, behind: bool) {
        self.backlog.observe(behind);
    }

    /// Whether the ticks are let go because pictures back up.
    pub fn is_released(&self) -> bool {
        self.backlog.released
    }

    /// Forgets the display, e.g. when the window went away.
    pub fn forget(&mut self) {
        self.seen = None;
    }

    /// When to run the tick that the schedule has due at `due`: within half a
    /// refresh of it, or `due` itself while nothing is known of the display or
    /// pictures back up.
    pub fn wake_for(&self, due: Instant) -> Instant {
        let Some((deadline, period, at)) = self.seen else {
            return due;
        };
        if self.backlog.released || due.saturating_duration_since(at) > STALE {
            return due;
        }
        let period_ns = period.as_nanos() as i128;
        let lead = self.work + period.mul_f64(MARGIN);
        // How far `due` is past the latest of the wanted wake-ups before it.
        let past = (nanos_between(deadline, due) + lead.as_nanos() as i128).rem_euclid(period_ns);
        let shift = if past * 2 > period_ns {
            period_ns - past
        } else {
            -past
        };
        offset(due, shift)
    }
}

/// `to - from` in nanoseconds, negative when `to` is the earlier one.
fn nanos_between(from: Instant, to: Instant) -> i128 {
    match to.checked_duration_since(from) {
        Some(forward) => forward.as_nanos() as i128,
        None => -(from.duration_since(to).as_nanos() as i128),
    }
}

/// `at` moved by `nanos`, which is less than a refresh either way.
fn offset(at: Instant, nanos: i128) -> Instant {
    let by = Duration::from_nanos(u64::try_from(nanos.unsigned_abs()).unwrap_or(0));
    if nanos < 0 {
        at.checked_sub(by).unwrap_or(at)
    } else {
        at + by
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestep::FixedTimestep;
    use pretty_assertions::assert_eq;

    /// Repeatable small delays.
    struct Noise(u64);

    impl Noise {
        /// A time from 0 to `most`.
        fn up_to(&mut self, most: Duration) -> Duration {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            most.mul_f64((self.0 % 1000) as f64 / 1000.0)
        }
    }

    const TICKS: u32 = 60 * 60;

    /// From the display taking a picture to its reaching the screen, on a phone.
    const TO_SCREEN: Duration = Duration::from_millis(12);

    /// A minute of a 60 fps game on a display of `hz`: how many refreshes each
    /// picture stayed, and when the last tick was due after the start.
    fn show(hz: f64, locked: bool) -> (Vec<u64>, Duration) {
        let (held, last, _) = draw(hz, locked, |_| Duration::from_millis(1));
        (held, last)
    }

    /// [`show`] with a graphics chip that needs `chip(tick)` for a picture: also
    /// how often the ticks were let go or locked again.
    fn draw(hz: f64, locked: bool, chip: impl Fn(u32) -> Duration) -> (Vec<u64>, Duration, u32) {
        let start = Instant::now();
        let period = Duration::from_secs_f64(1.0 / hz);
        // The first deadline falls somewhere inside the first tick.
        let grid = start + Duration::from_millis(3);
        let mut schedule = FixedTimestep::new(60, start);
        let mut lock = PhaseLock::default();
        let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
        let mut now = start;
        let mut latched = 0;
        let mut held = Vec::new();
        let mut finished = start;
        let (mut switches, mut released) = (0, false);
        for tick in 0..TICKS {
            if locked {
                lock.observe(grid, period, now);
            }
            let wake = lock.wake_for(schedule.next_tick());
            // The timer wakes within a millisecond either side.
            now = wake.max(now) + noise.up_to(Duration::from_millis(2)) - Duration::from_millis(1);
            let ran = schedule.advance_at(now.max(wake), |due| lock.wake_for(due));
            assert_eq!(ran, 1, "tick {tick}");
            let mut work = Duration::from_millis(3) + noise.up_to(Duration::from_millis(1));
            if tick % 50 == 0 {
                work += Duration::from_millis(2);
            }
            lock.observe_work(work);
            let queued = now + work;
            lock.observe_backlog(finished > queued);
            switches += u32::from(lock.is_released() != released);
            released = lock.is_released();
            // The chip draws one picture at a time.
            finished = finished.max(queued) + chip(tick) + noise.up_to(Duration::from_millis(1));
            // The next refresh after it was queued, one picture for each.
            // The display takes it at the next deadline and shows it then, or later if the chip
            // still draws it when it is to reach the screen.
            let next = queued
                .max(finished.checked_sub(TO_SCREEN).unwrap_or(start))
                .saturating_duration_since(grid)
                .as_nanos()
                .div_ceil(period.as_nanos());
            let next = u64::try_from(next).unwrap_or(u64::MAX);
            let shown = next.max(latched + 1);
            if tick > 0 {
                held.push(shown - latched);
            }
            latched = shown;
        }
        (held, schedule.last_tick() - start, switches)
    }

    /// The part of the pictures shown for another number of refreshes than the
    /// display's rate gives them.
    fn uneven(hz: f64, held: &[u64]) -> f64 {
        let ratio = hz / 60.0;
        let (low, high) = if (ratio - ratio.round()).abs() < 0.01 {
            (ratio.round(), ratio.round())
        } else {
            (ratio.floor(), ratio.ceil())
        };
        let outside = held
            .iter()
            .filter(|&&n| (n as f64) < low || (n as f64) > high)
            .count();
        outside as f64 / held.len() as f64
    }

    #[test]
    fn a_locked_game_keeps_its_rate() {
        for hz in [59.94, 60.0, 90.0, 120.0, 120.75, 144.0] {
            let (_, last) = show(hz, true);
            let exact = FixedTimestep::new(60, Instant::now()).interval() * TICKS;
            assert_eq!(last, exact, "{hz} Hz");
        }
    }

    #[test]
    fn a_locked_120_hz_screen_shows_each_picture_twice() {
        let (free, _) = show(120.75, false);
        assert!(uneven(120.75, &free) > 0.04, "{}", uneven(120.75, &free));
        let (locked, _) = show(120.75, true);
        // 60 pictures on 120.75 refreshes leave one refresh in 80 pictures over.
        assert!(
            uneven(120.75, &locked) < 0.014,
            "{}",
            uneven(120.75, &locked)
        );
        assert!(locked.iter().all(|&n| n == 2 || n == 3), "{locked:?}");
    }

    #[test]
    fn no_screen_rate_gets_worse() {
        for hz in [59.94, 60.0, 90.0, 120.0, 120.75, 144.0] {
            let free = uneven(hz, &show(hz, false).0);
            let locked = uneven(hz, &show(hz, true).0);
            assert!(locked <= free + 0.001, "{hz} Hz: {locked} against {free}");
        }
    }

    #[test]
    fn a_busy_graphics_chip_lets_the_ticks_go_once() {
        // One picture in three outlasts the tick.
        let slow = |tick| Duration::from_millis(if tick % 3 == 0 { 19 } else { 14 });
        let (locked, _, switches) = draw(120.75, true, slow);
        assert_eq!(switches, 1);
        let (free, _, _) = draw(120.75, false, slow);
        let (locked, free) = (uneven(120.75, &locked), uneven(120.75, &free));
        assert!(locked <= free + 0.01, "{locked} against {free}");
    }

    #[test]
    fn a_picture_is_drawn_in_time_the_ticks_stay_locked() {
        let (held, _, switches) = draw(120.75, true, |_| Duration::from_millis(6));
        assert_eq!(switches, 0);
        assert!(uneven(120.75, &held) < 0.02, "{}", uneven(120.75, &held));
    }

    #[test]
    fn a_heavy_scene_that_ends_gets_its_lock_back() {
        let mut lock = PhaseLock::default();
        for _ in 0..WINDOW {
            lock.observe_backlog(true);
        }
        assert!(lock.is_released());
        for _ in 0..WINDOW * (FIRST_CALM - 1) {
            lock.observe_backlog(false);
        }
        assert!(lock.is_released(), "not yet");
        for _ in 0..WINDOW {
            lock.observe_backlog(false);
        }
        assert!(!lock.is_released());
    }

    #[test]
    fn a_scene_on_the_edge_switches_less_and_less() {
        let mut lock = PhaseLock::default();
        let mut released = false;
        let mut switches = 0;
        // An hour of seven heavy seconds after six calm ones: enough calm for the first lock
        // to come back, again and again.
        for picture in 0..60 * 60 * WINDOW {
            lock.observe_backlog(picture / WINDOW % 13 >= 6);
            switches += u32::from(lock.is_released() != released);
            released = lock.is_released();
        }
        assert!(switches <= 3, "{switches}");
    }

    #[test]
    fn between_heavy_and_calm_nothing_changes() {
        let mut lock = PhaseLock::default();
        // One picture in six: neither.
        for picture in 0..WINDOW * 100 {
            lock.observe_backlog(picture % 6 == 0);
        }
        assert!(!lock.is_released());
        for _ in 0..WINDOW {
            lock.observe_backlog(true);
        }
        for picture in 0..WINDOW * 100 {
            lock.observe_backlog(picture % 6 == 0);
        }
        assert!(lock.is_released());
    }

    #[test]
    fn a_wake_up_moves_by_at_most_half_a_refresh() {
        let start = Instant::now();
        let period = Duration::from_millis(8);
        let mut lock = PhaseLock::default();
        assert_eq!(lock.wake_for(start), start, "nothing seen");
        lock.observe(start, period, start);
        for ms in 0..100 {
            let due = start + Duration::from_millis(ms);
            let wake = lock.wake_for(due);
            assert!(nanos_between(due, wake).unsigned_abs() <= period.as_nanos() / 2);
        }
        let late = start + STALE + Duration::from_millis(1);
        assert_eq!(lock.wake_for(late), late, "not seen for long");
        for slow in [Duration::from_micros(16_667), Duration::from_secs(1)] {
            lock.observe(start, slow, start);
            let due = start + Duration::from_millis(5);
            assert_eq!(lock.wake_for(due), due, "{slow:?}");
        }
    }
}
