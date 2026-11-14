//! Which choice row the mouse is over.
//!
//! The choice window's rows are laid out by the host, which has the fonts;
//! the host hands the boxes it drew to [`ChoiceHitLayout`] and the window's
//! update asks it which row a pointer position falls on. All of it is in
//! pixels of the game's screen, the mouse's own unit.

use crate::system_info::{
    SYSTEM_CHOICE_MARGIN_X, SYSTEM_CHOICE_MARGIN_Y, SYSTEM_RESOLUTION_MULTIPLIER,
};
use crate::variables::VariableStore;

/// Which of the two window layouts the rows were placed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceHitForm {
    /// Adjusted version 2.30 and later: a box past the text by the
    /// window's margins (at most 4 pixels) and a few pixels above and below.
    Modern,
    /// Below 2.30: a box taken from the tile size.
    Legacy {
        /// The tile size in pixels the box is taken from.
        tile: i32,
    },
}

/// One shown row: where it sits in the window and how tall it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceHitRow {
    /// Index of the row's option in the prompt.
    pub option: usize,
    /// The row's top, from the window's top.
    pub offset: i32,
    /// The row's height; 0 for a row with no text, which never matches.
    pub height: i32,
}

/// The window's rows as the host laid them out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceHitLayout {
    /// Which window layout the rows were placed with.
    pub form: ChoiceHitForm,
    /// The window's left: the text's for [`ChoiceHitForm::Modern`], the
    /// window's own for [`ChoiceHitForm::Legacy`].
    pub x: i32,
    /// The window's top.
    pub y: i32,
    /// The text's width for [`ChoiceHitForm::Modern`], the window's for
    /// [`ChoiceHitForm::Legacy`].
    pub width: i32,
    /// The shown rows, top to bottom.
    pub rows: Vec<ChoiceHitRow>,
}

/// What the modern box reads of the system variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceHitSettings {
    /// System variables 26 and 27, "Choice Window X / Y Margin".
    pub margin: (i32, i32),
    /// System variable 119, "Screen Resolution Multiplier".
    pub multiplier: i32,
}

impl ChoiceHitSettings {
    /// The settings the game's system variables give.
    pub fn of(variables: &VariableStore) -> Self {
        Self {
            margin: (
                variables.system_var(SYSTEM_CHOICE_MARGIN_X),
                variables.system_var(SYSTEM_CHOICE_MARGIN_Y),
            ),
            multiplier: variables.system_var(SYSTEM_RESOLUTION_MULTIPLIER),
        }
    }
}

impl ChoiceHitLayout {
    /// The option whose row box holds `point`, the first one in row order.
    /// Edges do not count.
    pub fn option_at(&self, point: (i32, i32), settings: ChoiceHitSettings) -> Option<usize> {
        self.rows
            .iter()
            .filter(|row| row.height > 0)
            .find(|row| {
                let (left, right, top, bottom) = self.row_box(row, settings);
                left < point.0 && point.0 < right && top < point.1 && point.1 < bottom
            })
            .map(|row| row.option)
    }

    /// `(left, right, top, bottom)` of `row`'s box.
    fn row_box(&self, row: &ChoiceHitRow, settings: ChoiceHitSettings) -> (i32, i32, i32, i32) {
        let row_top = self.y.saturating_add(row.offset);
        let row_bottom = row_top.saturating_add(row.height);
        match self.form {
            ChoiceHitForm::Modern => {
                let multiplier = settings.multiplier.max(1);
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "the divisor is at least 1 (`max(1)` above), so neither a zero division nor `MIN / -1` can occur"
                )]
                let reach = settings.margin.0.min(MODERN_REACH) / multiplier;
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "the divisor is at least 1 (`max(1)` above), so neither a zero division nor `MIN / -1` can occur"
                )]
                let overhang = MODERN_OVERHANG / multiplier;
                (
                    self.x.saturating_sub(reach),
                    self.x.saturating_add(self.width).saturating_add(reach),
                    row_top
                        .saturating_sub(overhang)
                        .saturating_add(settings.margin.1),
                    row_bottom
                        .saturating_add(overhang)
                        .saturating_add(settings.margin.1),
                )
            }
            ChoiceHitForm::Legacy { tile } => {
                // The size class: 48 -> 3, 40 -> 2, 32 -> 1, else 0.
                let class = match tile {
                    48 => 3,
                    40 => 2,
                    32 => 1,
                    _ => 0,
                };
                let inset = tile.saturating_mul(4) / 10;
                let when = |condition: bool, pixels: i32| if condition { pixels } else { 0 };
                let left = self
                    .x
                    .saturating_add(tile.saturating_mul(2) / 10)
                    .saturating_add(inset)
                    .saturating_sub(13)
                    .saturating_add(when(class < 3, 5))
                    .saturating_add(when(class == 0, 5));
                let right = self
                    .x
                    .saturating_add(self.width)
                    .saturating_add(21)
                    .saturating_sub(inset)
                    .saturating_sub(when(class == 0, 12))
                    .saturating_sub(when(class < 2, 10))
                    .saturating_sub(when(class < 3, 8));
                (
                    left,
                    right,
                    row_top
                        .saturating_add(inset)
                        .saturating_add(when(class == 0, 1)),
                    row_bottom.saturating_add(inset).saturating_add(3),
                )
            }
        }
    }
}

/// The most the modern box reaches past the text sideways.
const MODERN_REACH: i32 = 4;
/// How far the modern box reaches above and below the row.
const MODERN_OVERHANG: i32 = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const ROW_HEIGHT: i32 = 16;
    const ROW_PITCH: i32 = 22;

    fn rows(count: usize) -> Vec<ChoiceHitRow> {
        (0..count)
            .map(|option| ChoiceHitRow {
                option,
                offset: ROW_PITCH * i32::try_from(option).unwrap(),
                height: ROW_HEIGHT,
            })
            .collect()
    }

    fn modern() -> ChoiceHitLayout {
        ChoiceHitLayout {
            form: ChoiceHitForm::Modern,
            x: 100,
            y: 50,
            width: 80,
            rows: rows(3),
        }
    }

    fn settings(multiplier: i32) -> ChoiceHitSettings {
        ChoiceHitSettings {
            margin: (10, 8),
            multiplier,
        }
    }

    #[test]
    fn the_modern_box_reaches_4_pixels_past_the_text_and_3_above_and_below() {
        // m = 1: x in (96, 184); row 0 is y in (50 + 8 - 3, 50 + 8 + 16 + 3).
        let layout = modern();
        let at = |x, y| layout.option_at((x, y), settings(1));
        assert_eq!(at(140, 66), Some(0));
        assert_eq!(at(97, 56), Some(0));
        assert_eq!(at(183, 76), Some(0));
        assert_eq!(at(96, 66), None, "the left edge is outside");
        assert_eq!(at(184, 66), None, "the right edge is outside");
        assert_eq!(at(140, 55), None, "the top edge is outside");
        assert_eq!(at(140, 77), None, "the bottom edge is outside");
        // Row 2 starts 44 pixels lower.
        assert_eq!(at(140, 110), Some(2));
    }

    #[test]
    fn the_modern_box_shrinks_with_the_multiplier() {
        // m = 2: margin min(10, 4) / 2 = 2, d = 3 / 2 = 1.
        let layout = modern();
        let at = |x, y| layout.option_at((x, y), settings(2));
        assert_eq!(at(99, 59), Some(0));
        assert_eq!(at(98, 66), None, "x must be past 100 - 2");
        assert_eq!(at(182, 66), None, "x must be below 100 + 80 + 2");
        assert_eq!(at(181, 66), Some(0));
        assert_eq!(at(140, 57), None, "y must be past 50 + 8 - 1");
        assert_eq!(at(140, 58), Some(0));
        assert_eq!(at(140, 74), Some(0), "y below 50 + 8 + 16 + 1");
        assert_eq!(at(140, 75), None);
    }

    #[test]
    fn a_small_margin_narrows_the_modern_box() {
        let layout = modern();
        let tight = ChoiceHitSettings {
            margin: (1, 8),
            multiplier: 1,
        };
        assert_eq!(layout.option_at((99, 66), tight), None);
        assert_eq!(layout.option_at((100, 66), tight), Some(0));
    }

    #[test]
    fn a_row_without_height_never_matches() {
        let mut layout = modern();
        layout.rows[1].height = 0;
        // Row 1's box would hold y = 80 + 8 (its top is 22 below row 0's).
        assert_eq!(layout.option_at((140, 80), settings(1)), None);
        assert_eq!(layout.option_at((140, 66), settings(1)), Some(0));
    }

    #[test]
    fn the_first_matching_row_wins() {
        // The boxes reach past their rows, so neighbours overlap.
        let layout = ChoiceHitLayout {
            rows: vec![
                ChoiceHitRow {
                    option: 4,
                    offset: 0,
                    height: 10,
                },
                ChoiceHitRow {
                    option: 5,
                    offset: 10,
                    height: 10,
                },
            ],
            ..modern()
        };
        // y = 69 is in both boxes: (55, 71) and (65, 81).
        assert_eq!(layout.option_at((140, 69), settings(1)), Some(4));
        assert_eq!(layout.option_at((140, 72), settings(1)), Some(5));
    }

    fn legacy(tile: i32) -> ChoiceHitLayout {
        ChoiceHitLayout {
            form: ChoiceHitForm::Legacy { tile },
            x: 200,
            y: 100,
            width: 120,
            rows: rows(2),
        }
    }

    /// The legacy box's `(left, right, top, bottom)` over row 0, from the
    /// formulas by hand.
    fn legacy_box(tile: i32) -> (i32, i32, i32, i32) {
        match tile {
            // a = 6, size class 0.
            16 => (206, 305, 107, 125),
            // a = 12, class 1.
            32 => (210, 311, 112, 131),
            // a = 19, class 3.
            48 => (215, 322, 119, 138),
            other => panic!("no box for {other}"),
        }
    }

    #[test]
    fn the_legacy_box_follows_the_tile_size() {
        for tile in [16, 32, 48] {
            let (left, right, top, bottom) = legacy_box(tile);
            let layout = legacy(tile);
            let at = |x, y| layout.option_at((x, y), settings(1));
            let (mid_x, mid_y) = (left + 1, top + 1);
            assert_eq!(at(mid_x, mid_y), Some(0), "T = {tile}");
            assert_eq!(at(right - 1, bottom - 1), Some(0), "T = {tile}");
            assert_eq!(at(left, mid_y), None, "T = {tile}, left edge");
            assert_eq!(at(right, mid_y), None, "T = {tile}, right edge");
            assert_eq!(at(mid_x, top), None, "T = {tile}, top edge");
            assert_eq!(at(mid_x, bottom), None, "T = {tile}, bottom edge");
        }
    }

    #[test]
    fn the_legacy_box_ignores_the_margins_and_the_multiplier() {
        let layout = legacy(32);
        let (left, _, top, _) = legacy_box(32);
        for multiplier in [1, 2] {
            assert_eq!(
                layout.option_at((left + 1, top + 1), settings(multiplier)),
                Some(0)
            );
            assert_eq!(
                layout.option_at((left, top + 1), settings(multiplier)),
                None
            );
        }
    }

    #[test]
    fn the_legacy_rows_are_a_pitch_apart() {
        let layout = legacy(32);
        let (left, _, top, _) = legacy_box(32);
        assert_eq!(
            layout.option_at((left + 1, top + 1 + ROW_PITCH), settings(1)),
            Some(1)
        );
    }
}
