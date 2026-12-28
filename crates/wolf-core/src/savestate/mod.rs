//! Savestates (`.ewstate`): the whole running state of the simulation, taken between two ticks
//! and put back so the game goes on exactly as it would have.
//!
//! A savestate is not a game save. A save ([`crate::save`]) holds what Game.exe's own save
//! holds and starts the game over from it; a savestate holds everything the next tick reads:
//! the interpreters in the middle of their command lists (call stack, open loops, a message
//! half typed, a choice open, a wait counting down), every character in the middle of its
//! step and route, the pictures in the middle of their moves and effects, the random
//! generator's state, the databases as the commands left them and the key state the next
//! press edge is measured against.
//!
//! # Layout
//!
//! All integers are little-endian.
//!
//! | Bytes | Field |
//! |-------|-------|
//! | 8 | [`MAGIC`], `EWSTATE\0` |
//! | 2 | format version, [`FORMAT_VERSION`] |
//! | 2 | flags, 0 |
//! | 4 + n | [`StateMeta`], its length then its body |
//! | ... | sections: `tag: u16`, `len: u32`, `len` bytes of body |
//!
//! The core's sections have the tags of [`tags`]; a host adds its own from
//! [`tags::HOST_FIRST`] up. A reader skips a tag it does not know, and a section must be read
//! to its end, so a corrupt or truncated state is an error and never a panic.
//!
//! # Interpreter frames
//!
//! A frame of a running interpreter is saved as the [`FrameSource`] its commands came from
//! (a common event, or a page of a map event) and its place in them, not as the commands. A
//! restore asks a [`FrameResolver`] for the command list again, so a state stays small and
//! is bound to the game's own data.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use wolf_parsers::map::WolfMapEvent;

use crate::command_list::CommandList;
use crate::event::EventRunner;
pub use crate::interpreter::FrameSource;
use crate::player::Player;

pub mod codec;
mod foreign;
pub(crate) mod world;

#[cfg(test)]
mod tests;

pub use codec::{Persist, PersistInPlace, Reader, Writer};

/// The first bytes of a savestate.
pub const MAGIC: &[u8; 8] = b"EWSTATE\0";

/// The format version this build writes and reads.
pub const FORMAT_VERSION: u16 = 3;

/// The first format version whose interpreter frames keep the map they were entered on.
pub(crate) const ENTRY_MAP_STATE_VERSION: u16 = 2;

/// The first format version whose open choice prompts keep their font codes and the updates
/// left before they read input.
pub(crate) const CHOICE_STYLE_STATE_VERSION: u16 = 3;

/// The tags of the sections of a savestate.
pub mod tags {
    /// The random generator, the variables and the common events' self variables.
    pub const VARIABLES: u16 = 1;
    /// The three databases as the commands left them, the XY arrays and the dynamic types.
    pub const DATABASES: u16 = 2;
    /// The hero, the followers, the map events and the party.
    pub const CHARACTERS: u16 = 3;
    /// The main, parallel common and parallel map interpreters, and the requests they queued.
    pub const INTERPRETERS: u16 = 4;
    /// The pictures and the screen's effects.
    pub const VISUALS: u16 = 5;
    /// The music and sounds playing, and the key state.
    pub const AUDIO_INPUT: u16 = 6;
    /// The screen mask and the mask flags of the pictures and the characters. Optional: a
    /// state without it (written before masks were modelled) has every flag off.
    pub const MASKS: u16 = 7;
    /// The shadows of the hero and the followers. Optional: a state without it has the
    /// boot shadows (the hero's 0, every follower taking the hero's).
    pub const SHADOWS: u16 = 8;
    /// The image filters of the shown pictures. Optional: a state without it has none.
    pub const PICTURE_FILTERS: u16 = 9;
    /// The movement history of the hero, the followers and the map events. Optional: a state
    /// without it has none, as if every character had stood still.
    pub const MOTION_HISTORY: u16 = 10;
    /// The overlay character sheets (command 290 type 51) of the hero, the followers and the
    /// map events. Optional: a state without it has none.
    pub const OVERLAYS: u16 = 11;
    /// Command 105's request still waiting for the main event's message window. Optional and
    /// empty: a state without it has no request.
    pub const MESSAGE_CLOSE: u16 = 12;
    /// Which followers and map events slide past a blocked diagonal. Optional: a state
    /// without it has none.
    pub const DIAGONAL_SLIDES: u16 = 13;
    /// The message or question left open by a parallel event that has stopped: the parallel
    /// common events', then the parallel map events'. Optional: a state without it has none.
    pub const LEFT_WINDOW: u16 = 14;
    /// The first tag a host may use for its own sections.
    pub const HOST_FIRST: u16 = 0x100;
}

/// Why a savestate cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// The bytes do not start with [`MAGIC`].
    InvalidMagic,
    /// The state was written in a format version this build does not read.
    UnsupportedVersion(u16),
    /// The bytes end before the state does.
    Truncated,
    /// A value does not hold what its place says it holds.
    Corrupt(&'static str),
    /// The command list of an interpreter frame cannot be found in the game's data.
    MissingFrame(FrameSource),
    /// The state was taken in another game.
    GameMismatch {
        /// The title of the game running.
        expected: String,
        /// The title the state was taken in.
        found: String,
    },
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => f.write_str("not a savestate (bad magic)"),
            Self::UnsupportedVersion(version) => {
                write!(f, "savestate format version {version} is not supported")
            }
            Self::Truncated => f.write_str("the savestate is cut short"),
            Self::Corrupt(what) => write!(f, "the savestate is corrupt: {what}"),
            Self::MissingFrame(source) => {
                write!(f, "the commands of a running event are missing: {source:?}")
            }
            Self::GameMismatch { expected, found } => write!(
                f,
                "the savestate was taken in {found:?}, not in {expected:?}"
            ),
        }
    }
}

impl std::error::Error for StateError {}

/// Finds the command list an interpreter frame ran, for a restore.
pub trait FrameResolver {
    /// The commands of `source`, or `None` when the game has no such event or page.
    fn resolve(&mut self, source: FrameSource) -> Option<Arc<CommandList>>;
}

impl<F: FnMut(FrameSource) -> Option<Arc<CommandList>>> FrameResolver for F {
    fn resolve(&mut self, source: FrameSource) -> Option<Arc<CommandList>> {
        self(source)
    }
}

/// What a savestate says about itself, readable without decoding the rest
/// ([`StateMeta::peek`]): the game it was taken in and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StateMeta {
    /// The game's title (`Game.dat`), empty when unknown.
    pub game_title: String,
    /// The editor version `Game.dat` was written by ([`crate::SystemInfo::adjusted_version`]).
    pub adjusted_version: i32,
    /// `Game.dat`'s footer byte ([`crate::SystemInfo::footer_byte`]).
    pub footer_byte: u8,
    /// The host's tick count when the state was taken.
    pub tick_count: u64,
    /// The autotile animation frame.
    pub autotile_frame: u32,
    /// The play time in milliseconds.
    pub play_time_ms: u64,
    /// The map shown.
    pub map_id: u32,
    /// The hero's tile.
    pub hero_tile: (i32, i32),
}

codec::persist_struct!(StateMeta {
    game_title,
    adjusted_version,
    footer_byte,
    tick_count,
    autotile_frame,
    play_time_ms,
    map_id,
    hero_tile,
});

impl StateMeta {
    /// Reads the meta of the savestate `bytes` without decoding its sections.
    ///
    /// # Errors
    ///
    /// The bytes are not a savestate of a version this build reads, or end within the meta.
    pub fn peek(bytes: &[u8]) -> Result<Self, StateError> {
        let mut r = Reader::new(bytes);
        read_header(&mut r).map(|(_, meta)| meta)
    }
}

/// Checks the magic and version and reads the version and the meta.
fn read_header(r: &mut Reader<'_>) -> Result<(u16, StateMeta), StateError> {
    if r.take(MAGIC.len()).map_err(|_| StateError::InvalidMagic)? != MAGIC {
        return Err(StateError::InvalidMagic);
    }
    let version = r.u16()?;
    if !(1..=FORMAT_VERSION).contains(&version) {
        return Err(StateError::UnsupportedVersion(version));
    }
    let _flags = r.u16()?;
    let len = r.count()?;
    let mut meta = Reader::new(r.take(len)?);
    let parsed = StateMeta::load(&mut meta)?;
    meta.finish()?;
    Ok((version, parsed))
}

/// A savestate being written: the header and meta, then the core's and the host's sections.
#[derive(Debug)]
pub struct StateBuilder {
    out: Writer,
}

impl StateBuilder {
    /// Starts a state described by `meta`.
    pub fn new(meta: &StateMeta) -> Self {
        let mut out = Writer::new();
        out.raw(MAGIC);
        out.u16(FORMAT_VERSION);
        out.u16(0);
        let mut body = Writer::new();
        meta.save(&mut body);
        let body = body.into_bytes();
        out.count(body.len());
        out.raw(&body);
        Self { out }
    }

    /// Adds the core's sections: everything `runner` and `player` hold that the next tick reads.
    pub fn core(&mut self, runner: &EventRunner, player: &Player) {
        runner.save_state_sections(player, &mut self.out);
    }

    /// Adds a host section with `tag` (from [`tags::HOST_FIRST`] up).
    pub fn section(&mut self, tag: u16, fill: impl FnOnce(&mut Writer)) {
        self.out.section(tag, fill);
    }

    /// The maps whose commands the sections written so far read, by number.
    pub fn maps(&self) -> Vec<u32> {
        self.out.maps().collect()
    }

    /// The finished state.
    pub fn finish(self) -> Vec<u8> {
        self.out.into_bytes()
    }
}

/// A savestate split into its meta and sections, ready to restore.
#[derive(Debug)]
pub struct StateFile<'a> {
    /// What the state says about itself.
    pub meta: StateMeta,
    /// The format version the state was written in.
    pub(crate) version: u16,
    sections: BTreeMap<u16, &'a [u8]>,
}

impl<'a> StateFile<'a> {
    /// Splits `bytes` into the meta and the sections.
    ///
    /// # Errors
    ///
    /// The bytes are not a savestate of a version this build reads, are cut short, or repeat
    /// a section.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, StateError> {
        let mut r = Reader::new(bytes);
        let (version, meta) = read_header(&mut r)?;
        let mut sections = BTreeMap::new();
        while r.remaining() > 0 {
            let tag = r.u16()?;
            let len = usize::try_from(r.u32()?).map_err(|_| StateError::Truncated)?;
            if sections.insert(tag, r.take(len)?).is_some() {
                return Err(StateError::Corrupt("a section is repeated"));
            }
        }
        Ok(Self {
            meta,
            version,
            sections,
        })
    }

    /// The body of section `tag`, if the state has one.
    pub fn section(&self, tag: u16) -> Option<&'a [u8]> {
        self.sections.get(&tag).copied()
    }

    /// The body of section `tag`, which the state must have.
    pub(crate) fn required(&self, tag: u16) -> Result<&'a [u8], StateError> {
        self.section(tag)
            .ok_or(StateError::Corrupt("a core section is missing"))
    }

    /// Puts the core's sections back into `runner` and `player`. `events` are the events of the
    /// map the state was taken on ([`StateMeta::map_id`]), loaded by the host; `resolver` gives
    /// the command lists of the interpreters' frames.
    ///
    /// Nothing changes unless the whole state reads: the restore runs on copies, which replace
    /// `runner` and `player` at the end.
    ///
    /// # Errors
    ///
    /// A section is missing, cut short or corrupt, or a frame's commands cannot be found.
    pub fn restore_core(
        &self,
        runner: &mut EventRunner,
        player: &mut Player,
        events: &[WolfMapEvent],
        resolver: &mut dyn FrameResolver,
    ) -> Result<(), StateError> {
        let mut new_runner = runner.clone();
        let mut new_player = player.clone();
        new_runner.load_state_sections(self, &mut new_player, events, resolver)?;
        *runner = new_runner;
        *player = new_player;
        Ok(())
    }
}

/// [`read_section`] for a section holding interpreter frames, read as format `version` wrote
/// them.
pub(crate) fn read_frame_section<T>(
    body: &[u8],
    version: u16,
    resolver: &mut dyn FrameResolver,
    read: impl FnOnce(&mut Reader<'_>) -> Result<T, StateError>,
) -> Result<T, StateError> {
    let mut r = Reader::with_resolver(body, resolver);
    r.set_version(version);
    let value = read(&mut r)?;
    r.finish()?;
    Ok(value)
}

/// Reads a whole section with `read`, which must consume it to the end.
pub(crate) fn read_section<T>(
    body: &[u8],
    resolver: Option<&mut dyn FrameResolver>,
    read: impl FnOnce(&mut Reader<'_>) -> Result<T, StateError>,
) -> Result<T, StateError> {
    let mut r = match resolver {
        Some(resolver) => Reader::with_resolver(body, resolver),
        None => Reader::new(body),
    };
    let value = read(&mut r)?;
    r.finish()?;
    Ok(value)
}
