// crates/wolf-core/src/compat.rs
//! The editor-era capability table.
//!
//! Games built by older WOLF RPG Editor versions expect older `Game.exe` behaviour. Each of those
//! historical differences is one `bool` of [`CompatProfile`], derived once from the `Game.dat`
//! adjusted version and footer byte ([`CompatProfile::from_adjusted_version`], called by
//! [`crate::SystemInfo::from_game_dat`]) and read by the subsystems that carry the quirk. No other
//! module compares a raw adjusted version against a threshold, so every gate lives in this file.

use crate::system_info::{
    CHOICE_KEY_INPUT_VERSION, CHOICE_MARGIN_VERSION, ERASE_HALTS_ROUTE_VERSION,
    FIND_PATH_LOOP_VERSION, LATEST_ADJUSTED_VERSION, V2_GAME_DAT_FOOTER, V230_GAME_DAT_FOOTER,
};

/// The adjusted version below which the v2 tile passability slots are shifted
/// ([`CompatProfile::shift_v2_tile_passability_slots`]).
pub const SLOT_SHIFT_VERSION: i32 = 230;

/// The adjusted version from which a 0-frame Erase resets a slot's effects
/// ([`CompatProfile::erase_resets_effects`]).
pub const ERASE_RESETS_EFFECTS_VERSION: i32 = 330;

/// The adjusted version from which a picture move neither reads the link
/// nor drops it ([`CompatProfile::picture_move_preserves_link`]).
pub const PRESERVE_MOVE_LINK_VERSION: i32 = 330;

/// The adjusted version (`Game.dat` version `0x16c`) from which command 124's picture mouse hover
/// leaves the right and bottom edges out ([`CompatProfile::picture_hover_excludes_far_edges`]).
pub const PICTURE_HOVER_EXCLUSIVE_VERSION: i32 = 364;

/// The adjusted version (Ver 3.40) from which command 250's read of a `-3` name that is missing
/// writes `-1` to a number variable ([`CompatProfile::missing_name_reads_minus_one`]).
pub const MISSING_NAME_READ_VERSION: i32 = 340;

/// The adjusted version (Ver 3.40) from which command 124 reads `-1` from a picture slot a
/// 0-frame Erase emptied ([`CompatProfile::erased_picture_reads_minus_one`]).
pub const ERASED_PICTURE_READS_MINUS_ONE_VERSION: i32 = 340;

/// Which historical `Game.exe` behaviours a game's data expects.
///
/// Most fields are `true` for the newer behaviour; the three that name a legacy quirk
/// ([`Self::shift_v2_tile_passability_slots`], [`Self::basic_keys_follow_key_input`] and
/// [`Self::message_showing_is_sampled`]) are `true` for old data. [`Self::default`] is
/// [`Self::latest`]: every gate open, no legacy workaround active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a capability table: one independent confirmed gate per field"
)]
pub struct CompatProfile {
    /// Command 173 (Erase Event) also stops the erased event's forced route
    /// (Ver 3.692, [`ERASE_HALTS_ROUTE_VERSION`]; below it the route plays on).
    pub erase_halts_move_route: bool,
    /// A 0-frame picture Erase resets the slot's effects
    /// ([`ERASE_RESETS_EFFECTS_VERSION`]); below it the effects are kept for a Show of the same
    /// ID in the same frame.
    pub erase_resets_effects: bool,
    /// A picture move neither reads the link nor drops it
    /// ([`PRESERVE_MOVE_LINK_VERSION`]).
    pub picture_move_preserves_link: bool,
    /// Command 124's picture mouse hover leaves a picture's right and bottom edges out
    /// ([`PICTURE_HOVER_EXCLUSIVE_VERSION`]); below it they are on the picture.
    pub picture_hover_excludes_far_edges: bool,
    /// `FIND_PATH_DIR` without a loop key follows the map's loop (Ver 3.730,
    /// [`FIND_PATH_LOOP_VERSION`]); below it the plan never loops.
    pub find_path_defaults_to_map_loop: bool,
    /// The tileset's passability flags of command 240 sit in the v2 slot order
    /// (adjusted version below [`SLOT_SHIFT_VERSION`]).
    pub shift_v2_tile_passability_slots: bool,
    /// The choice window has margins (system variables 26 / 27): adjusted version from
    /// [`CHOICE_MARGIN_VERSION`] and a footer other than [`V2_GAME_DAT_FOOTER`]; the negation
    /// of the legacy choice window ([`crate::SystemInfo::legacy_choice_window`]).
    pub choice_margins_enabled: bool,
    /// The choice window lets through only the keys command 126 leaves enabled
    /// ([`CHOICE_KEY_INPUT_VERSION`]); below it every key moves and answers it.
    pub choice_reads_key_input: bool,
    /// The confirm, cancel and sub keys follow command 126's "Key Input" table at the source, for
    /// every reader (legacy data).
    pub basic_keys_follow_key_input: bool,
    /// The message window writes system variable 12 from its open flag as sampled at the start
    /// of its update (legacy data).
    pub message_showing_is_sampled: bool,
    /// Command 250's read of a `-3` (`DB_NAME`) index by a name no row, field or type has writes
    /// `-1` to a number variable ([`MISSING_NAME_READ_VERSION`]); below it the variable is left.
    pub missing_name_reads_minus_one: bool,
    /// Command 124 reads `-1` from a picture slot a 0-frame Erase emptied
    /// ([`ERASED_PICTURE_READS_MINUS_ONE_VERSION`]); below it the slot keeps its last geometry and
    /// the read returns it (the "in use" and mouse hover fields still read 0).
    pub erased_picture_reads_minus_one: bool,
}

impl CompatProfile {
    /// The profile of data adjusted to `adjusted_version` with the `Game.dat` footer byte
    /// `footer_byte`: the single source of truth for every gate.
    ///
    /// `adjusted_version` is the word [`crate::SystemInfo::adjusted_version`] holds, "Latest"
    /// already normalized for the pre-2.20 footers.
    pub const fn from_adjusted_version(adjusted_version: i32, footer_byte: u8) -> Self {
        let legacy_choice_window =
            footer_byte == V2_GAME_DAT_FOOTER || adjusted_version < CHOICE_MARGIN_VERSION;
        Self {
            erase_halts_move_route: adjusted_version >= ERASE_HALTS_ROUTE_VERSION,
            erase_resets_effects: adjusted_version >= ERASE_RESETS_EFFECTS_VERSION,
            picture_move_preserves_link: adjusted_version >= PRESERVE_MOVE_LINK_VERSION,
            picture_hover_excludes_far_edges: adjusted_version >= PICTURE_HOVER_EXCLUSIVE_VERSION,
            find_path_defaults_to_map_loop: adjusted_version >= FIND_PATH_LOOP_VERSION,
            shift_v2_tile_passability_slots: adjusted_version < SLOT_SHIFT_VERSION,
            choice_margins_enabled: !legacy_choice_window,
            choice_reads_key_input: adjusted_version >= CHOICE_KEY_INPUT_VERSION,
            basic_keys_follow_key_input: legacy_choice_window,
            message_showing_is_sampled: legacy_choice_window,
            missing_name_reads_minus_one: adjusted_version >= MISSING_NAME_READ_VERSION,
            erased_picture_reads_minus_one: adjusted_version
                >= ERASED_PICTURE_READS_MINUS_ONE_VERSION,
        }
    }

    /// "Latest" data (adjusted version [`LATEST_ADJUSTED_VERSION`], the v2.20+ footer): every gate
    /// open, no legacy workaround.
    pub const fn latest() -> Self {
        Self::from_adjusted_version(LATEST_ADJUSTED_VERSION, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 2.00 game: the 2.0x footer, adjusted version 200.
    pub const fn v200() -> Self {
        Self::from_adjusted_version(200, V2_GAME_DAT_FOOTER)
    }

    /// A Ver 2.24 game: adjusted version 224.
    pub const fn v224() -> Self {
        Self::from_adjusted_version(224, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.00 game: adjusted version 300.
    pub const fn v300() -> Self {
        Self::from_adjusted_version(300, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.30 game: adjusted version 330.
    pub const fn v330() -> Self {
        Self::from_adjusted_version(330, V230_GAME_DAT_FOOTER)
    }

    /// A Ver 3.69 game: adjusted version 369.
    pub const fn v369() -> Self {
        Self::from_adjusted_version(369, V230_GAME_DAT_FOOTER)
    }

    /// True if the data is below version 2.30 or has the 2.0x footer: the legacy choice window
    /// ([`crate::SystemInfo::legacy_choice_window`]).
    pub const fn legacy_choice_window(&self) -> bool {
        !self.choice_margins_enabled
    }
}

impl Default for CompatProfile {
    /// [`Self::latest`].
    fn default() -> Self {
        Self::latest()
    }
}

#[cfg(test)]
mod tests;
