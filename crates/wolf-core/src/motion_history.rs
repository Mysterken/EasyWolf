// crates/wolf-core/src/motion_history.rs
//! The per-character movement history that command 124's "Moving?" field reads
//! ([`crate::map_info`]).
//!
//! A step ends in the movement phase, before the parallel common events run, and the next one of
//! a held walk starts after them. The walking flag alone would therefore read 0 on every tile
//! boundary of a continuous walk; the history of the last ticks covers the gap.

use crate::savestate::codec::persist_struct;

/// The ticks a movement delta keeps a character "moving" for, counting the delta's own, in data
/// that has the grace window ([`crate::CompatProfile::moving_grace_window`]).
const GRACE_FRAMES: u8 = 4;

/// What one character's last movement phases did. [`Self::record`] is called exactly once per
/// character per tick, at the end of its movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MotionHistory {
    /// The character was mid-step or moved in the last movement phase.
    pub prev1_moving: bool,
    /// The same, one movement phase earlier.
    pub prev2_moving: bool,
    /// The drawn position changed in the last movement phase.
    pub cur_delta: bool,
    /// The same, one movement phase earlier.
    pub prev_delta: bool,
    /// Counts down from the last movement delta.
    pub grace_frames: u8,
}

impl MotionHistory {
    /// Shifts in one movement phase: `mid_step` if a step was under way as it began, `moved` if
    /// it changed the drawn position.
    pub fn record(&mut self, mid_step: bool, moved: bool) {
        self.prev2_moving = self.prev1_moving;
        self.prev1_moving = mid_step || moved;
        self.prev_delta = self.cur_delta;
        self.cur_delta = moved;
        self.grace_frames = if moved {
            GRACE_FRAMES
        } else {
            self.grace_frames.saturating_sub(1)
        };
    }

    /// Whether the last movement phases still count as moving; `grace_window` adds the countdown.
    pub const fn recent(&self, grace_window: bool) -> bool {
        self.prev1_moving
            || self.prev2_moving
            || self.cur_delta
            || self.prev_delta
            || (grace_window && self.grace_frames >= 1)
    }
}

persist_struct!(MotionHistory {
    prev1_moving,
    prev2_moving,
    cur_delta,
    prev_delta,
    grace_frames
});

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Ticks after the last delta that still read as recent.
    fn tail(grace_window: bool) -> usize {
        let mut history = MotionHistory::default();
        for _ in 0..3 {
            history.record(true, true);
        }
        std::iter::from_fn(|| {
            history.record(false, false);
            history.recent(grace_window).then_some(())
        })
        .count()
    }

    #[test]
    fn the_history_outlasts_the_last_delta_by_one_tick_and_the_grace_window_by_three() {
        assert_eq!(tail(false), 1);
        assert_eq!(tail(true), 3);
    }
}
