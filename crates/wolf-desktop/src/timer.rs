// crates/wolf-desktop/src/timer.rs
//! The operating system's timer resolution.
//!
//! Windows wakes a sleeping thread on a timer tick of about 15.6 ms unless a
//! process asks for finer ticks, so a 16.67 ms tick schedule can wake several
//! milliseconds late. `--timer precise` asks for 1 ms ticks with `timeBeginPeriod`
//! for the life of the process; [`TimerResolution`] gives them back when it
//! drops. Elsewhere timers are already fine and this does nothing.
//!
//! winit's `WaitUntil` sleeps with a millisecond timeout, so the 1 ms tick is
//! what makes it wake near its deadline; the last stretch is then spun away by
//! `wolf_host::precise_wait` (`--spin-ms`). A high-resolution waitable timer would
//! need a wait of our own beside winit's and is not used.
//!
//! Windows 11 may ignore the request for a window that is minimized or fully
//! hidden; the game window being visible is the case that matters here.

use crate::options::TimerMode;

/// The finest tick `--timer precise` asks for, in milliseconds.
const PERIOD_MS: u32 = 1;

/// The one place that talks to the Windows multimedia timer.
#[cfg(windows)]
#[allow(unsafe_code)]
mod platform {
    // SAFETY: `timeBeginPeriod` and `timeEndPeriod` (winmm.dll) take and return plain
    // integers and no pointers; they have no preconditions beyond being called in
    // pairs, which `TimerResolution` does. Declaring them `safe` states exactly that.
    #[link(name = "winmm")]
    unsafe extern "system" {
        pub safe fn timeBeginPeriod(period: u32) -> u32;
        pub safe fn timeEndPeriod(period: u32) -> u32;
    }

    /// `TIMERR_NOERROR`.
    const NO_ERROR: u32 = 0;

    pub fn begin(period_ms: u32) -> bool {
        timeBeginPeriod(period_ms) == NO_ERROR
    }

    pub fn end(period_ms: u32) {
        timeEndPeriod(period_ms);
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn begin(_period_ms: u32) -> bool {
        false
    }

    pub fn end(_period_ms: u32) {}
}

/// A raised timer resolution, undone on drop.
#[derive(Debug)]
pub struct TimerResolution {
    raised: bool,
}

impl TimerResolution {
    /// Raises the resolution for [`TimerMode::Precise`]; `Default` leaves the
    /// system's timer alone.
    pub fn raise(mode: TimerMode) -> Self {
        Self {
            raised: mode == TimerMode::Precise && platform::begin(PERIOD_MS),
        }
    }

    /// For the boot log and the summary.
    pub fn describe(&self, mode: TimerMode) -> String {
        match (mode, self.raised) {
            (_, true) => format!("raised to {PERIOD_MS} ms"),
            (TimerMode::Default, false) => "not raised (--timer default)".to_owned(),
            (TimerMode::Precise, false) if cfg!(windows) => {
                "not raised (timeBeginPeriod failed)".to_owned()
            }
            (TimerMode::Precise, false) => "not raised (only Windows needs it)".to_owned(),
        }
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        if self.raised {
            platform::end(PERIOD_MS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_default_timer_is_left_alone() {
        let timer = TimerResolution::raise(TimerMode::Default);
        assert_eq!(
            timer.describe(TimerMode::Default),
            "not raised (--timer default)"
        );
    }

    #[test]
    fn the_precise_timer_is_raised_on_windows_and_a_no_op_elsewhere() {
        let timer = TimerResolution::raise(TimerMode::Precise);
        let text = timer.describe(TimerMode::Precise);
        if cfg!(windows) {
            assert_eq!(text, "raised to 1 ms");
        } else {
            assert_eq!(text, "not raised (only Windows needs it)");
        }
    }

    #[test]
    fn dropping_a_raised_resolution_is_safe_to_repeat() {
        for _ in 0..3 {
            drop(TimerResolution::raise(TimerMode::Precise));
        }
    }
}
