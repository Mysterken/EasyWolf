//! Save files: the game saved and loaded by command 220, one variable read
//! from a save by command 221 and written into one by command 222.
//!
//! Game.exe names a save file from a slot and a path (`"%s%.2i.sav"`,
//! [`save_file_name`]) and keeps its whole state in it (writes,
//! The original reads). The engine keeps a [`SaveData`] snapshot instead, in
//! its own format ([`SaveData::to_bytes`]). Game.exe's v2 container (20-byte
//! header, 3-pass cipher, checksum, title and version record) is confirmed and opens as a [`NativeSave`], but the state records behind it
//! are not decoded into a [`SaveData`] (the spec does not size the records
//! before the variable store, nor map its banks to variable numbers), so
//! the engine still cannot read Game.exe's variables. The host stores the
//! bytes ([`SaveFiles`]); without one, every save file is missing.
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
//!   that loads and 0 from a missing one (as reads 0 for
//!   anything that does not load), which is how the Sample Game's save
//!   screen (CE 94 lines 259..263) shows "No Data". Reading a save does
//!   not change the running game's variable 24; loading one (220) brings
//!   the save's 1 along.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use wolf_parsers::save_cipher::{
    NativeSaveCipher, RECORD_DELIMITER, SaveCipherError, SaveHeaderRecord,
};

use crate::party::{PARTY_SLOTS, Party};
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, EventScope, SELF_VARIABLE_COUNT, VarRef,
    VariableStore,
};

/// System variable 24, "\[RO] Save Data Read Check (1:Success)".
pub const SYSTEM_SAVE_READ_CHECK: u32 = 24;

/// The file 221 / 222 / 220 use when no file name is given: slot `n` is
/// `Save/SaveData<nn>.sav`.
pub const DEFAULT_SAVE_PATH: &str = "Save/SaveData";

/// The save files the host keeps, as bytes.
pub trait SaveFiles {
    /// The bytes of `file`; `None` when there is no such file.
    fn read(&self, file: &str) -> Option<Vec<u8>>;
    /// Replaces `file` with `bytes`, creating it; false when it cannot.
    fn write(&self, file: &str, bytes: &[u8]) -> bool;
}

/// The host's [`SaveFiles`], if it installed one; without one, every save
/// file is missing and nothing is written. It holds no game state, so any
/// two compare equal.
#[derive(Clone, Default)]
pub struct Saves(Option<Rc<dyn SaveFiles>>);

impl Saves {
    pub fn new(files: Rc<dyn SaveFiles>) -> Self {
        Self(Some(files))
    }

    /// The save of `slot` and `path` ([`save_file_name`]), if the file is
    /// there and holds a save.
    pub fn load(&self, slot: i32, path: &str) -> Option<SaveData> {
        let file = save_file_name(slot, path)?;
        SaveData::from_bytes(&self.0.as_ref()?.read(&file)?)
    }

    /// Writes `data` as the save of `slot` and `path`, with system
    /// variable 24 set to 1 as Game.exe's writer sets it; false for a negative slot or when the host cannot write.
    pub fn save(&self, slot: i32, path: &str, data: &SaveData) -> bool {
        let (Some(file), Some(files)) = (save_file_name(slot, path), self.0.as_ref()) else {
            return false;
        };
        let mut data = data.clone();
        data.variables.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
        files.write(&file, &data.to_bytes())
    }

    /// Number variable `var` of the save of `slot` and `path`. A negative
    /// slot, a missing file, and the self variables of map events
    /// (`1100000+`) and common events (`1600000+`) read as 0. System
    /// variable 24 reads 1 from any save that loads, even one
    /// written before the engine stored it.
    pub fn int(&self, slot: i32, path: &str, var: i32) -> i32 {
        if is_map_self(var) || is_common_self(var) {
            return 0;
        }
        let Some(data) = self.load(slot, path) else {
            return 0;
        };
        if VarRef::decode(var) == VarRef::System(SYSTEM_SAVE_READ_CHECK) {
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
        self.load(slot, path)
            .map_or_else(String::new, |data| data.string(var))
    }

    /// Command 222 with a number: sets variable `var` of the save of `slot`
    /// and `path` to `value`. False (nothing written) for a missing file, a
    /// negative slot, self variables and variables
    /// events cannot write.
    pub fn set_int(&self, slot: i32, path: &str, var: i32, value: i32) -> bool {
        if is_map_self(var) || is_common_self(var) {
            return false;
        }
        self.update(slot, path, |data| {
            data.variables.set_int(SAVE_SCOPE, var, value)
        })
    }

    /// Command 222 with a string: sets string variable `var` of the save.
    pub fn set_string(&self, slot: i32, path: &str, var: i32, value: &str) -> bool {
        if is_map_self(var) || is_common_self(var) {
            return false;
        }
        self.update(slot, path, |data| data.variables.set_string(var, value))
    }

    fn update(&self, slot: i32, path: &str, change: impl FnOnce(&mut SaveData) -> bool) -> bool {
        let Some(mut data) = self.load(slot, path) else {
            return false;
        };
        change(&mut data) && self.save(slot, path, &data)
    }
}

impl fmt::Debug for Saves {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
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
/// `path` and the slot as two digits plus `.sav` above (`"%s%.2i.sav"`); `None` for a negative slot. Game.exe compares the names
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
}

/// A Game.exe v2 `.sav`: its title and version record, and the
/// state records after it, kept as stored. `keys` are the cipher keys the
/// file was written with, so [`NativeSave::to_bytes`] reproduces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSave {
    pub header: SaveHeaderRecord,
    /// The plaintext after the header record: the 7 state records of
    pub state: Vec<u8>,
    pub keys: [u8; 3],
}

impl NativeSave {
    /// Opens `bytes` as a v2 save: decrypts it, checks the checksum and the
    /// delimiter, and reads the header record. An engine save is not one.
    pub fn parse(bytes: &[u8]) -> Result<Self, SaveCipherError> {
        if bytes.starts_with(MAGIC) {
            return Err(SaveCipherError::InvalidDelimiter {
                found: bytes.first().copied(),
            });
        }
        let payload = NativeSaveCipher::decrypt_v2(bytes)?;
        let (header, used) = SaveHeaderRecord::parse(&payload)?;
        Ok(Self {
            header,
            state: payload[used..].to_vec(),
            keys: [bytes[0], bytes[3], bytes[9]],
        })
    }

    /// The file: header record and state, encrypted with [`Self::keys`].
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
        NativeSaveCipher::encrypt_v2(&payload, self.keys)
    }
}

/// The first bytes of an engine save, then its format version.
const MAGIC: &[u8; 8] = b"EWSAVE\0\x01";

impl SaveData {
    /// String variable `var` (`S[n]`, or system string `n`).
    pub fn string(&self, var: i32) -> String {
        match VarRef::decode(var) {
            VarRef::String(n) => self.variables.string(n).to_owned(),
            VarRef::SystemString(n) => self.variables.system_string(n).to_owned(),
            _ => String::new(),
        }
    }

    /// The save as bytes: [`MAGIC`], then little-endian fields, maps in key
    /// order.
    pub fn to_bytes(&self) -> Vec<u8> {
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

    /// The save `bytes` hold; `None` when they are not an engine save or
    /// are cut short.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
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

/// [`SaveFiles`] in memory, shared between clones: for tests and hosts
/// without storage.
#[derive(Debug, Clone, Default)]
pub struct MemorySaves {
    files: Rc<std::cell::RefCell<HashMap<String, Vec<u8>>>>,
}

impl MemorySaves {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes of `file`, if written.
    pub fn file(&self, file: &str) -> Option<Vec<u8>> {
        self.files.borrow().get(file).cloned()
    }
}

impl SaveFiles for MemorySaves {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.file(file)
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        self.files
            .borrow_mut()
            .insert(file.to_owned(), bytes.to_vec());
        true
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
        assert!(
            !saves.set_int(1, DEFAULT_SAVE_PATH, 2_000_000, 1),
            "not created"
        );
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

    /// The v2.x Wolf game `System.sav` (not checked in); `None` when absent.
    fn system_sav() -> Option<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/mad_father/Save/System.sav");
        std::fs::read(path).ok()
    }

    #[test]
    fn native_saves_open_as_containers_and_rewrite_identically() {
        let Some(file) = system_sav() else {
            eprintln!("skipped: a v2.x Wolf game System.sav not found");
            return;
        };
        let native = NativeSave::parse(&file).unwrap();
        assert_eq!(native.header.title(), "a v2.x Wolf game");
        assert_eq!(native.header.version_magic, 0x7D);
        assert_eq!(native.keys, [file[0], file[3], file[9]]);
        // The header record is 1 + 2 + 11 + 2 = 16 bytes; the state records follow untouched.
        assert_eq!(native.state.len(), file.len() - NATIVE_HEADER_LEN - 16);
        assert_eq!(
            native.to_bytes()[NATIVE_HEADER_LEN..],
            file[NATIVE_HEADER_LEN..]
        );
        assert_eq!(native.to_bytes()[2], file[2], "v2 checksum");
        // Its state records (§5) are not decoded into a SaveData yet.
        assert_eq!(SaveData::from_bytes(&file), None);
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
        assert_eq!(SaveData::from_bytes(&bytes), Some(data.clone()));
        assert_eq!(data.to_bytes(), bytes, "the same bytes each time");
        // Not a save, cut short, or with bytes left over.
        assert_eq!(SaveData::from_bytes(b"WOLFSAVE"), None);
        assert_eq!(SaveData::from_bytes(&bytes[..bytes.len() - 1]), None);
        let mut longer = bytes;
        longer.push(0);
        assert_eq!(SaveData::from_bytes(&longer), None);
    }
}
