//! Random numbers for command 121's random operator and the route
//! commands.
//!
//! The source sits behind [`RandomSource`]; the engine keeps a
//! [`SeededRandom`], so a game started from the same seed rolls the same
//! numbers (tests seed it, hosts seed it from the clock).

/// A source of uniformly distributed 32-bit values.
pub trait RandomSource {
    fn next_u32(&mut self) -> u32;

    /// A value in `lo..=hi`, both bounds included; the bounds may come in
    /// either order: `min(lo, hi) + rand % (abs(lo - hi) + 1)`, as Game.exe
    /// rolls command 121's random operator.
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
    #[allow(clippy::cast_possible_truncation)]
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
}
