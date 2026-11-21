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

use wolf_parsers::save_cipher::{
    NativeSaveCipher, RECORD_DELIMITER, SaveCipherError, SaveHeaderRecord,
};
use wolf_parsers::text::{WolfEncoding, WolfString, decode_shift_jis, encode_shift_jis};
use wolf_parsers::{DbRawDataRow, DbTypeDat, DbValueIndex, WolfMap};

use crate::audio::bgm_pitch_percent;
use crate::collision::NO_TILE;
use crate::contact::HalfPoint;
use crate::map_info::FollowerPlace;
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::native_patch::{PatchRefusal, PatchReport};
use crate::native_stream::{
    BgsChannelState, Character, MOVE_SPEED_AT, NativeStream, Picture, ROUTE_INDEX_AT, RawText,
    StateReader, SystemPart,
};
use crate::party::{PARTY_SLOTS, Party};
use crate::picture::{
    Anchor, BlendMode, Corners, PictureLook, PictureSource, PictureTraits, RestoredPicture,
};
use crate::save_pictures;
use crate::screen::{MapZoom, ScreenTone};
use crate::text_codes::expand;
use crate::var_table::VarTable;
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, DbRef, EventScope, SELF_VARIABLE_COUNT,
    VarRef, VariableStore,
};

/// System variable 24, "\[RO] Save Data Read Check (1:Success)".
pub const SYSTEM_SAVE_READ_CHECK: u32 = 24;

/// System variable 25, "Current Save (0+)": the slot the running game was
/// loaded from (set by command 220's load).
pub const SYSTEM_CURRENT_SAVE: u32 = 25;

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
    /// The game's declared bank capacities, for the variable store of a save
    /// written with no base to copy it from ([`NativeSave::fresh_base`]).
    bank_capacities: Option<[usize; 10]>,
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
            bank_capacities: None,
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
        let (bytes, written, report, holds_pictures) = match self.native_bytes(path, &data) {
            Ok((bytes, report, holds_pictures)) => {
                let written = if report.rebuilt_map {
                    SaveWrite::NativeRebuilt
                } else {
                    SaveWrite::Native
                };
                (bytes, written, report, holds_pictures)
            }
            Err(skip) => (
                data.to_bytes(),
                SaveWrite::Snapshot(skip),
                PatchReport::default(),
                false,
            ),
        };
        if !files.write(&file, &bytes) {
            return (SaveWrite::Failed, report);
        }
        // A save that cannot hold the pictures gets them in a file of their own; a stale one
        // is told by its fingerprint.
        if !holds_pictures && let Some(pictures) = &data.pictures {
            files.write(
                &save_pictures::file_of(&file),
                &save_pictures::encode(pictures, &bytes),
            );
        }
        (written, report)
    }

    /// The Game.exe save holding `data`, written over a base.
    fn native_bytes(
        &self,
        path: &str,
        data: &SaveData,
    ) -> Result<(Vec<u8>, PatchReport, bool), NativeSkip> {
        let magic = self.native_magic.ok_or(NativeSkip::UnknownBuild)?;
        if data.camera.is_none() {
            return Err(NativeSkip::NoGameState);
        }
        let patched = |base: &Rc<NativeSave>| {
            let mut stream = base.native_stream().map_err(|_| NativeSkip::NoBase)?;
            let report = stream
                .patch(data, self.encoding)
                .map_err(|refusal| match refusal {
                    PatchRefusal::Map { .. } => NativeSkip::Map,
                    PatchRefusal::EventIds => NativeSkip::Events,
                    PatchRefusal::TileSize => NativeSkip::TileSize,
                })?;
            Ok::<_, NativeSkip>((stream, report))
        };
        // A base of another build, or of a map the engine's state does not fit, is
        // not written over: the save is rebuilt from a fresh base.
        // When no fresh base can be built, the reason the original base was skipped stays.
        let rebuilt = |skip: NativeSkip| {
            let base = self.fresh_base(magic, data).map_err(|_| skip)?;
            let (stream, report) = patched(&base)?;
            Ok::<_, NativeSkip>((base, stream, report))
        };
        let (base, stream, report) = match self.base(path, magic, data) {
            Ok(base) => match patched(&base) {
                Ok((stream, report)) => (base, stream, report),
                Err(skip @ (NativeSkip::Map | NativeSkip::Events | NativeSkip::TileSize)) => {
                    rebuilt(skip)?
                }
                Err(skip) => return Err(skip),
            },
            Err(skip @ NativeSkip::Layout) => rebuilt(skip)?,
            Err(skip) => return Err(skip),
        };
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
        // Every layout, the `0x7D` one included, holds the pictures in its stream.
        Ok((bytes, report, true))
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

    /// A save with the state of a game that has never been saved, in a
    /// container of fresh keys and entropy, for a build whose layout is
    /// decoded; `None` for any other build.
    fn fresh_native(&self) -> Option<NativeSave> {
        let magic = self.native_magic?;
        let layout = StateLayout::from_magic(magic)?;
        let banks = self.bank_capacities.as_ref().map(|banks| banks.as_slice());
        let base = NativeSave::fresh_base(layout, &self.title, self.encoding, banks)
            .ok()?
            .with_version_magic(magic);
        let keys = [self.random(), self.random(), self.random()];
        let container = match base.container {
            NativeContainer::V2 => NativeContainer::V2,
            NativeContainer::V3 { .. } => NativeContainer::V3 {
                salt: self.random(),
                byte11: self.random(),
                byte14: self.random(),
            },
        };
        Some(
            NativeSave::new(base.header.clone(), base.state().to_vec(), keys)
                .with_container(container)
                .with_encoding(self.encoding),
        )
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

    /// The save file of `slot` and `path` as a Game.exe save, decoded once while its bytes stay
    /// the same: the file is read every time (another program may have written it) but only
    /// decrypted and walked when it changed. `Err(())` when there is no such file;
    /// `Ok((bytes, None))` when it is not a Game.exe save.
    #[allow(clippy::type_complexity)]
    fn read_native(&self, slot: i32, path: &str) -> Result<(Vec<u8>, Option<Rc<NativeSave>>), ()> {
        let file = save_file_name(slot, path).ok_or(())?;
        let bytes = self.files.as_ref().ok_or(())?.read(&file).ok_or(())?;
        let mut reads = self.reads.borrow_mut();
        if let Some(read) = reads.get(&file)
            && read.encoding == self.encoding
            && read.bytes == bytes
        {
            return Ok((bytes, read.save.clone()));
        }
        let save = self.native(&bytes).ok().map(Rc::new);
        if reads.len() >= READ_CACHE_FILES && !reads.contains_key(&file) {
            reads.clear();
        }
        reads.insert(
            file,
            ReadSave {
                bytes: bytes.clone(),
                encoding: self.encoding,
                save: save.clone(),
            },
        );
        Ok((bytes, save))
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
                if let Some(mut fresh) = self.fresh_native() {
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
    /// The hero's exact half-tile position, read from a Game.exe save or taken from the map
    /// when saving; `None` for an engine save, which keeps [`Self::position`]'s tile only. A
    /// hero that walks half tiles stands on an odd one as often as an even one.
    pub hero_half_tile: Option<HalfPoint>,
    /// Where the followers (party slots 1..=5) stood, read from a Game.exe save or taken from
    /// the map when saving; empty for an engine save, whose followers a load puts on the hero.
    pub followers: Vec<FollowerPlace>,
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

/// `n` as an index; a number no index holds (a `usize` narrower than `u32`) reads as past every
/// list.
fn to_usize(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The place of the cell at `layer`, row `y` and column `x` in a grid held layer by layer, row by
/// row, of `h` rows and `w` columns; `None` when the index does not fit.
fn cell_index(layer: usize, y: usize, x: usize, h: usize, w: usize) -> Option<usize> {
    layer
        .checked_mul(h)?
        .checked_add(y)?
        .checked_mul(w)?
        .checked_add(x)
}

/// The id of the global number `index` of bank `bank` (a bank holds [`BANK_SIZE`] numbers).
pub(crate) fn global_number(bank: u32, index: u32) -> Option<u32> {
    bank.checked_mul(BANK_SIZE)?.checked_add(index)
}

/// The place of word `index` of a run of 4-byte words that starts at `start`.
fn word_offset(start: usize, index: usize) -> Option<usize> {
    start.checked_add(index.checked_mul(4)?)
}

/// The tiles of a map in the order of the state stream: layer, then column,
/// then row. The ids are the map file's (the Sample Game's map 1 saved by
/// Game.exe holds the ids of `SampleMapA.mps` unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTiles {
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    /// The tile IDs, layer by layer, then column by column, then row.
    pub ids: Vec<i32>,
}

impl MapTiles {
    /// The tiles of a map held layer by layer, row by row (`MapGrid`,
    /// `WolfMap`), in the stream's order; `None` when `tiles` is not a
    /// whole grid of the size, or holds an id a stream cannot (the stream
    /// then keeps its own tiles).
    pub fn from_rows(size: (u32, u32, u32), tiles: &[u32]) -> Option<Self> {
        let (w, h, layers) = (to_usize(size.0), to_usize(size.1), to_usize(size.2));
        let layer_len = w.checked_mul(h)?;
        if layer_len.checked_mul(layers)? != tiles.len() {
            return None;
        }
        let mut ids = Vec::with_capacity(tiles.len());
        // A grid with no cell has no layer to walk (and `chunks_exact` takes no zero size).
        if layer_len > 0 {
            for layer in tiles.chunks_exact(layer_len) {
                // Column by column, each column read down the rows.
                for x in 0..w {
                    for row in layer.chunks_exact(w) {
                        ids.push(i32::try_from(*row.get(x)?).ok()?);
                    }
                }
            }
        }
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
            to_usize(self.size.0),
            to_usize(self.size.1),
            to_usize(self.size.2),
        );
        let Some(layer_len) = w.checked_mul(h) else {
            return;
        };
        if layer_len.checked_mul(layers) != Some(self.ids.len()) {
            return;
        }
        let kept = |layer: usize, x: usize, y: usize| {
            let (old_w, old_h) = (to_usize(map.width), to_usize(map.height));
            (x < old_w && y < old_h && layer < to_usize(map.layer_count))
                .then(|| {
                    let at = cell_index(layer, y, x, old_h, old_w)?;
                    map.tiles.get(at).copied()
                })
                .flatten()
                .unwrap_or(NO_TILE)
        };
        // Stream order is layer, column, row; the map's is layer, row, column.
        let mut tiles = vec![NO_TILE; self.ids.len()];
        // A grid with no cell holds no id (and `chunks_exact` takes no zero size).
        if layer_len > 0 {
            for (layer, ids) in self.ids.chunks_exact(layer_len).enumerate() {
                for (x, column) in ids.chunks_exact(h).enumerate() {
                    for (y, &id) in column.iter().enumerate() {
                        let slot = cell_index(layer, y, x, h, w).and_then(|at| tiles.get_mut(at));
                        if let Some(slot) = slot {
                            *slot = u32::try_from(id).unwrap_or_else(|_| kept(layer, x, y));
                        }
                    }
                }
            }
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
    /// The move speed, read from a Game.exe save; `None` for an engine save, which holds
    /// it in [`LiveEvent::move_speed`].
    pub move_speed: Option<u8>,
}

/// The container a [`NativeSave`] was read from and is written back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeContainer {
    /// v2.x: the LCG keystream over the payload.
    V2,
    /// v3.x: an LZ4 block under the MT19937 keystream and the span swap
    /// With the header bytes the writer chooses.
    V3 {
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

/// The decoded views of a [`NativeSave`]'s state that its readers share. A clone starts empty and
/// two saves compare equal whatever they hold: it is a cache, not content.
#[derive(Default)]
struct ReadMemo {
    layout: OnceLock<Result<VariableLayout, SaveError>>,
    tail: OnceLock<Result<NativeTail, StateError>>,
    play_seconds: OnceLock<Option<i32>>,
}

impl Clone for ReadMemo {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for ReadMemo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadMemo")
    }
}

impl PartialEq for ReadMemo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ReadMemo {}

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
            memo: ReadMemo::default(),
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

    /// The same save grown to hold `count` global strings, the new ones
    /// empty; `None` when it already does or its stream does not read.
    fn with_strings(&self, count: usize) -> Option<Self> {
        if count == 0 || self.variable_layout().ok()?.strings.len() >= count {
            return None;
        }
        let mut stream = self.native_stream().ok()?;
        let empty = RawText::from_text("", self.encoding);
        stream.variables.strings.resize(count, empty);
        Some(
            Self::new(self.header.clone(), stream.write(), self.keys)
                .with_container(self.container)
                .with_encoding(self.encoding),
        )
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
        let state = payload
            .get(used..)
            .ok_or(SaveCipherError::Truncated)?
            .to_vec();
        // The decrypt above accepted a 20-byte header, so these bytes exist.
        let [b0, b1, _, b3, _, b5, _, _, _, b9, _, b11, _, _, b14, ..] = *bytes else {
            return Err(SaveCipherError::TooShort { len: bytes.len() });
        };
        Ok(if v3 {
            Self::new(header, state, [b0, b1, b5]).with_container(NativeContainer::V3 {
                salt: b9,
                byte11: b11,
                byte14: b14,
            })
        } else {
            Self::new(header, state, [b0, b3, b9])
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
        variables
            .self_vars
            .extend(layout.map_selves.iter().map(|(&key, &vars)| (key, vars)));
        for (b, &(start, len)) in (0u32..).zip(&layout.banks) {
            // `walk_variables` keeps every bank within `BANK_SIZE`.
            for i in 0..u32::try_from(len).unwrap_or(BANK_SIZE) {
                if let Some(number) = global_number(b, i)
                    && let Some(value) =
                        word_offset(start, to_usize(i)).and_then(|at| self.int_at(at))
                {
                    variables.globals.insert(number, value);
                }
            }
        }
        for (s, &(at, len)) in (0u32..).zip(&layout.strings) {
            variables
                .strings
                .insert(s, self.string_at(at.saturating_add(4), len));
        }
        // The message and choice window variables live in the state stream's
        // system block, not in the variable record. A build whose stream is
        // not decoded keeps the variable record only.
        if let Ok(stream) = self.native_stream() {
            variables.system.extend(stream.system.system_variables());
        }
        Ok((variables, layout.commons.clone()))
    }

    /// Number variable `var` (`V[n]`, raw `2000000 + n`) or CDB cell
    /// (`1100000000 + type * 1000000 + row * 100 + field`), if the save holds
    /// it, the play time (system variable 29, in seconds), or a system variable
    /// the state stream's system block holds (the window, key repeat and fog
    /// variables). User and system database cells and the other system
    /// variables are not saved.
    pub fn get_int(&self, var: i32) -> Option<i32> {
        match VarRef::decode(var) {
            VarRef::Cdb(cell) => return self.memo_tail().ok()?.cdb_int(cell),
            VarRef::System(SYSTEM_PLAY_TIME) => {
                return *self.memo.play_seconds.get_or_init(|| {
                    self.native_state()
                        .ok()?
                        .play_seconds
                        .map(|seconds| seconds.max(0))
                });
            }
            VarRef::System(n) => {
                return self
                    .native_stream()
                    .ok()?
                    .system
                    .system_variables()
                    .into_iter()
                    .find_map(|(k, value)| (k == n).then_some(value));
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
            VarRef::Cdb(cell) => return self.memo_tail().ok()?.cdb_string(cell),
            _ => return None,
        };
        let layout = self.variable_layout().ok()?;
        let &(at, len) = layout.strings.get(to_usize(n))?;
        Some(self.string_at(at.saturating_add(4), len))
    }

    /// Overwrites the four bytes of number variable `var`, or the system variable the state stream's
    /// system block holds (`S[n]` of the audio, window and key repeat words and the like); false, changing
    /// nothing, when the save does not hold it.
    pub fn set_int(&mut self, var: i32, value: i32) -> bool {
        if let VarRef::System(n) = VarRef::decode(var) {
            return self.set_system_int(n, value);
        }
        let Some(at) = self.int_offset(var) else {
            return false;
        };
        self.memo = ReadMemo::default();
        let Some(slot) = self
            .state
            .get_mut(at..)
            .and_then(<[u8]>::first_chunk_mut::<4>)
        else {
            return false;
        };
        *slot = value.to_le_bytes();
        true
    }

    /// Writes system variable `n` into the state stream's system block and puts the stream
    /// back; false, changing nothing, when the block does not hold `n`.
    fn set_system_int(&mut self, n: u32, value: i32) -> bool {
        let Ok(mut stream) = self.native_stream() else {
            return false;
        };
        if !stream.system.set_system_variable(n, value) {
            return false;
        }
        self.memo = ReadMemo::default();
        self.state = stream.write();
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
        let Some(&(at, len)) = layout.strings.get(to_usize(n)) else {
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
        // The old record: its length word and its `len` bytes.
        let Some(end) = at
            .checked_add(4)
            .and_then(|text_at| text_at.checked_add(len))
            .filter(|&end| end <= self.state.len())
        else {
            return false;
        };
        let mut record = byte_len.to_le_bytes().to_vec();
        record.extend_from_slice(&bytes);
        self.state.splice(at..end, record);
        self.memo = ReadMemo::default();
        true
    }

    /// The offset in [`Self::state`] of the number variable `var`.
    fn int_offset(&self, var: i32) -> Option<usize> {
        let VarRef::Normal(n) = VarRef::decode(var) else {
            return None;
        };
        let layout = self.variable_layout().ok()?;
        let &(start, len) = layout.banks.get(to_usize(n / BANK_SIZE))?;
        let i = to_usize(n % BANK_SIZE);
        if i >= len {
            return None;
        }
        word_offset(start, i)
    }

    fn int_at(&self, at: usize) -> Option<i32> {
        Some(i32::from_le_bytes(*self.state.get(at..)?.first_chunk()?))
    }

    /// The string of `len` bytes at `at`, up to its terminator.
    fn string_at(&self, at: usize, len: usize) -> String {
        let bytes = at
            .checked_add(len)
            .and_then(|end| self.state.get(at..end))
            .unwrap_or_default();
        self.decode_text(bytes.split(|&b| b == 0).next().unwrap_or_default())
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
        let start = self
            .state
            .len()
            .checked_sub(remaining)?
            .checked_add(VARIABLE_SALT_LEN)?;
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

    /// The variable store's blocks, walked once per save (and again after a write).
    fn variable_layout(&self) -> Result<&VariableLayout, SaveError> {
        self.memo
            .layout
            .get_or_init(|| {
                let start = self.variable_record()?;
                self.walk_variables(start).ok_or(SaveError::Truncated)
            })
            .as_ref()
            .map_err(|&error| error)
    }

    /// [`Self::native_tail`], decoded once per save: reading the changeable database
    /// cell by cell would otherwise decode the whole stream for each cell.
    fn memo_tail(&self) -> Result<&NativeTail, StateError> {
        self.memo
            .tail
            .get_or_init(|| self.native_tail())
            .as_ref()
            .map_err(|&error| error)
    }

    /// Walks the five sub-blocks of §6 from `start`.
    fn walk_variables(&self, start: usize) -> Option<VariableLayout> {
        let mut input = Reader(self.state.get(start..)?);
        // `input` is what is left of the state, so this is where it starts.
        let offset = |input: &Reader| self.state.len().saturating_sub(input.0.len());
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
            let len = input.u32()?;
            if len > BANK_SIZE {
                return None;
            }
            let len = usize::try_from(len).ok()?;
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
                let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
                cself.set_string(
                    COMMON_SELF_STRINGS.start.saturating_add(slot),
                    &self.decode_text(text),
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
                let held = values.get_mut(..count)?;
                for value in held.iter_mut() {
                    *value = input.i32()?;
                }
                if count > 0 {
                    keep(map, event, held);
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
    /// The move speed (the second word of the counters run): clamped to `0..=255`;
    /// 3, "Standard", when the run is short.
    pub move_speed: u8,
}

/// The map record of the state stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeMapState {
    /// The map's ID.
    pub id: i32,
    /// The screen scroll in quarter pixels.
    pub camera: (i32, i32),
    /// Width, height and layer count.
    pub size: (u32, u32, u32),
    /// The map's events as characters, in stream order.
    pub events: Vec<NativeCharacter>,
}

/// What the state stream of a Game.exe save says about the map, the hero and
/// the party (stages C1 and C2 of the spec); every other field is skipped.
/// The `0x7D` layout's system record is kept whole, so its music is `""` at
/// the default levels; its play time is the `u32` at byte 2 of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeState {
    /// The layout of the state stream.
    pub layout: StateLayout,
    /// The map record.
    pub map: NativeMapState,
    /// The music playing (system block), `""` for none.
    pub bgm: String,
    /// The volume of the music playing, 100 when the block lacks it.
    pub bgm_volume: i32,
    /// The pitch of the music playing, 100 when the block lacks it.
    pub bgm_pitch: i32,
    /// The pan of the music playing, 0 when the block lacks it.
    pub bgm_pan: i32,
    /// The background sounds playing, by channel (system block table; channel 0 of the
    /// `0x7D` record).
    pub bgs: BTreeMap<i32, SavedBgs>,
    /// The play time in whole seconds (system block, system variable 29).
    pub play_seconds: Option<i32>,
    /// The frames played (system block), 60 to the second.
    pub play_frames: Option<i32>,
    /// The map's tiles; `None` when the stream tells the reader to take them from the map file.
    pub tiles: Option<MapTiles>,
    /// The hero's character.
    pub hero: NativeCharacter,
    /// The followers, party slot 1 first.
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
            opacity: c.raw_48_4a.bytes.first_chunk().map_or(u8::MAX, |b| {
                u8::try_from(i16::from_le_bytes(*b).clamp(0, 255)).unwrap_or(u8::MAX)
            }),
            move_speed: c
                .raw_counters
                .bytes
                .get(MOVE_SPEED_AT..)
                .and_then(|b| b.first_chunk())
                .map_or(3, |b| {
                    u8::try_from(i16::from_le_bytes(*b).clamp(0, 255)).unwrap_or(u8::MAX)
                }),
            route_index: {
                let index = c
                    .raw_counters
                    .bytes
                    .get(ROUTE_INDEX_AT..)
                    .and_then(|b| b.first_chunk())
                    .map_or(0, |b| i16::from_le_bytes(*b));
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
            bgs: saved_bgs(&head.system.bgs_channels(), encoding),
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
        let cdb = stream.cdb.iter().map(|ty| ty.decode(encoding)).collect();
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

    /// The map zoom the map record holds (the 11 words).
    pub fn map_zoom(&self) -> Option<MapZoom> {
        self.native_stream().ok()?.map.map_zoom()
    }

    /// A reader at the start of the state stream, and the layout it follows.
    fn state_reader(&self) -> Result<(StateLayout, StateReader<'_>), StateError> {
        let magic = self.header.version_magic;
        let layout = StateLayout::from_magic(magic).ok_or(StateError::UnsupportedVersion(magic))?;
        Ok((layout, StateReader::new(&self.state, layout)))
    }
}

/// The background sounds a system block holds, by channel, as `encoding` reads their names;
/// a channel with no file is not playing. A pitch of 0 or less reads 100, as for the music.
pub(crate) fn saved_bgs(
    channels: &[BgsChannelState],
    encoding: WolfEncoding,
) -> BTreeMap<i32, SavedBgs> {
    channels
        .iter()
        .filter_map(|channel| {
            let file = channel.file.text(encoding);
            (!file.is_empty()).then(|| {
                (
                    channel.channel,
                    SavedBgs {
                        file,
                        volume: channel.volume,
                        pitch: bgm_pitch_percent(channel.pitch),
                        pan: channel.pan,
                        number: (channel.number >= 0).then_some(channel.number),
                    },
                )
            })
        })
        .collect()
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
    /// The animation pattern.
    pub pattern: i32,
    /// The opacity, `0..=255`.
    pub opacity: i32,
    /// The position in pixels.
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
    /// How the picture is composited.
    pub blend: BlendMode,
    /// Which point of the picture sits at its position.
    pub anchor: Anchor,
    /// (in the `0x7D` layout): the picture is drawn in map coordinates, so its
    /// position is a world position.
    pub link_to_scroll: bool,
    /// The Red, Green and Blue tint percentages, `0..=200` (100 is untinted).
    pub color: [i32; 3],
}

impl NativePicture {
    /// The picture of a stream: the first of each pair of values is the
    /// target, the second the start; the pairs are unverified, so a restore
    /// takes the target and [`Self::halves_differ`] says when they disagree.
    pub(crate) fn from_stream(picture: &Picture, encoding: WolfEncoding) -> Self {
        let [x, y, x_start, y_start] = picture.position;
        let [zoom_w, zoom_h, zoom_w_start, zoom_h_start] = picture.zoom;
        // Corners: X ×4, Y ×4 target, then X ×4, Y ×4 start.
        let [
            tx0,
            tx1,
            tx2,
            tx3,
            ty0,
            ty1,
            ty2,
            ty3,
            sx0,
            sx1,
            sx2,
            sx3,
            sy0,
            sy1,
            sy2,
            sy3,
        ] = picture.corners;
        let transform = picture.transform != 0;
        let target: Corners = [(tx0, ty0), (tx1, ty1), (tx2, ty2), (tx3, ty3)];
        let start: Corners = [(sx0, sy0), (sx1, sy1), (sx2, sy2), (sx3, sy3)];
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
            blend: BlendMode::from_code(picture.word_1f8).unwrap_or_default(),
            anchor: Anchor::from_code(i32::from(picture.anchor_code())).unwrap_or_default(),
            link_to_scroll: picture.link_to_scroll(),
            color: picture.rgb_color(),
        }
    }

    /// Whether the picture was moving when the save was made.
    pub fn is_moving(&self) -> bool {
        self.frames_remaining != IDLE_FRAMES
    }

    /// The picture as a load puts it back: at its target, idle, with the
    /// stream's anchor, blend and color. A free transform only applies to a file picture.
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
                color: self.color,
                free_transform,
            },
            z_order: self.z_order,
            show_order: self.show_order,
            traits: PictureTraits {
                anchor: self.anchor,
                blend: self.blend,
                link_to_scroll: self.link_to_scroll,
                ..PictureTraits::default()
            },
        }
    }
}

/// Of a picture that is not moving.
const IDLE_FRAMES: i32 = -1;

/// The tail of the state stream: the pictures and the changeable database
/// (CDB). The record list between them is passed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTail {
    /// The pictures, in slot order.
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

/// The first bytes of an engine save that holds a background sound, then its format version.
/// Version 3 adds the background sounds playing after the followers' places; a save with none
/// is still written as version 2, which older builds read.
const MAGIC: &[u8; 8] = b"EWSAVE\0\x03";

/// Version 2 of the engine's save, which holds the hero's half tile and the followers' places
/// but no background sound: a load reads it with none playing.
const MAGIC_V2: &[u8; 8] = b"EWSAVE\0\x02";

/// Version 1 of the engine's save, which holds neither: a load reads it as before.
const MAGIC_V1: &[u8; 8] = b"EWSAVE\0\x01";

/// Whether `bytes` open an engine snapshot of any version.
fn is_snapshot(bytes: &[u8]) -> bool {
    [MAGIC, MAGIC_V2, MAGIC_V1]
        .iter()
        .any(|magic| bytes.starts_with(magic.as_slice()))
}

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

    /// The save as bytes: the snapshot (`MAGIC`, then little-endian
    /// fields, maps in key order) inside Game.exe's v2 container
    /// ([`NativeSaveCipher::encrypt_v2`]), with the same keys every time.
    pub fn to_bytes(&self) -> Vec<u8> {
        NativeSaveCipher::encrypt_v2(&self.snapshot(), ENGINE_KEYS)
    }

    /// The snapshot [`Self::to_bytes`] encrypts.
    fn snapshot(&self) -> Vec<u8> {
        let magic = if self.bgs.is_empty() { MAGIC_V2 } else { MAGIC };
        let mut out = Writer(magic.to_vec());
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
        match self.hero_half_tile {
            Some(at) => {
                out.0.push(1);
                out.i32(at.x);
                out.i32(at.y);
            }
            None => out.0.push(0),
        }
        out.count(self.followers.len());
        for follower in &self.followers {
            out.i32(follower.position.x);
            out.i32(follower.position.y);
            out.0.push(follower.direction);
        }
        if self.bgs.is_empty() {
            return out.0;
        }
        out.count(self.bgs.len());
        for (&channel, bgs) in &self.bgs {
            out.i32(channel);
            out.string(&bgs.file);
            out.i32(bgs.volume);
            out.i32(bgs.pitch);
            out.i32(bgs.pan);
            out.i32(bgs.number.unwrap_or(-1));
        }
        out.0
    }

    /// The save `bytes` hold: an unencrypted snapshot, a v2 or v3 container
    /// holding one, or a Game.exe save, of which the variables are kept.
    /// `None` for anything else, or a save cut short. The strings of a
    /// Game.exe save are read as `encoding`, the game's text encoding.
    pub fn from_bytes(bytes: &[u8], encoding: WolfEncoding) -> Option<Self> {
        if is_snapshot(bytes) {
            return Self::from_snapshot(bytes);
        }
        let payload = if bytes.get(6) == Some(&V3_FLAG) {
            NativeSaveCipher::decrypt_v3_payload(bytes).ok()?
        } else {
            NativeSaveCipher::decrypt_v2_payload(bytes).ok()?
        };
        if is_snapshot(&payload) {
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
            data.map_zoom = native.map_zoom();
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
        self.bgs.clone_from(&state.bgs);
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
        self.hero_move_speed = Some(state.hero.move_speed);
        self.hero_half_tile = Some(HalfPoint {
            x: state.hero.half_tile.0,
            y: state.hero.half_tile.1,
        });
        self.followers = state
            .followers
            .iter()
            .map(|follower| FollowerPlace {
                position: HalfPoint {
                    x: follower.half_tile.0,
                    y: follower.half_tile.1,
                },
                direction: numpad(follower.direction),
            })
            .collect();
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
                move_speed: Some(event.move_speed),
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
        // Version 1 stops after the music, version 2 after the followers, version 3 holds the
        // background sounds too.
        let version = [MAGIC_V1, MAGIC_V2, MAGIC]
            .iter()
            .zip(1_u8..)
            .find_map(|(magic, version)| bytes.starts_with(magic.as_slice()).then_some(version))?;
        let current = version >= 2;
        let mut input = Reader(bytes.get(MAGIC.len()..)?);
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
        let (hero_half_tile, followers) = if current {
            input.hero_and_followers()?
        } else {
            (None, Vec::new())
        };
        let bgs = if version >= 3 {
            input.background_sounds()?
        } else {
            BTreeMap::new()
        };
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
            bgs,
            events: Vec::new(),
            cdb: None,
            pictures: None,
            camera: None,
            screen_tone: None,
            map_zoom: None,
            tiles: None,
            tileset: None,
            event_pages: MapEventPages::default(),
            native_base: NativeBase::default(),
            bank_capacities: None,
            hero_opacity: None,
            hero_move_speed: None,
            hero_half_tile,
            followers,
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

    fn ints(&mut self, map: &VarTable<i32>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (key, &value) in entries {
            self.u32(key);
            self.i32(value);
        }
    }

    fn strings(&mut self, map: &VarTable<String>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (key, value) in entries {
            self.u32(key);
            self.string(value);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    /// The hero's half tile (a flag, then the tile) and the followers' places (a count, then
    /// each one's half tile and facing), as a version 2 snapshot holds them.
    fn hero_and_followers(&mut self) -> Option<(Option<HalfPoint>, Vec<FollowerPlace>)> {
        let mut hero_half_tile = None;
        if self.u8()? != 0 {
            hero_half_tile = Some(HalfPoint {
                x: self.i32()?,
                y: self.i32()?,
            });
        }
        let mut followers = Vec::new();
        for _ in 0..self.u32()? {
            followers.push(FollowerPlace {
                position: HalfPoint {
                    x: self.i32()?,
                    y: self.i32()?,
                },
                direction: self.u8()?,
            });
        }
        Some((hero_half_tile, followers))
    }

    /// The background sounds of a version 3 snapshot: a count, then per channel its number, file,
    /// volume, pitch, pan and list row (-1 for none).
    fn background_sounds(&mut self) -> Option<BTreeMap<i32, SavedBgs>> {
        let mut bgs = BTreeMap::new();
        for _ in 0..self.u32()? {
            let channel = self.i32()?;
            let file = self.string()?;
            let (volume, pitch, pan) = (self.i32()?, self.i32()?, self.i32()?);
            let number = self.i32()?;
            bgs.insert(
                channel,
                SavedBgs {
                    file,
                    volume,
                    pitch,
                    pan,
                    number: (number >= 0).then_some(number),
                },
            );
        }
        Some(bgs)
    }

    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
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

    fn ints(&mut self) -> Option<VarTable<i32>> {
        (0..self.u32()?)
            .map(|_| Some((self.u32()?, self.i32()?)))
            .collect()
    }

    fn strings(&mut self) -> Option<VarTable<String>> {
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
    /// Creates an empty in-memory save store.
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
        let stamp = self.writes.get().saturating_add(1);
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
mod tests;

#[cfg(test)]
mod state_tests;
