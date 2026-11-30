// crates/wolf-core/src/screen_mask.rs
//! The screen mask (command 290, target 3, types `0..=10`): a screen-sized buffer of one byte
//! per pixel (`0` shows what is drawn, `0xFF` hides it), written by fills and by mask images,
//! and read by the pictures, the characters and the map whose mask flag is on.
//!
//! The core records the writes in order ([`MaskState::ops`]); the renderer rasterizes them into
//! the buffer (Game.exe draws them into its mask screen as they come, and records them too).
//! Confirmed in Game.exe `v3.691` (the handler's target 3 branch).
//!
//! A Game.exe save lists that history and flags the pictures and characters the mask clips
//! ([`SavedMask`]; `universal_native_save_system.md` §3.1).

use std::collections::BTreeSet;

use wolf_parsers::WolfEncoding;

use crate::native_stream::{ListEntry, RawText};

/// A saved record's left that marks a fill: an image's left is kept at least one more.
const FILL_MARK: i32 = -9999;
/// The least left of a drawn image.
const LEAST_LEFT: i32 = -9998;
/// The byte a hiding fill writes (a showing one writes 0).
const HIDING_FILL: i32 = 0xFF;

/// One write to the mask buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaskOp {
    /// Type 3: every pixel shown (`0`).
    FillShow,
    /// Type 4: every pixel hidden (`0xFF`).
    FillHide,
    /// Types 5 (`hide == false`) and 6 (`hide == true`): an image drawn into the mask. Type 5's
    /// dark pixels show (`0`), type 6's bright pixels hide (`0xFF`); the others leave the buffer
    /// as it is.
    Write {
        /// The image file, its value codes expanded.
        file: String,
        /// Screen x of its top-left (or of its center), at least `-9998`.
        x: i32,
        /// Screen y of its top-left (or of its center).
        y: i32,
        /// `(x, y)` is the image's center (`int_args[6] == 1`).
        center: bool,
        /// Type 6 (hide) rather than type 5 (show).
        hide: bool,
    },
}

/// The screen mask's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaskState {
    /// The mask screen exists (any fill or write made it): the flagged draws are clipped by it.
    pub active: bool,
    /// The writes since the last reset (type 0), oldest first, over a buffer that starts all
    /// shown.
    pub ops: Vec<MaskOp>,
    /// The map is clipped (types 9 / 10).
    pub map_mask: bool,
}

impl MaskState {
    /// Type 0's mask reset: the buffer all shown again, the writes forgotten; the mask stays
    /// active if it was.
    pub fn reset(&mut self) {
        self.ops.clear();
    }

    /// Records `op` and makes the mask active.
    pub fn push(&mut self, op: MaskOp) {
        self.active = true;
        // A fill covers every write before it.
        if matches!(op, MaskOp::FillShow | MaskOp::FillHide) {
            self.ops.clear();
        }
        self.ops.push(op);
    }

    /// The history as a Game.exe save lists it: none without a mask screen, else a fill (the
    /// showing one the screen started from, unless the first write fills it) and every image by
    /// its top-left. `size` measures an image for a centered write; one it cannot measure is
    /// left out, as the renderer draws nothing for it.
    #[must_use]
    pub fn records(&self, size: impl Fn(&str) -> Option<(u32, u32)>) -> Vec<MaskRecord> {
        if !self.active {
            return Vec::new();
        }
        let started = !matches!(self.ops.first(), Some(MaskOp::FillShow | MaskOp::FillHide));
        let mut records = Vec::new();
        if started {
            records.push(MaskRecord::Fill { hide: false });
        }
        records.extend(self.ops.iter().filter_map(|op| match op {
            MaskOp::FillShow => Some(MaskRecord::Fill { hide: false }),
            MaskOp::FillHide => Some(MaskRecord::Fill { hide: true }),
            MaskOp::Write {
                file,
                x,
                y,
                center,
                hide,
            } => {
                let (left, top) = if *center {
                    let (width, height) = size(file)?;
                    let half = |n: u32| i32::try_from(n / 2).unwrap_or(i32::MAX);
                    (
                        x.saturating_sub(half(width)).max(LEAST_LEFT),
                        y.saturating_sub(half(height)),
                    )
                } else {
                    (*x, *y)
                };
                Some(MaskRecord::Draw {
                    file: file.clone(),
                    x: left,
                    y: top,
                    hide: *hide,
                })
            }
        }));
        records
    }

    /// Replays a saved history in place of the writes held, as Game.exe does on a load: the
    /// mask screen exists when there is a record. The map's flag, which no save holds, stays.
    pub fn replay(&mut self, records: &[MaskRecord]) {
        self.active = false;
        self.ops.clear();
        for record in records {
            self.push(match record {
                MaskRecord::Fill { hide: false } => MaskOp::FillShow,
                MaskRecord::Fill { hide: true } => MaskOp::FillHide,
                MaskRecord::Draw { file, x, y, hide } => MaskOp::Write {
                    file: file.clone(),
                    x: *x,
                    y: *y,
                    center: false,
                    hide: *hide,
                },
            });
        }
    }

    /// Whether a draw whose mask flag is `flag` is clipped by the mask.
    #[must_use]
    pub const fn clips(&self, flag: bool) -> bool {
        self.active && flag
    }
}

/// One write of the mask history as a Game.exe save lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaskRecord {
    /// The whole buffer filled.
    Fill {
        /// Filled hidden rather than shown.
        hide: bool,
    },
    /// An image drawn into the buffer by its top-left.
    Draw {
        /// The image file.
        file: String,
        /// Its left.
        x: i32,
        /// Its top.
        y: i32,
        /// A hiding write (type 6) rather than a showing one (type 5).
        hide: bool,
    },
}

impl MaskRecord {
    /// The record of the stream's list `entry`; `None` for values Game.exe does not write
    /// (a replay of them draws nothing).
    #[must_use]
    pub fn from_entry(entry: &ListEntry, encoding: WolfEncoding) -> Option<Self> {
        match entry.words {
            [FILL_MARK, _, 0] => Some(Self::Fill { hide: false }),
            [FILL_MARK, _, HIDING_FILL] => Some(Self::Fill { hide: true }),
            [FILL_MARK, ..] => None,
            [x, y, kind @ (0 | 1)] => Some(Self::Draw {
                file: entry.name.text(encoding),
                x,
                y,
                hide: kind == 1,
            }),
            _ => None,
        }
    }

    /// The record as the stream's list holds it.
    #[must_use]
    pub fn to_entry(&self, encoding: WolfEncoding) -> ListEntry {
        let (name, words) = match self {
            Self::Fill { hide } => {
                let byte = if *hide { HIDING_FILL } else { 0 };
                ("", [FILL_MARK, -1, byte])
            }
            Self::Draw { file, x, y, hide } => (file.as_str(), [*x, *y, i32::from(*hide)]),
        };
        ListEntry {
            name: RawText::from_text(name, encoding),
            words,
        }
    }
}

/// The screen mask as a save carries it: the history, and the pictures and characters whose
/// mask flag is on. The map's flag is in no save.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedMask {
    /// The history, empty without a mask screen.
    pub records: Vec<MaskRecord>,
    /// The IDs of the flagged pictures.
    pub pictures: BTreeSet<i32>,
    /// The IDs of the flagged characters: the followers `-7..=-3`, the hero `-2`, map events.
    pub characters: BTreeSet<i32>,
}

/// Types 7 / 8: the mask flag of the characters whose IDs are in `lo..=hi` set to `on`: the
/// followers `-7..=-3`, the hero `-2`, the event running (`-1`, `this_event`) and the map events
/// from `0`. Applied by the [`crate::EventRunner`], which holds the characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterMaskRequest {
    /// The lowest ID.
    pub lo: i32,
    /// The highest ID.
    pub hi: i32,
    /// The map event that ran the command, if a map event did.
    pub this_event: Option<i32>,
    /// The flag set.
    pub on: bool,
}

impl CharacterMaskRequest {
    /// Whether character `id` (`-7..=-2`, or a map event's ID) is covered.
    #[must_use]
    pub fn covers(&self, id: i32) -> bool {
        let range = self.lo..=self.hi;
        range.contains(&id) || (id >= 0 && range.contains(&-1) && self.this_event == Some(id))
    }

    /// Applies the request to the `flagged` IDs, among the characters `ids`.
    pub fn apply_to(&self, flagged: &mut BTreeSet<i32>, ids: impl Iterator<Item = i32>) {
        for id in ids.filter(|&id| self.covers(id)) {
            if self.on {
                flagged.insert(id);
            } else {
                flagged.remove(&id);
            }
        }
    }
}

crate::savestate::codec::persist_enum!(MaskOp {
    0 => FillShow {},
    1 => FillHide {},
    2 => Write { file, x, y, center, hide },
});
crate::savestate::codec::persist_struct!(MaskState {
    active,
    ops,
    map_mask
});
crate::savestate::codec::persist_struct!(CharacterMaskRequest {
    lo,
    hi,
    this_event,
    on
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_forget_earlier_writes_and_reset_keeps_active() {
        let mut mask = MaskState::default();
        assert!(!mask.clips(true));
        mask.push(MaskOp::Write {
            file: "a.png".into(),
            x: 0,
            y: 0,
            center: false,
            hide: true,
        });
        mask.push(MaskOp::FillHide);
        assert_eq!(mask.ops, vec![MaskOp::FillHide]);
        assert!(mask.clips(true) && !mask.clips(false));
        mask.reset();
        assert!(mask.active && mask.ops.is_empty());
    }

    #[test]
    fn character_request_covers_this_event_through_minus_one() {
        let request = CharacterMaskRequest {
            lo: -2,
            hi: -1,
            this_event: Some(7),
            on: true,
        };
        assert!(request.covers(-2) && request.covers(7));
        assert!(!request.covers(-3) && !request.covers(6));
        let events = CharacterMaskRequest {
            lo: 0,
            hi: 5,
            this_event: Some(7),
            on: true,
        };
        assert!(events.covers(5) && !events.covers(7));
    }

    fn write(file: &str, x: i32, y: i32, center: bool) -> MaskOp {
        MaskOp::Write {
            file: file.into(),
            x,
            y,
            center,
            hide: true,
        }
    }

    fn draw(file: &str, x: i32, y: i32) -> MaskRecord {
        MaskRecord::Draw {
            file: file.into(),
            x,
            y,
            hide: true,
        }
    }

    #[test]
    fn a_saved_history_starts_with_a_fill_and_places_images_by_their_top_left() {
        let size = |file: &str| (file != "gone.png").then_some((101, 40));
        let mut mask = MaskState::default();
        assert!(mask.records(size).is_empty(), "no mask screen");
        mask.push(write("a.png", 190, 250, true));
        mask.push(write("gone.png", 5, 5, true));
        mask.push(write("gone.png", 6, 7, false));
        // The halves are cut toward zero; only the left is held to -9998, after centring.
        mask.push(write("a.png", -9990, -9990, true));
        let show = MaskRecord::Fill { hide: false };
        assert_eq!(
            mask.records(size),
            vec![
                show.clone(),
                draw("a.png", 140, 230),
                draw("gone.png", 6, 7),
                draw("a.png", -9998, -10010),
            ]
        );
        mask.push(MaskOp::FillHide);
        assert_eq!(mask.records(size), vec![MaskRecord::Fill { hide: true }]);
        mask.reset();
        assert_eq!(mask.records(size), vec![show], "a reset screen is still on");
    }

    #[test]
    fn a_record_is_the_streams_name_and_three_words() {
        let records = [
            (MaskRecord::Fill { hide: false }, "", [-9999, -1, 0]),
            (MaskRecord::Fill { hide: true }, "", [-9999, -1, 0xFF]),
            (draw("m.png", -3, 8), "m.png", [-3, 8, 1]),
        ];
        for (record, name, words) in records {
            let entry = record.to_entry(WolfEncoding::ShiftJis);
            assert_eq!(entry.name.text(WolfEncoding::ShiftJis), name);
            assert_eq!(entry.words, words);
            assert_eq!(
                MaskRecord::from_entry(&entry, WolfEncoding::ShiftJis),
                Some(record)
            );
        }
        // Values Game.exe does not write: a replay of them draws nothing.
        for words in [[-9999, -1, 7], [0, 0, 2]] {
            let entry = ListEntry {
                name: RawText::from_text("m.png", WolfEncoding::ShiftJis),
                words,
            };
            assert_eq!(MaskRecord::from_entry(&entry, WolfEncoding::ShiftJis), None);
        }
    }

    #[test]
    fn a_pending_character_request_applies_to_the_ids_it_covers() {
        let mut flagged = BTreeSet::from([-3, 4]);
        let request = |lo, hi, on| CharacterMaskRequest {
            lo,
            hi,
            this_event: None,
            on,
        };
        request(-2, 4, false).apply_to(&mut flagged, [-3, -2, 4].into_iter());
        assert_eq!(flagged, BTreeSet::from([-3]));
        request(-2, -2, true).apply_to(&mut flagged, [-3, -2, 4].into_iter());
        assert_eq!(flagged, BTreeSet::from([-3, -2]));
    }
}
