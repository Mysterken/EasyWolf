//! Random numbers for command 121's random operator.
//!
//! The source sits behind [`RandomSource`]; the engine keeps a
//! [`SeededRandom`], so a game started from the same seed rolls the same
//! numbers (tests seed it, hosts seed it from the clock).

/// A source of uniformly distributed 32-bit values.
pub trait RandomSource {
    fn next_u32(&mut self) -> u32;

    /// A value in `lo..=hi`, both bounds included; the bounds may come in
    /// either order.
    fn range_inclusive(&mut self, lo: i32, hi: i32) -> i32 {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        // At most 2^32 values: fits in u64, and the product below in u64.
        let span = u64::try_from(i64::from(hi) - i64::from(lo) + 1).unwrap_or(1);
        let offset = (u64::from(self.next_u32()) * span) >> 32;
        let value = i64::from(lo) + i64::try_from(offset).unwrap_or(0);
        i32::try_from(value).unwrap_or(hi)
    }
}

/// `SplitMix64`: small, fast, and good enough for game rolls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeededRandom {
    state: u64,
}

impl SeededRandom {
    /// Seed used by [`Default`].
    pub const DEFAULT_SEED: u64 = 0x5745_4F4C_4652_5047;

    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl Default for SeededRandom {
    fn default() -> Self {
        Self::new(Self::DEFAULT_SEED)
    }
}

impl RandomSource for SeededRandom {
    fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        // The high half of the mixed state.
        u32::try_from((z ^ (z >> 31)) >> 32).unwrap_or(0)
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
        assert_eq!(Fixed(0).range_inclusive(1, 3), 1);
        assert_eq!(Fixed(u32::MAX).range_inclusive(1, 3), 3);
        assert_eq!(Fixed(u32::MAX).range_inclusive(-20_000, 20_000), 20_000);
        assert_eq!(Fixed(0).range_inclusive(-20_000, 20_000), -20_000);
        assert_eq!(Fixed(u32::MAX).range_inclusive(3, 1), 3, "either order");
        assert_eq!(Fixed(7).range_inclusive(5, 5), 5);
        assert_eq!(
            Fixed(u32::MAX).range_inclusive(i32::MIN, i32::MAX),
            i32::MAX
        );
        assert_eq!(Fixed(0).range_inclusive(i32::MIN, i32::MAX), i32::MIN);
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
