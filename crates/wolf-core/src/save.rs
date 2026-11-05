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
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::OnceLock;

use wolf_parsers::save_cipher::{
    NativeSaveCipher, RECORD_DELIMITER, SaveCipherError, SaveHeaderRecord,
};
use wolf_parsers::text::{WolfEncoding, WolfString, decode_shift_jis, encode_shift_jis};
use wolf_parsers::{DbRawDataRow, DbTypeDat, DbValueIndex, WolfMap};

use crate::collision::NO_TILE;
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::native_patch::{PatchRefusal, PatchReport};
use crate::native_stream::{
    Character, NativeStream, Picture, ROUTE_INDEX_AT, RawText, StateReader, SystemPart,
};
use crate::party::{PARTY_SLOTS, Party};
use crate::picture::{Corners, PictureLook, PictureSource, RestoredPicture};
use crate::screen::ScreenTone;
use crate::text_codes::expand;
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, DbRef, EventScope, SELF_VARIABLE_COUNT,
    VarRef, VariableStore,
};

/// System variable 24, "\[RO] Save Data Read Check (1:Success)".
pub const SYSTEM_SAVE_READ_CHECK: u32 = 24;

/// System variable 29, the play time in seconds (`Editor.Lang.SystemValue.txt`).
pub const SYSTEM_PLAY_TIME: u32 = 29;

/// The frames a second of the system block's play counter: its word reads 3622 in the save the slot list shows as 0:01, whose
/// common event splits system variable 29 into `n / 3600` hours and
/// `n % 3600 / 60` minutes. Inferred from the five saves we have, not confirmed
/// in Game.exe's reader of the variable.
pub(crate) const PLAY_FRAMES_PER_SECOND: i32 = 60;

/// The file 221 / 222 / 220 use when no file name is given: slot `n` is
/// `Save/SaveData<nn>.sav`.
pub const DEFAULT_SAVE_PATH: &str = "Save/SaveData";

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
    /// The version magic the game's `Game.exe` build writes
    /// ([`NATIVE_MAGICS`]); `None` when the build is not one we decoded, and
    /// then no native save is written.
    native_magic: Option<u16>,
    /// The game's title, for the header record of a save written with no
    /// base to copy it from ([`NativeSave::fresh_base`]).
    title: String,
    /// The source of the container's keys, salt and swap bytes.
    entropy: Option<SaveEntropy>,
    /// How many bytes the default source gave.
    drawn: Rc<Cell<u64>>,
    /// What the last write did, for a tool or a test to read.
    last: Rc<RefCell<Option<(SaveWrite, PatchReport)>>>,
}

/// A source of random bytes for the container of a native save.
pub type SaveEntropy = Rc<dyn Fn() -> u8>;

/// The version magic a `Game.exe` writes, by the length of the settings in
/// its `Game.dat` (the byte at offset 10 of the file), across the WOLF
/// generations:
///
/// | settings | magic | build |
/// |---|---|---|
/// | `0x14` | `0x7B` | early v2.00 |
/// | `0x15` | `0x7D` | v2.00 to v2.10 |
/// | `0x16` | `0x80` | v2.20 to v2.24z |
/// | `0x20` | `0x9E` | v3 remakes |
/// | `0x23` | `0x9E` | v3.3x |
/// | `0x26` | `0x9B` | v3.00 UTF-8 |
/// | `0x29` | `0x9E` | v3.69 |
/// | `0x2b` | `0xA0` | v3.70 to v3.735 |
///
/// A correlation over the builds checked, not a confirmed rule. The one
/// variant sharing a length (`0x9F`, also `0x2b`) is not found by length; a
/// save of it is read ([`StateLayout::from_magic`]) and written back as it
/// was loaded. A length outside the table is deduced
/// (`crate::system_info::deduce_native_save_magic`).
pub const NATIVE_MAGICS: [(usize, u16); 8] = [
    (0x14, 0x7B),
    (0x15, 0x7D),
    (0x16, 0x80),
    (0x20, 0x9E),
    (0x23, 0x9E),
    (0x26, 0x9B),
    (0x29, 0x9E),
    (0x2b, 0xA0),
];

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
            title: String::new(),
            entropy: None,
            drawn: Rc::default(),
            last: Rc::default(),
        }
    }

    /// The same saves, titling a save written with no base to copy the
    /// title from with `title`: the game's title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The same saves, writing Game.exe saves of the build whose version
    /// magic is `magic` ([`NATIVE_MAGICS`]).
    pub fn with_native_magic(mut self, magic: Option<u16>) -> Self {
        self.native_magic = magic;
        self
    }

    /// The version magic Game.exe saves are written with, if any.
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
        SaveData::from_bytes(&self.files.as_ref()?.read(&file)?, self.encoding)
    }

    /// Writes `data` as the save of `slot` and `path`, with system
    /// variable 24 set to 1 as Game.exe's writer sets it; false for a negative slot or when the host cannot write.
    /// A Game.exe save when one can be written ([`Self::write_save`]).
    pub fn save(&self, slot: i32, path: &str, data: &SaveData) -> bool {
        self.write_save(slot, path, data) != SaveWrite::Failed
    }

    /// [`Self::save`], saying what was written. The state is written over a
    /// Game.exe save of the same build, map and map events: the one `data`
    /// was loaded from, else the newest of the save folder. Without one the
    /// snapshot is written.
    pub fn write_save(&self, slot: i32, path: &str, data: &SaveData) -> SaveWrite {
        self.write_save_reported(slot, path, data).0
    }

    /// [`Self::write_save`], with what the native writer lost or guessed
    /// (empty for a snapshot).
    pub fn write_save_reported(
        &self,
        slot: i32,
        path: &str,
        data: &SaveData,
    ) -> (SaveWrite, PatchReport) {
        let result = self.write_reported(slot, path, data);
        *self.last.borrow_mut() = Some(result.clone());
        result
    }

    /// What the last [`Self::write_save`] did, with what it lost or guessed.
    pub fn last_write(&self) -> Option<(SaveWrite, PatchReport)> {
        self.last.borrow().clone()
    }

    fn write_reported(&self, slot: i32, path: &str, data: &SaveData) -> (SaveWrite, PatchReport) {
        let (Some(file), Some(files)) = (save_file_name(slot, path), self.files.as_ref()) else {
            return (SaveWrite::Failed, PatchReport::default());
        };
        let mut data = data.clone();
        data.variables.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
        let (bytes, written, report) = match self.native_bytes(path, &data) {
            Ok((bytes, report)) => {
                let written = if report.rebuilt_map {
                    SaveWrite::NativeRebuilt
                } else {
                    SaveWrite::Native
                };
                (bytes, written, report)
            }
            Err(skip) => (
                data.to_bytes(),
                SaveWrite::Snapshot(skip),
                PatchReport::default(),
            ),
        };
        if files.write(&file, &bytes) {
            (written, report)
        } else {
            (SaveWrite::Failed, report)
        }
    }

    /// The Game.exe save holding `data`, written over a base.
    fn native_bytes(
        &self,
        path: &str,
        data: &SaveData,
    ) -> Result<(Vec<u8>, PatchReport), NativeSkip> {
        let magic = self.native_magic.ok_or(NativeSkip::UnknownBuild)?;
        if data.camera.is_none() {
            return Err(NativeSkip::NoGameState);
        }
        let base = self.base(path, magic, data)?;
        let mut stream = base.native_stream().map_err(|_| NativeSkip::NoBase)?;
        let report = stream
            .patch(data, self.encoding)
            .map_err(|refusal| match refusal {
                PatchRefusal::Map { .. } => NativeSkip::Map,
                PatchRefusal::EventIds => NativeSkip::Events,
                PatchRefusal::TileSize => NativeSkip::TileSize,
            })?;
        let keys = [self.random(), self.random(), self.random()];
        let container = match base.container {
            NativeContainer::V2 => NativeContainer::V2,
            NativeContainer::V3 { .. } => NativeContainer::V3 {
                salt: self.random(),
                byte11: self.random(),
                byte14: self.random(),
            },
        };
        let bytes = NativeSave::new(base.header.clone(), stream.write(), keys)
            .with_container(container)
            .to_bytes();
        Ok((bytes, report))
    }

    /// The Game.exe save to write over: the one the game was loaded from, else
    /// the newest of the save folder that reads; either way one of the game's
    /// build.
    ///
    /// With neither (a game saved for the first time), a running game of a
    /// decoded layout, one that gave its tiles and tileset, gets a fresh
    /// base ([`NativeSave::fresh_base`]); the first patch rebuilds its map.
    fn base(&self, path: &str, magic: u16, data: &SaveData) -> Result<Rc<NativeSave>, NativeSkip> {
        let base = match &data.native_base.0 {
            Some(loaded) => Rc::clone(loaded),
            None => match self.newest_in_folder(path) {
                Some(newest) => newest,
                None => return self.fresh_base(magic, data),
            },
        };
        if base.header.version_magic != magic {
            return Err(NativeSkip::Layout);
        }
        Ok(base)
    }

    /// The base of a game with no save to write over. Without the map's
    /// tiles and tileset the rebuild has nothing to build from, so the save
    /// is the engine's snapshot.
    fn fresh_base(&self, magic: u16, data: &SaveData) -> Result<Rc<NativeSave>, NativeSkip> {
        if data.tiles.is_none() || data.tileset.is_none() {
            return Err(NativeSkip::NoBase);
        }
        let layout = StateLayout::from_magic(magic).ok_or(NativeSkip::NoBase)?;
        let banks = data.bank_capacities.as_ref().map(|banks| banks.as_slice());
        // The header keeps the build's own magic (0x7B, 0x80, 0x9F ...), not
        // the one its layout is written under.
        NativeSave::fresh_base(layout, &self.title, self.encoding, banks)
            .map(|base| base.with_version_magic(magic))
            .map(Rc::new)
            .map_err(|_| NativeSkip::NoBase)
    }

    /// The newest `SaveDataNN.sav` of `path`'s folder that is a Game.exe
    /// save: the latest modification, the highest slot among equals.
    fn newest_in_folder(&self, path: &str) -> Option<Rc<NativeSave>> {
        let files = self.files.as_ref()?;
        let (dir, stem) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
        let stem = stem.to_lowercase();
        let mut found: Vec<_> = files
            .list(dir)
            .into_iter()
            .filter_map(|info| {
                let name = info.name.rsplit(['/', '\\']).next()?.to_lowercase();
                let slot = name.strip_prefix(&stem)?.strip_suffix(".sav")?;
                let slot: u32 = slot.parse().ok().filter(|_| slot.len() >= 2)?;
                Some((info.modified, slot, info.name))
            })
            .collect();
        found.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
        found.into_iter().find_map(|(_, _, name)| {
            let save = NativeSave::parse(&files.read(&name)?).ok()?;
            Some(Rc::new(save.with_encoding(self.encoding)))
        })
    }

    /// A random byte for a container: the injected source's, else the next of
    /// a fixed sequence (any value reads back).
    fn random(&self) -> u8 {
        if let Some(entropy) = &self.entropy {
            return entropy();
        }
        let n = self.drawn.get();
        self.drawn.set(n.wrapping_add(1));
        // SplitMix64 of the count.
        let mut z = n
            .wrapping_add(0x9E37_79B9_7F4A_7C15)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)).to_le_bytes()[0]
    }

    /// The bytes of the save file of `slot` and `path`.
    fn read(&self, slot: i32, path: &str) -> Option<Vec<u8>> {
        self.files.as_ref()?.read(&save_file_name(slot, path)?)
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
        let Some(bytes) = self.read(slot, path) else {
            return 0;
        };
        let system_check = VarRef::decode(var) == VarRef::System(SYSTEM_SAVE_READ_CHECK);
        if let Ok(native) = self.native(&bytes) {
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
        let Some(bytes) = self.read(slot, path) else {
            return String::new();
        };
        if let Ok(native) = self.native(&bytes) {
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
            |native| native.set_int(var, value),
            |data| data.variables.set_int(SAVE_SCOPE, var, value),
        )
    }

    /// Command 222 with a string: sets string variable `var` of the save.
    pub fn set_string(&self, slot: i32, path: &str, var: i32, value: &str) -> bool {
        if is_map_self(var) || is_common_self(var) {
            return false;
        }
        self.update(
            slot,
            path,
            |native| native.set_string(var, value),
            |data| data.variables.set_string(var, value),
        )
    }

    /// Applies a change to the save of `slot` and `path` and writes it back:
    /// `native` for a Game.exe save, `engine` for the engine's.
    fn update(
        &self,
        slot: i32,
        path: &str,
        native: impl FnOnce(&mut NativeSave) -> bool,
        engine: impl FnOnce(&mut SaveData) -> bool,
    ) -> bool {
        let (Some(files), Some(file)) = (self.files.as_ref(), save_file_name(slot, path)) else {
            return false;
        };
        let bytes = match self.read(slot, path) {
            Some(bytes) => bytes,
            // Game.exe starts from a fresh save when it writes to a file that
            // does not exist, and writes that file out.
            None => {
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
        if let Ok(mut save) = self.native(&bytes) {
            return native(&mut save) && files.write(&file, &save.to_bytes());
        }
        let Some(mut data) = SaveData::from_bytes(&bytes, self.encoding) else {
            return false;
        };
        engine(&mut data) && self.save(slot, path, &data)
    }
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

/// How the music of a Game.exe save plays (system block ).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmLevels {
    /// Percent, 100 by default.
    pub volume: i32,
    /// Percent, 100 by default.
    pub pitch: i32,
    /// -255..=255, 0 by default.
    pub pan: i32,
}

/// What a save holds (the engine's format, not Game.exe's): the variables
/// (normal, string, system, system strings, every map event's self
/// variables), every common event's self variables, the party's sprites,
/// where the hero stands, and the music playing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveData {
    pub variables: VariableStore,
    pub common_selves: CommonSelves,
    pub party: Party,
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
}

/// The tileset of a map as the state stream holds it (§B rows 5 and 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTileset {
    /// The base chip file (`MapChip/…png`).
    pub chip: String,
    /// The 31 auto-tile chip files.
    pub autotile_chips: Vec<String>,
    /// The passability flags of each tile slot (`WolfTileSet::passability_flags`):
    /// the "tag table" of the spec holds these, not the tag numbers.
    pub passability: Vec<i32>,
}

/// The tiles of a map in the order of the state stream: layer, then column,
/// then row. The ids are the map file's (the Sample Game's map 1 saved by
/// Game.exe holds the ids of `SampleMapA.mps` unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTiles {
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    pub ids: Vec<i32>,
}

impl MapTiles {
    /// The tiles of a map held layer by layer, row by row (`MapGrid`,
    /// `WolfMap`), in the stream's order; `None` when `tiles` is not a
    /// whole grid of the size, or holds an id a stream cannot (the stream
    /// then keeps its own tiles).
    pub fn from_rows(size: (u32, u32, u32), tiles: &[u32]) -> Option<Self> {
        let (w, h, layers) = (size.0 as usize, size.1 as usize, size.2 as usize);
        if w.checked_mul(h)?.checked_mul(layers)? != tiles.len() {
            return None;
        }
        let ids = (0..layers)
            .flat_map(|layer| (0..w).flat_map(move |x| (0..h).map(move |y| (layer, x, y))))
            .map(|(layer, x, y)| i32::try_from(tiles[(layer * h + y) * w + x]).ok())
            .collect::<Option<Vec<_>>>()?;
        Some(Self { size, ids })
    }

    /// Makes `map` the map this record describes: Game.exe loads the map file first,
    /// then the record overwrites the width, height, layer count and every tile, so the saved
    /// size wins. A saved id the engine cannot hold (below 0) keeps the map file's cell at the
    /// same layer, column and row; a cell the map file has no such place for (a larger saved
    /// map, or a file that omits its grid) is empty. Nothing changes when the record is not a
    /// whole grid of its size.
    pub fn apply_to(&self, map: &mut WolfMap) {
        let (w, h, layers) = (
            self.size.0 as usize,
            self.size.1 as usize,
            self.size.2 as usize,
        );
        if w.checked_mul(h).and_then(|cells| cells.checked_mul(layers)) != Some(self.ids.len()) {
            return;
        }
        let kept = |layer: usize, x: usize, y: usize| {
            let (old_w, old_h) = (map.width as usize, map.height as usize);
            (x < old_w && y < old_h && layer < map.layer_count as usize)
                .then(|| map.tiles.get((layer * old_h + y) * old_w + x).copied())
                .flatten()
                .unwrap_or(NO_TILE)
        };
        // Stream order is layer, column, row; the map's is layer, row, column.
        let mut tiles = vec![NO_TILE; self.ids.len()];
        for (at, &id) in self.ids.iter().enumerate() {
            let (layer, x, y) = (at / (w * h), at % (w * h) / h, at % h);
            tiles[(layer * h + y) * w + x] =
                u32::try_from(id).unwrap_or_else(|_| kept(layer, x, y));
        }
        map.width = self.size.0;
        map.height = self.size.1;
        map.layer_count = self.size.2;
        map.tiles = tiles;
    }
}

/// A Game.exe save kept to be written over. It holds no game state, so any
/// two compare equal (as [`Saves`] do).
#[derive(Debug, Clone, Default)]
pub struct NativeBase(pub Option<Rc<NativeSave>>);

impl PartialEq for NativeBase {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for NativeBase {}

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
    /// Erased and staying so: Game.exe's of a kind-0 character, read from a Game.exe save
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
}

/// The container a [`NativeSave`] was read from and is written back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeContainer {
    /// v2.x: the LCG keystream over the payload.
    V2,
    /// v3.x: an LZ4 block under the MT19937 keystream and the span swap
    /// With the header bytes the writer chooses.
    V3 { salt: u8, byte11: u8, byte14: u8 },
}

/// A Game.exe `.sav`: its title and version record, and the
/// state records after it, kept as stored. `keys` and `container` are what
/// the file was written with, so [`NativeSave::to_bytes`] reproduces its
/// payload (a v3 file's LZ4 block may differ in bytes, not in content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSave {
    pub header: SaveHeaderRecord,
    /// The plaintext after the header record: the 7 state records.
    state: Vec<u8>,
    pub keys: [u8; 3],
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
}

impl NativeSave {
    /// A save holding `state` (the records after the header record). The
    /// variable store is located on first use.
    pub fn new(header: SaveHeaderRecord, state: Vec<u8>, keys: [u8; 3]) -> Self {
        Self {
            header,
            state,
            keys,
            container: NativeContainer::V2,
            encoding: WolfEncoding::ShiftJis,
            variable_offset: OnceLock::new(),
        }
    }

    /// The save of a game that has never been saved, to patch
    /// ([`NativeStream::fresh`]): titled `title` and of `layout`'s build,
    /// in the v3 container every decoded build writes. `custom_banks` are
    /// the game's declared bank capacities, if it gave any.
    ///
    /// # Errors
    ///
    /// [`StateError::UnsupportedVersion`] for a layout without a native
    /// stream.
    pub fn fresh_base(
        layout: StateLayout,
        title: &str,
        encoding: WolfEncoding,
        custom_banks: Option<&[usize]>,
    ) -> Result<Self, StateError> {
        let stream = NativeStream::fresh(layout, encoding, custom_banks)?;
        let header = SaveHeaderRecord {
            title_raw: RawText::from_text(title, encoding).0,
            version_magic: layout.version_magic(),
        };
        Ok(Self::new(header, stream.write(), [0; 3]).with_container(layout.default_container()))
    }

    /// The same save, its header record stamped with `magic`: the build's
    /// own version magic, where it differs from the one its layout is
    /// written under ([`StateLayout::version_magic`]).
    pub fn with_version_magic(mut self, magic: u16) -> Self {
        self.header.version_magic = magic;
        self
    }

    /// The same save, written back as `container`.
    pub fn with_container(mut self, container: NativeContainer) -> Self {
        self.container = container;
        self
    }

    /// The same save, its strings read and written as `encoding`.
    pub fn with_encoding(mut self, encoding: WolfEncoding) -> Self {
        self.encoding = encoding;
        self
    }

    /// The plaintext after the header record.
    pub fn state(&self) -> &[u8] {
        &self.state
    }

    /// Opens `bytes` as a v2 or v3 save: decrypts it, checks the checksum and
    /// the delimiter, and reads the header record. An engine save is not one.
    pub fn parse(bytes: &[u8]) -> Result<Self, SaveCipherError> {
        if bytes.starts_with(MAGIC) {
            return Err(SaveCipherError::InvalidDelimiter {
                found: bytes.first().copied(),
            });
        }
        let v3 = bytes.get(6) == Some(&V3_FLAG);
        let payload = if v3 {
            NativeSaveCipher::decrypt_v3(bytes)?
        } else {
            NativeSaveCipher::decrypt_v2(bytes)?
        };
        let (header, used) = SaveHeaderRecord::parse(&payload)?;
        let state = payload[used..].to_vec();
        Ok(if v3 {
            // decrypt_v3 accepted the 20-byte header, so these exist.
            Self::new(header, state, [bytes[0], bytes[1], bytes[5]]).with_container(
                NativeContainer::V3 {
                    salt: bytes[9],
                    byte11: bytes[11],
                    byte14: bytes[14],
                },
            )
        } else {
            Self::new(header, state, [bytes[0], bytes[3], bytes[9]])
        })
    }

    /// The file: header record and state, encrypted with [`Self::keys`] in
    /// [`Self::container`].
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut payload = vec![RECORD_DELIMITER];
        payload.extend_from_slice(
            &u16::try_from(self.header.title_raw.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        payload.extend_from_slice(&self.header.title_raw);
        payload.extend_from_slice(&self.header.version_magic.to_le_bytes());
        payload.extend_from_slice(&self.state);
        match self.container {
            NativeContainer::V2 => NativeSaveCipher::encrypt_v2(&payload, self.keys),
            NativeContainer::V3 {
                salt,
                byte11,
                byte14,
            } => NativeSaveCipher::encrypt_v3(&payload, self.keys, salt, byte11, byte14),
        }
    }
}

/// Header byte 6 of a v3 container.
const V3_FLAG: u8 = 0x55;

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

/// Where Record 3, the variable store, starts in [`NativeSave::state`] in
/// `System.sav` (offset 4110 of the payload less its 16-byte header record);
/// other saves are searched for it.
const VARIABLE_RECORD_OFFSET: usize = 4094;

/// The bytes before the variable store's first sub-block: a runtime salt that
/// Game.exe writes from `GetTickCount()` and ignores when reading (§6.1).
const VARIABLE_SALT_LEN: usize = 4;

/// Number variable `2_000_000 + n` lives in bank `n / BANK_SIZE`, at index
/// `n % BANK_SIZE`: the stride of Game.exe's variable ids, and so the most
/// numbers a bank can address.
const BANK_SIZE: u32 = 100_000;

/// Ids below `3_000_000` address banks: a v2 store writes ten, a v3 one up to
/// a hundred.
const BANK_COUNT: u32 = 100;

/// The bank count of a v2 store; a v3 one writes [`BANK_COUNT`].
const V2_BANK_COUNT: u32 = 10;

/// Upper bounds on Sub-block 1's counts when searching for a store's start
/// Maps holding self variables, events per map, and self variables
/// per event. No WOLF game comes near them.
const MAX_HEAD_MAPS: u32 = 2_000;
const MAX_HEAD_EVENTS: u32 = 10_000;
const MAX_HEAD_SELF_VARIABLES: usize = 100;

/// The fewest common events a scanned store holds: a game has dozens (the v2
/// game 91, the Sample Game 225, the UTF-8 3.x game 520), while one accidental match
/// inside event bytecode held a single one.
const MIN_STORE_COMMONS: usize = 2;

/// The longest string Game.exe's variable store holds, terminator included.
const MAX_STRING_BYTES: usize = 32_001;

/// The variable store's blocks, located in [`NativeSave::state`] (§6).
struct VariableLayout {
    /// Per bank: the offset of its first number and how many it holds.
    banks: Vec<(usize, usize)>,
    /// Per global string: the offset of its length and its byte length.
    strings: Vec<(usize, usize)>,
    commons: CommonSelves,
    /// The self variables of the events of every map the table holds.
    map_selves: HashMap<(u32, u32), [i32; SELF_VARIABLE_COUNT]>,
}

impl VariableLayout {
    /// Whether the store holds banks and common events, as a store written
    /// by Game.exe does; a run of zero bytes also reads as an empty one.
    fn is_populated(&self) -> bool {
        !self.banks.is_empty() && self.commons.iter().count() >= MIN_STORE_COMMONS
    }
}

impl NativeSave {
    /// The variables Record 3 holds (§6): the global numbers (bank `b`,
    /// index `i` is `V[100_000 * b + i]`), the global strings, and the common
    /// events' self variables (`C[0..5]` numbers, `C[5..10]` strings), and
    /// the self variables of the events of other maps: the table at the head
    /// of the store has one entry per map id, one record per event id, and a
    /// record is the values of that event's self variables 0, 1, 2, .... The map the save
    /// was made on keeps its own in its character records, not here.
    pub fn parse_variables(&self) -> Result<(VariableStore, CommonSelves), SaveError> {
        let layout = self.variable_layout()?;
        let mut variables = VariableStore::new();
        variables.self_vars = layout.map_selves;
        for (b, &(start, len)) in (0u32..).zip(&layout.banks) {
            // `walk_variables` keeps every bank within `BANK_SIZE`.
            for i in 0..u32::try_from(len).unwrap_or(BANK_SIZE) {
                if let Some(value) = self.int_at(start + 4 * i as usize) {
                    variables.globals.insert(b * BANK_SIZE + i, value);
                }
            }
        }
        for (s, &(at, len)) in (0u32..).zip(&layout.strings) {
            variables.strings.insert(s, self.string_at(at + 4, len));
        }
        // The message and choice window variables live in the state stream's
        // system block, not in the variable record. A build whose stream is
        // not decoded keeps the variable record only.
        if let Ok(stream) = self.native_stream() {
            variables.system.extend(stream.system.system_variables());
        }
        Ok((variables, layout.commons))
    }

    /// Number variable `var` (`V[n]`, raw `2000000 + n`) or CDB cell
    /// (`1100000000 + type * 1000000 + row * 100 + field`), if the save holds
    /// it, or the play time (system variable 29, in seconds). User and system
    /// database cells and the other system variables are not saved.
    pub fn get_int(&self, var: i32) -> Option<i32> {
        match VarRef::decode(var) {
            VarRef::Cdb(cell) => return self.native_tail().ok()?.cdb_int(cell),
            VarRef::System(SYSTEM_PLAY_TIME) => {
                return self.native_state().ok()?.play_seconds.map(|s| s.max(0));
            }
            _ => {}
        }
        let at = self.int_offset(var)?;
        self.int_at(at)
    }

    /// String variable `var` (`S[n]`, raw `3000000 + n`) or CDB string cell,
    /// if the save holds it.
    pub fn get_string(&self, var: i32) -> Option<String> {
        let n = match VarRef::decode(var) {
            VarRef::String(n) => n,
            VarRef::Cdb(cell) => return self.native_tail().ok()?.cdb_string(cell),
            _ => return None,
        };
        let layout = self.variable_layout().ok()?;
        let &(at, len) = layout.strings.get(n as usize)?;
        Some(self.string_at(at + 4, len))
    }

    /// Overwrites the four bytes of number variable `var`; false, changing
    /// nothing, when the save does not hold it.
    pub fn set_int(&mut self, var: i32, value: i32) -> bool {
        let Some(at) = self.int_offset(var) else {
            return false;
        };
        let Some(slot) = self.state.get_mut(at..at + 4) else {
            return false;
        };
        slot.copy_from_slice(&value.to_le_bytes());
        true
    }

    /// Replaces string variable `var`; false, changing nothing, when the
    /// save does not hold it or `value` is not a string of the save's encoding of at most
    /// 32000 bytes. The records are not length-framed (§5.2), so a string of
    /// another length moves the records after it.
    pub fn set_string(&mut self, var: i32, value: &str) -> bool {
        let VarRef::String(n) = VarRef::decode(var) else {
            return false;
        };
        let Ok(layout) = self.variable_layout() else {
            return false;
        };
        let Some(&(at, len)) = layout.strings.get(n as usize) else {
            return false;
        };
        let mut bytes = match self.encoding {
            WolfEncoding::ShiftJis => encode_shift_jis(value),
            WolfEncoding::Utf8 => value.as_bytes().to_vec(),
        };
        if self.decode_text(&bytes) != value || bytes.len() >= MAX_STRING_BYTES {
            return false;
        }
        bytes.push(0);
        let Ok(byte_len) = u32::try_from(bytes.len()) else {
            return false;
        };
        let mut record = byte_len.to_le_bytes().to_vec();
        record.extend_from_slice(&bytes);
        self.state.splice(at..at + 4 + len, record);
        true
    }

    /// The offset in [`Self::state`] of the number variable `var`.
    fn int_offset(&self, var: i32) -> Option<usize> {
        let VarRef::Normal(n) = VarRef::decode(var) else {
            return None;
        };
        let layout = self.variable_layout().ok()?;
        let &(start, len) = layout.banks.get((n / BANK_SIZE) as usize)?;
        let i = (n % BANK_SIZE) as usize;
        (i < len).then_some(start + 4 * i)
    }

    fn int_at(&self, at: usize) -> Option<i32> {
        let bytes = self.state.get(at..at + 4)?;
        Some(i32::from_le_bytes(bytes.try_into().ok()?))
    }

    /// The string of `len` bytes at `at`, up to its terminator.
    fn string_at(&self, at: usize, len: usize) -> String {
        let bytes = self.state.get(at..at + len).unwrap_or_default();
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        self.decode_text(&bytes[..end])
    }

    /// `bytes` (without a terminator) as text in the save's encoding.
    fn decode_text(&self, bytes: &[u8]) -> String {
        decode_text(bytes, self.encoding)
    }

    /// The offset of the variable store's first sub-block, after the salt
    /// (§6.1), found on first use.
    fn variable_record(&self) -> Result<usize, SaveError> {
        *self
            .variable_offset
            .get_or_init(|| self.locate_variable_record())
    }

    /// Finds the variable store's first sub-block in [`Self::state`].
    /// `System.sav` (Record 1 holds map -1) has it at a fixed offset, else it
    /// is searched for like any other save's. A
    /// gameplay save of a decoded layout has it right after the system block
    /// and the block's token, where the state stream's walk arrives. Any other
    /// save, whose Records 1 and 2 vary in length, is searched for the first
    /// offset where a whole store reads. A store cut short is
    /// [`SaveError::Truncated`].
    fn locate_variable_record(&self) -> Result<usize, SaveError> {
        let populated = |start: &usize| {
            self.walk_variables(*start)
                .is_some_and(|layout| layout.is_populated())
        };
        if self.int_at(0) == Some(-1) {
            let fixed = VARIABLE_RECORD_OFFSET + VARIABLE_SALT_LEN;
            if populated(&fixed) {
                return Ok(fixed);
            }
            // Another layout (v3 has the store at 4111): search for it.
        }
        if let Some(framed) = self.framed_variable_record() {
            return Ok(framed);
        }
        let mut heads = (0..self.state.len()).filter(|&start| self.has_variable_head(start));
        let first_head = heads.next();
        first_head
            .into_iter()
            .chain(heads)
            .find(populated)
            .ok_or(if first_head.is_some() {
                SaveError::Truncated
            } else {
                SaveError::NoVariableRecord
            })
    }

    /// Where the state stream's walk puts the variable store's first
    /// sub-block (the system block, then the token that is the salt of §6.1),
    /// if the layout is decoded, the walk reaches it and a store reads there.
    fn framed_variable_record(&self) -> Option<usize> {
        let (_, mut reader) = self.state_reader().ok()?;
        let remaining = reader.remaining_at_variable_block().ok()?;
        let start = (self.state.len() - remaining).checked_add(VARIABLE_SALT_LEN)?;
        self.walk_variables(start).map(|_| start)
    }

    /// Whether Sub-block 1 reads from `start` and Sub-block 2 opens with
    /// [`V2_BANK_COUNT`] or [`BANK_COUNT`] banks, the first of at most [`BANK_SIZE`] numbers:
    /// where a store may start, cut short or not.
    fn has_variable_head(&self, start: usize) -> bool {
        let mut input = Reader(self.state.get(start..).unwrap_or_default());
        let head = (|| {
            Self::walk_map_selves(&mut input, |_, _, _| ())?;
            matches!(input.u32()?, V2_BANK_COUNT | BANK_COUNT).then_some(())?;
            (input.u32()? <= BANK_SIZE).then_some(())
        })();
        head.is_some()
    }

    fn variable_layout(&self) -> Result<VariableLayout, SaveError> {
        let start = self.variable_record()?;
        self.walk_variables(start).ok_or(SaveError::Truncated)
    }

    /// Walks the five sub-blocks of §6 from `start`.
    fn walk_variables(&self, start: usize) -> Option<VariableLayout> {
        let mut input = Reader(self.state.get(start..)?);
        let offset = |input: &Reader| self.state.len() - input.0.len();
        // 1: map event self variables, by map id and event id.
        let mut map_selves = HashMap::new();
        Self::walk_map_selves(&mut input, |map, event, values| {
            let mut selves = [0; SELF_VARIABLE_COUNT];
            for (slot, &value) in selves.iter_mut().zip(values) {
                *slot = value;
            }
            map_selves.insert((map, event), selves);
        })?;
        // 2: global numbers, by bank; no more banks than ids address, none
        // longer than its id stride.
        let bank_count = input.u32()?;
        if bank_count > BANK_COUNT {
            return None;
        }
        let mut banks = Vec::new();
        for _ in 0..bank_count {
            let len = usize::try_from(input.u32()?).ok()?;
            if len > BANK_SIZE as usize {
                return None;
            }
            let at = offset(&input);
            input.take(len.checked_mul(4)?)?;
            banks.push((at, len));
        }
        // 3: global strings.
        let mut strings = Vec::new();
        for _ in 0..input.u32()? {
            let at = offset(&input);
            let len = usize::try_from(input.u32()?).ok()?;
            input.take(len)?;
            strings.push((at, len));
        }
        // 4: common event self numbers, 5: their strings.
        let mut commons = CommonSelves::default();
        for id in 0..input.u32()? {
            let cself = commons.get_mut(id);
            for slot in 0..usize::from(input.u8()?) {
                cself.set_int(slot, input.i32()?);
            }
        }
        for id in 0..input.u32()? {
            let cself = commons.get_mut(id);
            for slot in 0..usize::from(input.u8()?) {
                let len = usize::try_from(input.u32()?).ok()?;
                let bytes = input.take(len)?;
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(len);
                cself.set_string(
                    COMMON_SELF_STRINGS.start + slot,
                    &self.decode_text(&bytes[..end]),
                );
            }
        }
        Some(VariableLayout {
            banks,
            strings,
            commons,
            map_selves,
        })
    }

    /// Walks Sub-block 1, the self variables of map events: `u32` maps,
    /// each `u32` events, each `u8` count and that many `i32`. `keep` gets
    /// the map id (the index of the entry), the event id (the index of the
    /// record) and the values of every event that holds any. The counts are
    /// held to what a game can have, so a walk that did not start at a
    /// store ends at once ([`MAX_HEAD_MAPS`], [`MAX_HEAD_EVENTS`],
    /// [`MAX_HEAD_SELF_VARIABLES`]).
    fn walk_map_selves(
        input: &mut Reader<'_>,
        mut keep: impl FnMut(u32, u32, &[i32]),
    ) -> Option<()> {
        let map_count = input.u32()?;
        if map_count > MAX_HEAD_MAPS {
            return None;
        }
        for map in 0..map_count {
            let event_count = input.u32()?;
            if event_count > MAX_HEAD_EVENTS {
                return None;
            }
            for event in 0..event_count {
                let count = usize::from(input.u8()?);
                if count > MAX_HEAD_SELF_VARIABLES {
                    return None;
                }
                let mut values = [0; MAX_HEAD_SELF_VARIABLES];
                for value in &mut values[..count] {
                    *value = input.i32()?;
                }
                if count > 0 {
                    keep(map, event, &values[..count]);
                }
            }
        }
        Some(())
    }
}

/// The layout of a Game.exe state stream. The stream is not self-describing:
/// the header record's version magic picks the layout. Each variant is named
/// for the engine generation whose build writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateLayout {
    /// Version magic `0x7D` (a WOLF 2 build): no header maps, the map events
    /// inside the map record, the party after the variable store, an older,
    /// shorter character record, and no keyed table or list.
    Version200,
    /// Version magic `0x9B` (an early 3.x build with UTF-8 text): no event
    /// tail after a map event, no virtual-getter pair or trailing flag in a
    /// character.
    Version300Utf8,
    /// Version magic `0x9E` (the Sample Game build).
    Version224,
    /// Version magic `0xA0` (the later 3.x build): the system block holds one
    /// more `i32`.
    Version300,
}

/// The version magic of the [`StateLayout::Version200`] layout.
pub(crate) const V200_MAGIC: u16 = 0x7D;

/// The other version magics the [`StateLayout::Version200`] layout is read
/// under: early v2.00 and v2.20 to v2.24z.
const V200_EARLY_MAGIC: u16 = 0x7B;
const V200_LATE_MAGIC: u16 = 0x80;

impl StateLayout {
    /// The layout a header record with `magic` is read with; `None` for any
    /// other build.
    pub fn from_magic(magic: u16) -> Option<Self> {
        match magic {
            V200_EARLY_MAGIC | V200_MAGIC | V200_LATE_MAGIC => Some(Self::Version200),
            0x9B => Some(Self::Version300Utf8),
            0x9E => Some(Self::Version224),
            0x9F | 0xA0 => Some(Self::Version300),
            _ => None,
        }
    }

    /// The container a save of this build is written in: the v2 game (a WOLF 2
    /// build) reads only the 10-byte-header container, with no compression;
    /// every later build reads the LZ4 container.
    pub fn default_container(self) -> NativeContainer {
        match self {
            Self::Version200 => NativeContainer::V2,
            Self::Version300Utf8 | Self::Version224 | Self::Version300 => NativeContainer::V3 {
                salt: 0,
                byte11: 0,
                byte14: 0,
            },
        }
    }

    /// The version magic of the build, as the header record stores it.
    pub fn version_magic(self) -> u16 {
        match self {
            Self::Version200 => V200_MAGIC,
            Self::Version300Utf8 => 0x9B,
            Self::Version224 => 0x9E,
            Self::Version300 => 0xA0,
        }
    }

    /// Whether characters hold the two virtual-getter `i32` and the trailing
    /// flag, and map events the event tail.
    pub(crate) fn has_extended_characters(self) -> bool {
        matches!(self, Self::Version224 | Self::Version300)
    }
}

/// A character of the state stream (a map event, the hero or a follower), the
/// fields the spec names; the rest of the object is skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCharacter {
    /// A map event's ID, `-2` for the hero, `-3..=-7` for the followers.
    pub id: i32,
    /// The position in half tiles (a tile is half of it, rounded down).
    pub half_tile: (i32, i32),
    /// The character sheet file (`CharaChip/…png`), `""` for none.
    pub graphic: String,
    /// The facing, numpad 1..9.
    pub direction: i16,
    /// The erased flag as stored (in the `0x7D` layout).
    pub erased: bool,
    /// The character's kind (in the `0x9B` layout): 1 holds the interpreter state
    /// of a running event. 0 in the `0x7D` layout, whose record has no kind.
    pub kind: i32,
    /// The route instruction pointer: the index of the movement route command to run next.
    /// In the `0x7D` layout it sits, and a negative value reads as 0.
    pub route_index: i16,
    /// The opacity (the `0x7D` layout's): the first word of the run, clamped to
    /// `0..=255`; 255 when the run is short.
    pub opacity: u8,
}

/// The map record of the state stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeMapState {
    pub id: i32,
    /// The screen scroll in quarter pixels.
    pub camera: (i32, i32),
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    pub events: Vec<NativeCharacter>,
}

/// What the state stream of a Game.exe save says about the map, the hero and
/// the party (stages C1 and C2 of the spec); every other field is skipped.
/// The `0x7D` layout's system record is kept whole, so its music is `""` at
/// the default levels; its play time is the `u32` at byte 2 of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeState {
    pub layout: StateLayout,
    pub map: NativeMapState,
    /// The music playing (system block), `""` for none.
    pub bgm: String,
    /// The volume of the music playing, 100 when the block lacks it.
    pub bgm_volume: i32,
    /// The pitch of the music playing, 100 when the block lacks it.
    pub bgm_pitch: i32,
    /// The pan of the music playing, 0 when the block lacks it.
    pub bgm_pan: i32,
    /// The play time in whole seconds (system block, system variable 29).
    pub play_seconds: Option<i32>,
    /// The frames played (system block), 60 to the second.
    pub play_frames: Option<i32>,
    /// The map's tiles; `None` when the stream tells the reader to take them from the map file.
    pub tiles: Option<MapTiles>,
    pub hero: NativeCharacter,
    pub followers: Vec<NativeCharacter>,
}

/// Why a state stream could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    /// The header record's version magic is not one of the decoded layouts.
    UnsupportedVersion(u16),
    /// The stream ends inside a field.
    Truncated,
    /// A count, length or id is outside what the layout allows, or the walk
    /// did not reach the hero block.
    Malformed,
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(magic) => {
                write!(f, "the state layout of version {magic:#x} is not decoded")
            }
            Self::Truncated => f.write_str("the save's state stream is cut short"),
            Self::Malformed => f.write_str("the save's state stream does not follow its layout"),
        }
    }
}

impl std::error::Error for StateError {}

impl NativeSave {
    /// The map, hero and party the state stream holds (stages C1 and C2),
    /// read in the layout the header record's version magic picks. The read
    /// is checked at the hero block: the hero is id `-2` and the followers
    /// `-3`, `-4`, …, or the layout did not fit.
    pub fn native_state(&self) -> Result<NativeState, StateError> {
        let (layout, mut reader) = self.state_reader()?;
        let head = reader.head()?;
        let encoding = self.encoding;
        let character = |c: &Character| NativeCharacter {
            id: c.id,
            half_tile: c.half_tile,
            graphic: c.graphic.text(encoding),
            direction: c.direction,
            erased: c.raw_c0_ba.bytes.get(4).is_some_and(|&flag| flag != 0),
            kind: c.kind,
            opacity: c.raw_48_4a.bytes.get(..2).map_or(u8::MAX, |b| {
                u8::try_from(i16::from_le_bytes([b[0], b[1]]).clamp(0, 255)).unwrap_or(u8::MAX)
            }),
            route_index: {
                let index = c
                    .raw_counters
                    .bytes
                    .get(ROUTE_INDEX_AT..ROUTE_INDEX_AT + 2)
                    .map_or(0, |b| i16::from_le_bytes([b[0], b[1]]));
                // The `0x7D` layout's index reads as none when negative.
                if layout == StateLayout::Version200 {
                    index.max(0)
                } else {
                    index
                }
            },
        };
        let levels = head.system.bgm_levels();
        Ok(NativeState {
            layout,
            map: NativeMapState {
                id: head.map.id,
                camera: head.map.camera,
                size: head.map.size,
                events: head
                    .map
                    .events
                    .iter()
                    .map(|event| character(&event.character))
                    .collect(),
            },
            bgm: head
                .system
                .bgm()
                .map(|bgm| bgm.text(encoding))
                .unwrap_or_default(),
            bgm_volume: levels.map_or(100, |l| l.volume),
            bgm_pitch: levels.map_or(100, |l| l.pitch),
            bgm_pan: levels.map_or(0, |l| l.pan),
            play_seconds: head.system.play_seconds(),
            play_frames: head.system.play_frames(),
            tiles: (!head.map.tiles_from_map_file).then(|| MapTiles {
                size: head.map.size,
                ids: head.map.tiles.clone(),
            }),
            hero: character(&head.hero),
            followers: head.followers.iter().map(character).collect(),
        })
    }

    /// The pictures and the changeable database the tail of the state stream
    /// holds (stage D2): the read of [`Self::native_state`], the rest of the
    /// hero block, the picture section, the record list, the marker and
    /// the database. The read must reach the closing zero byte.
    pub fn native_tail(&self) -> Result<NativeTail, StateError> {
        let stream = self.native_stream()?;
        let encoding = self.encoding;
        // The engine does not restore the `0x7D` layout's database yet, so
        // its tail carries the pictures only.
        let cdb = if stream.layout == StateLayout::Version200 {
            Vec::new()
        } else {
            stream.cdb.iter().map(|ty| ty.decode(encoding)).collect()
        };
        Ok(NativeTail {
            pictures: stream
                .pictures
                .iter()
                .map(|picture| NativePicture::from_stream(picture, encoding))
                .collect(),
            cdb,
            unread: stream.trailer.len(),
        })
    }

    /// The whole state stream as a typed, lossless tree
    /// ([`NativeStream`]): [`NativeStream::write`] gives the stream's bytes
    /// back.
    pub fn native_stream(&self) -> Result<NativeStream, StateError> {
        let (layout, _) = self.state_reader()?;
        NativeStream::parse(&self.state, layout)
    }

    /// The screen tone the system block holds: 32 bytes in the
    /// v2.24 and v3 layouts, and at offset 62 of the v2.00 system record.
    pub fn screen_tone(&self) -> Option<ScreenTone> {
        let (layout, _) = self.state_reader().ok()?;
        let stream = self.native_stream().ok()?;
        let raw = |wanted: fn(&str) -> bool| {
            stream.system.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if wanted(raw.name) => Some(raw),
                _ => None,
            })
        };
        if layout == StateLayout::Version200 {
            let record = raw(|name| name.starts_with("0x7D system record"))?;
            record.bytes.get(62..94).and_then(ScreenTone::from_raw)
        } else {
            let tone = raw(|name| name == "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932")?;
            ScreenTone::from_raw(&tone.bytes)
        }
    }

    /// A reader at the start of the state stream, and the layout it follows.
    fn state_reader(&self) -> Result<(StateLayout, StateReader<'_>), StateError> {
        let magic = self.header.version_magic;
        let layout = StateLayout::from_magic(magic).ok_or(StateError::UnsupportedVersion(magic))?;
        Ok((layout, StateReader::new(&self.state, layout)))
    }
}

/// A picture of the state stream, the fields a restore uses. Positions are whole pixels
/// (the stream truncates the doubles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePicture {
    /// The picture ID.
    pub id: i32,
    /// A text picture, whose `text` is the text.
    pub is_text: bool,
    /// A window picture.
    pub is_window: bool,
    /// The image file, or the text of a text picture.
    pub text: String,
    /// The window's width and height.
    pub window_size: (i32, i32),
    pub pattern: i32,
    pub opacity: i32,
    pub position: (i32, i32),
    /// Zoom width and height, percent.
    pub zoom: (i32, i32),
    /// Tenths of a degree.
    pub angle: i32,
    /// Kept as read; the meaning is not known.
    pub z_order: i32,
    /// The free transform corners (set), at their target.
    pub free_transform: Option<Corners>,
    /// `-1` for a picture that is not moving.
    pub frames_remaining: i32,
    /// The rank the picture was shown at here. Game.exe holds the
    /// showing event's caller line there, which nothing reads back.
    pub show_order: i32,
    /// Whether any target half differs from its start half (position,
    /// opacity, zoom, angle, corners). The pairs are unverified against a
    /// moving picture; for a settled one they are equal.
    pub halves_differ: bool,
}

impl NativePicture {
    /// The picture of a stream: the first of each pair of values is the
    /// target, the second the start; the pairs are unverified, so a restore
    /// takes the target and [`Self::halves_differ`] says when they disagree.
    fn from_stream(picture: &Picture, encoding: WolfEncoding) -> Self {
        let [x, y, x_start, y_start] = picture.position;
        let [zoom_w, zoom_h, zoom_w_start, zoom_h_start] = picture.zoom;
        // Corners: X ×4, Y ×4 target, then X ×4, Y ×4 start.
        let corner_pairs = |at: usize| -> Corners {
            [0, 1, 2, 3].map(|i| (picture.corners[at + i], picture.corners[at + 4 + i]))
        };
        let transform = picture.transform != 0;
        let (target, start) = (corner_pairs(0), corner_pairs(8));
        Self {
            id: picture.id,
            is_text: picture.is_text != 0,
            is_window: picture.is_window != 0,
            text: picture.text.text(encoding),
            window_size: picture.window_size,
            pattern: picture.pattern,
            opacity: picture.opacity,
            position: (x, y),
            zoom: (zoom_w, zoom_h),
            angle: picture.angle,
            z_order: picture.z_order,
            free_transform: transform.then_some(target),
            frames_remaining: picture.frames_remaining,
            show_order: picture.show_order().unwrap_or(0),
            halves_differ: (x, y) != (x_start, y_start)
                || picture.opacity != picture.opacity_start
                || (zoom_w, zoom_h) != (zoom_w_start, zoom_h_start)
                || picture.angle != picture.angle_start
                || (transform && target != start),
        }
    }

    /// Whether the picture was moving when the save was made.
    pub fn is_moving(&self) -> bool {
        self.frames_remaining != IDLE_FRAMES
    }

    /// The picture as a load puts it back: at its target, idle, with the
    /// default anchor, blend and color (the stream's values for those are
    /// not decoded). A free transform only applies to a file picture.
    pub fn restored(&self) -> RestoredPicture {
        let source = if self.is_text {
            PictureSource::Text(expand(&self.text, |_, _| None))
        } else if self.is_window {
            PictureSource::Window {
                file: self.text.clone(),
                width: self.window_size.0,
                height: self.window_size.1,
            }
        } else {
            PictureSource::File(self.text.clone())
        };
        let free_transform = self
            .free_transform
            .filter(|_| matches!(source, PictureSource::File(_)));
        RestoredPicture {
            id: self.id,
            source,
            pattern: self.pattern,
            look: PictureLook {
                x: self.position.0,
                y: self.position.1,
                opacity: self.opacity.clamp(0, 255),
                zoom_width: self.zoom.0,
                zoom_height: self.zoom.1,
                angle: self.angle,
                free_transform,
                ..PictureLook::default()
            },
            z_order: self.z_order,
            show_order: self.show_order,
        }
    }
}

/// Of a picture that is not moving.
const IDLE_FRAMES: i32 = -1;

/// The tail of the state stream: the pictures and the changeable database
/// (CDB). The record list between them is passed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTail {
    pub pictures: Vec<NativePicture>,
    /// One record per CDB type, in the `CDataBase.dat` layout: the index
    /// infos say which fields are numbers and which are strings, the rows
    /// hold the values at the time of the save.
    pub cdb: Vec<DbTypeDat>,
    /// Bytes after the closing zero: the container's `0x19` in every save we
    /// have.
    pub unread: usize,
}

impl NativeTail {
    /// How many pictures were moving when the save was made.
    pub fn moving_pictures(&self) -> usize {
        self.pictures.iter().filter(|p| p.is_moving()).count()
    }

    /// The value slot of CDB cell `type_index`, `row` and `field` (an index
    /// into the type's field list), if the save holds that row and field.
    fn cdb_cell(&self, cell: DbRef) -> Option<(DbValueIndex, &DbRawDataRow)> {
        let ty = self.cdb.get(usize::try_from(cell.type_index).ok()?)?;
        let info = *ty
            .index_infos
            .get(usize::try_from(cell.field_index).ok()?)?;
        let row = ty.rows.get(usize::try_from(cell.data_index).ok()?)?;
        Some((DbValueIndex::from_index_info(info), row))
    }

    /// The number in a CDB cell; `None` for a cell that is out of range or
    /// holds a string.
    pub fn cdb_int(&self, cell: DbRef) -> Option<i32> {
        match self.cdb_cell(cell)? {
            (DbValueIndex::Int(slot), row) => row.int_values.get(slot).copied(),
            _ => None,
        }
    }

    /// The text in a CDB cell; `None` for a cell that is out of range or
    /// holds a number.
    pub fn cdb_string(&self, cell: DbRef) -> Option<String> {
        match self.cdb_cell(cell)? {
            (DbValueIndex::String(slot), row) => {
                row.string_values.get(slot).map(|s| s.as_str().to_owned())
            }
            _ => None,
        }
    }
}

/// A numpad direction (1..9) from a state stream's `i16`; 0 for any other value.
pub(crate) fn numpad(direction: i16) -> u8 {
    u8::try_from(direction)
        .ok()
        .filter(|d| (1..=9).contains(d))
        .unwrap_or(0)
}

/// `bytes` (without a terminator) as text in `encoding`.
fn decode_text(bytes: &[u8], encoding: WolfEncoding) -> String {
    match encoding {
        WolfEncoding::ShiftJis => decode_shift_jis(bytes),
        WolfEncoding::Utf8 => WolfString::decode(bytes, WolfEncoding::Utf8).0,
    }
}

/// The first bytes of an engine save, then its format version.
const MAGIC: &[u8; 8] = b"EWSAVE\0\x01";

/// The cipher keys of the engine's saves, "EWS".
const ENGINE_KEYS: [u8; 3] = *b"EWS";

impl SaveData {
    /// String variable `var` (`S[n]`, or system string `n`).
    pub fn string(&self, var: i32) -> String {
        match VarRef::decode(var) {
            VarRef::String(n) => self.variables.string(n).to_owned(),
            VarRef::SystemString(n) => self.variables.system_string(n).to_owned(),
            _ => String::new(),
        }
    }

    /// The save as bytes: the snapshot ([`MAGIC`], then little-endian
    /// fields, maps in key order) inside Game.exe's v2 container
    /// ([`NativeSaveCipher::encrypt_v2`]), with the same keys every time.
    pub fn to_bytes(&self) -> Vec<u8> {
        NativeSaveCipher::encrypt_v2(&self.snapshot(), ENGINE_KEYS)
    }

    /// The snapshot [`Self::to_bytes`] encrypts.
    fn snapshot(&self) -> Vec<u8> {
        let mut out = Writer(MAGIC.to_vec());
        let vars = &self.variables;
        out.ints(&vars.globals);
        out.strings(&vars.strings);
        out.ints(&vars.system);
        out.strings(&vars.system_strings);
        let mut selves: Vec<_> = vars.self_vars.iter().collect();
        selves.sort_unstable_by_key(|&(&key, _)| key);
        out.count(selves.len());
        for (&(map, event), values) in selves {
            out.u32(map);
            out.u32(event);
            values.iter().for_each(|&value| out.i32(value));
        }
        let mut commons: Vec<_> = self.common_selves.iter().collect();
        commons.sort_unstable_by_key(|&(id, _)| id);
        out.count(commons.len());
        for (id, cself) in commons {
            out.u32(id);
            for n in 0..COMMON_SELF_COUNT {
                if COMMON_SELF_STRINGS.contains(&n) {
                    out.string(cself.string(n));
                } else {
                    out.i32(cself.int(n));
                }
            }
        }
        (0..PARTY_SLOTS).for_each(|slot| out.string(self.party.sprite(slot)));
        out.u32(self.map_id);
        out.i32(self.position.0);
        out.i32(self.position.1);
        out.0.push(self.direction);
        out.i32(self.bgm_number.unwrap_or(-1));
        out.0.push(u8::from(self.bgm_number.is_some()));
        out.string(&self.bgm_file);
        out.0
    }

    /// The save `bytes` hold: an unencrypted snapshot, a v2 or v3 container
    /// holding one, or a Game.exe save, of which the variables are kept.
    /// `None` for anything else, or a save cut short. The strings of a
    /// Game.exe save are read as `encoding`, the game's text encoding.
    pub fn from_bytes(bytes: &[u8], encoding: WolfEncoding) -> Option<Self> {
        if bytes.starts_with(MAGIC) {
            return Self::from_snapshot(bytes);
        }
        let payload = if bytes.get(6) == Some(&V3_FLAG) {
            NativeSaveCipher::decrypt_v3_payload(bytes).ok()?
        } else {
            NativeSaveCipher::decrypt_v2_payload(bytes).ok()?
        };
        if payload.starts_with(MAGIC) {
            return Self::from_snapshot(&payload);
        }
        if payload.first() != Some(&RECORD_DELIMITER) {
            return None;
        }
        let native = NativeSave::parse(bytes).ok()?.with_encoding(encoding);
        let (variables, common_selves) = native.parse_variables().ok()?;
        let mut data = Self {
            variables,
            common_selves,
            ..Self::default()
        };
        let native = Rc::new(native);
        // A build whose state layout is not decoded keeps its variables only.
        // The v2 game's state decodes, but its tail does not.
        if let Ok(state) = native.native_state() {
            data.native_base = NativeBase(Some(Rc::clone(&native)));
            data.apply_state(&state);
            data.screen_tone = native.screen_tone();
            // Only a save of a map (`System.sav`'s is -1) holds a game.
            if state.map.id >= 0
                && let Ok(tail) = native.native_tail()
            {
                data.apply_tail(&tail);
            }
        }
        Some(data)
    }

    /// Takes the map, the hero, the party and the map events from a decoded
    /// Game.exe state. The stream holds half tiles (a tile is two of them,
    /// the hero's start on the Sample Game's map 1 is half tile (30, 42) for
    /// tile (15, 21)), so the hero's tile is half of its half tile. A state
    /// without a map (id below 0) changes nothing. The play time is system
    /// variable 29, left as the store has it when the layout's
    /// stream is not read that far. The tiles are the stream's. The camera, the music and
    /// everything else the stream holds are not restored.
    fn apply_state(&mut self, state: &NativeState) {
        let Ok(map_id) = u32::try_from(state.map.id) else {
            return;
        };
        self.map_id = map_id;
        self.camera = Some(state.map.camera);
        self.bgm_file.clone_from(&state.bgm);
        self.bgm_levels = Some(BgmLevels {
            volume: state.bgm_volume,
            pitch: state.bgm_pitch,
            pan: state.bgm_pan,
        });
        if let Some(seconds) = state.play_seconds {
            self.variables
                .system
                .insert(SYSTEM_PLAY_TIME, seconds.max(0));
        }
        self.tiles.clone_from(&state.tiles);
        self.position = (
            state.hero.half_tile.0.div_euclid(2),
            state.hero.half_tile.1.div_euclid(2),
        );
        self.direction = numpad(state.hero.direction);
        self.hero_opacity = Some(state.hero.opacity);
        let mut sprites: [String; PARTY_SLOTS] = Default::default();
        let members = std::iter::once(&state.hero).chain(&state.followers);
        for (sprite, member) in sprites.iter_mut().zip(members) {
            sprite.clone_from(&member.graphic);
        }
        self.party = Party::from_sprites(sprites);
        self.events = state
            .map
            .events
            .iter()
            .map(|event| SavedEvent {
                id: event.id,
                position: event.half_tile,
                graphic: event.graphic.clone(),
                direction: numpad(event.direction),
                erased: event.erased && event.kind != 1,
                live: None,
                route_index: Some(usize::try_from(event.route_index).unwrap_or(0)),
            })
            .collect();
    }

    /// Takes the changeable database and the pictures from a decoded tail.
    fn apply_tail(&mut self, tail: &NativeTail) {
        // A tail without database records (the `0x7D` layout's) leaves the
        // engine's own values.
        self.cdb = (!tail.cdb.is_empty()).then(|| tail.cdb.clone());
        self.pictures = Some(tail.pictures.iter().map(NativePicture::restored).collect());
    }

    fn from_snapshot(bytes: &[u8]) -> Option<Self> {
        let mut input = Reader(bytes.strip_prefix(MAGIC.as_slice())?);
        let mut variables = VariableStore::new();
        variables.globals = input.ints()?;
        variables.strings = input.strings()?;
        variables.system = input.ints()?;
        variables.system_strings = input.strings()?;
        for _ in 0..input.u32()? {
            let key = (input.u32()?, input.u32()?);
            let mut values = [0; SELF_VARIABLE_COUNT];
            for value in &mut values {
                *value = input.i32()?;
            }
            variables.self_vars.insert(key, values);
        }
        let mut common_selves = CommonSelves::default();
        for _ in 0..input.u32()? {
            let cself = common_selves.get_mut(input.u32()?);
            for n in 0..COMMON_SELF_COUNT {
                if COMMON_SELF_STRINGS.contains(&n) {
                    cself.set_string(n, &input.string()?);
                } else {
                    cself.set_int(n, input.i32()?);
                }
            }
        }
        let mut sprites: [String; PARTY_SLOTS] = Default::default();
        for sprite in &mut sprites {
            *sprite = input.string()?;
        }
        let map_id = input.u32()?;
        let position = (input.i32()?, input.i32()?);
        let direction = input.u8()?;
        let number = input.i32()?;
        let bgm_number = (input.u8()? != 0).then_some(number);
        let bgm_file = input.string()?;
        input.0.is_empty().then_some(Self {
            variables,
            common_selves,
            party: Party::from_sprites(sprites),
            map_id,
            position,
            direction,
            bgm_number,
            bgm_file,
            bgm_levels: None,
            events: Vec::new(),
            cdb: None,
            pictures: None,
            camera: None,
            screen_tone: None,
            tiles: None,
            tileset: None,
            event_pages: MapEventPages::default(),
            native_base: NativeBase::default(),
            bank_capacities: None,
            hero_opacity: None,
        })
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }

    fn string(&mut self, text: &str) {
        self.count(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }

    fn ints(&mut self, map: &HashMap<u32, i32>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (&key, &value) in entries {
            self.u32(key);
            self.i32(value);
        }
    }

    fn strings(&mut self, map: &HashMap<u32, String>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (&key, value) in entries {
            self.u32(key);
            self.string(value);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.u32()?).ok()?;
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    fn ints(&mut self) -> Option<HashMap<u32, i32>> {
        (0..self.u32()?)
            .map(|_| Some((self.u32()?, self.i32()?)))
            .collect()
    }

    fn strings(&mut self) -> Option<HashMap<u32, String>> {
        (0..self.u32()?)
            .map(|_| Some((self.u32()?, self.string()?)))
            .collect()
    }
}

/// A file of [`MemorySaves`] and the write count at which it was last written.
type WrittenFile = (Vec<u8>, u64);

/// [`SaveFiles`] in memory, shared between clones: for tests and hosts
/// without storage.
#[derive(Debug, Clone, Default)]
pub struct MemorySaves {
    /// Each file with the count of writes when it was last written.
    files: Rc<std::cell::RefCell<HashMap<String, WrittenFile>>>,
    writes: Rc<Cell<u64>>,
}

impl MemorySaves {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes of `file`, if written.
    pub fn file(&self, file: &str) -> Option<Vec<u8>> {
        self.files
            .borrow()
            .get(file)
            .map(|(bytes, _)| bytes.clone())
    }
}

impl SaveFiles for MemorySaves {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.file(file)
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        let stamp = self.writes.get() + 1;
        self.writes.set(stamp);
        self.files
            .borrow_mut()
            .insert(file.to_owned(), (bytes.to_vec(), stamp));
        true
    }

    fn list(&self, dir: &str) -> Vec<SaveFileInfo> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.files
            .borrow()
            .iter()
            .filter(|(name, _)| {
                name.strip_prefix(&prefix)
                    .is_some_and(|rest| !rest.contains('/'))
            })
            .map(|(name, &(_, stamp))| SaveFileInfo {
                name: name.clone(),
                modified: Some(stamp),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_parsers::save_cipher::NATIVE_HEADER_LEN;

    /// A save holding `V[0] = 4` and `S[0] = "Hero"`.
    fn saved() -> SaveData {
        let mut data = SaveData::default();
        data.variables.globals.insert(0, 4);
        data.variables.strings.insert(0, "Hero".into());
        data
    }

    fn files_with(file: &str, data: &SaveData) -> (MemorySaves, Saves) {
        let memory = MemorySaves::new();
        memory.write(file, &data.to_bytes());
        (memory.clone(), Saves::new(Rc::new(memory)))
    }

    #[test]
    fn file_names_follow_the_slot() {
        assert_eq!(
            save_file_name(0, "Save/System.sav").as_deref(),
            Some("Save/System.sav")
        );
        assert_eq!(
            save_file_name(1, DEFAULT_SAVE_PATH).as_deref(),
            Some("Save/SaveData01.sav")
        );
        assert_eq!(
            save_file_name(123, DEFAULT_SAVE_PATH).as_deref(),
            Some("Save/SaveData123.sav")
        );
        assert_eq!(save_file_name(-1, DEFAULT_SAVE_PATH), None);
    }

    #[test]
    fn missing_files_read_as_zero_and_empty() {
        let saves = Saves::default();
        assert_eq!(saves.int(0, "Save/System.sav", 2_000_000), 0);
        assert_eq!(saves.string(0, "Save/System.sav", 3_000_000), "");
        assert!(!saves.set_int(0, "Save/System.sav", 2_000_000, 1));
        let (_, saves) = files_with("Save/System.sav", &saved());
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 2_000_000), 0);
        assert!(!saves.set_int(-1, DEFAULT_SAVE_PATH, 2_000_000, 1));
    }

    #[test]
    fn a_write_to_a_missing_save_creates_it() {
        let (memory, saves) = files_with("Save/System.sav", &saved());
        assert!(memory.file("Save/SaveData99.sav").is_none());
        assert!(saves.set_int(99, DEFAULT_SAVE_PATH, 2_000_008, 1));
        assert!(memory.file("Save/SaveData99.sav").is_some(), "created");
        assert_eq!(saves.int(99, DEFAULT_SAVE_PATH, 2_000_008), 1);
        assert_eq!(saves.int(99, DEFAULT_SAVE_PATH, 9_000_024), 1);
        assert!(saves.set_string(98, DEFAULT_SAVE_PATH, 3_000_001, "Inn"));
        assert_eq!(saves.string(98, DEFAULT_SAVE_PATH, 3_000_001), "Inn");
        // Without an installed host nothing can be created.
        assert!(!Saves::default().set_int(99, DEFAULT_SAVE_PATH, 2_000_008, 1));
    }

    #[test]
    fn present_files_are_read() {
        let (_, saves) = files_with("Save/System.sav", &saved());
        assert_eq!(saves.int(0, "Save/System.sav", 2_000_000), 4);
        assert_eq!(saves.string(0, "Save/System.sav", 3_000_000), "Hero");
        // Self variables are never read from the file.
        assert_eq!(saves.int(0, "Save/System.sav", 1_100_000), 0);
        assert_eq!(saves.int(0, "Save/System.sav", 1_600_000), 0);
        assert_eq!(saves.string(0, "Save/System.sav", 1_600_005), "");
        assert_eq!(saves.int(-1, "Save/System.sav", 2_000_000), 0);
    }

    #[test]
    fn save_data_read_check_is_one_for_a_save_that_loads() {
        // CE 94 line 259 reads `9000024` to tell a save from none.
        let (memory, saves) = files_with("Save/SaveData01.sav", &saved());
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_024), 1);
        assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, 9_000_024), 0, "missing");
        assert_eq!(saves.int(-1, DEFAULT_SAVE_PATH, 9_000_024), 0);
        memory.write("Save/SaveData03.sav", b"not a save");
        assert_eq!(saves.int(3, DEFAULT_SAVE_PATH, 9_000_024), 0, "unreadable");
        // Writing a save stores 1 in it, as Game.exe's writer does, so a
        // loaded game carries it.
        assert!(saves.save(4, DEFAULT_SAVE_PATH, &saved()));
        let written = saves.load(4, DEFAULT_SAVE_PATH).unwrap();
        assert_eq!(written.variables.system.get(&24), Some(&1));
        assert_eq!(saves.int(4, DEFAULT_SAVE_PATH, 9_000_024), 1);
    }

    #[test]
    fn writes_change_one_variable_of_an_existing_save() {
        let (memory, saves) = files_with("Save/SaveData02.sav", &saved());
        assert!(saves.set_int(2, DEFAULT_SAVE_PATH, 2_000_003, -7));
        assert!(saves.set_string(2, DEFAULT_SAVE_PATH, 3_000_001, "Inn"));
        assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, 2_000_003), -7);
        assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, 2_000_000), 4, "kept");
        assert_eq!(saves.string(2, DEFAULT_SAVE_PATH, 3_000_001), "Inn");
        // Self variables, read-only system variables and a negative slot
        // write nothing.
        let before = memory.file("Save/SaveData02.sav");
        assert!(!saves.set_int(2, DEFAULT_SAVE_PATH, 1_100_000, 1));
        assert!(!saves.set_int(2, DEFAULT_SAVE_PATH, 1_600_000, 1));
        assert!(!saves.set_int(2, DEFAULT_SAVE_PATH, 9_000_111, 1));
        assert!(!saves.set_int(-2, DEFAULT_SAVE_PATH, 2_000_000, 1));
        assert_eq!(memory.file("Save/SaveData02.sav"), before);
    }

    /// The v2 game `System.sav` (not checked in); `None` when absent.
    fn system_sav() -> Option<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/v200/Save/System.sav");
        std::fs::read(path).ok()
    }

    #[test]
    fn native_saves_open_as_containers_and_rewrite_identically() {
        let Some(file) = system_sav() else {
            eprintln!("skipped: Fixture Game System.sav not found");
            return;
        };
        let native = NativeSave::parse(&file).unwrap();
        assert!(!native.header.title().is_empty());
        assert_eq!(native.header.version_magic, 0x7D);
        assert_eq!(native.keys, [file[0], file[3], file[9]]);
        // The header record is 1 + 2 + the title + NUL + 2 bytes; the state records follow untouched.
        assert_eq!(
            native.state.len(),
            file.len() - NATIVE_HEADER_LEN - (1 + 2 + native.header.title_raw.len() + 2)
        );
        assert_eq!(
            native.to_bytes()[NATIVE_HEADER_LEN..],
            file[NATIVE_HEADER_LEN..]
        );
        assert_eq!(native.to_bytes()[2], file[2], "v2 checksum");
        // Record 3 starts at 4110 of the payload and Records 4..7 follow it
        // after 589 bytes.
        assert_eq!(native.variable_record(), Ok(4110 - 16 + 4));
        let layout = native.variable_layout().unwrap();
        assert_eq!(layout.banks.len(), 10);
        let end = native.state.len() - 589;
        // The store ends exactly where Record 4 starts: cutting at that
        // point keeps it whole, one byte earlier cuts it short.
        let cut = |len: usize| {
            NativeSave::new(
                native.header.clone(),
                native.state[..len].to_vec(),
                native.keys,
            )
        };
        assert!(cut(end).parse_variables().is_ok());
        assert_eq!(cut(end - 1).parse_variables(), Err(SaveError::Truncated));
        assert!(layout.banks.iter().all(|&(at, len)| at + 4 * len <= end));
    }

    #[test]
    fn gameplay_save_variable_record_follows_its_variable_length_records() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/v200/Save/SaveData01.sav");
        let Ok(file) = std::fs::read(path) else {
            eprintln!("skipped: Fixture Game SaveData01.sav not found");
            return;
        };
        let native = NativeSave::parse(&file).unwrap();
        // Records 1 and 2 are longer than in System.sav; the salt at 9441
        // is skipped.
        assert_eq!(native.variable_record(), Ok(9441 + 4));
        assert_eq!(native.get_int(2_000_000), Some(4));
        assert_eq!(
            native.get_string(3_000_002).as_deref(),
            Some("2F:East Hall")
        );
    }

    #[test]
    fn engine_saves_are_not_native_and_garbage_is_rejected() {
        let engine = saved().to_bytes();
        assert!(NativeSave::parse(&engine).is_err());
        assert!(NativeSave::parse(b"short").is_err());
    }

    #[test]
    fn saves_round_trip_every_part() {
        let mut data = saved();
        data.variables.system.insert(25, 3);
        data.variables.system_strings.insert(33, "BGM/a.mid".into());
        data.variables
            .self_vars
            .insert((2, 5), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        data.common_selves.get_mut(48).set_int(20, 9);
        data.common_selves.get_mut(48).set_string(5, "Save/x.sav");
        data.party.insert(1, "CharaChip/hero.png");
        data.map_id = 3;
        data.position = (7, -1);
        data.direction = 6;
        data.bgm_number = Some(1);
        data.bgm_file = "BGM/a.mid".into();
        let bytes = data.to_bytes();
        assert_eq!(
            SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis),
            Some(data.clone())
        );
        assert_eq!(data.to_bytes(), bytes, "the same bytes each time");
        // Not a save, cut short, or with bytes left over.
        assert_eq!(
            SaveData::from_bytes(b"WOLFSAVE", WolfEncoding::ShiftJis),
            None
        );
        assert_eq!(
            SaveData::from_bytes(&bytes[..bytes.len() - 1], WolfEncoding::ShiftJis),
            None
        );
        let mut longer = bytes;
        longer.push(0);
        assert_eq!(SaveData::from_bytes(&longer, WolfEncoding::ShiftJis), None);
    }

    /// A Game.exe save whose variable store holds ten banks (`[5, 6]`,
    /// `[7]`, seven empty ones and `[8]`), the strings "ab" and "", and
    /// common event 0 with `C[0] = 9` and `C[5] = "hi"` and an empty common
    /// event 1, then a tail record.
    fn synthetic_native() -> NativeSave {
        let mut state = vec![0xAA; 10];
        let u32s = |state: &mut Vec<u8>, values: &[u32]| {
            values
                .iter()
                .for_each(|v| state.extend_from_slice(&v.to_le_bytes()));
        };
        state.extend_from_slice(&0x26dc_6a11u32.to_le_bytes());
        u32s(
            &mut state,
            &[0, 10, 2, 5, 6, 1, 7, 0, 0, 0, 0, 0, 0, 0, 1, 8, 2, 3],
        );
        state.extend_from_slice(b"ab\0");
        u32s(&mut state, &[0, 2]);
        state.push(1);
        u32s(&mut state, &[9]);
        state.push(0);
        u32s(&mut state, &[1]);
        state.push(1);
        u32s(&mut state, &[3]);
        state.extend_from_slice(b"hi\0");
        state.extend_from_slice(&[0xBB; 6]);
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: 0x7D,
            },
            state,
            [1, 2, 3],
        )
    }

    #[test]
    fn the_variable_record_is_located_once_when_the_save_is_built() {
        let built = synthetic_native();
        let mut native = NativeSave::new(built.header.clone(), built.state().to_vec(), built.keys);
        assert_eq!(native.variable_record(), Ok(14));
        // A string of another length moves the records after it, not the
        // store's start.
        assert!(native.set_string(3_000_000, "longer"));
        assert_eq!(native.variable_record(), Ok(14));
        assert_eq!(native.get_string(3_000_000).as_deref(), Some("longer"));
        assert_eq!(native.get_int(2_100_000), Some(7));
        // A state without a store keeps the error it was built with.
        let empty = NativeSave::new(built.header, vec![0xAA; 8], built.keys);
        assert_eq!(empty.variable_record(), Err(SaveError::NoVariableRecord));
    }

    /// A `System.sav`-shaped state (map -1 first) whose variable store starts
    /// at `store_at` behind a 4-byte salt, as a v3 file lays it out.
    fn system_state_with_store_at(store_at: usize, banks: &[&[i32]]) -> NativeSave {
        let built = native_with_banks(banks);
        let store = &built.state()[14..];
        let mut state = vec![0u8; store_at];
        state[..4].copy_from_slice(&(-1i32).to_le_bytes());
        state.extend_from_slice(store);
        // A build whose state layout is not decoded, so only the fixed offset
        // and the search can place the store.
        let header = SaveHeaderRecord {
            version_magic: 0xA5,
            ..built.header.clone()
        };
        NativeSave::new(header, state, built.keys)
    }

    #[test]
    fn a_system_save_with_the_store_off_the_v2_offset_is_searched() {
        let mut banks = vec![&[0][..]; 10];
        banks[0] = &[5];
        banks[1] = &[6];
        let native = system_state_with_store_at(4111, &banks);
        assert_eq!(native.variable_record(), Ok(4111));
        assert_eq!(native.get_int(2_000_000), Some(5));
        assert_eq!(native.get_int(2_100_000), Some(6));
        // The v2 offset still answers at once.
        let v2 = system_state_with_store_at(4098, &banks);
        assert_eq!(v2.variable_record(), Ok(4098));
    }

    #[test]
    fn a_store_with_up_to_a_hundred_banks_is_accepted() {
        let banks = vec![&[3][..]; 100];
        let native = system_state_with_store_at(4111, &banks);
        assert_eq!(native.variable_record(), Ok(4111));
        assert_eq!(native.get_int(2_900_000), Some(3));
        let over = vec![&[3][..]; 101];
        assert!(
            system_state_with_store_at(4111, &over)
                .variable_record()
                .is_err()
        );
        // A gameplay save of v3 is found by the head scan too.
        let scanned = native_with_banks(&banks);
        assert_eq!(scanned.variable_record(), Ok(14));
    }

    /// A Game.exe save whose store holds `banks` (one slice of numbers
    /// each), no strings and common event 0 with `C[0] = 9` and an empty
    /// common event 1.
    fn native_with_banks(banks: &[&[i32]]) -> NativeSave {
        let mut state = vec![0xAA; 10];
        state.extend_from_slice(&0x26dc_6a11u32.to_le_bytes());
        let mut u32s = |values: &[u32]| {
            values
                .iter()
                .for_each(|v| state.extend_from_slice(&v.to_le_bytes()));
        };
        u32s(&[0, u32::try_from(banks.len()).unwrap()]);
        for bank in banks {
            u32s(&[u32::try_from(bank.len()).unwrap()]);
            bank.iter().for_each(|&v| u32s(&[v as u32]));
        }
        u32s(&[0, 2]);
        state.push(1);
        state.extend_from_slice(&9i32.to_le_bytes());
        state.push(0);
        state.extend_from_slice(&0u32.to_le_bytes());
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: 0x7D,
            },
            state,
            [1, 2, 3],
        )
    }

    /// A Game.exe save whose store opens with the map self-variable table
    /// `maps` (one entry per map id, each a slice of events, each event the
    /// values of its self variables), then ten one-number banks and common
    /// event 0 with `C[0] = 9` and an empty common event 1.
    fn native_with_map_selves(maps: &[&[&[i32]]]) -> NativeSave {
        let mut state = vec![0xAA; 10];
        state.extend_from_slice(&0x26dc_6a11u32.to_le_bytes());
        state.extend_from_slice(&u32::try_from(maps.len()).unwrap().to_le_bytes());
        for events in maps {
            state.extend_from_slice(&u32::try_from(events.len()).unwrap().to_le_bytes());
            for values in *events {
                state.push(u8::try_from(values.len()).unwrap());
                values
                    .iter()
                    .for_each(|v| state.extend_from_slice(&v.to_le_bytes()));
            }
        }
        let mut u32s = |values: &[u32]| {
            values
                .iter()
                .for_each(|v| state.extend_from_slice(&v.to_le_bytes()));
        };
        u32s(&[10]);
        for _ in 0..10 {
            u32s(&[1, 3]);
        }
        u32s(&[0, 2]);
        state.push(1);
        state.extend_from_slice(&9i32.to_le_bytes());
        state.push(0);
        state.extend_from_slice(&0u32.to_le_bytes());
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: 0x7D,
            },
            state,
            [1, 2, 3],
        )
    }

    #[test]
    fn the_self_variables_of_other_maps_are_restored_by_map_and_event() {
        // Entry 0 is empty, entry 1 holds one event, entry 2 three events (the
        // second with no variables), entry 3 an event of twelve values of
        // which a map event keeps ten.
        let twelve: Vec<i32> = (1..=12).collect();
        let native = native_with_map_selves(&[
            &[],
            &[&[0, 0, 0, 0, 0, 0, 11]],
            &[&[166], &[], &[13, 10, 50]],
            &[&twelve],
        ]);
        let (variables, _) = native.parse_variables().unwrap();
        let mut wanted: HashMap<(u32, u32), [i32; SELF_VARIABLE_COUNT]> = HashMap::new();
        wanted.insert((1, 0), [0, 0, 0, 0, 0, 0, 11, 0, 0, 0]);
        wanted.insert((2, 0), [166, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        wanted.insert((2, 2), [13, 10, 50, 0, 0, 0, 0, 0, 0, 0]);
        wanted.insert((3, 0), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(variables.self_vars, wanted);
        // The rest of the store is read from where the table ends.
        assert_eq!(variables.globals.get(&0), Some(&3));
        assert_eq!(variables.globals.get(&900_000), Some(&3));
    }

    #[test]
    fn a_store_without_map_self_variables_restores_none() {
        let (variables, _) = native_with_map_selves(&[]).parse_variables().unwrap();
        assert!(variables.self_vars.is_empty());
        let (variables, _) = native_with_map_selves(&[&[], &[&[]]])
            .parse_variables()
            .unwrap();
        assert!(variables.self_vars.is_empty());
    }

    #[test]
    fn a_map_self_variable_table_cut_short_is_refused() {
        let whole = native_with_map_selves(&[&[], &[&[1, 2, 3]], &[&[4]]]);
        // Every cut inside the table (the salt's end to the first bank count)
        // leaves no store, or one cut short; never a partial restore.
        let table_start = 10 + 4;
        let table_end = table_start + 4 + 4 + (4 + 1 + 12) + (4 + 1 + 4);
        for end in table_start..table_end {
            let cut = NativeSave::new(
                whole.header.clone(),
                whole.state()[..end].to_vec(),
                whole.keys,
            );
            assert!(cut.parse_variables().is_err(), "cut at {end}");
        }
    }

    #[test]
    fn hostile_map_self_variable_counts_are_refused() {
        // A table at offset 14 of a zero-filled state, so only the count under
        // test stops the walk.
        let refused = |head: &[u8]| {
            let mut state = vec![0xAA; 14];
            state.extend_from_slice(head);
            state.extend_from_slice(&[0; 4096]);
            let native = NativeSave::new(
                SaveHeaderRecord {
                    title_raw: b"T\0".to_vec(),
                    version_magic: 0x7D,
                },
                state,
                [1, 2, 3],
            );
            native.walk_variables(14).is_none()
        };
        let u32s =
            |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
        assert!(
            refused(&u32s(&[MAX_HEAD_MAPS + 1])),
            "more maps than a game has"
        );
        assert!(
            refused(&u32s(&[1, MAX_HEAD_EVENTS + 1])),
            "more events than a map has"
        );
        let mut many_variables = u32s(&[1, 1]);
        many_variables.push(u8::try_from(MAX_HEAD_SELF_VARIABLES + 1).unwrap());
        assert!(refused(&many_variables), "more variables than an event has");
    }

    #[test]
    fn banks_are_keyed_with_a_stride_of_100_000() {
        // V[948] of the native game is bank 9, index 48: raw 2_900_048.
        let mut tail = vec![0; 49];
        tail[48] = 1;
        let mut banks: Vec<&[i32]> = vec![&[3]; 9];
        banks.push(&tail);
        let native = native_with_banks(&banks);
        let (variables, _) = native.parse_variables().unwrap();
        assert_eq!(variables.globals.get(&900_048), Some(&1));
        assert_eq!(variables.globals.get(&948), None);
        assert_eq!(native.get_int(2_900_048), Some(1));
        assert_eq!(native.get_int(2_000_948), None, "bank 0 holds one number");
    }

    #[test]
    fn a_bank_of_hundreds_of_numbers_is_held_whole() {
        let first: Vec<i32> = (0..999).collect();
        let mut banks: Vec<&[i32]> = vec![&first];
        banks.extend([&[1][..]; 9]);
        let native = native_with_banks(&banks);
        let (variables, _) = native.parse_variables().unwrap();
        assert_eq!(
            (0..999)
                .filter(|n| variables.globals.contains_key(n))
                .count(),
            999
        );
        assert_eq!(variables.globals[&998], 998);
        assert_eq!(native.get_int(2_000_998), Some(998));
        assert_eq!(native.get_int(2_000_999), None);
    }

    #[test]
    fn a_variable_head_needs_ten_or_a_hundred_banks() {
        for count in [1usize, 6, 9, 11, 99, 101] {
            let banks = vec![&[1i32][..]; count];
            let native = native_with_banks(&banks);
            assert_eq!(
                native.variable_record(),
                Err(SaveError::NoVariableRecord),
                "{count} banks"
            );
        }
        assert!(native_with_banks(&[&[1][..]; 10]).variable_record().is_ok());
        assert!(
            native_with_banks(&[&[1][..]; 100])
                .variable_record()
                .is_ok()
        );
    }

    #[test]
    fn a_first_bank_past_the_stride_is_no_variable_head() {
        let mut native = native_with_banks(&[&[1][..]; 10]);
        // The first bank's length sits after the salt, map count and bank count.
        let at = 10 + 4 + 4 + 4;
        native.state[at..at + 4].copy_from_slice(&(BANK_SIZE + 1).to_le_bytes());
        let rebuilt = NativeSave::new(native.header.clone(), native.state.clone(), native.keys);
        assert_eq!(rebuilt.variable_record(), Err(SaveError::NoVariableRecord));
    }

    #[test]
    fn a_scanned_store_needs_more_than_one_common_event() {
        let native = native_with_banks(&[&[1][..]; 10]);
        assert!(native.variable_record().is_ok());
        // Drop common event 1: its slot count, and one from the count of
        // common event numbers, which sits before the empty string count.
        let mut state = native.state().to_vec();
        let counts_at = state.len() - 14;
        state[counts_at..counts_at + 4].copy_from_slice(&1u32.to_le_bytes());
        state.remove(state.len() - 5);
        let one = NativeSave::new(native.header.clone(), state, native.keys);
        assert_eq!(one.variable_record(), Err(SaveError::Truncated));
    }

    #[test]
    fn a_decoded_layout_takes_its_store_from_the_stream_not_a_scan() {
        // The v3 owner saves hold a pattern in a map event's bytecode that
        // reads as a store with one common event.
        for (path, offset) in [
            ("owner_saves/v3/saveA/SaveData02.sav", 32_257),
            ("owner_saves/v3/saveB/SaveData01.sav", 32_250),
        ] {
            let Some(native) = golden_save(path) else {
                continue;
            };
            assert_eq!(native.variable_record(), Ok(offset), "{path}");
            let layout = native.variable_layout().unwrap();
            let lens: Vec<usize> = layout.banks.iter().map(|&(_, len)| len).collect();
            assert_eq!(lens, [18, 4, 5, 4, 1, 1, 1, 1, 1, 10], "{path}");
            assert_eq!(layout.commons.iter().count(), 225, "{path}");
        }
    }

    /// A save of a reference game's goldens; `None` when absent.
    fn golden_save(path: &str) -> Option<NativeSave> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets")
            .join(path);
        let Ok(file) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return None;
        };
        Some(NativeSave::parse(&file).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
    }

    #[test]
    fn a_native_save_gives_the_system_variables_of_its_stream() {
        // The save made while Goal Lady talks: message window on portrait 1 at
        // (20, 172), choice window at (160, 70), continue icon at (160, 60).
        let Some(native) =
            golden_save("wolf_game/save_goldens/SampleMapA_Goal_Lady_talk3/SaveData01.sav")
        else {
            return;
        };
        let (variables, _) = native.parse_variables().unwrap();
        let system = |n: u32| variables.system.get(&n).copied();
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6].map(system),
            [1, 20, 172, 160, 70, 160, 60].map(Some)
        );
    }

    #[test]
    fn the_run3_sample_save_parses() {
        // Salt 0x4F, checksum 0x04b8 (the 16-bit nibble rotate). The record's offset depends on the
        // run (the records before it hold run-dependent text), so only the store's neighbourhood is
        // pinned, not the party stats at 15616.
        let Some(native) = golden_save("wolf_game/goldens/runs/run3/Save/SaveData01.sav") else {
            return;
        };
        assert!(
            matches!(native.variable_record(), Ok(30_300..=30_500)),
            "{:?}",
            native.variable_record()
        );
    }

    #[test]
    fn sample_and_v3_saves_locate_the_store_not_the_party_stats() {
        // The sample's party stats read as a store at 15616; the real one is
        // at about 30375 (a few bytes either way per run: the records before it hold run-dependent
        // text). The v3 save has the same layout after 1875 more bytes of earlier records.
        for (path, offsets) in [
            ("wolf_game/goldens/Save/SaveData01.sav", 30_300..=30_500),
            ("wolf_game_v3/goldens/Save/SaveData01.sav", 32_150..=32_350),
        ] {
            let Some(native) = golden_save(path) else {
                continue;
            };
            assert!(
                matches!(native.variable_record(), Ok(at) if offsets.contains(&at)),
                "{path}: {:?}",
                native.variable_record()
            );
            let layout = native.variable_layout().unwrap();
            let lens: Vec<usize> = layout.banks.iter().map(|&(_, len)| len).collect();
            assert_eq!(lens, [18, 4, 5, 4, 1, 1, 1, 1, 1, 10], "{path}");
            assert_eq!(layout.commons.iter().count(), 225, "{path}");
            let (variables, _) = native.parse_variables().unwrap();
            assert!(variables.globals.values().all(|&v| v == 0), "{path}");
        }
    }

    #[test]
    fn the_v300_utf8_save_holds_999_numbers_in_bank_zero() {
        let Some(native) = golden_save("v300_utf8/goldens/Save/SaveData01.sav") else {
            return;
        };
        let layout = native.variable_layout().unwrap();
        let lens: Vec<usize> = layout.banks.iter().map(|&(_, len)| len).collect();
        assert_eq!(lens, [999, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
        let (variables, _) = native.parse_variables().unwrap();
        let bank_zero = (0..999)
            .filter(|n| variables.globals.contains_key(n))
            .count();
        assert_eq!(bank_zero, 999);
        // V[0..3] and V[44] are the oracle's run-dependent variables: they differ in every capture
        // (the three runs and the PrintWindow backup hold different values), so only the numbers
        // that are equal in all of them are pinned.
        assert_eq!(
            [8, 36, 37, 45, 162, 163, 164].map(|n| variables.globals[&n]),
            [2, 22, 16, 1, 151, 26, 20]
        );
        assert_eq!(layout.strings.len(), 9);
    }

    #[test]
    fn variable_store_decodes_banks_strings_and_common_selves() {
        let native = synthetic_native();
        let (variables, commons) = native.parse_variables().unwrap();
        assert_eq!(
            variables.globals,
            HashMap::from([(0, 5), (1, 6), (100_000, 7), (900_000, 8)])
        );
        assert_eq!(
            variables.strings,
            HashMap::from([(0, "ab".to_owned()), (1, String::new())])
        );
        assert_eq!(commons.int(0, 0), 9);
        assert_eq!(commons.get(0).unwrap().string(5), "hi");
        assert_eq!(native.get_int(2_100_000), Some(7));
        assert_eq!(native.get_int(2_900_000), Some(8));
        assert_eq!(native.get_int(2_000_100), None, "past bank 0");
        assert_eq!(native.get_int(2_100_001), None, "past bank 1");
        assert_eq!(native.get_int(2_200_000), None, "bank 2 is empty");
        assert_eq!(native.get_int(1), None, "a literal");
        assert_eq!(native.get_string(3_000_000).as_deref(), Some("ab"));
        assert_eq!(native.get_string(3_000_001).as_deref(), Some(""));
        assert_eq!(native.get_string(3_000_002), None);
    }

    #[test]
    fn a_utf8_game_reads_and_writes_its_save_strings_as_utf8() {
        // A v3 game's `Game.dat` has `is_utf8` set (`WolfEncoding::from_is_utf8`):
        // its saves hold UTF-8 text, **inferred** from the UTF-8 3.x game save.
        let mut native = synthetic_native().with_encoding(WolfEncoding::from_is_utf8(true));
        assert!(native.set_string(3_000_000, "😀ﾌﾛｰﾄ"));
        assert_eq!(native.get_string(3_000_000).as_deref(), Some("😀ﾌﾛｰﾄ"));
        let (variables, commons) = native.parse_variables().unwrap();
        assert_eq!(variables.strings[&0], "😀ﾌﾛｰﾄ");
        assert_eq!(commons.get(0).unwrap().string(5), "hi", "commons kept");
        // The common event strings decode with the same encoding.
        let mut state = native.state().to_vec();
        let at = state.len() - 6 - 3;
        state.splice(at..at + 3, *b"\xE6\x97\xA5\0");
        let len_at = at - 4;
        state[len_at..len_at + 4].copy_from_slice(&4u32.to_le_bytes());
        let native = NativeSave::new(native.header.clone(), state, native.keys)
            .with_encoding(WolfEncoding::Utf8);
        assert_eq!(
            native
                .parse_variables()
                .unwrap()
                .1
                .get(0)
                .unwrap()
                .string(5),
            "日"
        );
        // The default is still Shift-JIS, which cannot hold an emoji.
        let mut sjis = synthetic_native();
        assert!(!sjis.set_string(3_000_000, "😀"));
    }

    #[test]
    fn the_v300_utf8_save_strings_are_utf8() {
        // `S[8]` of the UTF-8 3.x game save is the name tag's `ﾌﾛｰﾄﾁｬﾝ`, which
        // Shift-JIS reads as mojibake (inferred encoding).
        let Some(native) = golden_save("v300_utf8/goldens/Save/SaveData01.sav") else {
            return;
        };
        let shift_jis = native.get_string(3_000_008).unwrap();
        assert_ne!(shift_jis, "ﾌﾛｰﾄﾁｬﾝ");
        let utf8 = native.with_encoding(WolfEncoding::from_is_utf8(true));
        assert_eq!(utf8.get_string(3_000_008).as_deref(), Some("ﾌﾛｰﾄﾁｬﾝ"));
    }

    #[test]
    fn variable_store_must_exist_and_be_whole() {
        let whole = synthetic_native();
        let rebuilt = |state: Vec<u8>| NativeSave::new(whole.header.clone(), state, whole.keys);
        let truncated = rebuilt(whole.state()[..30].to_vec());
        assert_eq!(truncated.parse_variables(), Err(SaveError::Truncated));
        let mut native = rebuilt(vec![0; 40]);
        assert_eq!(native.parse_variables(), Err(SaveError::NoVariableRecord));
        assert_eq!(native.get_int(2_000_000), None);
        assert!(!native.set_int(2_000_000, 1));
    }

    #[test]
    fn writing_a_string_moves_the_records_after_it() {
        let mut native = synthetic_native();
        let tail = native.state[native.state.len() - 6..].to_vec();
        assert!(native.set_string(3_000_000, "longer text"));
        assert_eq!(native.get_string(3_000_000).as_deref(), Some("longer text"));
        assert_eq!(native.state[native.state.len() - 6..], tail[..]);
        let (variables, commons) = native.parse_variables().unwrap();
        assert_eq!(variables.globals.len(), 4, "numbers kept");
        assert_eq!(commons.get(0).unwrap().string(5), "hi", "commons kept");
        assert!(native.set_string(3_000_000, "日本"));
        assert_eq!(native.get_string(3_000_000).as_deref(), Some("日本"));
        // Not held, not a string variable, not Shift-JIS, too long.
        let before = native.clone();
        assert!(!native.set_string(3_000_002, "x"));
        assert!(!native.set_string(2_000_000, "x"));
        assert!(!native.set_string(3_000_000, "😀"));
        assert!(!native.set_string(3_000_000, &"a".repeat(32_001)));
        assert_eq!(native, before);
    }

    #[test]
    fn saves_rewrite_a_native_file_in_place() {
        let native = synthetic_native();
        let memory = MemorySaves::new();
        memory.write("Save/System.sav", &native.to_bytes());
        let saves = Saves::new(Rc::new(memory.clone()));
        assert_eq!(saves.int(0, "Save/System.sav", 2_100_000), 7);
        assert!(saves.set_int(0, "Save/System.sav", 2_100_000, -3));
        assert!(saves.set_string(0, "Save/System.sav", 3_000_000, "xyz"));
        let after = NativeSave::parse(&memory.file("Save/System.sav").unwrap()).unwrap();
        assert_eq!(after.get_int(2_100_000), Some(-3));
        assert_eq!(after.get_string(3_000_000).as_deref(), Some("xyz"));
        assert_eq!(saves.string(0, "Save/System.sav", 3_000_000), "xyz");
        assert!(!saves.set_int(0, "Save/System.sav", 2_000_200, 1));
        assert_eq!(saves.int(0, "Save/System.sav", 9_000_024), 1);
    }

    #[test]
    fn engine_saves_are_encrypted_and_legacy_snapshots_still_load() {
        let data = saved();
        let bytes = data.to_bytes();
        assert!(!bytes.starts_with(MAGIC));
        assert_eq!(
            SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis),
            Some(data.clone())
        );
        assert_eq!(
            SaveData::from_bytes(&data.snapshot(), WolfEncoding::ShiftJis),
            Some(data)
        );
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A little-endian byte writer for synthetic state streams.
    #[derive(Default)]
    struct W(Vec<u8>);

    impl W {
        fn zeros(&mut self, n: usize) {
            self.0.resize(self.0.len() + n, 0);
        }
        fn u8(&mut self, v: u8) {
            self.0.push(v);
        }
        fn u16(&mut self, v: u16) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn i16(&mut self, v: i16) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn i32(&mut self, v: i32) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        /// `u16 n` then `n` bytes, the terminator included.
        fn s16(&mut self, text: &str) {
            self.u16(u16::try_from(text.len() + 1).unwrap());
            self.0.extend_from_slice(text.as_bytes());
            self.0.push(0);
        }
        /// `i32 n` then `n` bytes, the terminator included.
        fn s32(&mut self, text: &str) {
            self.i32(i32::try_from(text.len() + 1).unwrap());
            self.0.extend_from_slice(text.as_bytes());
            self.0.push(0);
        }
    }

    /// A character to write: `rich` adds the optional parts the walk must
    /// skip (a move route, a string table entry, the kind-1 words, the
    /// trailing flag's eight words).
    struct Spec {
        id: i32,
        half: (i32, i32),
        graphic: &'static str,
        direction: i16,
        rich: bool,
        /// The route pointer.
        route_index: i16,
    }

    const fn spec(id: i32, half: (i32, i32), graphic: &'static str, direction: i16) -> Spec {
        Spec {
            id,
            half,
            graphic,
            direction,
            rich: false,
            route_index: 0,
        }
    }

    fn route(w: &mut W, commands: usize) {
        w.zeros(6);
        w.i32(i32::try_from(commands).unwrap());
        for _ in 0..commands {
            w.u8(7); // command id
            w.u8(2); // two arguments
            w.zeros(8);
            w.u8(3); // a 3-byte string argument
            w.zeros(3);
        }
    }

    fn character(w: &mut W, layout: StateLayout, c: &Spec) {
        w.i32(c.id);
        w.i32(c.half.0);
        w.i32(c.half.1);
        w.i32(0xC0); // The record's next fields
        w.u8(1); // The record's next fields
        if layout.has_extended_characters() {
            w.i32(-1);
            w.i32(-1);
        }
        w.i32(9); // The record's next fields
        w.s16(c.graphic);
        w.i16(255);
        w.i16(0);
        w.i16(c.direction);
        w.i16(1);
        w.zeros(2); // The record's next fields
        route(w, usize::from(c.rich));
        route(w, 0);
        w.zeros(8);
        w.i16(c.route_index); // The record's next fields
        w.zeros(5);
        w.i32(if c.rich { 2 } else { 0 }); // vector
        if c.rich {
            w.i32(11);
            w.i32(12);
        }
        w.zeros(2);
        w.zeros(32);
        if c.rich {
            w.i16(1);
            w.i32(77);
            w.s16("per-character");
        } else {
            w.i16(0);
        }
        w.zeros(4 + 1 + 4 + 4 + 4 + 4); //x50
        w.i32(4);
        for map in 0..4 {
            if c.rich && map == 2 {
                w.i32(2);
                w.zeros(16);
            } else {
                w.i32(0);
            }
        }
        w.i32(0); // The record's next fields
        w.i32(i32::from(c.rich)); // kind
        if c.rich {
            w.zeros(24);
        }
        w.i32(0);
        if layout.has_extended_characters() {
            w.u8(u8::from(c.rich));
            if c.rich {
                w.zeros(32);
            }
        }
    }

    fn system_block(w: &mut W, layout: StateLayout, bgm: &str) {
        w.zeros(1 + 1 + 4 + 4 + 4);
        w.i32(1);
        w.zeros(8);
        w.zeros(11 * 4);
        w.zeros(0x12 + 2 + 2 + 6 + 2 + 2);
        w.zeros(9 * 4);
        w.zeros(1 + 2 + 4 + 4 + 2 + 2 + 2 + 2 + 4 + 4 + 4 + 1);
        w.zeros(5 * 4 + 1);
        w.i32(2);
        w.s32("ab");
        w.s32("");
        w.i32(2);
        w.zeros(8);
        w.zeros(11 * 4 + 2);
        w.s16("first");
        w.s16("");
        w.zeros(16);
        w.s16(bgm);
        // the volume, the pitch, a counter and the pan.
        w.i32(80);
        w.i32(120);
        w.i32(7);
        w.i32(-30);
        w.i32(1);
        w.i32(5);
        w.s16("key");
        w.zeros(16);
        w.s16("");
        w.s16("");
        w.zeros(2);
        w.s16("");
        w.s16("");
        w.s16("");
        w.zeros(5 * 4 + 8 * 4 + 2 + 4 * 4 + 2 * 12 * 4 + 4 * 4);
        w.s32("name");
        w.i32(1);
        w.s32("text");
        w.zeros(14 + 0x100 + 2 + 4);
        w.i32(1);
        w.i32(2);
        w.s32("a");
        w.s32("b");
        w.i32(1);
        w.s32("p");
        w.s32("q");
        w.zeros(12);
        if layout == StateLayout::Version300 {
            w.i32(1);
        }
        w.i32(1);
        w.i32(0);
    }

    fn variable_block(w: &mut W) {
        w.i32(0x2eea_2b64);
        w.i32(1);
        w.i32(1);
        w.u8(2);
        w.zeros(8);
        w.i32(1);
        w.i32(2);
        w.zeros(8);
        w.i32(1);
        w.s32("v");
        w.i32(1);
        w.u8(1);
        w.zeros(4);
        w.i32(1);
        w.u8(1);
        w.s32("w");
        w.i32(1);
        w.i32(5);
        w.u8(1);
    }

    struct Stream<'a> {
        layout: StateLayout,
        map_id: i32,
        camera: (i32, i32),
        size: (i32, i32, i32),
        events: &'a [Spec],
        bgm: &'a str,
        hero: &'a Spec,
        followers: &'a [Spec],
    }

    fn build(s: &Stream) -> Vec<u8> {
        let mut w = W::default();
        // Header maps: one entry in each.
        w.i32(1);
        w.i32(100);
        w.u16(1);
        w.u16(2);
        w.zeros(8);
        // The second map's entry has a name and no key.
        w.i32(1);
        w.s32("name");
        w.u16(1);
        w.u16(1);
        w.zeros(4);
        // Map record.
        w.i32(s.map_id);
        w.i32(s.camera.0);
        w.i32(s.camera.1);
        w.i32(s.size.0);
        w.i32(s.size.1);
        w.i32(s.size.2);
        w.zeros(4 * usize::try_from(s.size.0 * s.size.1 * s.size.2).unwrap());
        w.s32("MapChip/base.png");
        for i in 0..31 {
            w.s32(&format!("MapChip/auto{i}.png"));
        }
        w.i32(3);
        w.zeros(12);
        w.i32(i32::try_from(s.events.len()).unwrap());
        for (i, event) in s.events.iter().enumerate() {
            character(&mut w, s.layout, event);
            if s.layout.has_extended_characters() {
                // The tail: absent, or a flagged string on the second event.
                if i == 1 {
                    w.u8(1);
                    w.u16(4);
                    w.0.extend_from_slice(b"note");
                } else {
                    w.u8(0);
                }
            }
        }
        w.zeros(11 * 4);
        w.i32(1);
        w.i32(5);
        system_block(&mut w, s.layout, s.bgm);
        variable_block(&mut w);
        character(&mut w, s.layout, s.hero);
        w.i32(i32::try_from(s.followers.len()).unwrap());
        for follower in s.followers {
            character(&mut w, s.layout, follower);
        }
        // The rest of the hero block, then a tail the decoder never reads.
        w.zeros(2);
        w.i32(0);
        w.i32(0);
        w.zeros(16);
        w.0
    }

    fn followers() -> Vec<Spec> {
        (0..5)
            .map(|i| spec(-3 - i, (30 - i, 44 + i), "CharaChip/Friend.png", 2))
            .collect()
    }

    fn events() -> Vec<Spec> {
        vec![
            spec(0, (10, 12), "CharaChip/Door.png", 4),
            Spec {
                rich: true,
                ..spec(1, (21, 33), "", 8)
            },
            Spec {
                route_index: 4,
                ..spec(5, (74, 3), "CharaChip/Npc.png", 6)
            },
        ]
    }

    fn decode(layout: StateLayout, rich_hero: bool) -> NativeState {
        let events = events();
        let followers = followers();
        let hero = Spec {
            rich: rich_hero,
            ..spec(-2, (30, 46), "CharaChip/Hero.png", 2)
        };
        let bytes = build(&Stream {
            layout,
            map_id: 12,
            camera: (352, 960),
            size: (2, 3, 2),
            events: &events,
            bgm: "BGM/Town.mid",
            hero: &hero,
            followers: &followers,
        });
        let magic = match layout {
            StateLayout::Version200 => unreachable!("`build` writes the later layouts"),
            StateLayout::Version300Utf8 => 0x9B,
            StateLayout::Version224 => 0x9E,
            StateLayout::Version300 => 0xA0,
        };
        let native = NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: magic,
            },
            bytes,
            [1, 2, 3],
        );
        native.native_state().unwrap()
    }

    fn check(layout: StateLayout) {
        for rich_hero in [false, true] {
            let state = decode(layout, rich_hero);
            assert_eq!(state.layout, layout);
            assert_eq!(state.map.id, 12);
            assert_eq!(state.map.camera, (352, 960));
            assert_eq!(state.map.size, (2, 3, 2));
            let seen: Vec<_> = state
                .map
                .events
                .iter()
                .map(|e| (e.id, e.half_tile, e.graphic.as_str(), e.direction))
                .collect();
            assert_eq!(
                seen,
                [
                    (0, (10, 12), "CharaChip/Door.png", 4),
                    (1, (21, 33), "", 8),
                    (5, (74, 3), "CharaChip/Npc.png", 6),
                ]
            );
            assert_eq!(state.bgm, "BGM/Town.mid");
            assert_eq!(
                (state.bgm_volume, state.bgm_pitch, state.bgm_pan),
                (80, 120, -30)
            );
            let routes: Vec<_> = state.map.events.iter().map(|e| e.route_index).collect();
            assert_eq!(routes, [0, 0, 4]);
            assert_eq!(state.hero.id, -2);
            assert_eq!(state.hero.half_tile, (30, 46));
            assert_eq!(state.hero.graphic, "CharaChip/Hero.png");
            assert_eq!(state.hero.direction, 2);
            let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
            assert_eq!(ids, [-3, -4, -5, -6, -7]);
            assert_eq!(state.followers[2].half_tile, (28, 46));
        }
    }

    #[test]
    fn a_v300_utf8_stream_decodes() {
        check(StateLayout::Version300Utf8);
    }

    #[test]
    fn a_sample_stream_decodes() {
        check(StateLayout::Version224);
    }

    #[test]
    fn a_v3_stream_decodes() {
        check(StateLayout::Version300);
    }

    #[test]
    fn a_layout_is_chosen_by_the_version_magic_alone() {
        assert_eq!(
            StateLayout::from_magic(0x9B),
            Some(StateLayout::Version300Utf8)
        );
        assert_eq!(StateLayout::from_magic(0x9E), Some(StateLayout::Version224));
        assert_eq!(StateLayout::from_magic(0xA0), Some(StateLayout::Version300));
        assert_eq!(StateLayout::from_magic(0x7D), Some(StateLayout::Version200));
        // Anything else is not decoded.
        assert_eq!(StateLayout::from_magic(0x9C), None);
        let native = NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: 0x9C,
            },
            vec![0; 64],
            [1, 2, 3],
        );
        assert_eq!(
            native.native_state(),
            Err(StateError::UnsupportedVersion(0x9C))
        );
    }

    #[test]
    fn all_multi_era_magics_resolve_valid_layouts() {
        for (magic, layout) in [
            (0x7B, StateLayout::Version200),
            (0x7D, StateLayout::Version200),
            (0x80, StateLayout::Version200),
            (0x9B, StateLayout::Version300Utf8),
            (0x9E, StateLayout::Version224),
            (0x9F, StateLayout::Version300),
            (0xA0, StateLayout::Version300),
        ] {
            assert_eq!(StateLayout::from_magic(magic), Some(layout), "{magic:#x}");
        }
        // Every magic the settings lengths name has a layout that can write
        // a fresh base, stamped with that magic and read back under it.
        for &(len, magic) in &NATIVE_MAGICS {
            let layout = StateLayout::from_magic(magic)
                .unwrap_or_else(|| panic!("{len:#x} names {magic:#x}, which has no layout"));
            let base = NativeSave::fresh_base(layout, "T", WolfEncoding::ShiftJis, None)
                .unwrap()
                .with_version_magic(magic);
            assert_eq!(base.header.version_magic, magic);
            let reread = NativeSave::parse(&base.to_bytes()).unwrap();
            assert_eq!(reread.header.version_magic, magic, "{len:#x}");
            assert_eq!(
                StateLayout::from_magic(reread.header.version_magic),
                Some(layout)
            );
            assert!(reread.native_stream().is_ok(), "{magic:#x}");
        }
        // A layout's own magic is still the default of a fresh base.
        let base =
            NativeSave::fresh_base(StateLayout::Version300, "T", WolfEncoding::ShiftJis, None)
                .unwrap();
        assert_eq!(base.header.version_magic, 0xA0);
    }

    #[test]
    fn every_layout_names_the_game_dat_settings_length_that_writes_it() {
        let magics: Vec<_> = NATIVE_MAGICS.iter().map(|&(_, magic)| magic).collect();
        for layout in [
            StateLayout::Version200,
            StateLayout::Version300Utf8,
            StateLayout::Version224,
            StateLayout::Version300,
        ] {
            assert!(magics.contains(&layout.version_magic()), "{layout:?}");
        }
        // The v2 game's `Game.dat` settings are 21 bytes long.
        assert!(NATIVE_MAGICS.contains(&(0x15, 0x7D)));
    }

    // ---- the 0x7D layout (the v2 game) ---------------------------------------

    /// A `0x7D` character; `rich` adds a move route command and
    /// a word in the vector.
    fn v200_character(w: &mut W, c: &Spec) {
        w.i32(c.id);
        w.i32(c.half.0);
        w.i32(c.half.1);
        w.zeros(4 + 1); // The record's next fields
        w.i32(-1); // The record's next fields
        w.s16(c.graphic);
        w.i16(255); // The record's next fields
        w.i16(0); // The record's next fields
        w.i16(c.direction); // The record's next fields
        w.i16(1); // The record's next fields
        w.zeros(2); // The record's next fields
        route(w, usize::from(c.rich));
        route(w, 0);
        w.zeros(2 * 6 + 3);
        w.i32(i32::from(c.rich)); // vector
        if c.rich {
            w.i32(7);
        }
        w.zeros(2 + 4 * 4);
        w.i32(2); // The record's next fields
    }

    /// A `0x7D` stream: the map record and its events, the system record,
    /// the variable store (no keyed table) and the party, then bytes the
    /// decoder never reads.
    fn v200_stream(hero: &Spec, followers: &[Spec]) -> Vec<u8> {
        let mut w = W::default();
        w.i32(4);
        w.i32(16);
        w.i32(32);
        w.i32(2);
        w.i32(3);
        for tile in 0..2 * 3 * 3 {
            w.i32(100_000 + tile);
        }
        w.s32("MapChip/base.png");
        for i in 0..15 {
            w.s32(&format!("MapChip/auto{i}.png"));
        }
        w.i32(2);
        w.zeros(8);
        let events = events();
        w.i32(i32::try_from(events.len()).unwrap());
        for event in &events {
            v200_character(&mut w, event);
        }
        w.zeros(11 * 4);
        w.i32(1);
        w.i32(9);
        // The system record.
        w.zeros(183);
        w.i32(1);
        w.s32("x");
        w.i32(1);
        w.i32(-1);
        w.zeros(4 * 11 + 2);
        w.s16("");
        w.s16("window");
        w.zeros(16);
        w.s16("");
        w.zeros(12);
        w.s16("Fog/a.png");
        w.zeros(12);
        w.s16("");
        w.s16("");
        w.zeros(2);
        for _ in 0..3 {
            w.s16("");
        }
        w.zeros(12);
        // The variable store, which ends with the common strings.
        let mut store = W::default();
        variable_block(&mut store);
        store.0.truncate(store.0.len() - 4 - 4 - 1);
        w.0.extend_from_slice(&store.0);
        v200_character(&mut w, hero);
        w.i32(i32::try_from(followers.len()).unwrap());
        for follower in followers {
            v200_character(&mut w, follower);
        }
        // The rest of the party, then records 5 to 7.
        w.zeros(2);
        w.i32(0);
        w.zeros(16);
        w.0
    }

    fn v200_save(state: Vec<u8>) -> NativeSave {
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"Fixture Game\0".to_vec(),
                version_magic: 0x7D,
            },
            state,
            [1, 2, 3],
        )
    }

    fn v200_hero() -> Spec {
        Spec {
            rich: true,
            ..spec(-2, (16, 14), "CharaChip/Hero.png", 8)
        }
    }

    #[test]
    fn a_v200_stream_decodes() {
        let followers = followers();
        let state = v200_save(v200_stream(&v200_hero(), &followers))
            .native_state()
            .unwrap();
        assert_eq!(state.layout, StateLayout::Version200);
        assert_eq!(
            (state.map.id, state.map.camera, state.map.size),
            (4, (16, 32), (2, 3, 3))
        );
        let tiles = state.tiles.unwrap();
        assert_eq!(tiles.size, (2, 3, 3));
        assert_eq!(tiles.ids, (100_000..100_018).collect::<Vec<_>>());
        let seen: Vec<_> = state
            .map
            .events
            .iter()
            .map(|e| (e.id, e.half_tile, e.graphic.as_str(), e.direction))
            .collect();
        assert_eq!(
            seen,
            [
                (0, (10, 12), "CharaChip/Door.png", 4),
                (1, (21, 33), "", 8),
                (5, (74, 3), "CharaChip/Npc.png", 6),
            ]
        );
        assert_eq!(
            (state.hero.id, state.hero.half_tile, state.hero.direction),
            (-2, (16, 14), 8)
        );
        assert_eq!(state.hero.graphic, "CharaChip/Hero.png");
        let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
        assert_eq!(ids, [-3, -4, -5, -6, -7]);
        assert_eq!(state.followers[2].half_tile, (28, 46));
    }

    #[test]
    fn every_truncation_of_a_v200_stream_is_an_error() {
        let stream = v200_stream(&v200_hero(), &followers());
        let needed = (0..=stream.len())
            .find(|&n| v200_save(stream[..n].to_vec()).native_state().is_ok())
            .unwrap();
        // The decoder stops after the followers.
        assert_eq!(needed, stream.len() - 2 - 4 - 16);
        for n in 0..needed {
            assert_eq!(
                v200_save(stream[..n].to_vec()).native_state(),
                Err(StateError::Truncated),
                "cut at {n}"
            );
        }
    }

    #[test]
    fn a_v200_party_out_of_order_is_malformed() {
        let followers = followers();
        let not_the_hero = spec(-3, (16, 14), "", 8);
        assert_eq!(
            v200_save(v200_stream(&not_the_hero, &followers)).native_state(),
            Err(StateError::Malformed)
        );
        let swapped = [spec(-4, (0, 0), "", 2), spec(-3, (0, 0), "", 2)];
        assert_eq!(
            v200_save(v200_stream(&v200_hero(), &swapped)).native_state(),
            Err(StateError::Malformed)
        );
        // A later layout's stream does not read as the v2 game's by luck.
        assert!(v200_save(sample_stream()).native_state().is_err());
    }

    fn sample_stream() -> Vec<u8> {
        let events = events();
        let followers = followers();
        build(&Stream {
            layout: StateLayout::Version300,
            map_id: 1,
            camera: (0, 0),
            size: (2, 2, 1),
            events: &events,
            bgm: "",
            hero: &spec(-2, (4, 4), "", 2),
            followers: &followers,
        })
    }

    fn v3_save(state: Vec<u8>) -> NativeSave {
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: 0xA0,
            },
            state,
            [1, 2, 3],
        )
    }

    #[test]
    fn every_truncation_is_an_error_not_a_panic() {
        let stream = sample_stream();
        assert!(v3_save(stream.clone()).native_state().is_ok());
        // The decoder stops after the followers, so cutting the unread tail
        // changes nothing; every shorter stream must fail cleanly.
        let needed = (0..=stream.len())
            .find(|&n| v3_save(stream[..n].to_vec()).native_state().is_ok())
            .unwrap();
        assert!(needed > stream.len() - 40);
        for n in 0..needed {
            assert_eq!(
                v3_save(stream[..n].to_vec()).native_state(),
                Err(StateError::Truncated),
                "cut at {n}"
            );
        }
    }

    #[test]
    fn hostile_counts_and_sizes_fail_without_allocating() {
        // An event count far past the stream.
        let mut huge_events = sample_stream();
        // The map record follows the header maps: id, camera, size, tiles
        // (2x2x1), chip names, tag table, event count.
        let at = events_count_offset(&huge_events);
        huge_events[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(v3_save(huge_events).native_state().is_err());

        // A map whose tile area overflows.
        let mut huge_map = sample_stream();
        huge_map[HEADER_MAPS + 12..HEADER_MAPS + 24]
            .copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x7F].repeat(3));
        assert!(v3_save(huge_map).native_state().is_err());

        // Negative size.
        let mut negative = sample_stream();
        negative[HEADER_MAPS + 12..HEADER_MAPS + 16].copy_from_slice(&(-1i32).to_le_bytes());
        assert_eq!(v3_save(negative).native_state(), Err(StateError::Malformed));

        // Random garbage of every profile's magic.
        for magic in [0x9B, 0x9E, 0xA0] {
            let junk: Vec<u8> = (0..4096u32)
                .map(|i| u8::try_from(i.wrapping_mul(2_654_435_761) >> 24).unwrap())
                .collect();
            let mut save = v3_save(junk);
            save.header.version_magic = magic;
            assert!(save.native_state().is_err());
        }
        assert!(v3_save(Vec::new()).native_state().is_err());
    }

    /// The bytes of the two header maps `build` writes: a 20-byte entry in
    /// the first, a 21-byte one in the second (a name and no key).
    const HEADER_MAPS: usize = 20 + 21;

    /// The offset of the map event count in a stream `sample_stream` built.
    fn events_count_offset(stream: &[u8]) -> usize {
        let names: usize = 4
            + "MapChip/base.png".len()
            + 1
            + (0..31)
                .map(|i| 4 + format!("MapChip/auto{i}.png").len() + 1)
                .sum::<usize>();
        // Id, camera and size (24 bytes), 4 tiles, the names, the tag table.
        let at = HEADER_MAPS + 24 + 16 + names + 4 + 12;
        assert_eq!(
            i32::from_le_bytes(stream[at - 16..at - 12].try_into().unwrap()),
            3
        );
        at
    }

    #[test]
    fn a_wrong_hero_id_means_the_walk_went_astray() {
        let events = events();
        let followers = followers();
        let bytes = build(&Stream {
            layout: StateLayout::Version300,
            map_id: 1,
            camera: (0, 0),
            size: (2, 2, 1),
            events: &events,
            bgm: "",
            hero: &spec(-9, (4, 4), "", 2),
            followers: &followers,
        });
        assert_eq!(v3_save(bytes).native_state(), Err(StateError::Malformed));
    }

    #[test]
    fn the_wrong_layout_does_not_decode_by_luck() {
        // A 0xA0 stream read as 0x9B has no extended characters.
        let mut save = v3_save(sample_stream());
        save.header.version_magic = 0x9B;
        assert!(save.native_state().is_err());
    }

    /// A save under `.targets`; `None`, with a note, when absent.
    fn target_save(path: &str) -> Option<NativeSave> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets")
            .join(path);
        let Ok(file) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return None;
        };
        Some(NativeSave::parse(&file).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
    }

    /// The numbers the spec's probe reports for a real save.
    struct Expected {
        layout: StateLayout,
        map: i32,
        camera: (i32, i32),
        size: (u32, u32, u32),
        events: usize,
        hero: (i32, i32),
        graphic: Option<&'static str>,
    }

    fn check_target(path: &str, want: &Expected) {
        let Some(native) = target_save(path) else {
            return;
        };
        let state = native
            .native_state()
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(state.layout, want.layout, "{path}");
        assert_eq!(state.map.id, want.map, "{path}");
        assert_eq!(state.map.camera, want.camera, "{path}");
        assert_eq!(state.map.events.len(), want.events, "{path}");
        assert_eq!(state.hero.id, -2, "{path}");
        assert_eq!(state.hero.half_tile, want.hero, "{path}");
        assert_eq!(state.hero.direction, 2, "{path}");
        if let Some(graphic) = want.graphic {
            assert_eq!(state.hero.graphic, graphic, "{path}");
        }
        let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
        assert_eq!(ids, [-3, -4, -5, -6, -7], "{path}");
        assert_eq!(state.map.size, want.size, "{path}");
    }

    #[test]
    fn the_sample_golden_save_decodes() {
        check_target(
            "wolf_game/goldens/Save/SaveData01.sav",
            &Expected {
                layout: StateLayout::Version224,
                map: 1,
                camera: (352, 960),
                size: (40, 30, 3),
                events: 24,
                hero: (30, 46),
                graphic: Some("CharaChip/Special_Wolfarl.png"),
            },
        );
    }

    #[test]
    fn the_owner_save_of_the_sample_game_decodes_with_the_v3_layout() {
        check_target(
            "wolf_game/Save/SaveData01.sav",
            &Expected {
                layout: StateLayout::Version300,
                map: 1,
                camera: (352, 896),
                size: (40, 30, 3),
                events: 25,
                hero: (30, 42),
                graphic: None,
            },
        );
    }

    #[test]
    fn the_v3_golden_save_decodes() {
        check_target(
            "wolf_game_v3/goldens/Save/SaveData01.sav",
            &Expected {
                layout: StateLayout::Version300,
                map: 1,
                camera: (352, 960),
                size: (40, 30, 3),
                events: 25,
                hero: (30, 46),
                graphic: None,
            },
        );
    }

    #[test]
    fn the_v300_utf8_golden_save_decodes() {
        check_target(
            "v300_utf8/goldens/Save/SaveData01.sav",
            &Expected {
                layout: StateLayout::Version300Utf8,
                map: 190,
                camera: (0, 0),
                size: (20, 15, 3),
                events: 1,
                hero: (22, 16),
                graphic: Some("CharaChip/PC_Izumi.png"),
            },
        );
        let state = target_save("v300_utf8/goldens/Save/SaveData01.sav")
            .map(|native| native.native_state().unwrap());
        if let Some(state) = state {
            assert!(state.followers.iter().all(|f| f.half_tile == (22, 16)));
        }
    }

    #[test]
    fn the_owner_save_names_the_music_the_system_block_holds() {
        let Some(native) = target_save("wolf_game/Save/SaveData01.sav") else {
            return;
        };
        assert_eq!(
            native.native_state().unwrap().bgm,
            "BGM/Town05_Kagamiyomi.mid"
        );
        // The golden saves hold no music name.
        let Some(golden) = target_save("wolf_game/goldens/Save/SaveData01.sav") else {
            return;
        };
        assert_eq!(golden.native_state().unwrap().bgm, "");
    }

    #[test]
    fn v200_save_decodes_erased_flags_and_route_pointers() {
        let Some(native) = target_save("v200/Save/SaveData01.sav") else {
            return;
        };
        let state = native.native_state().unwrap();
        // Only event 21 was erased; events 19 and 20 are mid-route.
        let erased: Vec<_> = state
            .map
            .events
            .iter()
            .filter(|e| e.erased)
            .map(|e| e.id)
            .collect();
        assert_eq!(erased, [21]);
        let routes: Vec<_> = state
            .map
            .events
            .iter()
            .filter(|e| e.route_index != 0)
            .map(|e| (e.id, e.route_index))
            .collect();
        assert_eq!(routes, [(19, 1), (20, 1)]);
        assert!(!state.hero.erased);
        assert_eq!(state.hero.route_index, 0);
    }

    #[test]
    fn v200_save_decodes_state() {
        let Some(native) = target_save("v200/Save/SaveData01.sav") else {
            return;
        };
        let state = native.native_state().unwrap();
        assert_eq!(state.layout, StateLayout::Version200);
        assert_eq!(state.map.id, 4);
        assert_eq!(state.map.camera, (0, 0));
        assert_eq!(state.map.size, (20, 15, 3));
        let ids: Vec<_> = state.map.events.iter().map(|e| e.id).collect();
        assert_eq!(ids, (0..24).collect::<Vec<_>>());
        assert_eq!(
            (state.map.events[0].half_tile, state.map.events[0].direction),
            ((28, 12), 2)
        );
        assert_eq!(
            state.map.events[0].graphic,
            "CharaChip/[オブジェクト]扉.png"
        );
        assert_eq!(state.hero.id, -2);
        assert_eq!(state.hero.half_tile, (16, 14));
        assert_eq!(state.hero.direction, 8);
        assert_eq!(state.hero.graphic, "CharaChip/[キャラ]アヤ.png");
        assert_eq!(state.hero.opacity, 255, "Game.exe saved her visible");
        let followers: Vec<_> = state
            .followers
            .iter()
            .map(|f| (f.id, f.half_tile, f.direction, f.graphic.as_str()))
            .collect();
        assert_eq!(
            followers,
            [
                (-3, (16, 16), 4, ""),
                (-4, (18, 16), 4, ""),
                (-5, (20, 16), 4, ""),
                (-6, (22, 16), 4, ""),
                (-7, (24, 16), 4, ""),
            ]
        );
        assert!(state.tiles.is_some());
        // The system record is kept whole: no music, and the play time is its `u32` at byte 2.
        assert_eq!((state.bgm.as_str(), state.play_seconds), ("", Some(81)));
        assert_eq!(
            native.native_stream().unwrap().layout,
            StateLayout::Version200
        );
        // The pictures decode for a restore; the database is not restored yet.
        let tail = native.native_tail().expect("a v200 tail");
        assert_eq!(
            tail.pictures.len(),
            native.native_stream().unwrap().pictures.len()
        );
        assert!(tail.cdb.is_empty());
    }

    #[test]
    fn the_v200_save_holds_the_tiles_of_its_map_file() {
        let Some(native) = target_save("v200/Save/SaveData01.sav") else {
            return;
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/v200/Data/MapData/004二階東廊下.mps");
        let Ok(file) = std::fs::read(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let map = WolfMap::from_bytes(&file).unwrap();
        let tiles = native.native_state().unwrap().tiles.unwrap();
        let size = (map.width, map.height, map.layer_count);
        assert_eq!(MapTiles::from_rows(size, &map.tiles), Some(tiles));
    }

    #[test]
    fn the_v200_store_is_found_by_the_stream_walk() {
        let Some(native) = target_save("v200/Save/SaveData01.sav") else {
            return;
        };
        // Records 1 and 2 end at 0x24e1, then the store's token.
        assert_eq!(native.framed_variable_record(), Some(0x24e1 + 4));
        assert!(native.parse_variables().is_ok());
    }

    fn native_character(
        id: i32,
        half_tile: (i32, i32),
        graphic: &str,
        direction: i16,
    ) -> NativeCharacter {
        NativeCharacter {
            id,
            half_tile,
            graphic: graphic.to_owned(),
            direction,
            erased: false,
            kind: 0,
            route_index: 0,
            opacity: u8::MAX,
        }
    }

    fn state(map_id: i32) -> NativeState {
        NativeState {
            layout: StateLayout::Version224,
            map: NativeMapState {
                id: map_id,
                camera: (0, 0),
                size: (40, 30, 3),
                events: vec![
                    native_character(3, (21, 33), "CharaChip/Npc.png", 8),
                    native_character(0, (10, 12), "", 4),
                ],
            },
            bgm: "BGM/Town.mid".to_owned(),
            bgm_volume: 80,
            bgm_pitch: 120,
            bgm_pan: -30,
            play_seconds: Some(79),
            play_frames: Some(3622),
            tiles: None,
            hero: native_character(-2, (31, 47), "CharaChip/Hero.png", 6),
            followers: vec![
                native_character(-3, (30, 46), "CharaChip/Friend.png", 6),
                native_character(-4, (30, 44), "", 6),
            ],
        }
    }

    #[test]
    fn a_decoded_state_sets_the_map_the_hero_and_the_party() {
        let mut data = SaveData::default();
        data.apply_state(&state(12));
        assert_eq!(data.map_id, 12);
        // Half tiles halve to the tile the hero stands on; an odd one rounds
        // down.
        assert_eq!(data.position, (15, 23));
        assert_eq!(data.direction, 6);
        let sprites: Vec<_> = (0..PARTY_SLOTS).map(|i| data.party.sprite(i)).collect();
        assert_eq!(
            sprites,
            ["CharaChip/Hero.png", "CharaChip/Friend.png", "", "", "", ""]
        );
    }

    #[test]
    fn a_decoded_state_gives_the_opacity_the_hero_was_saved_with() {
        let mut data = SaveData::default();
        assert_eq!(data.hero_opacity, None, "an engine save says nothing");
        data.apply_state(&state(12));
        assert_eq!(data.hero_opacity, Some(u8::MAX));
        let mut hidden = state(12);
        hidden.hero.opacity = 0;
        data.apply_state(&hidden);
        assert_eq!(data.hero_opacity, Some(0));
    }

    #[test]
    fn a_decoded_state_keeps_every_map_event_by_id_in_half_tiles() {
        let mut data = SaveData::default();
        data.apply_state(&state(12));
        assert_eq!(
            data.events,
            [
                SavedEvent {
                    id: 3,
                    position: (21, 33),
                    graphic: "CharaChip/Npc.png".to_owned(),
                    direction: 8,
                    erased: false,
                    live: None,
                    route_index: Some(0),
                },
                SavedEvent {
                    id: 0,
                    position: (10, 12),
                    graphic: String::new(),
                    direction: 4,
                    erased: false,
                    live: None,
                    route_index: Some(0),
                },
            ]
        );
    }

    #[test]
    fn a_decoded_state_keeps_the_route_pointer_of_each_event() {
        let mut state = state(12);
        state.map.events[0].route_index = 4;
        let mut data = SaveData::default();
        data.apply_state(&state);
        let routes: Vec<_> = data.events.iter().map(|e| e.route_index).collect();
        assert_eq!(routes, [Some(4), Some(0)]);
    }

    #[test]
    fn a_decoded_state_keeps_the_music_playing_and_its_levels() {
        let mut data = SaveData::default();
        data.apply_state(&state(12));
        assert_eq!(data.bgm_file, "BGM/Town.mid");
        assert_eq!(
            data.bgm_levels,
            Some(BgmLevels {
                volume: 80,
                pitch: 120,
                pan: -30
            })
        );
    }

    #[test]
    fn a_decoded_state_keeps_the_erased_flag_of_kind_0_events_only() {
        // The original survives a load for a kind-0 character; a kind-1 event is set up again,
        // which clears it.
        let mut state = state(12);
        let flagged = |id, kind| NativeCharacter {
            erased: true,
            kind,
            ..native_character(id, (1, 1), "", 2)
        };
        state.map.events = vec![flagged(5, 0), flagged(6, 1)];
        state.map.events.push(native_character(7, (1, 1), "", 2));
        let mut data = SaveData::default();
        data.apply_state(&state);
        let erased: Vec<_> = data.events.iter().map(|e| (e.id, e.erased)).collect();
        assert_eq!(erased, [(5, true), (6, false), (7, false)]);
    }

    #[test]
    fn a_state_restores_its_play_time_from_the_seconds_word() {
        // The original counts wall-clock seconds, not / 60 (79 s at 3622 frames).
        let mut data = SaveData::default();
        data.apply_state(&state(1));
        assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&79));
        let mut wrapped = state(1);
        wrapped.play_seconds = Some(-5);
        data.apply_state(&wrapped);
        assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&0));
        // A stream not read as far as its play time leaves the store's.
        data.variables.system.insert(SYSTEM_PLAY_TIME, 12);
        let mut unread = state(1);
        unread.play_seconds = None;
        data.apply_state(&unread);
        assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&12));
    }

    #[test]
    fn a_state_takes_the_tiles_of_its_stream() {
        let mut data = SaveData::default();
        let mut with_tiles = state(1);
        with_tiles.tiles = Some(MapTiles {
            size: (1, 2, 1),
            ids: vec![7, 8],
        });
        data.apply_state(&with_tiles);
        assert_eq!(data.tiles, with_tiles.tiles);
        // A stream that takes its tiles from the map file leaves none.
        data.apply_state(&state(1));
        assert_eq!(data.tiles, None);
    }

    fn tiles(size: (u32, u32, u32), ids: Vec<i32>) -> MapTiles {
        MapTiles { size, ids }
    }

    #[test]
    fn saved_tiles_replace_the_map_files_in_the_maps_own_order() {
        // 2 x 2, one layer. The stream runs column by column: (0,0) (0,1) (1,0) (1,1).
        let mut map = crate::test_support::map(2, 2, &[&[1, 2, 3, 4]]);
        tiles((2, 2, 1), vec![10, 30, 20, 40]).apply_to(&mut map);
        assert_eq!(map.tiles, [10, 20, 30, 40]);
        assert_eq!((map.width, map.height, map.layer_count), (2, 2, 1));
    }

    #[test]
    fn a_saved_id_the_engine_cannot_hold_keeps_the_map_files_cell() {
        let mut map = crate::test_support::map(2, 1, &[&[5, 6], &[7, 8]]);
        tiles((2, 1, 2), vec![-1, 60, 70, -1]).apply_to(&mut map);
        assert_eq!(map.tiles, [5, 60, 70, 8]);
    }

    #[test]
    fn the_saved_size_wins_over_the_map_files() {
        // The file is 2 x 1 with one layer; the save is 3 x 2 with two. The file's cells stay
        // where a saved id is negative; places the file has none for are empty.
        let mut map = crate::test_support::map(2, 1, &[&[5, 6]]);
        let saved = tiles(
            (3, 2, 2),
            // Layer 0: columns 0, 1, 2 (rows 0, 1); layer 1 the same.
            vec![-1, 1, -1, 2, -1, 3, 4, 5, 6, 7, 8, 9],
        );
        saved.apply_to(&mut map);
        assert_eq!((map.width, map.height, map.layer_count), (3, 2, 2));
        assert_eq!(
            map.tiles,
            // Layer 0 rows: [5 6 empty] [1 2 3]; layer 1 rows: [4 6 8] [5 7 9].
            [5, 6, NO_TILE, 1, 2, 3, 4, 6, 8, 5, 7, 9]
        );
    }

    #[test]
    fn a_map_file_without_a_grid_has_empty_cells_where_a_saved_id_is_negative() {
        let mut map = crate::test_support::map(2, 1, &[]);
        map.width = 2;
        map.height = 1;
        map.layer_count = 1;
        tiles((2, 1, 1), vec![-1, 9]).apply_to(&mut map);
        assert_eq!(map.tiles, [NO_TILE, 9]);
    }

    #[test]
    fn a_record_that_is_not_a_whole_grid_changes_nothing() {
        let mut map = crate::test_support::map(2, 1, &[&[5, 6]]);
        let before = map.clone();
        tiles((2, 2, 1), vec![1, 2, 3]).apply_to(&mut map);
        assert_eq!(map, before);
    }

    #[test]
    fn a_state_without_a_map_leaves_the_save_as_it_was() {
        // Map id -1 is the stream's default: no map was ever entered.
        let mut data = SaveData::default();
        data.apply_state(&state(-1));
        assert_eq!(data, SaveData::default());
    }

    #[test]
    fn a_native_save_restores_its_state_through_from_bytes() {
        let Some(bytes) = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav"),
        )
        .ok() else {
            eprintln!("skipped: the Sample golden save is absent");
            return;
        };
        let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
        assert_eq!(data.map_id, 1);
        // Half tile (30, 46) is tile (15, 23).
        assert_eq!(data.position, (15, 23));
        assert_eq!(data.direction, 2);
        assert_eq!(data.party.leader(), "CharaChip/Special_Wolfarl.png");
        assert_eq!(data.events.len(), 24);
        assert!(data.events.iter().all(|e| e.id >= 0));
        // The variables still come from the store, and the play time (43 seconds at
        // 1993 frames) from the system block.
        let native = NativeSave::parse(&bytes).unwrap();
        let (mut variables, commons) = native.parse_variables().unwrap();
        variables.system.insert(SYSTEM_PLAY_TIME, 43);
        assert_eq!(data.variables, variables);
        assert_eq!(data.common_selves, commons);
    }

    #[test]
    fn a_v200_save_restores_its_map_hero_and_variables() {
        let Some(bytes) = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets/v200/Save/SaveData01.sav"),
        )
        .ok() else {
            eprintln!("skipped: Fixture Game save is absent");
            return;
        };
        let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
        // Half tile (16, 14) is tile (8, 7).
        assert_eq!((data.map_id, data.position, data.direction), (4, (8, 7), 8));
        assert_eq!(data.party.leader(), "CharaChip/[キャラ]アヤ.png");
        assert_eq!(data.events.len(), 24);
        assert!(data.tiles.is_some());
        // The tail restores the pictures; the changeable database stays unset.
        assert!(data.pictures.is_some());
        assert!(data.cdb.is_none());
        assert_eq!(
            data.screen_tone.map(|t| t.offsets()),
            Some([-127, -127, -51])
        );
        // The variables come from the store; the play time (system variable 29, 81 seconds) is
        // the state stream's.
        let native = NativeSave::parse(&bytes).unwrap();
        let (variables, commons) = native.parse_variables().unwrap();
        let mut restored = data.variables.clone();
        assert_eq!(restored.system.remove(&SYSTEM_PLAY_TIME), Some(81));
        assert_eq!(restored, variables);
        assert_eq!(data.common_selves, commons);
    }

    // ---- the tail: pictures and the changeable database (stage D2) ----------

    /// A picture to write: the values a restore uses, the others zero.
    struct Pic {
        id: i32,
        text: &'static str,
        is_text: bool,
        is_window: bool,
        window: (i32, i32),
        position: (i32, i32),
        pattern: i32,
        opacity: i32,
        zoom: (i32, i32),
        angle: i32,
        z_order: i32,
        corners: Option<[(i32, i32); 4]>,
        frames: i32,
        /// The start half of the position, when it is not the target's.
        start_position: Option<(i32, i32)>,
    }

    fn pic(id: i32, text: &'static str) -> Pic {
        Pic {
            id,
            text,
            is_text: false,
            is_window: false,
            window: (1, 1),
            position: (0, 0),
            pattern: 1,
            opacity: 255,
            zoom: (100, 100),
            angle: 0,
            z_order: 0,
            corners: None,
            frames: -1,
            start_position: None,
        }
    }

    fn picture(w: &mut W, layout: StateLayout, p: &Pic) {
        w.i32(p.id);
        w.zeros(2 + 2); // The record's next fields
        w.u8(u8::from(p.is_text));
        w.u8(u8::from(p.is_window));
        if layout == StateLayout::Version300 {
            w.s32(p.text);
        } else {
            w.s16(p.text);
        }
        let start = p.start_position.unwrap_or(p.position);
        for v in [p.position.0, p.position.1, start.0, start.1] {
            w.i32(v);
        }
        for v in [
            p.window.0, p.window.1, p.pattern, p.opacity, p.opacity, 0, p.frames, 1,
        ] {
            w.i32(v);
        }
        for v in [p.zoom.0, p.zoom.1, p.zoom.0, p.zoom.1] {
            w.i32(v);
        }
        w.i32(p.angle);
        w.i32(p.angle);
        w.zeros(6 * 4);
        w.i32(0x0064_6464);
        w.i32(0x0064_6464);
        w.zeros(8 * 4);
        w.zeros(8 * 4);
        w.zeros(2);
        w.u8(u8::from(p.corners.is_some()));
        let corners = p.corners.unwrap_or_default();
        for _ in 0..2 {
            for c in corners {
                w.i32(c.0);
            }
            for c in corners {
                w.i32(c.1);
            }
        }
        w.zeros(50 * 4);
        // A vector of two vectors, of one word and none.
        w.i32(2);
        w.i32(1);
        w.i32(9);
        w.i32(0);
        for v in [0, 0, 0, 0, 0, 0, 0, p.z_order, 1] {
            w.i32(v);
        }
        if layout != StateLayout::Version300Utf8 {
            // The flag, and the 13 words it announces.
            w.u8(1);
            w.zeros(13 * 4);
        }
    }

    /// One CDB type: its unknown word, its index infos and its rows (the
    /// integer values, then the strings).
    struct CdbType {
        unknown: i32,
        infos: Vec<i32>,
        rows: Vec<(Vec<i32>, Vec<&'static str>)>,
    }

    fn cdb_type(w: &mut W, t: &CdbType) {
        w.i32(-2);
        w.i32(t.unknown);
        w.i32(i32::try_from(t.infos.len()).unwrap());
        if t.unknown == 0x1D4C0 {
            w.s32("note");
        }
        for &info in &t.infos {
            w.i32(info);
        }
        w.i32(i32::try_from(t.rows.len()).unwrap());
        for (ints, strings) in &t.rows {
            for &v in ints {
                w.i32(v);
            }
            for s in strings {
                w.s32(s);
            }
        }
    }

    /// The party type and an actor type with a name, a level and a nested
    /// string field.
    fn cdb_types() -> Vec<CdbType> {
        vec![
            CdbType {
                unknown: 7,
                infos: vec![2000, 1000, 1001, 2001],
                rows: vec![
                    (vec![5, 99], vec!["Wolfarl", "Guide"]),
                    (vec![-1, 0], vec!["", "x"]),
                ],
            },
            CdbType {
                unknown: 0x1D4C0,
                infos: vec![1000, 1001, 1002],
                rows: vec![(vec![0, 12, -1], vec![])],
            },
        ]
    }

    /// The tail after the hero block: the picture section, the list, the
    /// marker, the database and the closing bytes.
    fn tail_bytes(layout: StateLayout, pictures: &[Pic], list: usize) -> Vec<u8> {
        let mut w = W::default();
        w.i16(i16::try_from(pictures.len()).unwrap());
        for p in pictures {
            picture(&mut w, layout, p);
        }
        w.i32(i32::try_from(list).unwrap());
        for _ in 0..list {
            w.s32("list entry");
            w.zeros(12);
        }
        w.u8(0x6f);
        let types = cdb_types();
        w.i32(i32::try_from(types.len()).unwrap());
        for t in &types {
            cdb_type(&mut w, t);
        }
        w.u8(0);
        w.u8(0x19);
        w.0
    }

    fn native_with_tail(layout: StateLayout, tail: &[u8]) -> NativeSave {
        let events = events();
        let followers = followers();
        let hero = spec(-2, (30, 46), "CharaChip/Hero.png", 2);
        let mut bytes = build(&Stream {
            layout,
            map_id: 12,
            camera: (352, 960),
            size: (2, 3, 2),
            events: &events,
            bgm: "",
            hero: &hero,
            followers: &followers,
        });
        // `build` ends with 16 bytes the decoder never reads.
        bytes.truncate(bytes.len() - 16);
        bytes.extend_from_slice(tail);
        let magic = match layout {
            StateLayout::Version200 => unreachable!("`build` writes the later layouts"),
            StateLayout::Version300Utf8 => 0x9B,
            StateLayout::Version224 => 0x9E,
            StateLayout::Version300 => 0xA0,
        };
        NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: magic,
            },
            bytes,
            [1, 2, 3],
        )
    }

    const LAYOUTS: [StateLayout; 3] = [
        StateLayout::Version300Utf8,
        StateLayout::Version224,
        StateLayout::Version300,
    ];

    fn pictures_under_test() -> Vec<Pic> {
        vec![
            Pic {
                position: (12, -4),
                pattern: 3,
                opacity: 128,
                zoom: (50, 75),
                angle: 900,
                z_order: -7,
                ..pic(5000, "Picture/COM_Black.png")
            },
            Pic {
                is_text: true,
                ..pic(7, "Hello\\nworld")
            },
            Pic {
                is_window: true,
                window: (96, 32),
                ..pic(8, "SystemFile/WindowBase.png")
            },
            Pic {
                corners: Some([(1, 2), (30, 4), (5, 60), (70, 80)]),
                frames: 12,
                start_position: Some((3, 3)),
                ..pic(9, "Picture/Moving.png")
            },
        ]
    }

    #[test]
    fn the_stream_writes_back_the_bytes_it_read_in_every_layout() {
        for layout in LAYOUTS {
            let native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 2));
            let stream = native
                .native_stream()
                .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
            assert_eq!(stream.layout, layout);
            assert_eq!(stream.write(), native.state(), "{layout:?}");
            assert_eq!(stream.pictures.len(), 4);
            assert_eq!(stream.list.len(), 2);
            assert_eq!(stream.trailer, [0x19]);
        }
    }

    #[test]
    fn a_typed_field_changes_only_its_own_bytes() {
        for layout in LAYOUTS {
            let native = native_with_tail(layout, &tail_bytes(layout, &[], 0));
            let mut stream = native.native_stream().expect("stream");
            stream.hero_block.hero.half_tile = (31, 47);
            stream.map.camera.0 += 4;
            let written = stream.write();
            assert_eq!(written.len(), native.state().len(), "{layout:?}");
            let changed = written
                .iter()
                .zip(native.state())
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(changed, 3, "{layout:?}: two half tiles and one camera byte");
            let reread = NativeSave::new(native.header.clone(), written, native.keys)
                .native_state()
                .expect("state");
            assert_eq!(reread.hero.half_tile, (31, 47));
            assert_eq!(
                reread.map.camera.0,
                native.native_state().unwrap().map.camera.0 + 4
            );
        }
    }

    #[test]
    fn the_hero_opacity_is_the_word_the_character_block_holds() {
        for layout in LAYOUTS {
            let native = native_with_tail(layout, &tail_bytes(layout, &[], 0));
            assert_eq!(
                native.native_state().expect("state").hero.opacity,
                u8::MAX,
                "{layout:?}: a fresh hero is opaque"
            );
            let mut stream = native.native_stream().expect("stream");
            stream.hero_block.hero.raw_48_4a.bytes[..2].copy_from_slice(&0i16.to_le_bytes());
            let hidden = NativeSave::new(native.header.clone(), stream.write(), native.keys)
                .native_state()
                .expect("state");
            assert_eq!(hidden.hero.opacity, 0, "{layout:?}");
            // A word past the byte range clamps to it.
            let mut stream = native.native_stream().expect("stream");
            stream.hero_block.hero.raw_48_4a.bytes[..2].copy_from_slice(&300i16.to_le_bytes());
            let clamped = NativeSave::new(native.header.clone(), stream.write(), native.keys)
                .native_state()
                .expect("state");
            assert_eq!(clamped.hero.opacity, u8::MAX, "{layout:?}: clamped");
        }
    }

    #[test]
    fn a_stream_cut_anywhere_is_an_error_not_a_panic() {
        let native = native_with_tail(
            StateLayout::Version300,
            &tail_bytes(StateLayout::Version300, &pictures_under_test(), 1),
        );
        let full = native.state().to_vec();
        // The last byte is the container's `0x19`, after the closing zero.
        for len in 0..full.len() - 1 {
            let cut = NativeSave::new(native.header.clone(), full[..len].to_vec(), native.keys);
            assert!(cut.native_stream().is_err(), "cut at {len}");
        }
        let closed = NativeSave::new(
            native.header.clone(),
            full[..full.len() - 1].to_vec(),
            native.keys,
        );
        assert_eq!(closed.native_stream().expect("stream").trailer, []);
    }

    #[test]
    fn the_tail_decodes_in_every_layout() {
        for layout in LAYOUTS {
            let native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 2));
            let tail = native
                .native_tail()
                .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
            assert_eq!(tail.unread, 1, "{layout:?}");
            let [a, b, c, d] = &tail.pictures[..] else {
                panic!("{layout:?}: {} pictures", tail.pictures.len());
            };
            assert_eq!((a.id, a.text.as_str()), (5000, "Picture/COM_Black.png"));
            assert_eq!(a.position, (12, -4));
            assert_eq!(
                (a.pattern, a.opacity, a.zoom, a.angle),
                (3, 128, (50, 75), 900)
            );
            assert_eq!(a.z_order, -7);
            assert!(!a.is_moving() && !a.halves_differ && a.free_transform.is_none());
            assert!(b.is_text && !b.is_window);
            assert!(c.is_window && !c.is_text);
            assert_eq!(c.window_size, (96, 32));
            assert!(d.is_moving());
            assert!(d.halves_differ, "its position halves differ");
            assert_eq!(d.free_transform, Some([(1, 2), (30, 4), (5, 60), (70, 80)]));
            assert_eq!(tail.moving_pictures(), 1);
            assert_eq!(tail.cdb.len(), 2);
            let party = &tail.cdb[0];
            assert_eq!(party.index_infos, [2000, 1000, 1001, 2001]);
            assert_eq!(party.rows[0].int_values, [5, 99]);
            assert_eq!(party.rows[0].string_values[0].as_str(), "Wolfarl");
            assert_eq!(party.rows[1].int_values, [-1, 0]);
            assert_eq!(tail.cdb[1].rows[0].int_values, [0, 12, -1]);
        }
    }

    #[test]
    fn a_picture_less_tail_is_empty_and_a_restored_picture_is_settled() {
        let native = native_with_tail(
            StateLayout::Version224,
            &tail_bytes(StateLayout::Version224, &[], 0),
        );
        assert!(native.native_tail().unwrap().pictures.is_empty());

        let native = native_with_tail(
            StateLayout::Version300,
            &tail_bytes(StateLayout::Version300, &pictures_under_test(), 0),
        );
        let tail = native.native_tail().unwrap();
        let restored: Vec<_> = tail.pictures.iter().map(NativePicture::restored).collect();
        assert_eq!(restored[0].look.x, 12);
        assert_eq!(restored[0].look.opacity, 128);
        assert_eq!(restored[0].pattern, 3);
        assert_eq!(restored[0].z_order, -7);
        assert_eq!(
            restored[0].source,
            PictureSource::File("Picture/COM_Black.png".into())
        );
        assert!(matches!(restored[1].source, PictureSource::Text(_)));
        assert_eq!(
            restored[2].source,
            PictureSource::Window {
                file: "SystemFile/WindowBase.png".into(),
                width: 96,
                height: 32
            }
        );
        // The moving picture is put at its target.
        assert_eq!(
            restored[3].look.free_transform,
            Some([(1, 2), (30, 4), (5, 60), (70, 80)])
        );
    }

    #[test]
    fn every_truncation_of_the_tail_is_a_clean_error() {
        for layout in LAYOUTS {
            let tail = tail_bytes(layout, &pictures_under_test(), 1);
            let full = native_with_tail(layout, &tail);
            let stream = full.state().to_vec();
            let head = stream.len() - tail.len();
            let save = |n: usize| native_with_tail_state(layout, stream[..n].to_vec());
            // Without the container's last byte the section is still whole.
            assert_eq!(save(stream.len() - 1).native_tail().unwrap().unread, 0);
            for n in 0..stream.len() - 1 {
                assert_eq!(
                    save(n).native_tail(),
                    Err(StateError::Truncated),
                    "{layout:?} cut at {n} (the tail starts at {head})"
                );
            }
        }
    }

    fn native_with_tail_state(layout: StateLayout, state: Vec<u8>) -> NativeSave {
        let mut native = native_with_tail(layout, &[]);
        native.state = state;
        native
    }

    /// `tail_bytes` with a few picture-less sections replaced.
    fn hostile(
        layout: StateLayout,
        edit: impl FnOnce(&mut Vec<u8>),
    ) -> Result<NativeTail, StateError> {
        let mut tail = tail_bytes(layout, &[], 0);
        edit(&mut tail);
        native_with_tail(layout, &tail).native_tail()
    }

    #[test]
    fn hostile_tails_fail_without_allocating() {
        let layout = StateLayout::Version224;
        // The picture count is an i16: negative is not a count.
        assert_eq!(
            hostile(layout, |t| t[..2].copy_from_slice(&(-1i16).to_le_bytes())),
            Err(StateError::Malformed)
        );
        // 32767 pictures in a stream with none.
        assert_eq!(
            hostile(layout, |t| t[..2].copy_from_slice(&i16::MAX.to_le_bytes())),
            Err(StateError::Truncated)
        );
        // A list count far past the stream.
        assert_eq!(
            hostile(layout, |t| t[2..6].copy_from_slice(&i32::MAX.to_le_bytes())),
            Err(StateError::Truncated)
        );
        // The marker.
        assert_eq!(hostile(layout, |t| t[6] = 0x6e), Err(StateError::Malformed));
        // A type count far past the stream, and a negative one.
        for count in [i32::MAX, -1] {
            assert_eq!(
                hostile(layout, |t| t[7..11].copy_from_slice(&count.to_le_bytes())),
                Err(StateError::Truncated)
            );
        }
        // A type that is not announced by the separator.
        assert_eq!(
            hostile(layout, |t| t[11..15].copy_from_slice(&5i32.to_le_bytes())),
            Err(StateError::Malformed)
        );
        // The closing byte.
        assert_eq!(
            hostile(layout, |t| {
                let n = t.len();
                t[n - 2] = 1;
            }),
            Err(StateError::Malformed)
        );
    }

    #[test]
    fn hostile_database_sizes_are_malformed() {
        let layout = StateLayout::Version300Utf8;
        let mut w = W::default();
        w.i16(0);
        w.i32(0);
        w.u8(0x6f);
        w.i32(1);
        w.i32(-2);
        w.i32(0);
        w.i32(1_000_000); // fields size
        let sized = native_with_tail(layout, &w.0).native_tail();
        assert_eq!(sized, Err(StateError::Malformed));

        let mut w = W::default();
        w.i16(0);
        w.i32(0);
        w.u8(0x6f);
        w.i32(1);
        w.i32(-2);
        w.i32(0);
        w.i32(0); // no fields
        w.i32(1_000_000); // rows
        assert_eq!(
            native_with_tail(layout, &w.0).native_tail(),
            Err(StateError::Malformed)
        );
    }

    #[test]
    fn an_undecoded_build_has_no_tail() {
        let mut native = native_with_tail(
            StateLayout::Version224,
            &tail_bytes(StateLayout::Version224, &[], 0),
        );
        native.header.version_magic = 0x9C;
        assert_eq!(
            native.native_tail(),
            Err(StateError::UnsupportedVersion(0x9C))
        );
    }

    #[test]
    fn a_cdb_cell_reads_by_type_row_and_field() {
        let native = native_with_tail(
            StateLayout::Version224,
            &tail_bytes(StateLayout::Version224, &[], 0),
        );
        let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
        // Field 1 of type 0 is its first number (slot 0), field 0 its first
        // string.
        assert_eq!(native.get_int(cell(0, 0, 1)), Some(5));
        assert_eq!(native.get_int(cell(0, 0, 2)), Some(99));
        assert_eq!(native.get_string(cell(0, 0, 0)).as_deref(), Some("Wolfarl"));
        assert_eq!(native.get_string(cell(0, 0, 3)).as_deref(), Some("Guide"));
        assert_eq!(native.get_int(cell(1, 0, 1)), Some(12));
        // Out of range, and the wrong kind, hold nothing.
        for var in [cell(2, 0, 0), cell(0, 2, 1), cell(0, 0, 4), cell(0, 0, 0)] {
            assert_eq!(native.get_int(var), None, "{var}");
        }
        assert_eq!(native.get_string(cell(0, 0, 1)), None);
        assert_eq!(native.get_string(cell(5, 0, 0)), None);
    }

    /// The golden or reference save `path` of `.targets` as the one slot-1 file of a
    /// [`Saves`] reading strings as `encoding`; `None` when absent.
    fn saves_of(path: &str, encoding: WolfEncoding) -> Option<Saves> {
        let file = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets")
                .join(path),
        )
        .ok()?;
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &file);
        Some(Saves::new(Rc::new(files)).with_encoding(encoding))
    }

    /// Cell `field` of row `row` of CDB type `type_id`.
    fn cdb_cell(type_id: i32, row: i32, field: i32) -> i32 {
        1_100_000_000 + type_id * 1_000_000 + row * 100 + field
    }

    #[test]
    fn the_cdb_strings_of_a_utf8_game_read_as_utf8() {
        // Type 0 row 0 of the v3 and the UTF-8 3.x game golden saves (the slot list's name, class and
        // sprite); under the default Shift-JIS they are mojibake.
        for path in [
            "wolf_game_v3/goldens/Save/SaveData01.sav",
            "v300_utf8/goldens/Save/SaveData01.sav",
        ] {
            let Some(saves) = saves_of(path, WolfEncoding::Utf8) else {
                eprintln!("skipped: {path} is absent");
                continue;
            };
            let row = |field| saves.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, field));
            assert_eq!(row(0), "ヒーローさん", "{path}");
            assert_eq!(row(1), "勇者", "{path}");
            assert_eq!(row(2), "CharaChip/Chara_Hero3_USM.png", "{path}");
            assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 5)), 99);
            let unaware = saves_of(path, WolfEncoding::ShiftJis).unwrap();
            assert_ne!(
                unaware.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 0)),
                "ヒーローさん",
                "{path}"
            );
        }
    }

    #[test]
    fn a_string_variable_of_a_utf8_save_reads_as_utf8() {
        // `S[8]` of the UTF-8 3.x game golden save; no v3 save holds a non-empty string variable.
        let Some(saves) = saves_of("v300_utf8/goldens/Save/SaveData01.sav", WolfEncoding::Utf8)
        else {
            return;
        };
        assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_008), "ﾌﾛｰﾄﾁｬﾝ");
        assert_eq!(saves.encoding(), WolfEncoding::Utf8);
    }

    #[test]
    fn the_sample_and_v200_saves_keep_reading_their_encoding() {
        // Sample: UTF-8, English strings; the v2 game: Shift-JIS.
        if let Some(saves) = saves_of("wolf_game/goldens/Save/SaveData01.sav", WolfEncoding::Utf8) {
            let name = |s: &Saves| s.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 0));
            assert_eq!(name(&saves), "The Hero");
            assert_eq!(
                name(&saves.clone().with_encoding(WolfEncoding::ShiftJis)),
                "The Hero"
            );
        }
        let Some(saves) = saves_of("v200/Save/SaveData01.sav", WolfEncoding::ShiftJis) else {
            return;
        };
        assert_eq!(
            saves.string(1, DEFAULT_SAVE_PATH, 3_000_002),
            "2F:East Hall"
        );
        // Writing a Japanese string stores Shift-JIS bytes and reads back through the same encoding.
        assert!(saves.set_string(1, DEFAULT_SAVE_PATH, 3_000_004, "日本語"));
        assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_004), "日本語");
        let raw = saves.read(1, DEFAULT_SAVE_PATH).unwrap();
        let stored = NativeSave::parse(&raw).unwrap();
        assert!(
            stored
                .state()
                .windows(6)
                .any(|w| w == encode_shift_jis("日本語").as_slice())
        );
    }

    #[test]
    fn a_load_decodes_the_strings_of_a_utf8_save() {
        // `SaveData::from_bytes` takes the encoding: the CDB of the loaded data holds the UTF-8 text.
        let Ok(bytes) = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets/wolf_game_v3/goldens/Save/SaveData01.sav"),
        ) else {
            return;
        };
        let name = |encoding| {
            let data = SaveData::from_bytes(&bytes, encoding).unwrap();
            let cdb = data.cdb.unwrap();
            assert_eq!(cdb.len(), 20);
            cdb[0].rows[0].string_values[0].to_string()
        };
        assert_eq!(name(WolfEncoding::Utf8), "ヒーローさん");
        assert_ne!(name(WolfEncoding::ShiftJis), "ヒーローさん");
    }

    #[test]
    fn the_slot_list_reads_the_cdb_of_a_native_save() {
        let native = native_with_tail(
            StateLayout::Version224,
            &tail_bytes(StateLayout::Version224, &[], 0),
        );
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &native.to_bytes());
        let saves = Saves::new(Rc::new(files));
        let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(1, 0, 1)), 12);
        assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, cell(0, 0, 0)), "Wolfarl");
        // Out of range reads 0 and "", the map and common self variables 0.
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(40, 0, 0)), 0);
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(0, 9, 1)), 0);
        assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, cell(0, 0, 9)), "");
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_100_001), 0);
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_600_001), 0);
        // A missing slot reads nothing.
        assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, cell(1, 0, 1)), 0);
        // User and system database cells are not saved.
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_000_000_001), 0);
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_300_000_001), 0);
    }

    #[test]
    fn a_native_save_load_carries_its_cdb_and_pictures() {
        // The Sample golden holds no picture; the UTF-8 3.x game one holds the
        // black one.
        for (path, types, picture_ids) in [
            ("wolf_game/goldens/Save/SaveData01.sav", 20, Vec::new()),
            ("v300_utf8/goldens/Save/SaveData01.sav", 80, vec![5000]),
        ] {
            let Ok(bytes) = std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.targets")
                    .join(path),
            ) else {
                eprintln!("skipped: {path} is absent");
                continue;
            };
            let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
            assert_eq!(data.cdb.as_ref().map(Vec::len), Some(types), "{path}");
            let ids: Vec<_> = data.pictures.iter().flatten().map(|p| p.id).collect();
            assert_eq!(ids, picture_ids, "{path}");
        }
        // An engine save holds neither: the load keeps the engine's.
        let engine =
            SaveData::from_bytes(&SaveData::default().to_bytes(), WolfEncoding::ShiftJis).unwrap();
        assert_eq!((engine.cdb, engine.pictures), (None, None));
    }

    /// The numbers the spec gives for the real saves' tails.
    fn check_tail(path: &str, types: usize) -> Option<NativeTail> {
        let native = target_save(path)?;
        let tail = native
            .native_tail()
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(tail.cdb.len(), types, "{path}");
        // The walk ends on exactly `00 19`.
        assert_eq!(tail.unread, 1, "{path}");
        assert_eq!(
            &native.state()[native.state().len() - 2..],
            [0, 0x19],
            "{path}"
        );
        let rows = |t: usize| tail.cdb[t].rows.len();
        assert_eq!((rows(0), rows(19)), (17, 200), "{path}");
        assert_eq!(tail.cdb[0].index_infos.len(), 59, "{path}");
        assert_eq!(tail.cdb[6].rows[0].int_values[0], 0, "{path}");
        Some(tail)
    }

    #[test]
    fn the_sample_golden_tail_holds_the_cdb_and_no_pictures() {
        let Some(tail) = check_tail("wolf_game/goldens/Save/SaveData01.sav", 20) else {
            return;
        };
        assert!(tail.pictures.is_empty());
        assert_eq!(tail.cdb[6].rows[0].int_values, [0, 12, -1, -1, -1, -1, -1]);
        assert_eq!(
            &tail.cdb[0].rows[0].int_values[..6],
            [1, 99, 50, 50, 20, 20]
        );
        // Actor 12 (party slot 1): level 5, "Wolfarl".
        let wolfarl = &tail.cdb[0].rows[12];
        assert_eq!(wolfarl.int_values[0], 5);
        assert_eq!(wolfarl.string_values[0].as_str(), "Wolfarl");
    }

    #[test]
    fn the_owner_and_v3_golden_tails_hold_the_same_database_shape() {
        for path in [
            "wolf_game/Save/SaveData01.sav",
            "wolf_game_v3/goldens/Save/SaveData01.sav",
        ] {
            if let Some(tail) = check_tail(path, 20) {
                assert!(tail.pictures.is_empty(), "{path}");
                assert_eq!(tail.cdb[6].rows[0].int_values[1], 12, "{path}");
            }
        }
    }

    #[test]
    fn the_v300_utf8_golden_tail_holds_one_picture_and_80_types() {
        let Some(tail) = check_tail("v300_utf8/goldens/Save/SaveData01.sav", 80) else {
            return;
        };
        let [black] = &tail.pictures[..] else {
            panic!("{} pictures", tail.pictures.len());
        };
        assert_eq!(black.id, 5000);
        assert_eq!(black.text, "Picture/COM_Black.png");
        assert!(!black.is_text && !black.is_window);
        assert_eq!(
            (black.pattern, black.opacity, black.zoom, black.angle),
            (1, 255, (100, 100), 0)
        );
        assert_eq!((black.position, black.z_order), ((0, 0), 0));
        assert_eq!(black.free_transform, None);
        assert!(!black.is_moving() && !black.halves_differ);
        assert_eq!(tail.moving_pictures(), 0);
    }

    #[test]
    fn the_real_saves_cdb_reads_through_the_slot_list() {
        let Ok(bytes) = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav"),
        ) else {
            eprintln!("skipped: the Sample golden save is absent");
            return;
        };
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &bytes);
        let saves = Saves::new(Rc::new(files));
        let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
        // Party slot 1 is actor 12: its level and name.
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(6, 0, 1)), 12);
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(0, 12, 4)), 5);
        assert_eq!(
            saves.string(1, DEFAULT_SAVE_PATH, cell(0, 12, 0)),
            "Wolfarl"
        );
    }
}
