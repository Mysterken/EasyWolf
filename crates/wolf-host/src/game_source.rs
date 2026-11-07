// crates/wolf-host/src/game_source.rs
//! Files that can be listed and opened one by one: the shape the importers, the `.zip`, `.7z` and
//! `.rar` readers and the in-memory sideloader share. It knows no file system, so it compiles for
//! the browser too; [`crate::import`] re-exports both types.

use std::io::{self, Read};

/// One file of a source: its place in the picked folder and its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// `/` separated, relative to the picked folder.
    pub path: String,
    /// The size the provider reports; 0 when it does not.
    pub size: u64,
}

/// Files that can be listed and opened one by one.
pub trait GameSource: Sync {
    /// The files of the source, in a fixed order that [`GameSource::open`]
    /// indexes. A source may stop listing after [`crate::import::MAX_ENTRIES`] + 1 entries.
    ///
    /// # Errors
    ///
    /// The source cannot be read; the message is for the player.
    fn list(&self) -> Result<Vec<SourceEntry>, String>;

    /// The content of entry `index` of the listing, read from the start.
    ///
    /// # Errors
    ///
    /// The file cannot be opened.
    fn open(&self, index: usize) -> io::Result<Box<dyn Read>>;
}
