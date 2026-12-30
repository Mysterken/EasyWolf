//! Tier 1 binary deserializers for WOLF RPG Editor data formats.
//!
//! This is the first crate of the pipeline: `wolf-parsers` -> `wolf-core` (event VM, variables,
//! collision, saves) -> `wolf-render` / `wolf-host` -> the frontends. It turns the bytes of the
//! game's files into plain, owned Rust values and nothing more; it holds no game state and does
//! no rendering. Every length field in a file is bounded before it allocates, so a corrupt or
//! hostile file yields a [`ParserError`] rather than an abort.
//!
//! # Modules
//!
//! - [`map`] - `Map*.mps` maps, their tile grid, events and event pages.
//! - [`map_tree`] - `MapTree.dat`, the editor's map hierarchy.
//! - [`command`] - the event command bytecode shared by maps and common events.
//! - [`common_event`] - `CommonEvent.dat`.
//! - [`database`] - the `.project` / `.dat` database pairs, merged into a [`WolfDatabase`].
//! - [`tileset`] - `TileSetData.dat`, tile graphics, tags and passability.
//! - [`game_dat`] - `Game.dat`, the engine configuration.
//! - [`save_cipher`] - the native `.sav` container.
//! - [`text`] - length-prefixed strings in Shift-JIS or UTF-8 ([`WolfString`], [`WolfEncoding`]).
//! - [`protection`] - recognition of the editor's Pro protection, which is refused.
//! - [`wolfx`] - keyless wrapped fonts (`.ttf.wolfx`, ...), unwrapped in memory for the font loader.
//! - [`pe_icon`] - the icon of a Windows executable.
//! - [`pe_version`] - the file version of a Windows executable.
//! - [`error`] - [`ParserError`] and [`ParserResult`].
//!
//! Archives are read with [`WolfArchive`], in memory only.

// The parsers read untrusted files: no `unsafe` block, ever (the workspace level is `deny`, this
// one cannot be switched off with an `allow`).
#![forbid(unsafe_code)]
// Every public item of the library is documented; test code and `test-support` fixtures are outside
// the guard.
#![cfg_attr(not(any(test, feature = "test-support")), deny(missing_docs))]
// The strict lints are cleared in the library code (`just lint-strict` reports 0): a new unwrap,
// unchecked index, plain arithmetic on data, `as` cast or very long function fails the normal clippy.
// A site that is sound by construction takes `#[allow(clippy::lint, reason = "...")]` on the smallest
// scope. Test code and the `test-support` fixtures are outside the guard.
#![cfg_attr(
    not(any(test, feature = "test-support")),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays,
        clippy::dbg_macro,
        clippy::todo,
        clippy::unimplemented,
        clippy::print_stdout,
        clippy::print_stderr
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

mod bounded;
mod byte_source;
pub mod command;
pub mod common_event;
pub mod database;
pub mod error;
pub mod game_dat;
mod legacy_cipher;
pub mod map;
pub mod map_tree;
pub mod pe_icon;
pub mod pe_version;
pub mod protection;
pub mod save_cipher;
pub mod text;
pub mod tileset;
mod wolf_archive;
pub mod wolfx;

pub use byte_source::ByteSource;
pub use command::{EventCommand, MovementRoute, RouteCommand};
pub use common_event::{
    CommonEvent, CommonEventReturnValue, CommonEventTrigger, WolfCommonEventData,
};
pub use database::{
    DbDataEntry, DbFieldSchema, DbRawDataRow, DbType, DbTypeDat, DbValue, DbValueIndex,
    WolfDatabase, WolfDatabaseDat, WolfDatabaseProject,
};
pub use error::{ParserError, ParserResult};
pub use game_dat::WolfGameDat;
pub use map::WolfMap;
pub use map_tree::{MapTree, MapTreeNode};
pub use pe_icon::{extract_pe_icon, extract_pe_icon_from};
pub use pe_version::{ExeVersion, read_exe_version};
pub use text::{WolfEncoding, WolfString, decode_utf8, encoded_len, read_wolf_bytes};
pub use tileset::{WolfTileSet, WolfTileSetData};
pub use wolf_archive::{
    ArchiveKeyConfig, KeyConfigError, LegacySeedSet, WolfArchive, WolfArchiveError,
    probe_archive_version_label, probe_archive_version_label_with_config,
};
pub use wolfx::{WolfxFontError, unwrap_wolfx_font};
