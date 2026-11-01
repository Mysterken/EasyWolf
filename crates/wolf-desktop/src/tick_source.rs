// crates/wolf-desktop/src/tick_source.rs
//! Choosing what decides when a tick runs: the free-running timer (today's), or
//! the presented frames (`--tick-source vsync`) when the display allows it.

use std::time::{Duration, Instant};

use wolf_host::FixedTimestep;
use wolf_host::precise_wait::{WaitClock, WaitStep, spin_until, wait_step};
use wolf_host::vsync_steps::{VsyncPlan, VsyncSteps, plan};

use crate::options::TickSource;

/// What `--tick-source` came to, once the monitor and the presenter are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickChoice {
    /// The frame-locked schedule, when ticks run on presented frames; `None`
    /// for the timer.
    pub vsync: Option<VsyncSteps>,
    /// Why `vsync` was asked for and not used, to print.
    pub notice: Option<String>,
}

impl TickChoice {
    fn timer() -> Self {
        Self {
            vsync: None,
            notice: None,
        }
    }

    fn fallback(why: String) -> Self {
        Self {
            vsync: None,
            notice: Some(format!(
                "--tick-source vsync: {why}; ticks stay on the timer"
            )),
        }
    }

    /// The tick source in effect, for the facts.
    pub fn effective(&self) -> TickSource {
        if self.vsync.is_some() {
            TickSource::Vsync
        } else {
            TickSource::Timer
        }
    }
}

/// Settles `requested` for a game of `fps` frames per second on a window whose
/// monitor refreshes at `refresh_millihertz`. `presenter_waits` says whether
/// presenting a frame waits for the display (the wgpu presenter in a vsync
/// present mode): without that, frames do not come at the display's pace and
/// counting them would not keep time.
pub fn choose_tick_source(
    requested: TickSource,
    presenter_waits: bool,
    refresh_millihertz: Option<u32>,
    fps: u32,
) -> TickChoice {
    if requested == TickSource::Timer {
        return TickChoice::timer();
    }
    if !presenter_waits {
        return TickChoice::fallback(
            "presenting does not wait for the display (a present mode that does not block, \
             or the CPU presenter)"
                .to_owned(),
        );
    }
    match plan(refresh_millihertz, fps) {
        VsyncPlan::Locked { frames_per_tick } => TickChoice {
            vsync: Some(VsyncSteps::new(frames_per_tick, fps)),
            notice: None,
        },
        VsyncPlan::Fallback { notice } => TickChoice {
            vsync: None,
            // The plan's notice already carries the option and the outcome.
            notice: Some(notice),
        },
    }
}

/// The timer schedule: a [`FixedTimestep`] whose wake-ups stop sleeping `spin` short
/// of a tick's deadline and spin the rest, so a coarse operating-system timer cannot
/// make the tick late. With no spin it is exactly "run what is due, sleep until the
/// next tick".
#[derive(Debug, Clone, Copy)]
pub struct TimerTicks {
    timestep: FixedTimestep,
    spin: Duration,
}

impl TimerTicks {
    pub fn new(fps: u32, now: Instant, spin: Duration) -> Self {
        Self {
            timestep: FixedTimestep::new(fps, now),
            spin,
        }
    }

    /// Restarts the schedule from `now`.
    pub fn reset(&mut self, now: Instant) {
        self.timestep.reset(now);
    }

    /// The time `ticks` ticks take.
    pub fn elapsed(&self, ticks: u32) -> Duration {
        self.timestep.elapsed(ticks)
    }

    /// How many ticks are due at `now`, and when to wake next. Within the spin margin
    /// of the deadline it spins on `clock` up to it and counts the ticks due then.
    pub fn due(&mut self, now: Instant, clock: &impl WaitClock) -> (u32, Instant) {
        let deadline = self.timestep.next_tick();
        let ticks = match wait_step(now, deadline, self.spin) {
            WaitStep::Sleep { until } => return (0, until),
            WaitStep::Ready => self.timestep.advance(now),
            WaitStep::Spin => {
                spin_until(clock, deadline);
                self.timestep.advance(clock.now())
            }
        };
        let next = self.timestep.next_tick();
        (ticks, next.checked_sub(self.spin).unwrap_or(next))
    }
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

    fn fake(start: Instant) -> FakeClock {
        FakeClock {
            now: Cell::new(start),
            step: Duration::from_micros(100),
        }
    }

    fn interval() -> Duration {
        Duration::from_nanos(16_666_666)
    }

    #[test]
    fn with_no_spin_it_sleeps_to_the_deadline_and_runs_what_is_due() {
        let start = Instant::now();
        let mut ticks = TimerTicks::new(60, start, Duration::ZERO);
        let clock = fake(start);
        // Before the first deadline: nothing, wake at it.
        assert_eq!(ticks.due(start, &clock), (0, start + interval()));
        assert_eq!(clock.now(), start, "no spinning");
        // At it: one tick, wake at the next.
        assert_eq!(
            ticks.due(start + interval(), &clock),
            (1, start + interval() * 2)
        );
        // Woken at the fourth interval, with the second, third and fourth due: all
        // three, as FixedTimestep does.
        assert_eq!(
            ticks.due(start + interval() * 4, &clock),
            (3, start + interval() * 5)
        );
    }

    #[test]
    fn with_a_spin_it_sleeps_short_of_the_deadline() {
        let start = Instant::now();
        let spin = Duration::from_millis(2);
        let mut ticks = TimerTicks::new(60, start, spin);
        let clock = fake(start);
        assert_eq!(
            ticks.due(start, &clock),
            (0, start + interval() - spin),
            "wake 2 ms before the tick"
        );
        assert_eq!(clock.now(), start);
    }

    #[test]
    fn within_the_spin_margin_it_spins_to_the_deadline_and_ticks_on_time() {
        let start = Instant::now();
        let spin = Duration::from_millis(2);
        let mut ticks = TimerTicks::new(60, start, spin);
        let woke = start + interval() - Duration::from_millis(1);
        let clock = fake(woke);
        let (due, wake) = ticks.due(woke, &clock);
        assert_eq!(due, 1);
        assert!(clock.now() >= start + interval(), "spun up to the deadline");
        assert!(
            clock.now() < start + interval() + Duration::from_micros(150),
            "and not past it by more than a step"
        );
        assert_eq!(wake, start + interval() * 2 - spin);
    }

    #[test]
    fn a_wake_up_already_past_the_deadline_does_not_spin() {
        let start = Instant::now();
        let mut ticks = TimerTicks::new(60, start, Duration::from_millis(2));
        let late = start + interval() + Duration::from_millis(3);
        let clock = fake(late);
        let (due, _wake) = ticks.due(late, &clock);
        assert_eq!(due, 1);
        assert_eq!(clock.now(), late);
    }

    #[test]
    fn reset_and_elapsed_follow_the_timestep() {
        let start = Instant::now();
        let mut ticks = TimerTicks::new(60, start, Duration::ZERO);
        assert_eq!(ticks.elapsed(30), Duration::from_millis(500));
        let clock = fake(start);
        // Reset three seconds on: the first tick is one interval after that.
        let later = start + Duration::from_secs(3);
        ticks.reset(later);
        assert_eq!(ticks.due(later, &clock), (0, later + interval()));
    }

    #[test]
    fn the_timer_is_the_default_and_needs_no_notice() {
        let choice = choose_tick_source(TickSource::Timer, true, Some(240_000), 60);
        assert_eq!(choice, TickChoice::timer());
        assert_eq!(choice.effective(), TickSource::Timer);
        // Whatever the display is.
        assert_eq!(
            choose_tick_source(TickSource::Timer, false, None, 60),
            TickChoice::timer()
        );
    }

    #[test]
    fn a_locked_display_runs_ticks_on_frames() {
        let choice = choose_tick_source(TickSource::Vsync, true, Some(240_000), 60);
        assert_eq!(choice.notice, None);
        assert_eq!(choice.vsync.map(|steps| steps.frames_per_tick()), Some(4));
        assert_eq!(choice.effective(), TickSource::Vsync);
        let choice = choose_tick_source(TickSource::Vsync, true, Some(60_000), 60);
        assert_eq!(choice.vsync.map(|steps| steps.frames_per_tick()), Some(1));
    }

    #[test]
    fn other_refresh_rates_stay_on_the_timer_with_a_notice() {
        for refresh in [Some(144_000), Some(75_000), None] {
            let choice = choose_tick_source(TickSource::Vsync, true, refresh, 60);
            assert_eq!(choice.vsync, None, "{refresh:?}");
            let notice = choice.notice.clone().expect("a notice");
            assert!(
                notice.contains("--tick-source vsync") && notice.contains("timer"),
                "{notice}"
            );
            assert_eq!(choice.effective(), TickSource::Timer);
        }
    }

    #[test]
    fn a_present_that_does_not_wait_cannot_keep_time() {
        let choice = choose_tick_source(TickSource::Vsync, false, Some(240_000), 60);
        assert_eq!(choice.vsync, None);
        let notice = choice.notice.expect("a notice");
        assert!(notice.contains("does not wait"), "{notice}");
        assert!(notice.starts_with("--tick-source vsync"), "{notice}");
    }
}
