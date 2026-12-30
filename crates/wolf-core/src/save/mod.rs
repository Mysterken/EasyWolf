//! Save files: the game saved and loaded by command 220, one variable read
//! from a save by command 221 and written into one by command 222
//!
//! Game.exe names a save file from a slot and a path (`"%s%.2i.sav"`,
//! [`save_file_name`]) and keeps its whole state in it. The engine
//! keeps a [`SaveData`] snapshot instead, in
//! its own format ([`SaveData::to_bytes`]), wrapped in Game.exe's v2
//! container (20-byte header, 3-pass cipher, checksum). Game.exe's own saves
//! Open as a [`NativeSave`]: the variable store behind the title and
//! version record is decoded ([`NativeSave::parse_variables`]), 221 reads
//! from it and 222 rewrites it in place, so `System.sav` stays Game.exe's.
//! The other state records are kept as stored. The host stores the bytes
//! ([`SaveFiles`]); without one, every save file is missing.
//!
//! - 221 reads a number or a string from a save:
//!   0 or `""` when the file is missing, the slot is negative, or the
//!   variable is a self variable.
//! - 222 writes one into a save that exists, and
//!   refuses the same variables; a missing file is not created.
//! - System variable 24 "\[RO] Save Data Read Check (1:Success)":
//!   Game.exe keeps the saves it reads in a cache, one game state per file.
//!   Loading a file sets that state's variable 24 to 0, then
//!   to 1 once the file reads; writing one (for
//!   220 and 222) sets it to 1. So 221 reads 1 from any save
//!   that loads and 0 from a missing one (as Game.exe reads 0 for
//!   anything that does not load), which is how the Sample Game's save
//!   screen (CE 94 lines 259..263) shows "No Data". Reading a save does
//!   not change the running game's variable 24; loading one (220) brings
//!   the save's 1 along.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::rc::Rc;
use std::sync::OnceLock;

use wolf_parsers::pe_version::ExeVersion;
use wolf_parsers::save_cipher::{
    NativeSaveCipher, RECORD_DELIMITER, SaveCipherError, SaveHeaderRecord, V3Mode,
};
use wolf_parsers::text::{WolfEncoding, WolfString, decode_shift_jis};
use wolf_parsers::{DbRawDataRow, DbTypeDat, DbValueIndex, MovementRoute, WolfMap};

use crate::audio::bgm_pitch_percent;
use crate::collision::NO_TILE;
use crate::contact::HalfPoint;
use crate::map_info::FollowerPlace;
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::native_patch::{PatchRefusal, PatchReport};
use crate::native_stream::{
    BgsChannelState, CdbRow, Character, FORCED_FLAG_AT, MOVE_SPEED_AT, NativeStream, Picture,
    ROUTE_INDEX_AT, RawText, StateReader, SystemPart,
};
use crate::party::{PARTY_SLOTS, Party};
use crate::picture::{
    Anchor, BlendMode, Corners, PictureLook, PictureSource, PictureTraits, RestoredPicture,
};
use crate::save_pictures;
use crate::screen::{MapZoom, ScreenTone};
use crate::text_codes::expand;
use crate::var_table::VarTable;
use crate::variables::DEFAULT_SCREEN;
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, DbRef, EventScope, SELF_VARIABLE_COUNT,
    VarRef, VariableStore,
};

mod slots;
mod tiles;
pub use self::tiles::*;
mod native;
use self::native::*;
mod vars_patch;
use self::vars_patch::*;
mod native_state;
pub(crate) use self::native_state::V200_MAGIC;
pub use self::native_state::*;
mod ewsave;
use self::ewsave::*;
mod memory;
mod scratch;
pub use self::memory::*;

/// System variable 24, "\[RO] Save Data Read Check (1:Success)".
pub const SYSTEM_SAVE_READ_CHECK: u32 = 24;

/// System variable 25, "Current Save (0+)": the slot the running game was
/// loaded from (set by command 220's load).
pub const SYSTEM_CURRENT_SAVE: u32 = 25;

/// System variable 29, the play time in seconds (`Editor.Lang.SystemValue.txt`).
pub const SYSTEM_PLAY_TIME: u32 = 29;

/// The frames a second of the system block's play counter: its word reads 3622 in the save the slot
/// list shows as 0:01, whose common event splits system variable 29 into `n / 3600` hours and `n %
/// 3600 / 60` minutes. Inferred from the five saves we have, not confirmed in Game.exe.
pub(crate) const PLAY_FRAMES_PER_SECOND: i32 = 60;

/// The file 221 / 222 / 220 use when no file name is given: slot `n` is
/// `Save/SaveData<nn>.sav`.
pub const DEFAULT_SAVE_PATH: &str = "Save/SaveData";

/// The file of what a game keeps across its saves.
const SYSTEM_SAVE_FILE: &str = "Save/System.sav";

/// The save files the host keeps, as bytes.
pub trait SaveFiles {
    /// The bytes of `file`; `None` when there is no such file.
    fn read(&self, file: &str) -> Option<Vec<u8>>;
    /// Replaces `file` with `bytes`, creating it; false when it cannot.
    fn write(&self, file: &str, bytes: &[u8]) -> bool;
    /// The files directly inside the folder `dir` (`"Save"`), named as
    /// [`Self::read`] takes them; empty for a host that cannot list.
    fn list(&self, _dir: &str) -> Vec<SaveFileInfo> {
        Vec::new()
    }
}

/// A file [`SaveFiles::list`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFileInfo {
    /// The name [`SaveFiles::read`] takes.
    pub name: String,
    /// When it was last written, in seconds on any clock that only grows;
    /// `None` when the host does not know.
    pub modified: Option<u64>,
}

/// The host's [`SaveFiles`], if it installed one; without one, every save
/// file is missing and nothing is written. It also knows the game's text
/// encoding, which every string of a Game.exe save is in. It holds no game
/// state, so any two compare equal.
#[derive(Clone, Default)]
pub struct Saves {
    files: Option<Rc<dyn SaveFiles>>,
    encoding: WolfEncoding,
    /// The version magic the game's data gives ([`NATIVE_MAGICS`]); `None`
    /// when the host does not know the game, and then no native save is
    /// written.
    native_magic: Option<u16>,
    /// The version magic the game's executable writes
    /// ([`executable_save_magic`]), when its version is known.
    executable_magic: Option<u16>,
    /// The game's title, for the header record of a save written with no
    /// base to copy it from ([`NativeSave::fresh_base`]).
    title: String,
    /// The game's declared bank capacities, for the variable store of a save
    /// written with no base to copy it from ([`NativeSave::fresh_base`]).
    bank_capacities: Option<[usize; 10]>,
    /// The game's logical screen width, for the word a v2.20 save written with no base
    /// starts with ([`NativeStream::with_version_magic_on`]).
    screen_width: i32,
    /// The source of the container's keys, salt and swap bytes.
    entropy: Option<SaveEntropy>,
    /// How many bytes the default source gave.
    drawn: Rc<Cell<u64>>,
    /// What the last write did, for a tool or a test to read.
    last: Rc<RefCell<Option<(SaveWrite, PatchReport)>>>,
    /// The Game.exe saves the readers (commands 221) decoded, by file, so a screen that asks
    /// for many variables of each slot every frame decodes each file once.
    reads: Rc<RefCell<HashMap<String, ReadSave>>>,
}

/// A save file read through [`Saves::int`] / [`Saves::string`]: its bytes (the proof that the
/// file is unchanged) and what they decode to, `None` when they are not a Game.exe save.
struct ReadSave {
    bytes: Vec<u8>,
    encoding: WolfEncoding,
    save: Option<Rc<NativeSave>>,
}

/// The most files whose decoded saves are kept; a game has a few dozen slots.
const READ_CACHE_FILES: usize = 64;

/// A source of random bytes for the container of a native save.
pub type SaveEntropy = Rc<dyn Fn() -> u8>;

/// The version magic the engine writes when the game's executable is not known and there is
/// no save to take it from: by the length of the settings in its `Game.dat` (the byte at
/// offset 10 of the file), the **lowest** magic known to ship with data of that length, so
/// that no build of the data refuses the save as one of a newer build
///:
///
/// | settings | magic | builds the data ships with |
/// |---|---|---|
/// | `0x14` | `0x7B` | early v2.00 |
/// | `0x15` | `0x7D` | v2.00 to v2.10 |
/// | `0x16` | `0x80` | v2.20 to v2.24z |
/// | `0x20` | `0x9E` | v3 remakes (no build of this length seen) |
/// | `0x23` | `0x8A` | v3.05 to v3.396 |
/// | `0x26` | `0x99` | v3.599 to v3.651 |
/// | `0x29` | `0x9E` | v3.69 |
/// | `0x2b` | `0x9E` | v3.707 to v3.736 |
///
/// A `Game.dat` cannot tell the builds of one length apart; the executable can
/// ([`executable_save_magic`]). A length outside the table is deduced
/// (`crate::system_info::deduce_native_save_magic`).
pub const NATIVE_MAGICS: [(usize, u16); 8] = [
    (0x14, 0x7B),
    (0x15, 0x7D),
    (0x16, 0x80),
    (0x20, 0x9E),
    (0x23, 0x8A),
    (0x26, 0x99),
    (0x29, 0x9E),
    (0x2b, 0x9E),
];

/// The version magic of the first v3 build (v3.05); a smaller one is a v2 build's.
const FIRST_V3_MAGIC: u16 = 0x8A;

/// The magic each v3 build writes, by the minor of its executable's file version: the first
/// minor of each run of builds that share one.
const EXECUTABLE_MAGICS: [(u16, u16); 13] = [
    (5, 0x8A),
    (113, 0x8B),
    (191, 0x8C),
    (303, 0x8F),
    (311, 0x90),
    (346, 0x91),
    (382, 0x92),
    (599, 0x99),
    (623, 0x9B),
    (651, 0x9C),
    (691, 0x9E),
    (714, 0x9F),
    (733, 0xA0),
];

/// The version magic the v3 `Game.exe` of file version `version` writes into its saves; a
/// build between two read ones gets the older one's, which it accepts. `None` for any other
/// major version (a v2 build, or an executable that is not the game's) and below v3.05.
#[must_use]
pub fn executable_save_magic(version: ExeVersion) -> Option<u16> {
    if version.major != 3 {
        return None;
    }
    EXECUTABLE_MAGICS
        .iter()
        .rev()
        .find(|&&(minor, _)| minor <= version.minor)
        .map(|&(_, magic)| magic)
}

/// Why a save was written as the engine's snapshot and not as a Game.exe
/// save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSkip {
    /// The game's build is not one whose layout is decoded.
    UnknownBuild,
    /// The data is a snapshot of variables, not the state of a running game.
    NoGameState,
    /// No Game.exe save to write over: the game was not loaded from one, and
    /// the save folder holds none.
    NoBase,
    /// The base is a save of another build than the game's.
    Layout,
    /// The base is a save of another map than the game is on.
    Map,
    /// The base's map events are not the live map's.
    Events,
    /// The engine's tiles are not the size of the base's map.
    TileSize,
}

/// What [`Saves::write_save`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveWrite {
    /// A Game.exe save, written over a base of the same map and map events.
    Native,
    /// A Game.exe save whose map record was rebuilt from the engine's map
    /// (tiles, tileset, characters from the event pages): the base was on
    /// another map or had other events.
    NativeRebuilt,
    /// The engine's snapshot, for the reason given.
    Snapshot(NativeSkip),
    /// The host could not write, or the slot is negative.
    Failed,
}

impl Saves {
    /// The saves in `files`, their strings read as Shift-JIS until
    /// [`Self::with_encoding`] says otherwise.
    pub fn new(files: Rc<dyn SaveFiles>) -> Self {
        Self {
            files: Some(files),
            encoding: WolfEncoding::default(),
            native_magic: None,
            executable_magic: None,
            title: String::new(),
            bank_capacities: None,
            screen_width: DEFAULT_SCREEN.0,
            entropy: None,
            drawn: Rc::default(),
            last: Rc::default(),
            reads: Rc::default(),
        }
    }

    /// The same saves, titling a save written with no base to copy the
    /// title from with `title`: the game's title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The same saves, sizing the variable store of a save written with no
    /// base to copy it from with the game's declared bank capacities
    /// (`None`: the build's defaults).
    pub fn with_bank_capacities(mut self, banks: Option<[usize; 10]>) -> Self {
        self.bank_capacities = banks;
        self
    }

    /// The same saves, of a game whose screen is `width` wide.
    #[must_use]
    pub fn with_screen_width(mut self, width: i32) -> Self {
        self.screen_width = width;
        self
    }

    /// The same saves, of a game whose data gives the version magic `magic`
    /// ([`NATIVE_MAGICS`]).
    pub fn with_native_magic(mut self, magic: Option<u16>) -> Self {
        self.native_magic = magic;
        self
    }

    /// The same saves, of a game whose executable writes `magic`
    /// ([`executable_save_magic`]). For a v3 game it decides the magic of
    /// every save written.
    #[must_use]
    pub fn with_executable_magic(mut self, magic: Option<u16>) -> Self {
        self.executable_magic = magic;
        self
    }

    /// The version magic the game's executable writes, if its version is known.
    pub fn executable_magic(&self) -> Option<u16> {
        self.executable_magic
    }

    /// The version magic the game's data gives, if any.
    pub fn native_magic(&self) -> Option<u16> {
        self.native_magic
    }

    /// The same saves, drawing the container's random bytes from `entropy`
    /// instead of the built-in sequence.
    pub fn with_entropy(mut self, entropy: SaveEntropy) -> Self {
        self.entropy = Some(entropy);
        self
    }

    /// The same saves, their strings read and written as `encoding`: the
    /// game's text encoding ([`WolfEncoding::from_is_utf8`]).
    pub fn with_encoding(mut self, encoding: WolfEncoding) -> Self {
        self.encoding = encoding;
        self
    }

    /// The encoding the strings of a Game.exe save are in.
    pub fn encoding(&self) -> WolfEncoding {
        self.encoding
    }

    /// The native save in `bytes`, with the game's text encoding.
    fn native(&self, bytes: &[u8]) -> Result<NativeSave, SaveCipherError> {
        NativeSave::parse(bytes).map(|save| save.with_encoding(self.encoding))
    }

    /// The save of `slot` and `path` ([`save_file_name`]), if the file is
    /// there and holds a save.
    pub fn load(&self, slot: i32, path: &str) -> Option<SaveData> {
        let file = save_file_name(slot, path)?;
        let files = self.files.as_ref()?;
        let bytes = files.read(&file)?;
        let mut data = SaveData::from_bytes(&bytes, self.encoding)?;
        // The pictures the engine kept beside a save that cannot hold them
        // ([`save_pictures`]) are the save's pictures.
        if let Some(kept) = kept_pictures(files.as_ref(), &file, &bytes) {
            data.pictures = Some(kept);
        }
        Some(data)
    }

    /// The files [`Self::load`] of `slot` and `path` reads, as they are now: the save, the
    /// pictures kept beside it, and `Save/System.sav`, which the game reads too.
    pub fn load_files(&self, slot: i32, path: &str) -> Vec<(String, Vec<u8>)> {
        let (Some(files), Some(file)) = (self.files.as_ref(), save_file_name(slot, path)) else {
            return Vec::new();
        };
        let mut names = vec![file.clone(), save_pictures::file_of(&file)];
        if !file.eq_ignore_ascii_case(SYSTEM_SAVE_FILE) {
            names.push(SYSTEM_SAVE_FILE.to_owned());
        }
        names
            .into_iter()
            .filter_map(|name| files.read(&name).map(|bytes| (name, bytes)))
            .collect()
    }

    /// `Save/System.sav` as it is now, which the game reads beside every save.
    pub fn system_files(&self) -> Vec<(String, Vec<u8>)> {
        self.files
            .as_ref()
            .and_then(|files| files.read(SYSTEM_SAVE_FILE))
            .map(|bytes| (SYSTEM_SAVE_FILE.to_owned(), bytes))
            .into_iter()
            .collect()
    }

    /// Number variable `var` of the save of `slot` and `path`. A negative
    /// slot, a missing file, and the self variables of map events
    /// (`1100000+`) and common events (`1600000+`) read as 0. System
    /// variable 24 reads 1 from any save that loads, even one
    /// written before the engine stored it. A Game.exe save answers from
    /// its variable store; a variable it does not hold reads as 0.
    pub fn int(&self, slot: i32, path: &str, var: i32) -> i32 {
        if is_map_self(var) || is_common_self(var) {
            return 0;
        }
        let Ok((bytes, native)) = self.read_native(slot, path) else {
            return 0;
        };
        let system_check = VarRef::decode(var) == VarRef::System(SYSTEM_SAVE_READ_CHECK);
        if let Some(native) = native {
            return if system_check {
                1
            } else {
                native.get_int(var).unwrap_or(0)
            };
        }
        let Some(data) = SaveData::from_bytes(&bytes, self.encoding) else {
            return 0;
        };
        if system_check {
            return 1;
        }
        data.variables.get_int(SAVE_SCOPE, var)
    }

    /// String variable `var` of the save of `slot` and `path`. A negative
    /// slot (Game.exe also shows an error), a missing file, and the common
    /// self variables read as `""`.
    pub fn string(&self, slot: i32, path: &str, var: i32) -> String {
        if is_common_self(var) {
            return String::new();
        }
        let Ok((bytes, native)) = self.read_native(slot, path) else {
            return String::new();
        };
        if let Some(native) = native {
            return native.get_string(var).unwrap_or_default();
        }
        SaveData::from_bytes(&bytes, self.encoding)
            .map_or_else(String::new, |data| data.string(var))
    }

    /// Command 222 with a number: sets variable `var` of the save of `slot`
    /// and `path` to `value`; a missing file is created first. False (nothing
    /// written) for a negative slot, self variables and variables
    /// events cannot write. A Game.exe save is rewritten in place: only the
    /// variable's bytes change.
    pub fn set_int(&self, slot: i32, path: &str, var: i32, value: i32) -> bool {
        if is_map_self(var) || is_common_self(var) {
            return false;
        }
        self.update(
            slot,
            path,
            0,
            |native| native.set_int(var, value),
            |data| data.variables.set_int(SAVE_SCOPE, var, value),
        )
    }

    /// Command 222 with a string: sets string variable `var` of the save.
    pub fn set_string(&self, slot: i32, path: &str, var: i32, value: &str) -> bool {
        if is_map_self(var) || is_common_self(var) {
            return false;
        }
        let strings = match VarRef::decode(var) {
            VarRef::String(n) => to_usize(n).saturating_add(1),
            _ => 0,
        };
        self.update(
            slot,
            path,
            strings,
            |native| native.set_string(var, value),
            |data| data.variables.set_string(var, value),
        )
    }

    /// Applies a change to the save of `slot` and `path` and writes it back:
    /// `native` for a Game.exe save, `engine` for the engine's. A Game.exe
    /// save is first grown to hold `strings` global strings, as a patch
    /// grows the list to the last one set.
    fn update(
        &self,
        slot: i32,
        path: &str,
        strings: usize,
        native: impl FnOnce(&mut NativeSave) -> bool,
        engine: impl FnOnce(&mut SaveData) -> bool,
    ) -> bool {
        let (Some(files), Some(file)) = (self.files.as_ref(), save_file_name(slot, path)) else {
            return false;
        };
        let bytes = match self.read(slot, path) {
            Some(bytes) => bytes,
            // Game.exe starts from a fresh save when it writes to a file that
            // does not exist, and writes that file out. For a build whose
            // layout is decoded, that is a Game.exe save.
            None => {
                if let Some(mut fresh) = self.fresh_native(path) {
                    if let Some(grown) = fresh.with_strings(strings) {
                        fresh = grown;
                    }
                    return native(&mut fresh) && files.write(&file, &fresh.to_bytes());
                }
                let mut fresh = SaveData::default();
                fresh.variables.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
                if !self.save(slot, path, &fresh) {
                    return false;
                }
                let Some(bytes) = self.read(slot, path) else {
                    return false;
                };
                bytes
            }
        };
        let kept = kept_pictures(files.as_ref(), &file, &bytes);
        if let Ok(mut save) = self.native(&bytes) {
            if let Some(stamped) = self.restamped(&save) {
                save = stamped;
            }
            if let Some(grown) = save.with_strings(strings) {
                save = grown;
            }
            if !native(&mut save) {
                return false;
            }
            let rewritten = save.to_bytes();
            if !files.write(&file, &rewritten) {
                return false;
            }
            // The pictures kept beside the save go with it into its new bytes.
            if let Some(kept) = kept {
                files.write(
                    &save_pictures::file_of(&file),
                    &save_pictures::encode(&kept, &rewritten),
                );
            }
            return true;
        }
        let Some(mut data) = SaveData::from_bytes(&bytes, self.encoding) else {
            return false;
        };
        data.pictures = kept;
        engine(&mut data) && self.save(slot, path, &data)
    }
}

/// The pictures the engine kept beside `file`, whose bytes are `bytes`, if there are any
/// written for exactly these bytes ([`save_pictures`]).
fn kept_pictures(files: &dyn SaveFiles, file: &str, bytes: &[u8]) -> Option<Vec<RestoredPicture>> {
    save_pictures::decode(&files.read(&save_pictures::file_of(file))?, bytes)
}

impl fmt::Debug for Saves {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.files.is_some() {
            "Saves(installed)"
        } else {
            "Saves(none)"
        })
    }
}

impl PartialEq for Saves {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Saves {}

/// Self variables are never read or written through a save, so any scope
/// serves for the rest.
const SAVE_SCOPE: EventScope = EventScope {
    map_id: 0,
    event_id: 0,
};

/// The save file Game.exe opens for `slot`: `path` itself for slot 0,
/// `path` and the slot as two digits plus `.sav` above (`"%s%.2i.sav"`);
/// `None` for a negative slot. Game.exe compares the names
/// in lower case.
pub fn save_file_name(slot: i32, path: &str) -> Option<String> {
    match slot {
        ..0 => None,
        0 => Some(path.to_owned()),
        n => Some(format!("{path}{n:02}.sav")),
    }
}

fn is_map_self(var: i32) -> bool {
    (1_100_000..1_200_000).contains(&var)
}

fn is_common_self(var: i32) -> bool {
    (1_600_000..1_700_000).contains(&var)
}

/// How the music of a Game.exe save plays (the system block's volume, pitch and pan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmLevels {
    /// Percent, 100 by default.
    pub volume: i32,
    /// Percent, 100 by default.
    pub pitch: i32,
    /// -255..=255, 0 by default.
    pub pan: i32,
}

/// A background sound playing on one channel when a game was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedBgs {
    /// The sound file, relative to the `Data` directory.
    pub file: String,
    /// Percent, 100 by default.
    pub volume: i32,
    /// Percent, 100 by default.
    pub pitch: i32,
    /// -255..=255, 0 by default.
    pub pan: i32,
    /// The BGS list row it plays from, or `None` for a file named by the game; a Game.exe save
    /// holds it too, and a write puts the row back (a file is stored as -1).
    pub number: Option<i32>,
}

/// What a save holds (the engine's format, not Game.exe's): the variables
/// (normal, string, system, system strings, every map event's self
/// variables), every common event's self variables, the party's sprites,
/// where the hero stands, and the music playing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveData {
    /// The variable banks (normal, string, system and per-event self variables).
    pub variables: VariableStore,
    /// The random generator's state when the game was saved, which a load puts back;
    /// `None` for a save that holds none.
    pub random_state: Option<u32>,
    /// The self variables of every common event.
    pub common_selves: CommonSelves,
    /// The party's sprites.
    pub party: Party,
    /// The ID of the map the hero is on.
    pub map_id: u32,
    /// The hero's tile.
    pub position: (i32, i32),
    /// The hero's facing, numpad 1..9.
    pub direction: u8,
    /// The BGM list row playing, if the music is from the list.
    pub bgm_number: Option<i32>,
    /// The music file playing (system string 33), `""` for none.
    pub bgm_file: String,
    /// The volume, pitch and pan the music plays at, read from a Game.exe save; `None` for an
    /// engine save, whose music plays at 100 %.
    pub bgm_levels: Option<BgmLevels>,
    /// The background sounds playing, by channel; empty for none (and for a save of a build whose
    /// system block does not decode).
    pub bgs: BTreeMap<i32, SavedBgs>,
    /// Where the map events stood and what they showed, by event ID. Kept
    /// from a Game.exe save only (an engine save leaves it empty), and
    /// applied by the host once the map is loaded.
    pub events: Vec<SavedEvent>,
    /// The changeable database as a Game.exe save left it, one record per
    /// type; `None` for an engine save, or a Game.exe save whose tail does
    /// not decode (the load then keeps the engine's own values).
    pub cdb: Option<Vec<DbTypeDat>>,
    /// The pictures a Game.exe save held, which a load puts in place of the
    /// shown ones; `None` as for [`Self::cdb`].
    pub pictures: Option<Vec<RestoredPicture>>,
    /// The screen scroll in quarter pixels, as the stream stores it; `None`
    /// when the engine has no camera to give (a snapshot).
    pub camera: Option<(i32, i32)>,
    /// The color tone and flash a Game.exe save held, which a load puts back
    /// on the screen; `None` for an engine save, or a layout whose system
    /// block does not hold one (the load then keeps the tone showing).
    pub screen_tone: Option<ScreenTone>,
    /// The map zoom (command 290, target 2) a Game.exe save held, which a load puts back; `None`
    /// for an engine save of a layout whose map record holds none (the load then keeps the zoom
    /// showing). It lives in the 11 words of the map record.
    pub map_zoom: Option<MapZoom>,
    /// The screen mask, with the flagged pictures and characters. `None` for a save that
    /// holds none (an engine snapshot, the `0x7D` layout): the running game keeps its own.
    pub mask: Option<crate::screen_mask::SavedMask>,
    /// The map's tiles as the engine shows them (map chip commands change
    /// them). A native write puts them in the stream, `None` leaves the base's; a native load
    /// puts the stream's in the map ([`MapTiles::apply_to`]), `None` when the stream takes them
    /// from the map file.
    pub tiles: Option<MapTiles>,
    /// The chip names and passability flags of the map's tileset, which a native
    /// write onto a base of another map needs; `None` leaves the base's.
    pub tileset: Option<MapTileset>,
    /// The pages of the map's events, from which the characters of a map the
    /// base does not hold are built.
    pub event_pages: MapEventPages,
    /// The Game.exe save this game was loaded from, which a native write
    /// starts from.
    pub native_base: NativeBase,
    /// The capacities the game's system database declares for the ten
    /// variable banks (types 14 to 23), which size the banks of a save
    /// written with no base; `None` when the game gave none.
    pub bank_capacities: Option<[usize; 10]>,
    /// The opacity the hero was saved with, read from a Game.exe save's hero block; `None` for
    /// an engine save, which leaves the hero as she is. A load puts it back, so a hero hidden
    /// by the event that ended in the load (the game over) is seen again.
    pub hero_opacity: Option<u8>,
    /// The move speed the hero was saved with, read from a Game.exe save's hero block and
    /// written to one; `None` for an engine save, which leaves the hero as she is. A load puts it
    /// back, so a hero slowed by the event that ended in the load (a game-over event sets
    /// speed 1 before its game over) walks at the saved speed again.
    pub hero_move_speed: Option<u8>,
    /// The forced route the hero is on: read from a Game.exe save, or the running game's when it
    /// saves. `None` without one, and for an engine save.
    pub hero_route: Option<Box<SavedRoute>>,
    /// The hero's height off the ground, read from a Game.exe save's hero block or taken from
    /// the running game when saving, and written to a Game.exe save; `None` for an engine save,
    /// which leaves the hero as she is.
    pub hero_height: Option<i32>,
    /// The pictures attached to characters (command 290 type 52). Read from a Game.exe save
    /// from version `0x93`; an engine save holds none.
    pub attachments: crate::picture::PictureAttachments,
    /// The hero's exact half-tile position, read from a Game.exe save or taken from the map
    /// when saving; `None` for an engine save, which keeps [`Self::position`]'s tile only. A
    /// hero that walks half tiles stands on an odd one as often as an even one.
    pub hero_half_tile: Option<HalfPoint>,
    /// Where the followers (party slots 1..=5) stood, read from a Game.exe save or taken from
    /// the map when saving; empty for an engine save, whose followers a load puts on the hero.
    pub followers: Vec<FollowerPlace>,
}

/// A Game.exe save kept to be written over. It holds no game state, so any
/// two compare equal (as [`Saves`] do).
#[derive(Debug, Clone, Default)]
pub struct NativeBase(pub Option<Rc<NativeSave>>);

/// A forced route (command 201) a Game.exe save holds a character on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRoute {
    /// The route as it was given, its flags included.
    pub route: MovementRoute,
    /// The index of the command to run next.
    pub index: usize,
}

/// A map event as a Game.exe save left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEvent {
    /// The event's ID on its map.
    pub id: i32,
    /// Where it stood, in half tiles (Game.exe's own unit).
    pub position: (i32, i32),
    /// The character sheet it showed (`CharaChip/…png`), `""` for none.
    pub graphic: String,
    /// Its facing, numpad 1..9; 0 when the save holds no such facing.
    pub direction: u8,
    /// Erased and staying so: Game.exe's erased flag of a kind-0 character, read from a Game.exe save
    /// (a kind-1 event is set up again on load, which clears it). The engine's own saves hold the
    /// flag in [`LiveEvent::erased`].
    pub erased: bool,
    /// What the engine tracks of it beside the above (the page shown, the
    /// options, speeds and opacity a command may have changed); `None` for
    /// an event read from a Game.exe save.
    pub live: Option<LiveEvent>,
    /// The page route's instruction pointer, read from a Game.exe save; `None` for an
    /// engine save, which holds it in [`LiveEvent::route_index`].
    pub route_index: Option<usize>,
    /// The move speed, read from a Game.exe save; `None` for an engine save, which holds
    /// it in [`LiveEvent::move_speed`].
    pub move_speed: Option<u8>,
    /// The height off the ground (in the `0x7D` layout). [`LiveEvent::height`]
    /// wins over it when [`Self::live`] is set.
    pub height: i32,
    /// The map chip the event is drawn with, negative for none: its
    /// [`Self::graphic`] is then not a character sheet. `None` for an engine save.
    pub tile: Option<i32>,
    /// The forced route the event is on, `None` for one on none.
    pub forced_route: Option<SavedRoute>,
}

/// The container a [`NativeSave`] was read from and is written back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeContainer {
    /// v2.x: the LCG keystream over the payload.
    V2,
    /// v3.05 to v3.303: the same keystream behind flag `0x55`.
    V3ThreePass,
    /// v3.311 and later: an LZ4 block under the MT19937 keystream, with the
    /// header bytes the writer chooses.
    V3 {
        /// Header byte 8.
        mode: V3Mode,
        /// The salt byte of the header.
        salt: u8,
        /// The header byte at offset 11.
        byte11: u8,
        /// The header byte at offset 14.
        byte14: u8,
    },
}

/// A Game.exe `.sav`: its title and version record, and the
/// state records after it, kept as stored. `keys` and `container` are what
/// the file was written with, so [`NativeSave::to_bytes`] reproduces its
/// payload (a v3 file's LZ4 block may differ in bytes, not in content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSave {
    /// The title and version record that opens the file.
    pub header: SaveHeaderRecord,
    /// The plaintext after the header record: the 7 state records.
    state: Vec<u8>,
    /// The three payload key bytes the file was written with.
    pub keys: [u8; 3],
    /// The container framing the file was written with.
    pub container: NativeContainer,
    /// How the strings are encoded: the game's text encoding (`Game.dat`'s
    /// `is_utf8`, [`WolfEncoding::from_is_utf8`]), Shift-JIS unless told
    /// otherwise. **Inferred** from the v3 saves, whose strings read as
    /// UTF-8.
    encoding: WolfEncoding,
    /// Where the variable store starts in `state` (§6.1), found on the first
    /// variable query so building or writing a save does not search for it
    /// Edits only touch bytes after it, so it stays valid.
    variable_offset: OnceLock<Result<usize, SaveError>>,
    /// What reading a variable computes from `state`, kept so a save read over and over (a
    /// load screen asks for a dozen variables of each slot every frame) is decoded once.
    /// Dropped by every write that changes `state`.
    memo: ReadMemo,
}

/// Why a Game.exe save's variable store could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    /// No variable store magic in the state records.
    NoVariableRecord,
    /// The variable store is cut short.
    Truncated,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoVariableRecord => "the save holds no variable store",
            Self::Truncated => "the save's variable store is cut short",
        })
    }
}

impl std::error::Error for SaveError {}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod state_tests;
