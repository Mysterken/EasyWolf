//! The encrypted containers of the native saves: a v2 save the engine writes reads, edits and
//! loads as a Game.exe save does, and the engine's own snapshots seal in either container.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::native_stream::NativeStream;
use wolf_core::save::{
    NativeContainer, NativeSave, SYSTEM_PLAY_TIME, SYSTEM_SAVE_READ_CHECK, StateLayout,
};
use wolf_core::{MemorySaves, SaveData, SaveFiles, Saves};
use wolf_parsers::WolfEncoding;
use wolf_parsers::save_cipher::{NATIVE_HEADER_LEN, NativeSaveCipher};

use crate::native_writer::first_save;

const SYSTEM_PATH: &str = "Save/System.sav";

/// The save a v2 game writes first, holding `V[0] = 7`, `V[100000] = 8` and `V[900048] = 5`.
fn system_sav() -> Vec<u8> {
    first_save(
        StateLayout::Version200,
        0x7D,
        WolfEncoding::ShiftJis,
        |data| {
            data.variables.globals.insert(0, 7);
            data.variables.globals.insert(100_000, 8);
            data.variables.globals.insert(900_048, 5);
        },
    )
}

fn saves_with_system_sav(bytes: &[u8]) -> (MemorySaves, Saves) {
    let memory = MemorySaves::new();
    memory.write(SYSTEM_PATH, bytes);
    (memory.clone(), Saves::new(Rc::new(memory)))
}

#[test]
fn a_v2_save_variables_parse() {
    let file = system_sav();
    let native = NativeSave::parse(&file).unwrap();
    let (variables, commons) = native.parse_variables().unwrap();
    // 10 banks: bank 0 has 49 values, bank 1 has 4, bank 8 has 2, bank 9 has 49.
    let bank =
        |b: u32, len: u32| (0..len).all(|i| variables.globals.contains_key(&(b * 100_000 + i)));
    assert!(bank(0, 49) && bank(1, 4) && bank(8, 2) && bank(9, 49));
    assert!(!variables.globals.contains_key(&49), "bank 0 has 49 values");
    assert!(!variables.globals.contains_key(&1_000_000), "no bank 10");
    assert_eq!(
        [0, 100_000, 900_048].map(|key| variables.globals[&key]),
        [7, 8, 5]
    );
    let stream: NativeStream = native.native_stream().unwrap();
    let count = u32::try_from(stream.variables.common_ints.len()).unwrap();
    assert_eq!(commons.iter().count(), count as usize);
    assert!((0..count).all(|id| commons.get(id).is_some()));
    assert!(commons.get(count).is_none());
}

#[test]
fn a_v2_save_command_221_reads_its_variables() {
    let file = system_sav();
    let native = NativeSave::parse(&file).unwrap();
    let (variables, _) = native.parse_variables().unwrap();
    let (_, saves) = saves_with_system_sav(&file);
    for var in [2_000_000, 2_000_001, 2_100_000, 2_800_001, 2_900_048] {
        let expected = variables.globals[&u32::try_from(var - 2_000_000).unwrap()];
        assert_eq!(native.get_int(var), Some(expected), "V[{var}]");
        assert_eq!(saves.int(0, SYSTEM_PATH, var), expected, "V[{var}]");
    }
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_000), 7);
    // Past the end of bank 1 (4 values) and of bank 9.
    assert_eq!(native.get_int(2_100_004), None);
    assert_eq!(native.get_int(2_999_999), None, "bank 9 has 49 values");
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_100_004), 0);
    // A save that loads reads 1 from system variable 24.
    assert_eq!(
        saves.int(0, SYSTEM_PATH, 9_000_000 + SYSTEM_SAVE_READ_CHECK as i32),
        1
    );
}

#[test]
fn a_v2_save_command_222_write_roundtrip() {
    let file = system_sav();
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
    assert!(payload.starts_with(b"EWSAVE\0\x02"));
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
fn a_v2_save_loads_as_save_data() {
    let file = system_sav();
    let save = SaveData::from_bytes(&file, WolfEncoding::ShiftJis).unwrap();
    let native = NativeSave::parse(&file).unwrap();
    let (mut variables, commons) = native.parse_variables().unwrap();
    // A load takes the play time from the state stream's system block.
    let seconds = native.native_state().unwrap().play_seconds.unwrap();
    variables.system.insert(SYSTEM_PLAY_TIME, seconds);
    assert_eq!(save.variables, variables);
    assert_eq!(save.common_selves, commons);
}

/// `SaveData::from_bytes` opens a v3 save and keeps the variables `NativeSave` reads.
#[test]
fn a_v3_save_loads_as_save_data() {
    let file = v3_save();
    assert_eq!(file[6], 0x55, "a v3 container");
    let save = SaveData::from_bytes(&file, WolfEncoding::Utf8).expect("loads a v3 save");
    let native = NativeSave::parse(&file).unwrap();
    let (mut variables, commons) = native.parse_variables().unwrap();
    // A load takes the play time from the state stream's system block.
    let seconds = native.native_state().unwrap().play_seconds.unwrap();
    variables.system.insert(SYSTEM_PLAY_TIME, seconds);
    assert_eq!(save.variables, variables);
    assert_eq!(save.common_selves, commons);
}

/// The first save of a 3.x game.
fn v3_save() -> Vec<u8> {
    first_save(StateLayout::Version300, 0xA0, WolfEncoding::Utf8, |data| {
        data.variables.globals.insert(3, -9);
    })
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
    assert!(snapshot.starts_with(b"EWSAVE\0\x02"));

    let bytes = NativeSaveCipher::encrypt_v3(&snapshot, *b"EWS", 9, 2, 7);
    assert_eq!((bytes[6], bytes[8]), (0x55, 0x03), "v3 flag and mode");
    assert_eq!(
        SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis),
        Some(data)
    );
}

/// A v3 save opens through `NativeSave::parse`, and rewriting it gives a v3 container that opens
/// to the same save.
#[test]
fn a_v3_save_parses_and_rewrites() {
    let file = v3_save();
    let native = NativeSave::parse(&file).unwrap();
    assert_eq!(native.header.version_magic, 0x00A0);
    assert_eq!(
        native.container,
        NativeContainer::V3 {
            salt: file[9],
            byte11: file[11],
            byte14: file[14]
        }
    );
    assert_eq!(native.keys, [file[0], file[1], file[5]]);

    let rewritten = native.to_bytes();
    assert_eq!((rewritten[6], rewritten[8]), (0x55, 0x03));
    assert_eq!(NativeSave::parse(&rewritten).unwrap(), native);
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

/// A brand-new `Save/System.sav` written by command 222 is a Game.exe save of the game's build,
/// not the engine's snapshot: it opens, holds the variables written, and reads 1 from the
/// save-read check. Synthetic, so it covers every decoded layout, not one confirmed build.
#[test]
fn a_missing_system_sav_is_created_as_a_native_save() {
    for (magic, container_is_v3) in [(0x7D, false), (0x80, false), (0x9E, true), (0xA0, true)] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_native_magic(Some(magic))
            .with_title("Game");
        assert!(memory.file(SYSTEM_PATH).is_none());
        assert!(saves.set_int(0, SYSTEM_PATH, 2_000_005, 42), "{magic:#x}");
        assert!(
            saves.set_string(0, SYSTEM_PATH, 3_000_002, "Cleared"),
            "{magic:#x}"
        );
        let written = memory.file(SYSTEM_PATH).unwrap();
        let native = NativeSave::parse(&written).unwrap_or_else(|e| panic!("{magic:#x}: {e:?}"));
        assert_eq!(native.header.version_magic, magic);
        assert_eq!(
            matches!(native.container, NativeContainer::V3 { .. }),
            container_is_v3,
            "{magic:#x}"
        );
        assert_eq!(native.get_int(2_000_005), Some(42), "{magic:#x}");
        assert_eq!(
            native.get_string(3_000_002).as_deref(),
            Some("Cleared"),
            "{magic:#x}"
        );
        assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_005), 42, "{magic:#x}");
        assert_eq!(saves.string(0, SYSTEM_PATH, 3_000_002), "Cleared");
        assert_eq!(
            saves.int(0, SYSTEM_PATH, 9_000_000 + SYSTEM_SAVE_READ_CHECK as i32),
            1,
            "{magic:#x}"
        );
        // The engine's sidecar of pictures is not needed for a stream that holds them.
        assert!(NativeSave::parse(&written).unwrap().native_stream().is_ok());
    }
}

/// A build whose layout is not decoded, or a host that gave no magic, keeps the snapshot
/// fallback for a missing file.
#[test]
fn a_missing_save_of_an_unknown_build_is_the_snapshot() {
    for magic in [None, Some(0x01)] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(magic);
        assert!(saves.set_int(0, SYSTEM_PATH, 2_000_005, 42));
        let written = memory.file(SYSTEM_PATH).unwrap();
        assert!(NativeSave::parse(&written).is_err());
        assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_005), 42);
    }
}

/// The declared bank capacities size the variable store of a created save.
#[test]
fn a_created_save_holds_the_declared_bank_capacities() {
    let memory = MemorySaves::new();
    let mut banks = [10usize; 10];
    banks[2] = 300;
    let saves = Saves::new(Rc::new(memory.clone()))
        .with_native_magic(Some(0x9E))
        .with_bank_capacities(Some(banks));
    assert!(saves.set_int(0, SYSTEM_PATH, 2_200_250, 9));
    assert_eq!(saves.int(0, SYSTEM_PATH, 2_200_250), 9);
    let native = NativeSave::parse(&memory.file(SYSTEM_PATH).unwrap()).unwrap();
    assert_eq!(native.get_int(2_200_299), Some(0));
    assert_eq!(native.get_int(2_300_010), None);
}
