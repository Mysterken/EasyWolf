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
use wolf_parsers::save_cipher::{Mt19937, NATIVE_HEADER_LEN, NativeSaveCipher, V3Mode};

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
            mode: V3Mode::Swapped,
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
        mode: V3Mode::Swapped,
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

// ---- each build's container (universal_native_save_system.md §3.2) ----

/// The 20-byte swap of a mode-3 file, its own inverse.
fn swap_spans(file: &mut [u8]) {
    let first = usize::from(file[11]) % 30 + 20;
    let second = usize::from(file[14]) % 40 + 80;
    for i in 0..20 {
        file.swap(first + i, second + i);
    }
}

/// `data[20..]` of an LZ4-mode file as it was before the keystream (and, in mode 3, the swap):
/// the two sizes and the block.
fn unsealed_envelope(file: &[u8]) -> Vec<u8> {
    let mut file = file.to_vec();
    if file[8] == 3 {
        swap_spans(&mut file);
    }
    let seed = u32::from(file[0]) << 16 | u32::from(file[1]) << 8 | u32::from(file[5]);
    let seed = seed ^ (seed << 13);
    let seed = seed ^ (seed >> 17);
    let mut table = Mt19937::new(seed ^ (seed << 5));
    let table: Vec<u8> = (0..128)
        .map(|_| table.next_u32().to_le_bytes()[0])
        .collect();
    (20..file.len()).map(|i| file[i] ^ table[i % 128]).collect()
}

/// A payload stamped `magic`: the header record and a state long enough for both swapped spans
/// to lie in the file.
fn stamped_payload(magic: u16) -> Vec<u8> {
    let mut payload = vec![0x19, 0x03, 0x00, b'A', b'B', 0];
    payload.extend_from_slice(&magic.to_le_bytes());
    payload.extend((0..=255u8).cycle().take(900));
    payload
}

/// A save of `magic` in the container `(flag, mode)`, built apart from the code under test.
fn container_file(magic: u16, (flag, mode): (u8, u8)) -> Vec<u8> {
    let payload = stamped_payload(magic);
    if mode == 0 {
        let mut file = NativeSaveCipher::encrypt_v2(&payload, [0x31, 0x41, 0x59]);
        file[6] = flag;
        return file;
    }
    if mode == 1 {
        // v3.311's mode: the payload itself, not compressed.
        return NativeSaveCipher::encrypt_v3_in(
            V3Mode::V3311,
            &payload,
            [0x31, 0x41, 0x59],
            9,
            2,
            7,
        );
    }
    let mut file = NativeSaveCipher::encrypt_v3(&payload, [0x31, 0x41, 0x59], 9, 2, 7);
    if mode != 3 {
        swap_spans(&mut file);
        file[8] = mode;
    }
    file
}

/// The flag and mode of `file`, after checking what its mode asks of the other bytes: a
/// nonzero mode swaps spans only as mode 3 and holds the sum of the unsealed envelope at byte
/// 3; mode 1 holds the payload itself, modes 2 and 3 its sizes and an LZ4 block.
fn container_of(file: &[u8], context: &str) -> (u8, u8) {
    if file[8] != 0 {
        let envelope = unsealed_envelope(file);
        if file[8] == 1 {
            assert_eq!(envelope[0], 0x19, "{context}: the payload is not as it is");
        } else {
            let sizes = u32::from_le_bytes(envelope[4..8].try_into().unwrap());
            assert_eq!(
                sizes as usize,
                envelope.len() - 8,
                "{context}: the swap does not match the mode"
            );
        }
        let sum = envelope.iter().fold(0u8, |sum, &b| sum.wrapping_add(b));
        assert_eq!(file[3], sum, "{context}: the envelope sum at byte 3");
    }
    (file[6], file[8])
}

#[test]
fn a_rewritten_save_keeps_a_container_its_build_reads() {
    // (magic, the container of the file loaded, the container written)
    let cases = [
        (0x7D, (0x00, 0), (0x00, 0)),
        (0x8A, (0x55, 0), (0x55, 0)),
        (0x8F, (0x55, 0), (0x55, 0)),
        // Both builds that write 0x90 keep their own mode.
        (0x90, (0x55, 1), (0x55, 1)),
        (0x90, (0x55, 2), (0x55, 2)),
        (0x91, (0x55, 2), (0x55, 2)),
        (0x92, (0x55, 2), (0x55, 2)),
        (0x99, (0x55, 2), (0x55, 2)),
        (0x99, (0x55, 3), (0x55, 3)),
        (0x9E, (0x55, 3), (0x55, 3)),
        (0xA0, (0x55, 3), (0x55, 3)),
        // What the engine wrote before: healed to the build's own.
        (0x8F, (0x00, 0), (0x55, 0)),
        (0x8F, (0x55, 3), (0x55, 0)),
        (0x90, (0x55, 3), (0x55, 1)),
        (0x91, (0x55, 3), (0x55, 2)),
        (0x92, (0x55, 3), (0x55, 2)),
    ];
    for (magic, read, written) in cases {
        let context = format!("{magic:#x} read as {read:?}");
        let native = NativeSave::parse(&container_file(magic, read)).unwrap();
        let rewritten = native.to_bytes();
        assert_eq!(container_of(&rewritten, &context), written, "{context}");
        let again = NativeSave::parse(&rewritten).unwrap();
        assert_eq!(
            (&again.header, again.state()),
            (&native.header, native.state()),
            "{context}"
        );
    }
}

#[test]
fn a_new_save_takes_the_container_of_its_build() {
    for (magic, container) in [
        (0x7D, (0x00, 0)),
        (0x8A, (0x55, 0)),
        (0x8F, (0x55, 0)),
        (0x90, (0x55, 1)),
        (0x91, (0x55, 2)),
        (0x92, (0x55, 2)),
        (0x99, (0x55, 3)),
        (0xA0, (0x55, 3)),
    ] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_native_magic(Some(magic))
            .with_title("Game");
        assert!(saves.set_int(0, SYSTEM_PATH, 2_000_005, 42), "{magic:#x}");
        let written = memory.file(SYSTEM_PATH).unwrap();
        let context = format!("{magic:#x}");
        assert_eq!(container_of(&written, &context), container, "{context}");
        assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_005), 42, "{context}");
    }
}
