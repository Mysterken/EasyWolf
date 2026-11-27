// crates/wolf-core/src/screen_mask.rs
//! The screen mask (command 290, target 3, types `0..=10`): a screen-sized buffer of one byte
//! per pixel (`0` shows what is drawn, `0xFF` hides it), written by fills and by mask images,
//! and read by the pictures, the characters and the map whose mask flag is on.
//!
//! The core records the writes in order ([`MaskState::ops`]); the renderer rasterizes them into
//! the buffer (Game.exe draws them into its mask screen as they come, and records them too).
//! Confirmed in Game.exe `v3.691` (the handler's target 3 branch).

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

    /// Whether a draw whose mask flag is `flag` is clipped by the mask.
    #[must_use]
    pub const fn clips(&self, flag: bool) -> bool {
        self.active && flag
    }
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
}
