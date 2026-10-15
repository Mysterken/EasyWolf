//! `EasyWolf` host core: the game runner every platform front end drives.
//!
//! [`EngineHost`] ticks the event VM, follows map transfers and loads the
//! images it needs, then composites each frame into a
//! [`wolf_render::FrameBuffer`]. It reads the game's `Data` folder through
//! [`GameFiles`], so the desktop serves it from disk and the browser from
//! memory; windows, audio devices and key events stay with each front end.

pub mod assets;
pub mod engine;
pub mod files;
pub mod text_entry;

pub use assets::{AssetLoader, LoadedGame, MapAssets};
pub use engine::{EngineHost, TransferError, WarningSink};
pub use files::{GameFiles, MemoryFiles};
pub use text_entry::{EntryKey, TextEntry};
