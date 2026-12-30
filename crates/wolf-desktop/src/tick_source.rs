//! Choosing what decides when a tick runs: the free-running timer, or the
//! presented frames when the display allows it (`--tick-source auto`, the
//! default, and `vsync`).

use std::time::{Duration, Instant};

use wolf_host::precise_wait::{AdaptiveMargin, WaitClock, WaitStep, spin_until, wait_step};
use wolf_host::vsync_steps::{VsyncPlan, VsyncSteps, plan};
use wolf_host::{FixedTimestep, VsyncMode};

use crate::options::TickSource;

/// What `--tick-source` came to, once the monitor and the presenter are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickChoice {
    /// The frame-locked schedule, when ticks run on presented frames; `None`
    /// for the timer.
    pub vsync: Option<VsyncSteps>,
    /// Why `vsync` was asked for and not used, to print; `auto` falls back
    /// without one.
    pub notice: Option<String>,
}

impl TickChoice {
    fn timer() -> Self {
        Self {
            vsync: None,
            notice: None,
        }
    }

    fn locked(frames_per_tick: u32, fps: u32) -> Self {
        Self {
            vsync: Some(VsyncSteps::new(frames_per_tick, fps)),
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
    match requested {
        TickSource::Timer => TickChoice::timer(),
        TickSource::Auto => match plan(refresh_millihertz, fps) {
            VsyncPlan::Locked { frames_per_tick } if presenter_waits => {
                TickChoice::locked(frames_per_tick, fps)
            }
            _ => TickChoice::timer(),
        },
        TickSource::Vsync if !presenter_waits => TickChoice::fallback(
            "presenting does not wait for the display (a present mode that does not block, \
             or the CPU presenter)"
                .to_owned(),
        ),
        TickSource::Vsync => match plan(refresh_millihertz, fps) {
            VsyncPlan::Locked { frames_per_tick } => TickChoice::locked(frames_per_tick, fps),
            VsyncPlan::Fallback { notice } => TickChoice {
                vsync: None,
                // The plan's notice already carries the option and the outcome.
                notice: Some(notice),
            },
        },
    }
}

/// Whether ordinary vsync should present as `Mailbox` where the surface offers it,
/// settled before the presenter exists. `Mailbox` suits ticks on the timer;
/// ticks counting presented frames need the present to wait. `auto` waits only when
/// the player's vsync setting `vsync` asks for it (`None`: not known, the default
/// automatic vsync) and the monitor can be locked to.
pub fn prefers_mailbox(
    requested: TickSource,
    vsync: Option<VsyncMode>,
    refresh_millihertz: Option<u32>,
    fps: u32,
) -> bool {
    match requested {
        TickSource::Timer => true,
        TickSource::Vsync => false,
        TickSource::Auto => {
            let waits = matches!(
                vsync,
                None | Some(VsyncMode::AutoVsync | VsyncMode::FifoRelaxed)
            );
            let locks = matches!(plan(refresh_millihertz, fps), VsyncPlan::Locked { .. });
            !(waits && locks)
        }
    }
}

/// The least ticks, and the least time, one measurement of [`VsyncWatchdog`] covers.
const WATCH_TICKS: u32 = 30;
const WATCH_TIME: Duration = Duration::from_millis(400);
/// How many times the game's frame rate the frame-locked ticks may run at.
const WATCH_OVERRUN: f64 = 1.05;
/// How many measurements in a row must be over it.
const WATCH_STRIKES: u8 = 2;

/// Notices frame-locked ticks running too fast: a graphics driver that has vsync forced
/// off presents without waiting while the present mode still says it waits, so counting
/// frames no longer keeps time.
#[derive(Debug, Clone, Copy, Default)]
pub struct VsyncWatchdog {
    /// When the measurement under way started.
    since: Option<Instant>,
    /// The ticks run since then.
    ticks: u32,
    /// The measurements in a row that were over the limit.
    strikes: u8,
}

impl VsyncWatchdog {
    /// Drops the measurement under way but keeps the count of those over the limit: the
    /// ticks left the display for a while.
    pub fn interrupt(&mut self) {
        self.since = None;
        self.ticks = 0;
    }

    /// Forgets what was measured: the tick source was settled again, or the game stood still.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Takes the `ticks` a frame shown at `now` ran, for a game of `fps` frames per second.
    /// True once the ticks have run too fast for long enough to give the frame lock up.
    pub fn observe(&mut self, now: Instant, ticks: u32, fps: u32) -> bool {
        let Some(since) = self.since else {
            self.since = Some(now);
            return false;
        };
        self.ticks = self.ticks.saturating_add(ticks);
        let elapsed = now.saturating_duration_since(since);
        if self.ticks < WATCH_TICKS || elapsed < WATCH_TIME {
            return false;
        }
        let rate = f64::from(self.ticks) / elapsed.as_secs_f64();
        self.strikes = if rate > f64::from(fps) * WATCH_OVERRUN {
            self.strikes.saturating_add(1)
        } else {
            0
        };
        self.since = Some(now);
        self.ticks = 0;
        self.strikes >= WATCH_STRIKES
    }
}

/// The monitor for the pacing facts: `DP-1 at 240.000 Hz`.
pub fn describe_monitor(name: Option<&str>, refresh_millihertz: Option<u32>) -> String {
    let name = name.unwrap_or("unnamed monitor");
    match refresh_millihertz {
        Some(mhz) => format!("{name} at {}.{:03} Hz", mhz / 1000, mhz % 1000),
        None => format!("{name}, refresh rate unknown"),
    }
}

/// The tick source for the pacing facts: what was asked for and what runs.
pub fn describe_tick_source(requested: TickSource, choice: &TickChoice) -> String {
    let running = match &choice.vsync {
        Some(steps) => format!(
            "presented frames, one tick per {} frames",
            steps.frames_per_tick()
        ),
        None => "the timer".to_owned(),
    };
    match &choice.notice {
        Some(notice) => format!(
            "requested {}, running {running} ({notice})",
            requested.label()
        ),
        None => format!("requested {}, running {running}", requested.label()),
    }
}

/// The timer schedule: a [`FixedTimestep`] whose wake-ups stop sleeping `spin` short
/// of a tick's deadline and spin the rest, so a coarse operating-system timer cannot
/// make the tick late. The margin widens to what the timer was seen to oversleep by
/// ([`AdaptiveMargin`]). With no spin it is exactly "run what is due, sleep until the
/// next tick".
#[derive(Debug, Clone, Copy)]
pub struct TimerTicks {
    timestep: FixedTimestep,
    spin: Duration,
    margin: AdaptiveMargin,
}

impl TimerTicks {
    pub fn new(fps: u32, now: Instant, spin: Duration) -> Self {
        Self {
            timestep: FixedTimestep::new(fps, now),
            spin,
            margin: AdaptiveMargin::default(),
        }
    }

    /// The least time before a deadline at which the wake-ups stop sleeping.
    pub fn spin(&self) -> Duration {
        self.spin
    }

    /// Stops sleeping `spin` short of the deadlines from now on.
    pub fn set_spin(&mut self, spin: Duration) {
        self.spin = spin;
    }

    /// Restarts the schedule from `now`.
    pub fn reset(&mut self, now: Instant) {
        self.timestep.reset(now);
    }

    /// When the next tick is due.
    pub fn next_tick(&self) -> Instant {
        self.timestep.next_tick()
    }

    /// The time `ticks` ticks take.
    pub fn elapsed(&self, ticks: u32) -> Duration {
        self.timestep.elapsed(ticks)
    }

    /// How far `now` is from the latest tick towards the next one ([`FixedTimestep::alpha`]).
    pub fn alpha(&self, now: Instant) -> f32 {
        self.timestep.alpha(now)
    }

    /// How many ticks are due at `now`, and when to wake next. Within the spin margin
    /// of the deadline it spins on `clock` up to it and counts the ticks due then.
    pub fn due(&mut self, now: Instant, clock: &impl WaitClock) -> (u32, Instant) {
        self.margin.woke(now);
        let spin = self.margin.margin(self.spin);
        let deadline = self.timestep.next_tick();
        let ticks = match wait_step(now, deadline, spin) {
            WaitStep::Sleep { until } => {
                self.margin.sleeping_until(until);
                return (0, until);
            }
            WaitStep::Ready => self.timestep.advance(now),
            WaitStep::Spin => {
                spin_until(clock, deadline);
                self.timestep.advance(clock.now())
            }
        };
        let next = self.timestep.next_tick();
        let wake = next.checked_sub(spin).unwrap_or(next);
        self.margin.sleeping_until(wake);
        (ticks, wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::Cell;

    #[test]
    fn a_120_hz_display_locks_a_60_fps_game_two_frames_to_a_tick() {
        let unknown = choose_tick_source(TickSource::Vsync, true, None, 60);
        assert!(unknown.vsync.is_none(), "{:?}", unknown.notice);
        let locked = choose_tick_source(TickSource::Vsync, true, Some(120_000), 60);
        assert_eq!(locked.vsync.map(|steps| steps.frames_per_tick()), Some(2));
    }

    /// Feeds `watchdog` one tick every `every` for `ticks` ticks from `from`, and returns
    /// whether it gave up and when it stopped.
    fn watch(
        watchdog: &mut VsyncWatchdog,
        from: Instant,
        every: Duration,
        ticks: u32,
    ) -> (bool, Instant) {
        let mut now = from;
        for _ in 0..ticks {
            now += every;
            if watchdog.observe(now, 1, 60) {
                return (true, now);
            }
        }
        (false, now)
    }

    const PACED: Duration = Duration::from_micros(16_667);
    const UNPACED: Duration = Duration::from_micros(8_333);

    #[test]
    fn the_watchdog_leaves_ticks_at_the_games_rate_alone() {
        let mut watchdog = VsyncWatchdog::default();
        assert!(!watch(&mut watchdog, Instant::now(), PACED, 600).0);
        // A display about 2.5% fast is within the margin.
        let slightly_fast = Duration::from_micros(16_260);
        assert!(
            !watch(
                &mut VsyncWatchdog::default(),
                Instant::now(),
                slightly_fast,
                600
            )
            .0
        );
        // A 72 Hz display (about 20% fast) trips the watchdog.
        let fifth_fast = Duration::from_micros(13_900);
        assert!(
            watch(
                &mut VsyncWatchdog::default(),
                Instant::now(),
                fifth_fast,
                600
            )
            .0
        );
    }

    #[test]
    fn the_watchdog_gives_up_after_two_fast_measurements() {
        let start = Instant::now();
        let mut watchdog = VsyncWatchdog::default();
        // At 120 ticks a second a measurement takes 400 ms, which is 48 ticks.
        assert!(
            !watch(&mut watchdog, start, UNPACED, 60).0,
            "one is not enough"
        );
        let (gave_up, when) = watch(&mut VsyncWatchdog::default(), start, UNPACED, 600);
        assert!(gave_up);
        assert!(when - start < Duration::from_secs(1), "{:?}", when - start);
    }

    #[test]
    fn a_measurement_at_the_games_rate_or_a_reset_clears_the_strike() {
        let mut watchdog = VsyncWatchdog::default();
        // 50 ticks at 120 a second close exactly one 400 ms measurement.
        let (_, now) = watch(&mut watchdog, Instant::now(), UNPACED, 50);
        assert_eq!(watchdog.strikes, 1);
        let (_, now) = watch(&mut watchdog, now, PACED, 90);
        assert_eq!(watchdog.strikes, 0);
        let (_, now) = watch(&mut watchdog, now, UNPACED, 60);
        watchdog.reset();
        assert!(!watch(&mut watchdog, now, UNPACED, 60).0);
    }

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
    fn the_monitor_reads_as_a_name_and_a_rate() {
        assert_eq!(
            describe_monitor(Some("DP-1"), Some(240_000)),
            "DP-1 at 240.000 Hz"
        );
        assert_eq!(
            describe_monitor(None, Some(59_940)),
            "unnamed monitor at 59.940 Hz"
        );
        assert_eq!(
            describe_monitor(Some("Generic PnP"), None),
            "Generic PnP, refresh rate unknown"
        );
    }

    #[test]
    fn the_tick_source_fact_says_what_was_asked_and_what_runs() {
        let timer = choose_tick_source(TickSource::Timer, true, Some(240_000), 60);
        assert_eq!(
            describe_tick_source(TickSource::Timer, &timer),
            "requested timer, running the timer"
        );
        let locked = choose_tick_source(TickSource::Vsync, true, Some(240_000), 60);
        assert_eq!(
            describe_tick_source(TickSource::Vsync, &locked),
            "requested vsync, running presented frames, one tick per 4 frames"
        );
        let fallback = choose_tick_source(TickSource::Vsync, true, Some(144_000), 60);
        let text = describe_tick_source(TickSource::Vsync, &fallback);
        assert!(
            text.starts_with("requested vsync, running the timer ("),
            "{text}"
        );
        assert!(text.contains("144"), "{text}");
    }

    #[test]
    fn the_timer_stays_on_the_timer_without_a_notice() {
        let choice = choose_tick_source(TickSource::Timer, true, Some(240_000), 60);
        assert_eq!(choice, TickChoice::timer());
        // Whatever the display is.
        assert_eq!(
            choose_tick_source(TickSource::Timer, false, None, 60),
            TickChoice::timer()
        );
    }

    #[test]
    fn auto_locks_where_it_can_and_otherwise_takes_the_timer_without_a_notice() {
        let locked = choose_tick_source(TickSource::Auto, true, Some(120_000), 60);
        assert_eq!(locked.notice, None);
        assert_eq!(locked.vsync.map(|steps| steps.frames_per_tick()), Some(2));
        for (waits, refresh) in [
            (true, Some(144_000)),
            (true, Some(165_000)),
            (true, None),
            (false, Some(120_000)),
        ] {
            let choice = choose_tick_source(TickSource::Auto, waits, refresh, 60);
            assert_eq!(choice, TickChoice::timer(), "{waits} {refresh:?}");
        }
        assert_eq!(
            describe_tick_source(TickSource::Auto, &TickChoice::timer()),
            "requested auto, running the timer"
        );
        let locked = choose_tick_source(TickSource::Auto, true, Some(240_000), 60);
        assert_eq!(
            describe_tick_source(TickSource::Auto, &locked),
            "requested auto, running presented frames, one tick per 4 frames"
        );
    }

    #[test]
    fn mailbox_is_left_out_only_where_ticks_will_count_frames() {
        let auto = |vsync, refresh| prefers_mailbox(TickSource::Auto, vsync, refresh, 60);
        for vsync in [
            None,
            Some(VsyncMode::AutoVsync),
            Some(VsyncMode::FifoRelaxed),
        ] {
            assert!(!auto(vsync, Some(60_000)), "{vsync:?}");
            assert!(auto(vsync, Some(144_000)), "{vsync:?}");
            assert!(auto(vsync, None), "{vsync:?}");
        }
        assert!(auto(Some(VsyncMode::Mailbox), Some(60_000)));
        assert!(auto(Some(VsyncMode::Immediate), Some(60_000)));
        assert!(prefers_mailbox(TickSource::Timer, None, Some(60_000), 60));
        assert!(!prefers_mailbox(TickSource::Vsync, None, Some(144_000), 60));
    }

    #[test]
    fn the_spin_can_be_changed_after_the_start() {
        let start = Instant::now();
        let mut ticks = TimerTicks::new(60, start, Duration::ZERO);
        let spin = Duration::from_millis(1);
        ticks.set_spin(spin);
        assert_eq!(ticks.spin(), spin);
        assert_eq!(
            ticks.due(start, &fake(start)),
            (0, start + interval() - spin)
        );
    }

    #[test]
    fn a_locked_display_runs_ticks_on_frames() {
        let choice = choose_tick_source(TickSource::Vsync, true, Some(240_000), 60);
        assert_eq!(choice.notice, None);
        assert_eq!(choice.vsync.map(|steps| steps.frames_per_tick()), Some(4));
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
