//! Character sheet animation: the sheet column each page shows, and the
//! timing the idle and walk animations of every character share.

use wolf_parsers::map::WolfEventPage;

/// What a standing character with "Idle Animation" adds to its accumulator
/// per frame step (a double constant in Game.exe).
pub(crate) const IDLE_ACCUMULATION: f64 = 0.75;

/// What a moving character with "Walk Animation" adds to its accumulator
/// per frame step (the same double as `IDLE_ACCUMULATION`).
pub const WALK_ACCUMULATION: f64 = 0.75;

/// What a moving character with "Idle Animation", the hero's default, adds
/// to its accumulator per frame step.
pub const DEFAULT_STEP_ACCUMULATION: f64 = 1.0;

/// The accumulator value a character must pass to take its next pattern,
/// by animation frequency `0..=6` (a table in Game.exe).
pub const ANIM_THRESHOLDS: [f64; 7] = [0.0, 6.0, 10.0, 16.0, 24.0, 60.0, 84.0];

/// The sheet columns of a moving character's cycle from base pattern 1:
/// neutral, right foot, neutral, left foot.
pub const WALK_CYCLE_SEQUENCE: [usize; 4] = [1, 2, 1, 0];

/// Steps of the idle cycle: neutral, then pattern 2, neutral,
/// pattern 0 for a base pattern of 1.
const IDLE_CYCLE: u8 = 4;

/// The accumulator value above which animation frequency `frequency`
/// (clamped to `0..=6`) takes its next pattern.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "the index is clamped to `len - 1` of a constant, non-empty array"
)]
pub fn animation_threshold(frequency: u8) -> f64 {
    ANIM_THRESHOLDS[usize::from(frequency).min(ANIM_THRESHOLDS.len() - 1)]
}

/// The idle cycle step after `cycle_index`.
pub(crate) fn next_cycle_index(cycle_index: u8) -> u8 {
    cycle_index.wrapping_add(1) % IDLE_CYCLE
}

/// The sheet column at idle cycle step `cycle_index` for a character whose
/// base pattern is `base`: `base + step` for the first two
/// steps, `base + 2 - step` for the others, so 1 -> 2 -> 1 -> 0 from base 1.
///
/// A base outside the 3-pattern sheet (`0..=2`) cycles around the neutral
/// column 1, and the result stays on the sheet.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`base` is in `0..=2` and `step` in `0..4` after the reductions above, widened to `i32`"
)]
pub(crate) fn idle_pattern(base: u8, cycle_index: u8) -> usize {
    let base = if base > 2 { 1 } else { i32::from(base) };
    let step = i32::from(cycle_index % IDLE_CYCLE);
    let pattern = if step < 2 {
        base + step
    } else {
        base + 2 - step
    };
    // Clamped to the sheet's columns, so it fits a usize.
    #[allow(
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "the value is clamped to `0..=2` just above, so the sign cast is lossless"
    )]
    {
        pattern.clamp(0, 2) as usize
    }
}

/// The sheet column `page` shows before its character has any state of its
/// own: its fixed `frame`. A standing character animates from its actor
/// (`EventActor::sheet_column`).
pub fn event_sheet_column(page: &WolfEventPage) -> usize {
    usize::from(page.frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn thresholds_follow_the_traced_table() {
        let table: Vec<f64> = (0..=6).map(animation_threshold).collect();
        assert_eq!(table, [0.0, 6.0, 10.0, 16.0, 24.0, 60.0, 84.0]);
        assert_eq!(animation_threshold(200), 84.0, "clamped to the slowest");
    }

    #[test]
    fn the_cycle_from_the_neutral_base_steps_to_pattern_two_first() {
        let columns: Vec<usize> = (0..8).map(|step| idle_pattern(1, step)).collect();
        assert_eq!(columns, [1, 2, 1, 0, 1, 2, 1, 0]);
        let steps: Vec<u8> = (0..5)
            .scan(0, |i, _| {
                let now = *i;
                *i = next_cycle_index(*i);
                Some(now)
            })
            .collect();
        assert_eq!(steps, [0, 1, 2, 3, 0]);
    }

    #[test]
    fn the_cycle_index_wraps_instead_of_overflowing() {
        // A corrupt save can hold any `u8`; 255 + 1 wraps to 0.
        assert_eq!(next_cycle_index(255), 0);
        assert_eq!(next_cycle_index(3), 0);
    }

    #[test]
    fn the_cycle_stays_on_the_sheet() {
        for base in 0..=255 {
            for step in 0..4 {
                assert!(idle_pattern(base, step) <= 2, "base {base}, step {step}");
            }
        }
    }
}
