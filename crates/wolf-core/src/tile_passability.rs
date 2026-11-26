//! The live passability flags of the map's tileset, which command 240
//! (`ChangeTilePassability`) rewrites and restores.
//!
//! Game.exe keeps two buffers per map: the live flags that movement and the
//! tile priority builder read, and a baseline copy of the tileset's flags that
//! command 240's reset restores. Both are filled when a map loads and when
//! command 241 changes the tileset. [`TilePassability`] holds both; the
//! [`crate::EventRunner`] lets the tick's collision see the live flags at once
//! and the host copies them into the tileset it draws with.

use crate::collision::BASE_TILE_SLOT_OFFSET;
use crate::compat::CompatProfile;

/// `int_args[0]` of command 240 that restores every slot to the baseline.
pub const RESET_ALL: i32 = -1_000_000;
/// From this `int_args[0]` the target is a variable reference, not a chip.
const VARIABLE_REFERENCE: i32 = 1_000_000;
/// Autotile slots of a v2.0x tileset (the blank one and 15 more).
const V2_AUTOTILE_SLOTS: usize = 16;
/// The base tile whose chip number is the first of the base tiles.
const FIRST_BASE_CHIP: i32 = 8;
/// The chip numbers of the autotiles 8..: `-11` is slot 8, `-18` slot 15.
const LOWER_AUTOTILE_CHIPS: std::ops::RangeInclusive<i32> = -18..=-11;
/// The chip numbers of the autotiles 16..: `-19` is slot 16, `-34` slot 31.
const UPPER_AUTOTILE_CHIPS: std::ops::RangeInclusive<i32> = -34..=-19;
/// Distance in slots from a chip number's negation to its autotile slot.
const AUTOTILE_CHIP_BIAS: usize = 3;

/// The tileset's passability flags as the map has them now, and as they were
/// when the tileset loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilePassability {
    /// The tileset's flags as loaded; command 240's reset copies them back.
    baseline: Vec<u32>,
    /// The flags movement and the tile priorities read.
    live: Vec<u32>,
    /// Autotile slots of the tileset, the blank one included: 16 for the 15
    /// files of a v2 title, 32 for 31 (32 where the tileset names none).
    autotile_slots: usize,
    /// The game's era capabilities, for the variable slots of old projects
    /// ([`CompatProfile::shift_v2_tile_passability_slots`]).
    compat: CompatProfile,
    /// A command changed the live flags since the host last took them.
    changed: bool,
}

impl Default for TilePassability {
    fn default() -> Self {
        Self {
            baseline: Vec::new(),
            live: Vec::new(),
            autotile_slots: BASE_TILE_SLOT_OFFSET,
            compat: CompatProfile::latest(),
            changed: false,
        }
    }
}

impl TilePassability {
    /// Takes `flags`, the flags of a tileset that just loaded (a map's, or the
    /// one of command 241), as both the live flags and the baseline.
    /// `autotile_files` is the length of the tileset's autotile file list,
    /// which stays unpadded where the flags are aligned to 32 autotile slots.
    pub fn rebase(&mut self, flags: &[u32], autotile_files: usize) {
        self.baseline.clear();
        self.baseline.extend_from_slice(flags);
        self.live.clone_from(&self.baseline);
        self.autotile_slots = match autotile_files {
            0 => BASE_TILE_SLOT_OFFSET,
            files => files.saturating_add(1),
        };
        self.changed = false;
    }

    /// Whether the flags held are not those of a tileset of `slots` flags, so
    /// the tileset has to be [`Self::rebase`]d.
    pub fn needs_rebase(&self, slots: usize) -> bool {
        self.live.len() != slots
    }

    /// Sets the era capabilities of `Game.dat`.
    pub fn set_compat(&mut self, compat: CompatProfile) {
        self.compat = compat;
    }

    /// The flags movement and the tile priorities read now.
    pub fn live(&self) -> &[u32] {
        &self.live
    }

    /// The live flags if a command changed them since the last call, which
    /// the host copies into the tileset it draws with.
    pub fn take_changed(&mut self) -> Option<&[u32]> {
        std::mem::take(&mut self.changed).then_some(self.live.as_slice())
    }

    /// Runs command 240 with its `raw_target` and `raw_flags` (`int_args[0]`
    /// and `int_args[1]` as the command holds them) and `target`, the
    /// first's value after variable references are resolved.
    ///
    /// [`RESET_ALL`] restores every slot to the baseline. Otherwise the
    /// slot `target` names takes `raw_flags` as a bit mask, never resolved as
    /// a variable. A target that names no slot of the tileset changes nothing.
    pub fn change(&mut self, raw_target: i32, target: i32, raw_flags: i32) {
        if raw_target == RESET_ALL {
            self.live.clone_from(&self.baseline);
            self.changed = true;
            return;
        }
        let slot = if raw_target >= VARIABLE_REFERENCE {
            self.variable_slot(target)
        } else {
            self.chip_slot(target)
        };
        if let Some(flags) = slot.and_then(|slot| self.live.get_mut(slot)) {
            *flags = raw_flags.cast_unsigned();
            self.changed = true;
        }
    }

    /// The slot of the flags, which start base tiles at
    /// [`BASE_TILE_SLOT_OFFSET`], that the editor's chip number `chip` names:
    /// autotiles 0..=7 are `0..=7`, `-11..=-18` are 8..=15, `-19..=-34` 16..=31
    /// (a tileset of 31 autotile files only), and base tile `n` is chip
    /// `n + 8`. `None` for any other chip.
    fn chip_slot(&self, chip: i32) -> Option<usize> {
        let autotile = |chip: i32| {
            usize::try_from(chip.unsigned_abs())
                .ok()?
                .checked_sub(AUTOTILE_CHIP_BIAS)
        };
        match chip {
            0..FIRST_BASE_CHIP => usize::try_from(chip).ok(),
            chip if LOWER_AUTOTILE_CHIPS.contains(&chip) => autotile(chip),
            chip if UPPER_AUTOTILE_CHIPS.contains(&chip)
                && self.autotile_slots > V2_AUTOTILE_SLOTS =>
            {
                autotile(chip)
            }
            FIRST_BASE_CHIP.. => usize::try_from(chip.saturating_sub(FIRST_BASE_CHIP))
                .ok()?
                .checked_add(BASE_TILE_SLOT_OFFSET),
            _ => None,
        }
    }

    /// The slot of the flags that the slot number `slot` a variable held names:
    /// the number counts a v2 tileset's 16 autotile slots, then base tiles,
    /// so base tiles are moved to start at [`BASE_TILE_SLOT_OFFSET`]. `None`
    /// for a negative number.
    fn variable_slot(&self, slot: i32) -> Option<usize> {
        let slot = usize::try_from(slot).ok()?;
        if self.autotile_slots < BASE_TILE_SLOT_OFFSET {
            if slot >= self.autotile_slots {
                slot.checked_add(BASE_TILE_SLOT_OFFSET.saturating_sub(self.autotile_slots))
            } else {
                Some(slot)
            }
        } else if self.compat.shift_v2_tile_passability_slots && slot >= V2_AUTOTILE_SLOTS {
            slot.checked_add(V2_AUTOTILE_SLOTS)
        } else {
            Some(slot)
        }
    }
}

// The era gates stay the host's (set from `Game.dat` at boot).
crate::savestate::codec::persist_in_place!(TilePassability {
    baseline,
    live,
    autotile_slots,
    changed
} keep { compat });

#[cfg(test)]
mod tests {
    use super::*;

    /// Flags numbered by slot, 40 of them, of a tileset of `files` autotile
    /// files.
    fn rebased(files: usize) -> TilePassability {
        let mut passability = TilePassability::default();
        let flags: Vec<u32> = (0..40).collect();
        passability.rebase(&flags, files);
        passability
    }

    /// The slots whose flags differ from the slot number after `change`s.
    fn changed_slots(passability: &TilePassability) -> Vec<usize> {
        passability
            .live()
            .iter()
            .enumerate()
            .filter(|&(slot, &flags)| usize::try_from(flags) != Ok(slot))
            .map(|(slot, _)| slot)
            .collect()
    }

    #[test]
    fn a_literal_autotile_writes_its_slot_with_the_raw_flags() {
        let mut passability = rebased(15);
        passability.change(1, 1, 16);
        assert_eq!(passability.live()[1], 0x10);
        assert_eq!(changed_slots(&passability), [1]);
        assert_eq!(passability.take_changed().map(<[u32]>::len), Some(40));
        assert!(passability.take_changed().is_none());
    }

    #[test]
    fn literal_chips_name_the_slots_of_an_aligned_tileset() {
        let mut passability = rebased(15);
        // Base tile 0 is chip 8, and starts at slot 32 whatever the file count.
        passability.change(8, 8, 99);
        passability.change(-11, -11, 98);
        passability.change(-18, -18, 97);
        assert_eq!(passability.live()[BASE_TILE_SLOT_OFFSET], 99);
        assert_eq!(passability.live()[8], 98);
        assert_eq!(passability.live()[15], 97);
        assert_eq!(changed_slots(&passability), [8, 15, 32]);
        // The upper autotiles do not exist on 15 files; the gap stays as it was.
        for chip in [-19, -34, -10, -1, -35] {
            passability.change(chip, chip, 55);
        }
        assert_eq!(changed_slots(&passability), [8, 15, 32]);
    }

    #[test]
    fn the_upper_autotiles_exist_on_a_tileset_of_31_files() {
        let mut passability = rebased(31);
        passability.change(-19, -19, 70);
        passability.change(-34, -34, 71);
        assert_eq!(passability.live()[16], 70);
        assert_eq!(passability.live()[31], 71);
        passability.change(-35, -35, 72);
        assert_eq!(changed_slots(&passability), [16, 31]);
    }

    #[test]
    fn a_variable_target_moves_base_slots_past_the_gap_of_a_v2_tileset() {
        let mut passability = rebased(15);
        // The variable held 3: an autotile, as it is.
        passability.change(1_000_000, 3, 5);
        // 16 is base tile 0 of a v2 tileset: slot 32 here.
        passability.change(1_000_000, 16, 6);
        passability.change(1_000_005, 20, 7);
        assert_eq!(passability.live()[3], 5);
        assert_eq!(passability.live()[32], 6);
        assert_eq!(passability.live()[36], 7);
        passability.change(1_000_000, -1, 8);
        assert_eq!(changed_slots(&passability), [3, 32, 36]);
    }

    #[test]
    fn a_variable_target_on_31_files_shifts_only_for_an_old_project() {
        let mut passability = rebased(31);
        passability.change(1_000_000, 16, 1);
        assert_eq!(passability.live()[16], 1);
        passability.set_compat(CompatProfile::v224());
        passability.change(1_000_000, 16, 2);
        passability.change(1_000_000, 8, 3);
        assert_eq!(passability.live()[32], 2);
        assert_eq!(passability.live()[8], 3);
    }

    #[test]
    fn the_flags_are_raw_even_where_they_look_like_a_variable() {
        let mut passability = rebased(15);
        passability.change(0, 0, 1_000_001);
        assert_eq!(passability.live()[0], 1_000_001);
    }

    #[test]
    fn the_reset_restores_the_baseline_and_a_rebase_replaces_both() {
        let mut passability = rebased(15);
        passability.change(1, 1, 16);
        passability.change(-1_000_000, -1_000_000, 0);
        assert!(changed_slots(&passability).is_empty());
        assert!(passability.take_changed().is_some());
        passability.change(2, 2, 0x10);
        passability.rebase(&[7; 40], 15);
        assert_eq!(passability.live(), [7; 40]);
        passability.change(-1_000_000, -1_000_000, 0);
        assert_eq!(passability.live(), [7; 40]);
    }

    #[test]
    fn a_target_beyond_the_flags_or_before_a_rebase_changes_nothing() {
        let mut passability = rebased(15);
        passability.change(1_000_000, 500, 1);
        passability.change(1_000_000, i32::MAX, 1);
        passability.change(i32::MAX, i32::MAX, 1);
        assert!(changed_slots(&passability).is_empty());
        assert!(passability.take_changed().is_none());
        let mut empty = TilePassability::default();
        empty.change(1, 1, 1);
        assert!(empty.live().is_empty());
        assert!(empty.needs_rebase(40));
    }
}
