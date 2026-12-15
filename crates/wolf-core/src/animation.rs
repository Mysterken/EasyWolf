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

/// The accumulator thresholds of a 5-pattern sheet, by animation frequency
/// `0..=6`: its cycle is longer, so each step comes sooner.
pub const WIDE_ANIM_THRESHOLDS: [f64; 7] = [0.0, 3.0, 5.0, 8.0, 12.0, 40.0, 63.0];

/// The sheet columns of a moving character's cycle from base pattern 1:
/// neutral, right foot, neutral, left foot.
pub const WALK_CYCLE_SEQUENCE: [usize; 4] = [1, 2, 1, 0];

/// Patterns per facing of a standard character sheet (`Game.dat` settings
/// byte 7 is not 5).
pub const DEFAULT_PATTERN_COUNT: u8 = 3;

/// Patterns per facing of a 5-pattern character sheet (`Game.dat` settings
/// byte 7 is 5).
pub const WIDE_PATTERN_COUNT: u8 = 5;

/// The pattern count a `Game.dat` settings byte 7 selects: `5` for 5-pattern
/// sheets, the standard `3` for every other value.
pub const fn normalize_pattern_count(raw: u8) -> u8 {
    if raw == WIDE_PATTERN_COUNT {
        WIDE_PATTERN_COUNT
    } else {
        DEFAULT_PATTERN_COUNT
    }
}

/// The neutral (resting) sheet column of a sheet with `pattern_count`
/// patterns per facing: the middle one (1 or 2).
pub const fn neutral_column(pattern_count: u8) -> u8 {
    if pattern_count == WIDE_PATTERN_COUNT {
        2
    } else {
        1
    }
}

/// Steps of the idle cycle of a 3-pattern sheet: neutral, then
/// pattern 2, neutral, pattern 0 for a base pattern of 1.
const IDLE_CYCLE: u8 = 4;

/// Steps of the ping-pong cycle of a 5-pattern sheet: `2 -> 3 -> 4 -> 3 ->
/// 2 -> 1 -> 0 -> 1`.
const WIDE_IDLE_CYCLE: u8 = 8;

/// Steps of the cycle of a sheet with `pattern_count` patterns.
const fn cycle_length(pattern_count: u8) -> u8 {
    if pattern_count == WIDE_PATTERN_COUNT {
        WIDE_IDLE_CYCLE
    } else {
        IDLE_CYCLE
    }
}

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

/// The accumulator value above which animation frequency `frequency`
/// (clamped to `0..=6`) takes the next pattern of a sheet with
/// `pattern_count` patterns per facing (5-pattern sheets use a faster table).
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "the index is clamped to `len - 1` of a constant, non-empty array"
)]
pub fn animation_threshold_for(pattern_count: u8, frequency: u8) -> f64 {
    let table = if pattern_count == WIDE_PATTERN_COUNT {
        &WIDE_ANIM_THRESHOLDS
    } else {
        &ANIM_THRESHOLDS
    };
    table[usize::from(frequency).min(table.len() - 1)]
}

/// The cycle step after `cycle_index` on a sheet with `pattern_count`
/// patterns: the cycle is 4 steps long for 3 patterns, 8 for 5.
pub(crate) fn next_cycle_index(pattern_count: u8, cycle_index: u8) -> u8 {
    cycle_index
        .wrapping_add(1)
        .checked_rem(cycle_length(pattern_count))
        .unwrap_or(0)
}

/// The sheet column at cycle step `cycle_index` of a sheet with
/// `pattern_count` patterns for a character whose base pattern (cycle
/// anchor) is `base`.
///
/// 3 patterns: `base + step` for the first two steps, `base + 2 - step` for
/// the others, so 1 -> 2 -> 1 -> 0 from base 1. A base outside the sheet
/// (`0..=2`) cycles around the neutral column 1.
///
/// 5 patterns: the period-8 ping-pong `anchor - |2 - step| + 2` for steps
/// `0..5` and `|6 - step| + anchor - 2` for steps `5..8`, so 2 -> 3 -> 4 ->
/// 3 -> 2 -> 1 -> 0 -> 1 from anchor 2. An anchor outside the sheet
/// (`0..=4`) cycles around the neutral column 2.
///
/// The result stays on the sheet.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`base` is in `0..=4` and `step` in `0..8` after the reductions, widened to `i32`"
)]
pub(crate) fn idle_pattern(pattern_count: u8, base: u8, cycle_index: u8) -> usize {
    let wide = pattern_count == WIDE_PATTERN_COUNT;
    let last = if wide { 4 } else { 2 };
    let neutral = i32::from(neutral_column(pattern_count));
    let base = if i32::from(base) > last {
        neutral
    } else {
        i32::from(base)
    };
    let step = i32::from(cycle_index % cycle_length(pattern_count));
    let pattern = if wide {
        if step < 5 {
            base - (2 - step).abs() + 2
        } else {
            (6 - step).abs() + base - 2
        }
    } else if step < 2 {
        base + step
    } else {
        base + 2 - step
    };
    // Clamped to the sheet's columns, so it fits a usize.
    #[allow(
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "the value is clamped to `0..=last` just above, so the sign cast is lossless"
    )]
    {
        pattern.clamp(0, last) as usize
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
    fn five_pattern_sheets_use_the_faster_threshold_table() {
        let three: Vec<f64> = (0..=6).map(|f| animation_threshold_for(3, f)).collect();
        let five: Vec<f64> = (0..=6).map(|f| animation_threshold_for(5, f)).collect();
        assert_eq!(three, [0.0, 6.0, 10.0, 16.0, 24.0, 60.0, 84.0]);
        assert_eq!(five, [0.0, 3.0, 5.0, 8.0, 12.0, 40.0, 63.0]);
        assert_eq!(animation_threshold_for(5, 200), 63.0, "clamped");
        assert_eq!(
            animation_threshold_for(4, 2),
            10.0,
            "other counts are standard"
        );
    }

    #[test]
    fn the_cycle_from_the_neutral_base_steps_to_pattern_two_first() {
        let columns: Vec<usize> = (0..8).map(|step| idle_pattern(3, 1, step)).collect();
        assert_eq!(columns, [1, 2, 1, 0, 1, 2, 1, 0]);
        let steps: Vec<u8> = (0..5)
            .scan(0, |i, _| {
                let now = *i;
                *i = next_cycle_index(3, *i);
                Some(now)
            })
            .collect();
        assert_eq!(steps, [0, 1, 2, 3, 0]);
    }

    #[test]
    fn the_cycle_index_wraps_instead_of_overflowing() {
        // A corrupt save can hold any `u8`; 255 + 1 wraps to 0.
        assert_eq!(next_cycle_index(3, 255), 0);
        assert_eq!(next_cycle_index(3, 3), 0);
    }

    #[test]
    fn the_cycle_stays_on_the_sheet() {
        for base in 0..=255 {
            for step in 0..4 {
                assert!(idle_pattern(3, base, step) <= 2, "base {base}, step {step}");
            }
        }
    }

    #[test]
    fn the_five_pattern_cycle_ping_pongs_around_column_two() {
        let columns: Vec<usize> = (0..16).map(|step| idle_pattern(5, 2, step)).collect();
        assert_eq!(columns, [2, 3, 4, 3, 2, 1, 0, 1, 2, 3, 4, 3, 2, 1, 0, 1]);
        let steps: Vec<u8> = (0..10)
            .scan(0, |i, _| {
                let now = *i;
                *i = next_cycle_index(5, *i);
                Some(now)
            })
            .collect();
        assert_eq!(steps, [0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
        assert_eq!(next_cycle_index(5, 255), 0, "a corrupt index wraps");
    }

    #[test]
    fn the_five_pattern_cycle_stays_on_the_sheet() {
        for base in 0..=255 {
            for step in 0..=255 {
                assert!(idle_pattern(5, base, step) <= 4, "base {base}, step {step}");
            }
        }
    }

    #[test]
    fn the_pattern_count_is_three_unless_the_setting_is_five() {
        assert_eq!(normalize_pattern_count(5), 5);
        for raw in [0, 1, 3, 4, 6, 255] {
            assert_eq!(normalize_pattern_count(raw), 3);
        }
        assert_eq!((neutral_column(3), neutral_column(5)), (1, 2));
    }
}
