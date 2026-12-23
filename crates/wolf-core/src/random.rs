//! Random numbers for command 121's random operator and the route
//! commands.
//!
//! The source sits behind [`RandomSource`]; the engine keeps a
//! [`SeededRandom`], so a game started from the same seed rolls the same
//! numbers (tests seed it, hosts seed it from the clock). A [`TapeRandom`]
//! instead replays the rolls another run made.

use std::cell::RefCell;
use std::rc::Rc;

/// A source of uniformly distributed 32-bit values.
pub trait RandomSource {
    /// Returns the next value of the sequence.
    fn next_u32(&mut self) -> u32;

    /// A value in `lo..=hi`, both bounds included; the bounds may come in
    /// either order: `min(lo, hi) + rand % (abs(lo - hi) + 1)`, as Game.exe
    /// rolls command 121's random operator.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the operands are i32 values widened to i64, so the span (at most 2^32) and the sum cannot overflow, and the span is never below 1"
    )]
    fn range_inclusive(&mut self, lo: i32, hi: i32) -> i32 {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        // At most 2^32 values: fits in u64.
        let span = u64::try_from(i64::from(hi) - i64::from(lo) + 1).unwrap_or(1);
        let offset = u64::from(self.next_u32()) % span;
        let value = i64::from(lo) + i64::try_from(offset).unwrap_or(0);
        i32::try_from(value).unwrap_or(hi)
    }
}

/// Game.exe's event random number generator (the UTF-8 3.x game):
/// Park-Miller "MINSTD", `state * 16807 mod
/// (2^31 - 1)`, stepped again while the state is above 2,000,000,000. A game
/// seeded the same way rolls the same numbers; Game.exe seeds itself with
/// `GetTickCount()` on its first roll, and the host's clock stands for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeededRandom {
    state: u32,
}

/// The modulus of the generator, `2^31 - 1`.
const MODULUS: u64 = 0x7fff_ffff;
/// Its multiplier.
const MULTIPLIER: u64 = 16_807;
/// A state above this is stepped over.
const REJECTED_ABOVE: u32 = 2_000_000_000;

impl SeededRandom {
    /// Seed used by [`Default`], and in place of a seed of 0, which the
    /// generator could never leave (Game.exe takes the tick count then).
    pub const DEFAULT_SEED: u32 = 0x5745_4F4C;

    /// A generator at `seed`, folded to 32 bits.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "folding the seed to its low 32 bits is the intent"
    )]
    pub const fn new(seed: u64) -> Self {
        Self::at(((seed >> 32) ^ seed) as u32)
    }

    /// Mode 2 of the generator: the state becomes `seed`.
    pub fn set_seed(&mut self, seed: u32) {
        *self = Self::at(seed);
    }

    /// The generator's current state: the seed the next roll steps from.
    pub const fn state(&self) -> u32 {
        self.state
    }

    /// The generator at exactly `state`, as [`Self::state`] read it (a savestate's restore);
    /// 0, which the generator never reaches, gives [`Self::DEFAULT_SEED`].
    pub const fn at_state(state: u32) -> Self {
        Self::at(state)
    }

    const fn at(state: u32) -> Self {
        Self {
            state: if state == 0 {
                Self::DEFAULT_SEED
            } else {
                state
            },
        }
    }
}

impl Default for SeededRandom {
    fn default() -> Self {
        Self::at(Self::DEFAULT_SEED)
    }
}

impl RandomSource for SeededRandom {
    fn next_u32(&mut self) -> u32 {
        loop {
            // The product of a 31-bit state and 16807 fits in 64 bits.
            let next = (u64::from(self.state) * MULTIPLIER) % MODULUS;
            self.state = u32::try_from(next).unwrap_or(Self::DEFAULT_SEED);
            if self.state <= REJECTED_ABOVE {
                return self.state;
            }
        }
    }
}

/// A generator that returns recorded rolls in order, whatever the seed, so a
/// replay draws what the recorded run drew. Past the last roll it goes on with a
/// [`SeededRandom`] and counts those draws as fallbacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapeRandom {
    rolls: Vec<u32>,
    cursor: usize,
    fallback: SeededRandom,
    fallbacks: usize,
    last_state: u32,
    held: bool,
    held_rolls: usize,
    restores: Vec<TapeRestore>,
}

/// What a load that restored a saved state did to a tape's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapeRestore {
    /// The next tape entry before the load.
    pub from: usize,
    /// The entry the tape went on at, `None` when it does not hold the one that follows the
    /// restored state (the place then stayed `from`).
    pub to: Option<usize>,
}

/// Where a tape's order and the replay's rolls came apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TapeAlignment {
    /// Rolls made while the tape was held: they took no entry.
    pub held_rolls: usize,
    /// The loads that restored a saved state, in order.
    pub restores: Vec<TapeRestore>,
}

impl TapeRandom {
    /// A tape of `rolls`, with the fallback generator at `fallback_seed`.
    pub fn new(rolls: Vec<u32>, fallback_seed: u32) -> Self {
        let fallback = SeededRandom::at_state(fallback_seed);
        Self {
            rolls,
            cursor: 0,
            last_state: fallback.state(),
            fallback,
            fallbacks: 0,
            held: false,
            held_rolls: 0,
            restores: Vec::new(),
        }
    }

    /// While held, a roll comes from the fallback generator and takes no entry: the
    /// recorded run made it before its recorder was there.
    pub fn set_held(&mut self, held: bool) {
        self.held = held;
    }

    /// A load restored the saved `state`. Each entry is the generator's output after the one
    /// before it, so the tape goes on at the output after `state`: the first such entry from
    /// the present place on, else an earlier one. Without one the place stays.
    pub fn restore_state(&mut self, state: u32) {
        self.set_seed(state);
        let next = SeededRandom::at_state(state).next_u32();
        let after = self.rolls.iter().skip(self.cursor);
        let to = after
            .clone()
            .position(|&roll| roll == next)
            .map(|at| self.cursor.saturating_add(at))
            .or_else(|| self.rolls.iter().position(|&roll| roll == next));
        self.restores.push(TapeRestore {
            from: self.cursor,
            to,
        });
        if let Some(to) = to {
            self.cursor = to;
            // The entry is the one this state leads to, whenever the recorder attached.
            self.held = false;
        }
    }

    /// How many recorded rolls have been drawn.
    pub const fn consumed(&self) -> usize {
        self.cursor
    }

    /// How many rolls the tape holds.
    pub fn total(&self) -> usize {
        self.rolls.len()
    }

    /// How many rolls the fallback generator has made.
    pub const fn fallbacks(&self) -> usize {
        self.fallbacks
    }

    /// The last roll or seed set, the fallback seed before either.
    pub const fn state(&self) -> u32 {
        self.last_state
    }

    /// Re-seeds the fallback generator; the tape and its place stay, since the
    /// recorded rolls already include the draws made after a re-seed.
    pub fn set_seed(&mut self, seed: u32) {
        self.fallback.set_seed(seed);
        self.last_state = self.fallback.state();
    }
}

impl RandomSource for TapeRandom {
    fn next_u32(&mut self) -> u32 {
        if self.held {
            self.held_rolls = self.held_rolls.saturating_add(1);
            self.last_state = self.fallback.next_u32();
            return self.last_state;
        }
        self.last_state = match self.rolls.get(self.cursor) {
            Some(&roll) => {
                self.cursor = self.cursor.saturating_add(1);
                roll
            }
            None => {
                self.fallbacks = self.fallbacks.saturating_add(1);
                self.fallback.next_u32()
            }
        };
        self.last_state
    }
}

/// What a [`SharedRandom`] draws from.
#[derive(Debug, Clone)]
enum RandomInner {
    Seeded(SeededRandom),
    Tape(TapeRandom),
}

impl Default for RandomInner {
    fn default() -> Self {
        Self::Seeded(SeededRandom::default())
    }
}

/// The one generator of a running game: the event commands, the route
/// commands and the `8_000_000 + x` references all draw from it, and system
/// variable 110 reads and re-seeds it (Game.exe keeps a single global
/// generator, stepped by every random roll and reached through the modes of
/// one function: roll, get the seed, set the seed).
///
/// [`share`](Self::share) gives another handle on the same generator;
/// [`Clone`] copies the generator, so a cloned world rolls on its own. The
/// generator is not part of what a game's state compares by: every two
/// handles compare equal.
#[derive(Debug, Default)]
pub struct SharedRandom(Rc<RefCell<RandomInner>>);

impl SharedRandom {
    /// A handle on a generator that starts as `random`.
    pub fn new(random: SeededRandom) -> Self {
        Self::of(RandomInner::Seeded(random))
    }

    /// A handle on a generator that replays `tape`.
    pub fn from_tape(tape: TapeRandom) -> Self {
        Self::of(RandomInner::Tape(tape))
    }

    fn of(inner: RandomInner) -> Self {
        Self(Rc::new(RefCell::new(inner)))
    }

    /// Another handle on this same generator: a roll through either steps
    /// both.
    pub fn share(&self) -> Self {
        Self(Rc::clone(&self.0))
    }

    /// Whether `other` is a handle on this same generator.
    pub fn is_shared_with(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// The generator becomes `random`, for every handle.
    pub fn replace(&self, random: SeededRandom) {
        *self.0.borrow_mut() = RandomInner::Seeded(random);
    }

    /// The generator replays `tape`, for every handle.
    pub fn replace_tape(&self, tape: TapeRandom) {
        *self.0.borrow_mut() = RandomInner::Tape(tape);
    }

    /// `(consumed, total, fallbacks)` of the tape, `None` without one.
    pub fn tape_stats(&self) -> Option<(usize, usize, usize)> {
        match &*self.0.borrow() {
            RandomInner::Seeded(_) => None,
            RandomInner::Tape(tape) => Some((tape.consumed(), tape.total(), tape.fallbacks())),
        }
    }

    /// The rolls a replayed run has made as its tape counts them, `None` without a tape.
    pub(crate) fn tape_position(&self) -> Option<u64> {
        match &*self.0.borrow() {
            RandomInner::Seeded(_) => None,
            RandomInner::Tape(tape) => {
                u64::try_from(tape.cursor.saturating_add(tape.fallbacks)).ok()
            }
        }
    }

    /// [`TapeRandom::set_held`], for every handle; nothing without a tape.
    pub fn set_tape_held(&self, held: bool) {
        if let RandomInner::Tape(tape) = &mut *self.0.borrow_mut() {
            tape.set_held(held);
        }
    }

    /// Where the tape's order and the rolls came apart, `None` without a tape.
    pub fn tape_alignment(&self) -> Option<TapeAlignment> {
        match &*self.0.borrow() {
            RandomInner::Seeded(_) => None,
            RandomInner::Tape(tape) => Some(TapeAlignment {
                held_rolls: tape.held_rolls,
                restores: tape.restores.clone(),
            }),
        }
    }

    /// A load restores the saved `state`, for every handle: [`Self::set_seed`], and a tape
    /// also moves ([`TapeRandom::restore_state`]).
    pub fn restore_state(&self, state: u32) {
        match &mut *self.0.borrow_mut() {
            RandomInner::Seeded(random) => random.set_seed(state),
            RandomInner::Tape(tape) => tape.restore_state(state),
        }
    }

    /// Mode 2 of the generator: the state becomes `seed`, for every handle.
    pub fn set_seed(&self, seed: u32) {
        match &mut *self.0.borrow_mut() {
            RandomInner::Seeded(random) => random.set_seed(seed),
            RandomInner::Tape(tape) => tape.set_seed(seed),
        }
    }

    /// The generator's current state (mode 1), as system variable 110 reads
    /// it.
    pub fn state(&self) -> u32 {
        match &*self.0.borrow() {
            RandomInner::Seeded(random) => random.state(),
            RandomInner::Tape(tape) => tape.state(),
        }
    }

    /// A roll (mode 0) through a shared reference.
    pub fn roll(&self) -> u32 {
        match &mut *self.0.borrow_mut() {
            RandomInner::Seeded(random) => random.next_u32(),
            RandomInner::Tape(tape) => tape.next_u32(),
        }
    }
}

impl Clone for SharedRandom {
    fn clone(&self) -> Self {
        Self::of(self.0.borrow().clone())
    }
}

impl PartialEq for SharedRandom {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for SharedRandom {}

impl RandomSource for SharedRandom {
    fn next_u32(&mut self) -> u32 {
        self.roll()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Always returns `value`.
    struct Fixed(u32);

    impl RandomSource for Fixed {
        fn next_u32(&mut self) -> u32 {
            self.0
        }
    }

    #[test]
    fn ranges_include_both_bounds() {
        // `min(a, b) + rand % (abs(a - b) + 1)`.
        assert_eq!(Fixed(0).range_inclusive(1, 3), 1);
        assert_eq!(Fixed(2).range_inclusive(1, 3), 3);
        assert_eq!(Fixed(7).range_inclusive(1, 3), 2);
        assert_eq!(Fixed(40_000).range_inclusive(-20_000, 20_000), 20_000);
        assert_eq!(Fixed(40_001).range_inclusive(20_000, -20_000), -20_000);
        assert_eq!(Fixed(0).range_inclusive(-20_000, 20_000), -20_000);
        assert_eq!(Fixed(2).range_inclusive(3, 1), 3, "either order");
        assert_eq!(Fixed(7).range_inclusive(5, 5), 5);
        assert_eq!(
            Fixed(u32::MAX).range_inclusive(i32::MIN, i32::MAX),
            i32::MAX
        );
        assert_eq!(Fixed(0).range_inclusive(i32::MIN, i32::MAX), i32::MIN);
    }

    fn rolls(mut rng: SeededRandom, count: usize) -> Vec<u32> {
        (0..count).map(|_| rng.next_u32()).collect()
    }

    #[test]
    fn the_generator_is_game_exes_minstd_from_seed_1() {
        // Mode 0: state * 16807 mod (2^31 - 1), stepped again
        // while the state is above 2,000,000,000. The tenth step
        // of plain MINSTD, 2,007,237,709, is above it and is stepped over.
        assert_eq!(
            rolls(SeededRandom::new(1), 12),
            [
                16_807,
                282_475_249,
                1_622_650_073,
                984_943_658,
                1_144_108_930,
                470_211_272,
                101_027_544,
                1_457_850_878,
                1_458_777_923,
                823_564_440,
                1_115_438_165,
                1_784_484_492,
            ]
        );
    }

    #[test]
    fn the_state_after_ten_thousand_rolls_is_the_games() {
        let mut rng = SeededRandom::new(1);
        let last = (0..10_000).map(|_| rng.next_u32()).last();
        assert_eq!(last, Some(322_670_650));
    }

    #[test]
    fn a_state_above_two_billion_is_stepped_over() {
        let mut rng = SeededRandom::new(1_458_777_923);
        assert_eq!(rng.next_u32(), 823_564_440);
        assert!(
            rolls(SeededRandom::new(7), 5_000)
                .iter()
                .all(|&v| v <= 2_000_000_000)
        );
    }

    /// The generator's outputs after `state`.
    fn after(state: u32, count: usize) -> Vec<u32> {
        rolls(SeededRandom::at_state(state), count)
    }

    #[test]
    fn a_held_roll_takes_no_tape_entry() {
        let mut tape = TapeRandom::new(vec![10, 20], 1);
        tape.set_held(true);
        assert_eq!(tape.next_u32(), 16_807);
        tape.set_held(false);
        assert_eq!(tape.next_u32(), 10);
        assert_eq!((tape.consumed(), tape.fallbacks()), (1, 0));
        assert_eq!(tape.held_rolls, 1);
    }

    #[test]
    fn a_restored_state_moves_the_tape_to_the_entry_after_it() {
        // Three outputs after state 5, then three after state 9.
        let mut rolls = after(5, 3);
        rolls.extend(after(9, 3));
        let mut tape = TapeRandom::new(rolls.clone(), 1);
        tape.set_held(true);
        // Forwards, past entries the replay never drew.
        tape.restore_state(9);
        assert_eq!(tape.state(), 9);
        assert_eq!(tape.next_u32(), rolls[3], "no longer held");
        // Backwards, when it is not ahead.
        tape.restore_state(rolls[0]);
        assert_eq!(tape.next_u32(), rolls[1]);
        // A state the tape does not lead on from: the order stays.
        tape.restore_state(123);
        assert_eq!(tape.next_u32(), rolls[2]);
        assert_eq!(
            tape.restores,
            [(0, Some(3)), (4, Some(1)), (2, None)].map(|(from, to)| TapeRestore { from, to })
        );
    }

    #[test]
    fn the_entry_from_the_present_place_on_wins_over_an_earlier_one() {
        let mut rolls = after(5, 2);
        rolls.extend(after(5, 2));
        let mut tape = TapeRandom::new(rolls, 1);
        tape.next_u32();
        tape.restore_state(5);
        assert_eq!(tape.consumed(), 2);
    }

    #[test]
    fn mode_2_sets_the_seed() {
        let mut rng = SeededRandom::new(99);
        rng.next_u32();
        rng.set_seed(1);
        assert_eq!(rng.next_u32(), 16_807);
    }

    #[test]
    fn a_state_of_zero_is_replaced_not_stuck() {
        // Zero would stay zero for ever; Game.exe takes `GetTickCount()`,
        // the engine its default seed.
        let rolled = rolls(SeededRandom::new(0), 3);
        assert!(rolled.iter().all(|&v| v != 0));
        assert_eq!(rolled, rolls(SeededRandom::default(), 3));
    }

    #[test]
    fn seeded_rolls_cover_the_range_and_repeat() {
        let roll = |seed| {
            let mut rng = SeededRandom::new(seed);
            (0..2_000)
                .map(|_| rng.range_inclusive(0, 9))
                .collect::<Vec<_>>()
        };
        let rolls = roll(42);
        assert!(rolls.iter().all(|v| (0..=9).contains(v)));
        for edge in [0, 9] {
            assert!(rolls.contains(&edge), "{edge} is rolled");
        }
        assert_eq!(rolls, roll(42), "same seed, same rolls");
        assert_ne!(rolls, roll(43));
    }

    #[test]
    fn handles_roll_one_generator_and_clones_copy_it() {
        let mut first = SharedRandom::new(SeededRandom::new(7));
        let mut second = first.share();
        assert!(first.is_shared_with(&second));
        let mut alone = SeededRandom::new(7);
        // Alternating handles walk the one sequence.
        assert_eq!(first.next_u32(), alone.next_u32());
        assert_eq!(second.next_u32(), alone.next_u32());
        assert_eq!(first.state(), second.state());
        // Re-seeding through one handle re-seeds the other.
        first.set_seed(99);
        assert_eq!(second.state(), 99);
        // A clone is a copy: it rolls on without the original.
        let mut copy = first.clone();
        assert!(!copy.is_shared_with(&first));
        assert_eq!(copy.state(), first.state());
        let _ = copy.next_u32();
        assert_ne!(copy.state(), first.state());
        assert_eq!(first.state(), 99);
    }

    #[test]
    fn a_tape_replays_its_rolls_whatever_the_seed() {
        for seed in [1, 99] {
            let mut tape = TapeRandom::new(vec![42, 7, 1_999_999_999], seed);
            let got: Vec<u32> = (0..3).map(|_| tape.next_u32()).collect();
            assert_eq!(got, [42, 7, 1_999_999_999]);
            assert_eq!(tape.state(), 1_999_999_999);
            assert_eq!((tape.consumed(), tape.total(), tape.fallbacks()), (3, 3, 0));
        }
        // A range takes the taped raw value as it takes a rolled one.
        let mut tape = TapeRandom::new(vec![16_807], 5);
        assert_eq!(
            tape.range_inclusive(0, 9),
            SeededRandom::new(1).range_inclusive(0, 9)
        );
    }

    #[test]
    fn a_spent_tape_goes_on_with_the_fallback_generator() {
        let mut tape = TapeRandom::new(vec![5], 1);
        assert_eq!(tape.next_u32(), 5);
        assert_eq!(tape.next_u32(), 16_807);
        assert_eq!(tape.next_u32(), 282_475_249);
        assert_eq!(tape.state(), 282_475_249);
        assert_eq!((tape.consumed(), tape.total(), tape.fallbacks()), (1, 1, 2));
        // An empty tape is the fallback generator from the start.
        assert_eq!(TapeRandom::new(Vec::new(), 1).next_u32(), 16_807);
    }

    #[test]
    fn a_reseed_keeps_the_tape_and_its_place() {
        let mut tape = TapeRandom::new(vec![10, 20], 99);
        tape.next_u32();
        tape.set_seed(1);
        assert_eq!((tape.state(), tape.consumed()), (1, 1));
        assert_eq!(tape.next_u32(), 20);
        assert_eq!(tape.next_u32(), 16_807);
    }

    #[test]
    fn handles_share_one_tape_and_a_clone_forks_it() {
        let mut first = SharedRandom::from_tape(TapeRandom::new(vec![1, 2, 3], 1));
        let mut second = first.share();
        assert_eq!(first.next_u32(), 1);
        assert_eq!(second.next_u32(), 2);
        assert_eq!(first.state(), 2);
        let copy = first.clone();
        assert_eq!(copy.roll(), 3);
        assert_eq!(copy.tape_stats(), Some((3, 3, 0)));
        assert_eq!(first.tape_stats(), Some((2, 3, 0)));
        first.set_seed(9);
        assert_eq!(second.state(), 9);
        assert_eq!(second.next_u32(), 3);
    }

    #[test]
    fn a_tape_is_installed_and_removed_for_every_handle() {
        let first = SharedRandom::new(SeededRandom::new(1));
        let second = first.share();
        assert_eq!(second.tape_stats(), None);
        first.replace_tape(TapeRandom::new(vec![8], 1));
        assert_eq!(second.roll(), 8);
        second.replace(SeededRandom::new(1));
        assert_eq!((first.tape_stats(), first.roll()), (None, 16_807));
    }
}
