//! Game.exe's `System.sav` and the engine's encrypted saves (§7).
//!
//! The authentic fixture is `.targets/mad_father/Save/System.sav` (not
//! checked in); those tests are skipped when it is absent.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::{NativeContainer, NativeSave, SYSTEM_SAVE_READ_CHECK};
use wolf_core::{MemorySaves, SaveData, SaveFiles, Saves};
use wolf_parsers::WolfEncoding;
use wolf_parsers::save_cipher::{NATIVE_HEADER_LEN, NativeSaveCipher};

const SYSTEM_PATH: &str = "Save/System.sav";

fn system_sav() -> Option<Vec<u8>> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mad_father/Save/System.sav");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("skipped: {} not found", path.display());
            None
        }
    }
}

fn save_data_01() -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/mad_father/Save/SaveData01.sav");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("skipped: {} not found", path.display());
            None
        }
    }
}

fn saves_with_system_sav(bytes: &[u8]) -> (MemorySaves, Saves) {
    let memory = MemorySaves::new();
    memory.write(SYSTEM_PATH, bytes);
    (memory.clone(), Saves::new(Rc::new(memory)))
}

#[test]
fn authentic_system_sav_variables_parse() {
    let Some(file) = system_sav() else {
        return;
    };
    let native = NativeSave::parse(&file).unwrap();
    let (variables, commons) = native.parse_variables().unwrap();
    // 10 banks: bank 0 has 49 values, bank 1 has 4, bank 8 has 2, bank 9 has 49.
    let bank =
        |b: u32, len: u32| (0..len).all(|i| variables.globals.contains_key(&(b * 100_000 + i)));
    assert!(bank(0, 49) && bank(1, 4) && bank(8, 2) && bank(9, 49));
    assert!(!variables.globals.contains_key(&49), "bank 0 has 49 values");
    assert!(!variables.globals.contains_key(&1_000_000), "no bank 10");
    assert!(variables.strings.is_empty());
    assert_eq!(commons.iter().count(), 91);
    assert!((0..91).all(|id| commons.get(id).is_some()));
    assert!(commons.get(91).is_none());
}

#[test]
fn authentic_system_sav_command_221_read() {
    let Some(file) = system_sav() else {
        return;
    };
    let native = NativeSave::parse(&file).unwrap();
    let (variables, _) = native.parse_variables().unwrap();
    let (_, saves) = saves_with_system_sav(&file);
    for var in [2_000_000, 2_000_001, 2_100_000, 2_800_001, 2_900_048] {
        let expected = variables.globals[&u32::try_from(var - 2_000_000).unwrap()];
        assert_eq!(native.get_int(var), Some(expected), "V[{var}]");
        assert_eq!(saves.int(0, SYSTEM_PATH, var), expected, "V[{var}]");
    }
    // Past the end of bank 1 (4 values) and of bank 9.
    assert_eq!(native.get_int(2_100_004), None);
    assert_eq!(native.get_int(2_999_999), None, "bank 9 has 49 values");
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_100_004), 0);
    // A save that loads reads 1 from system variable 24.
    assert_eq!(
        saves.int(0, SYSTEM_PATH, 9_000_000 + SYSTEM_SAVE_READ_CHECK as i32),
        1
    );
    assert_eq!(saves.string(0, SYSTEM_PATH, 3_000_000), "", "no strings");
}

#[test]
fn authentic_system_sav_command_222_write_roundtrip() {
    let Some(file) = system_sav() else {
        return;
    };
    let (memory, saves) = saves_with_system_sav(&file);
    let before = NativeSave::parse(&file).unwrap();
    assert!(saves.set_int(0, SYSTEM_PATH, 2_000_000, 42));
    let written = memory.file(SYSTEM_PATH).unwrap();
    // The file still decrypts and passes its checksum.
    let payload = NativeSaveCipher::decrypt_v2(&written).unwrap();
    let sum = payload.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    assert_eq!(written[2], sum);
    assert_eq!(written.len(), file.len());
    assert_ne!(written[NATIVE_HEADER_LEN..], file[NATIVE_HEADER_LEN..]);
    let after = NativeSave::parse(&written).unwrap();
    assert_eq!(after.get_int(2_000_000), Some(42));
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_000), 42);
    // Everything else is byte-for-byte what it was: only four bytes differ.
    assert_eq!(after.header, before.header);
    assert_eq!(after.keys, before.keys);
    let differing = before
        .state()
        .iter()
        .zip(after.state())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing <= 4,
        "only V[2000000] changed ({differing} bytes)"
    );
    // A variable the file does not hold writes nothing.
    assert!(!saves.set_int(0, SYSTEM_PATH, 2_999_999, 1));
    assert!(!saves.set_int(0, SYSTEM_PATH, 2_100_004, 1));
    assert_eq!(memory.file(SYSTEM_PATH).unwrap(), written);
}

#[test]
fn save_data_encrypted_container_roundtrip() {
    let mut data = SaveData::default();
    data.variables.globals.insert(3, -9);
    data.variables.strings.insert(1, "Alma".into());
    data.party.insert(1, "CharaChip/hero.png");
    data.map_id = 12;
    data.position = (4, 9);
    data.direction = 8;
    data.bgm_number = Some(2);
    data.bgm_file = "BGM/town.mid".into();
    let bytes = data.to_bytes();
    assert!(bytes.len() > NATIVE_HEADER_LEN);
    assert!(!bytes.starts_with(b"EWSAVE"), "encrypted");
    assert_eq!((bytes[6], bytes[8]), (0, 0), "v2 flag and mode");
    let payload = NativeSaveCipher::decrypt_v2_payload(&bytes).unwrap();
    assert!(payload.starts_with(b"EWSAVE\0\x01"));
    assert_eq!(
        payload.iter().fold(0u8, |a, &b| a.wrapping_add(b)),
        bytes[2]
    );
    // An engine save is not a Game.exe state stream.
    assert!(NativeSave::parse(&bytes).is_err());
    let restored = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
    assert_eq!(restored, data);
    assert_eq!(restored.party, data.party);
    assert_eq!(restored.map_id, 12);
    assert_eq!(restored.position, (4, 9));
    assert_eq!(restored.direction, 8);
    assert_eq!(restored.bgm_number, Some(2));
    assert_eq!(restored.bgm_file, "BGM/town.mid");
    // The unencrypted legacy snapshot still loads.
    assert_eq!(
        SaveData::from_bytes(&payload, WolfEncoding::ShiftJis),
        Some(data)
    );
}

#[test]
fn authentic_system_sav_loads_as_save_data() {
    let Some(file) = system_sav() else {
        return;
    };
    let save = SaveData::from_bytes(&file, WolfEncoding::ShiftJis).unwrap();
    let native = NativeSave::parse(&file).unwrap();
    let (variables, commons) = native.parse_variables().unwrap();
    assert_eq!(save.variables, variables);
    assert_eq!(save.common_selves, commons);
}

/// `SaveData::from_bytes` opens a Woditor v3.733 save and keeps
/// the variables `NativeSave` reads.
#[test]
fn authentic_v3_system_sav_loads_as_save_data() {
    let Some(file) = wolf_game_save("System.sav") else {
        return;
    };
    assert_eq!(file[6], 0x55, "a v3 container");
    let save = SaveData::from_bytes(&file, WolfEncoding::ShiftJis)
        .expect("loads v3 System.sav into SaveData");
    let native = NativeSave::parse(&file).unwrap();
    let (variables, commons) = native.parse_variables().unwrap();
    assert_eq!(save.variables, variables);
    assert_eq!(save.common_selves, commons);
}

/// An engine snapshot sealed in a v3 container loads back unchanged.
#[test]
fn engine_snapshot_in_a_v3_container_roundtrips() {
    let mut data = SaveData::default();
    data.variables.globals.insert(3, -9);
    data.variables.strings.insert(1, "Alma".into());
    data.party.insert(1, "CharaChip/hero.png");
    data.map_id = 12;
    data.position = (4, 9);
    data.direction = 8;
    data.bgm_number = Some(2);
    data.bgm_file = "BGM/town.mid".into();
    let snapshot = NativeSaveCipher::decrypt_v2_payload(&data.to_bytes()).unwrap();
    assert!(snapshot.starts_with(b"EWSAVE\0\x01"));

    let bytes = NativeSaveCipher::encrypt_v3(&snapshot, *b"EWS", 9, 2, 7);
    assert_eq!((bytes[6], bytes[8]), (0x55, 0x03), "v3 flag and mode");
    assert_eq!(
        SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis),
        Some(data)
    );
}

#[test]
fn authentic_gameplay_save_variables_parse() {
    let Some(file) = save_data_01() else {
        return;
    };
    let native = NativeSave::parse(&file).unwrap();
    // Records 1 and 2 are longer than in System.sav (24 pictures, map
    // actors), so Record 3 is not at the System.sav offset (§6.1).
    let (variables, _) = native.parse_variables().unwrap();
    assert_eq!(variables.globals[&0], 4, "V[0]");
    assert_eq!(variables.globals[&30], 1, "V[30]");
    assert_eq!(variables.globals[&800_000], 13, "V[800] is bank 8 index 0");
    assert_eq!(variables.globals[&900_000], 1, "V[900] is bank 9 index 0");
    assert_eq!(variables.strings[&2], "2F:East Hall", "S[2]");
    assert_eq!(variables.strings[&3], "Save/AutoSave.sav", "S[3]");
    assert_eq!(variables.strings[&4], "Nursery", "S[4]");
    assert_eq!(native.get_int(2_000_000), Some(4));
    assert_eq!(
        native.get_string(3_000_002).as_deref(),
        Some("2F:East Hall")
    );
    let (_, saves) = saves_with_system_sav(&file);
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_800_000), 13);
}

/// The owner's WOLF RPG Editor 3.733 saves (layout 0xA0), made by hand in a
/// copy of the vendored game (`.targets/owner_saves/README.txt`). Not
/// `wolf_game/Save`: the vendored Game.exe runs there and rewrites it.
fn wolf_game_save(name: &str) -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/owner_saves/v3/saveA")
        .join(name);
    let bytes = std::fs::read(&path).ok();
    if bytes.is_none() {
        eprintln!("skipped: {} not found", path.display());
    }
    bytes
}

/// The Woditor v3.733 saves open through `NativeSave::parse`, and
/// rewriting one gives a v3 container that opens to the same save.
#[test]
fn authentic_v3_saves_parse_and_rewrite() {
    for name in ["System.sav", "SaveData01.sav"] {
        let Some(file) = wolf_game_save(name) else {
            continue;
        };
        let native = NativeSave::parse(&file).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(native.header.version_magic, 0x00A0, "{name}");
        assert_eq!(
            native.container,
            NativeContainer::V3 {
                salt: file[9],
                byte11: file[11],
                byte14: file[14]
            },
            "{name}"
        );
        assert_eq!(native.keys, [file[0], file[1], file[5]], "{name}");

        let rewritten = native.to_bytes();
        assert_eq!((rewritten[6], rewritten[8]), (0x55, 0x03), "{name}");
        assert_eq!(NativeSave::parse(&rewritten).unwrap(), native, "{name}");
    }
}

#[test]
fn a_v3_save_built_in_memory_roundtrips() {
    let (header, _) = wolf_parsers::save_cipher::SaveHeaderRecord::parse(&[
        0x19, 0x03, 0x00, b'A', b'B', 0, 0xA0, 0x00,
    ])
    .unwrap();
    let state: Vec<u8> = (0..=255u8).cycle().take(900).collect();
    let native = NativeSave::new(header, state, [3, 1, 4]).with_container(NativeContainer::V3 {
        salt: 9,
        byte11: 2,
        byte14: 7,
    });
    let bytes = native.to_bytes();
    assert_eq!((bytes[6], bytes[8], bytes[9]), (0x55, 0x03, 9));
    assert_eq!(NativeSave::parse(&bytes).unwrap(), native);
}
