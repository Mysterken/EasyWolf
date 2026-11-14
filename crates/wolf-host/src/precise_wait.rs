//! Waiting for a tick's due time more precisely than the operating system's
//! timer: sleep until a little before the deadline, then spin (yielding) for the
//! rest. A coarse timer (about 15.6 ms on Windows unless it was raised) wakes
//! late by several milliseconds; the spin makes the last stretch exact at the
//! price of a busy core for that stretch.
//!
//! The decision is [`wait_step`], a pure function of the clock; [`spin_until`]
//! runs the spin through a [`WaitClock`], so both are tested with a fake clock.

use std::time::{Duration, Instant};

/// What an event loop does next, given a deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStep {
    /// The deadline has passed.
    Ready,
    /// Sleep until this instant (the deadline, or a little before it), then ask again.
    Sleep {
        /// The instant to wake at.
        until: Instant,
    },
    /// Within the spin margin: spin to the deadline ([`spin_until`]).
    Spin,
}

/// Decides how to wait for `deadline` at `now`, spinning the last `spin`.
pub fn wait_step(now: Instant, deadline: Instant, spin: Duration) -> WaitStep {
    if now >= deadline {
        return WaitStep::Ready;
    }
    match deadline.checked_sub(spin) {
        Some(wake) if wake > now => WaitStep::Sleep { until: wake },
        _ if spin.is_zero() => WaitStep::Sleep { until: deadline },
        _ => WaitStep::Spin,
    }
}

/// The clock [`spin_until`] reads and the pause it takes between reads.
pub trait WaitClock {
    /// Returns the current instant.
    fn now(&self) -> Instant;
    /// Gives up the rest of the time slice (`std::thread::yield_now`).
    fn relax(&self);
}

/// The system clock and `yield_now`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemWaitClock;

impl WaitClock for SystemWaitClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn relax(&self) {
        std::thread::yield_now();
    }
}

/// Spins until `deadline`; returns how many times it relaxed.
pub fn spin_until(clock: &impl WaitClock, deadline: Instant) -> u32 {
    let mut relaxed = 0u32;
    while clock.now() < deadline {
        clock.relax();
        relaxed = relaxed.saturating_add(1);
    }
    relaxed
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::Cell;

    /// A clock that moves only when it relaxes.
    struct FakeClock {
        now: Cell<Instant>,
        step: Duration,
    }

    impl WaitClock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }

        fn relax(&self) {
            self.now.set(self.now.get() + self.step);
        }
    }

    #[test]
    fn without_a_spin_margin_it_sleeps_to_the_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(10);
        assert_eq!(
            wait_step(now, deadline, Duration::ZERO),
            WaitStep::Sleep { until: deadline }
        );
        assert_eq!(
            wait_step(deadline, deadline, Duration::ZERO),
            WaitStep::Ready
        );
        assert_eq!(
            wait_step(
                deadline + Duration::from_millis(1),
                deadline,
                Duration::ZERO
            ),
            WaitStep::Ready
        );
    }

    #[test]
    fn with_a_spin_margin_it_sleeps_short_of_the_deadline_then_spins() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(10);
        let spin = Duration::from_millis(2);
        assert_eq!(
            wait_step(now, deadline, spin),
            WaitStep::Sleep {
                until: deadline - spin
            }
        );
        // At the margin and inside it: spin.
        assert_eq!(wait_step(deadline - spin, deadline, spin), WaitStep::Spin);
        assert_eq!(
            wait_step(deadline - Duration::from_micros(1), deadline, spin),
            WaitStep::Spin
        );
        assert_eq!(wait_step(deadline, deadline, spin), WaitStep::Ready);
    }

    #[test]
    fn a_late_wake_up_is_ready_whatever_the_margin() {
        let now = Instant::now();
        let deadline = now - Duration::from_millis(3);
        assert_eq!(
            wait_step(now, deadline, Duration::from_millis(2)),
            WaitStep::Ready
        );
    }

    #[test]
    fn spinning_stops_at_the_deadline_and_counts_the_relaxes() {
        let start = Instant::now();
        let clock = FakeClock {
            now: Cell::new(start),
            step: Duration::from_micros(100),
        };
        let deadline = start + Duration::from_millis(1);
        assert_eq!(spin_until(&clock, deadline), 10);
        assert_eq!(clock.now(), deadline);
        // Already there: no relax at all.
        assert_eq!(spin_until(&clock, deadline), 0);
        assert_eq!(spin_until(&clock, start), 0);
    }

    #[test]
    fn a_coarse_clock_overshoots_by_at_most_one_step() {
        let start = Instant::now();
        let clock = FakeClock {
            now: Cell::new(start),
            step: Duration::from_micros(300),
        };
        let deadline = start + Duration::from_millis(1);
        assert_eq!(spin_until(&clock, deadline), 4);
        assert_eq!(clock.now(), start + Duration::from_micros(1_200));
    }

    #[test]
    fn the_system_clock_reaches_a_near_deadline() {
        let clock = SystemWaitClock;
        let deadline = clock.now() + Duration::from_millis(2);
        spin_until(&clock, deadline);
        assert!(clock.now() >= deadline);
    }
}
