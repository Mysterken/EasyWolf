//! Recorded readings of the clock and frame counters, system variables 28 to 31.
//!
//! A replay of a recorded run cannot compute what these variables held: they follow the
//! recorded machine's clock. With a [`ClockTape`] installed, an event's read of one of them
//! takes the recorded value instead. Without one, which is every ordinary game, the reads
//! are the engine's own.
//!
//! The readings are taken in order, and each must agree with the recorded one: the same
//! variable, after the same number of random rolls, and in the same engine tick as the read
//! before it exactly when the recording made both in one update. At the first disagreement
//! the tape is put aside for good, and the reads are the engine's own again. It never
//! looks ahead or back for a reading that would fit.

use std::cell::RefCell;
use std::rc::Rc;

/// One recorded reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockReading {
    /// The system variable read, 28 to 31.
    pub variable: u32,
    /// What it held.
    pub value: i32,
    /// The random rolls the recorded run had made before this read.
    pub rolls_before: u64,
    /// Which update of the recorded run made the read: two readings of one update are equal.
    pub update: (i64, u64),
}

/// A recorded run's readings and the replay's place in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockTape {
    readings: Vec<ClockReading>,
    used: usize,
    /// The replay's tick, and the one it made its last recorded read in.
    tick: u64,
    last_read_tick: u64,
    parted: Option<String>,
}

/// How far a replay got through a tape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockTapeStats {
    /// Reads that took a recorded value.
    pub used: usize,
    /// Readings on the tape.
    pub total: usize,
    /// Why the replay left the tape, `None` while it agrees with it.
    pub parted: Option<String>,
}

impl ClockTape {
    /// A tape of `readings`, in the order they were made.
    pub const fn new(readings: Vec<ClockReading>) -> Self {
        Self {
            readings,
            used: 0,
            tick: 0,
            last_read_tick: 0,
            parted: None,
        }
    }

    /// The recorded value for a read of `variable`, made after `rolls` random rolls
    /// (`None` when the replay does not count them). `None` once the two runs disagree.
    fn read(&mut self, variable: u32, rolls: Option<u64>) -> Option<i32> {
        if self.parted.is_some() {
            return None;
        }
        match self.check(variable, rolls) {
            Ok(value) => {
                self.used = self.used.saturating_add(1);
                self.last_read_tick = self.tick;
                Some(value)
            }
            Err(why) => {
                self.parted = Some(format!(
                    "read {} (variable {variable}): {why}",
                    self.used.saturating_add(1)
                ));
                None
            }
        }
    }

    fn check(&self, variable: u32, rolls: Option<u64>) -> Result<i32, String> {
        let Some(next) = self.readings.get(self.used) else {
            return Err("the recording has no further read".to_owned());
        };
        if next.variable != variable {
            return Err(format!("the recording read variable {}", next.variable));
        }
        if let Some(rolls) = rolls
            && rolls != next.rolls_before
        {
            return Err(format!(
                "made after {rolls} roll(s), the recorded one after {}",
                next.rolls_before
            ));
        }
        let previous = self
            .used
            .checked_sub(1)
            .and_then(|at| self.readings.get(at));
        if let Some(previous) = previous {
            let here = self.last_read_tick == self.tick;
            if here != (previous.update == next.update) {
                return Err(if here {
                    "made in the same tick as the read before it, the recorded ones were not"
                } else {
                    "made in a later tick than the read before it, the recorded ones were not"
                }
                .to_owned());
            }
        }
        Ok(next.value)
    }

    fn stats(&self) -> ClockTapeStats {
        ClockTapeStats {
            used: self.used,
            total: self.readings.len(),
            parted: self.parted.clone(),
        }
    }
}

/// The one clock tape of a running game, if any, held like its random generator: a load, a
/// reset and a restart keep it and its place. [`Clone`] copies it, and every two handles
/// compare equal, since it is no part of a game's state.
#[derive(Debug, Default)]
pub struct SharedClockTape(Rc<RefCell<Option<ClockTape>>>);

impl SharedClockTape {
    /// Another handle on this same tape.
    pub fn share(&self) -> Self {
        Self(Rc::clone(&self.0))
    }

    /// The game replays `tape` from here on, for every handle.
    pub fn install(&self, tape: ClockTape) {
        *self.0.borrow_mut() = Some(tape);
    }

    /// An engine tick begins.
    pub fn next_tick(&self) {
        if let Some(tape) = self.0.borrow_mut().as_mut() {
            tape.tick = tape.tick.saturating_add(1);
        }
    }

    /// See [`ClockTape::read`]; `None` without a tape.
    pub(crate) fn read(&self, variable: u32, rolls: Option<u64>) -> Option<i32> {
        self.0.borrow_mut().as_mut()?.read(variable, rolls)
    }

    /// How far the replay got, `None` without a tape.
    pub fn stats(&self) -> Option<ClockTapeStats> {
        self.0.borrow().as_ref().map(ClockTape::stats)
    }
}

impl Clone for SharedClockTape {
    fn clone(&self) -> Self {
        Self(Rc::new(RefCell::new(self.0.borrow().clone())))
    }
}

impl PartialEq for SharedClockTape {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for SharedClockTape {}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(variable: u32, value: i32, rolls_before: u64, update: i64) -> ClockReading {
        ClockReading {
            variable,
            value,
            rolls_before,
            update: (update, 0),
        }
    }

    fn installed(readings: Vec<ClockReading>) -> SharedClockTape {
        let clock = SharedClockTape::default();
        clock.install(ClockTape::new(readings));
        clock
    }

    #[test]
    fn without_a_tape_there_is_no_recorded_value() {
        let clock = SharedClockTape::default();
        clock.next_tick();
        assert_eq!(clock.read(30, None), None);
        assert_eq!(clock.stats(), None);
    }

    #[test]
    fn reads_take_the_readings_in_order() {
        let clock = installed(vec![
            reading(30, 181, 1, 5),
            reading(30, 181, 2, 5),
            reading(29, 7, 2, 6),
        ]);
        clock.next_tick();
        assert_eq!(clock.read(30, Some(1)), Some(181));
        assert_eq!(clock.read(30, Some(2)), Some(181));
        clock.next_tick();
        clock.next_tick();
        assert_eq!(clock.read(29, Some(2)), Some(7));
        let stats = clock.stats().unwrap();
        assert_eq!((stats.used, stats.total, stats.parted), (3, 3, None));
    }

    #[test]
    fn a_disagreement_puts_the_tape_aside_for_good() {
        // Each case: the second read, and whether a tick passes before it.
        for (variable, rolls, later_tick, why) in [
            (29, 2, false, "variable 30"),
            (30, 3, false, "after 3 roll(s)"),
            (30, 2, true, "later tick"),
        ] {
            let clock = installed(vec![reading(30, 1, 1, 5), reading(30, 1, 2, 5)]);
            clock.next_tick();
            assert_eq!(clock.read(30, Some(1)), Some(1));
            if later_tick {
                clock.next_tick();
            }
            assert_eq!(clock.read(variable, Some(rolls)), None);
            assert_eq!(clock.read(30, Some(2)), None, "not picked up again");
            let stats = clock.stats().unwrap();
            assert_eq!(stats.used, 1);
            assert!(stats.parted.as_ref().unwrap().contains(why), "{stats:?}");
        }
    }

    #[test]
    fn two_recorded_updates_need_two_ticks() {
        let clock = installed(vec![reading(30, 1, 0, 5), reading(30, 9, 0, 6)]);
        assert_eq!(clock.read(30, None), Some(1));
        assert_eq!(clock.read(30, None), None);
        assert!(clock.stats().unwrap().parted.unwrap().contains("same tick"));
    }

    #[test]
    fn a_tape_without_readings_parts_at_the_first_read() {
        let clock = installed(Vec::new());
        assert_eq!(clock.read(28, None), None);
        assert!(
            clock
                .stats()
                .unwrap()
                .parted
                .unwrap()
                .contains("no further")
        );
    }

    #[test]
    fn a_clone_keeps_its_own_place() {
        let clock = installed(vec![reading(30, 4, 0, 1)]);
        let fork = clock.clone();
        assert_eq!(fork.read(30, None), Some(4));
        assert_eq!(clock.stats().unwrap().used, 0);
        assert_eq!(clock.share().read(30, None), Some(4));
        assert_eq!(clock.stats().unwrap().used, 1);
    }
}
