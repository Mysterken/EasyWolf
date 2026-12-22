//! Unit tests of the `save` module.

use super::*;
use crate::var_table::VarTable;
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

#[test]
fn native_saves_open_as_containers_and_rewrite_identically() {
    let built = synthetic_native();
    let file = built.to_bytes();
    let native = NativeSave::parse(&file).unwrap();
    assert_eq!(native.header.title(), "T");
    assert_eq!(native.header.version_magic, 0x7D);
    assert_eq!(native.keys, [file[0], file[3], file[9]]);
    assert_eq!(native.keys, built.keys);
    assert_eq!(native.state(), built.state());
    // The header record is 1 + 2 + the title + NUL + 2 bytes; the state records follow untouched.
    assert_eq!(
        native.state.len(),
        file.len() - NATIVE_HEADER_LEN - (1 + 2 + native.header.title_raw.len() + 2)
    );
    assert_eq!(native.to_bytes(), file);
    assert_eq!(
        native.to_bytes()[NATIVE_HEADER_LEN..],
        file[NATIVE_HEADER_LEN..]
    );
    assert_eq!(native.to_bytes()[2], file[2], "v2 checksum");
    // The store starts after 10 bytes of earlier records and its 4-byte generator state, and the records
    // after it (here a 6-byte tail) are not part of it.
    assert_eq!(native.variable_record(), Ok(14));
    let layout = native.variable_layout().unwrap();
    assert_eq!(layout.banks.len(), 10);
    let end = native.state.len() - 6;
    // The store ends exactly where the tail starts: cutting at that point keeps it whole, one
    // byte earlier cuts it short.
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
fn a_flag_0x55_mode_0_save_opens_with_the_v2_cipher() {
    // v3.05 to v3.303 write flag 0x55 with mode 0: still the 3-pass v2 cipher.
    let built = synthetic_native();
    let mut file = built.to_bytes();
    assert_eq!((file[6], file[8]), (0, 0));
    let v2_data = SaveData::from_bytes(&file, WolfEncoding::ShiftJis);
    assert!(v2_data.is_some());
    file[6] = V3_FLAG;
    // The load path reads it the same as the flag-0 file.
    assert_eq!(SaveData::from_bytes(&file, WolfEncoding::ShiftJis), v2_data);
    let native = NativeSave::parse(&file).unwrap();
    assert_eq!(native.container, NativeContainer::V3ThreePass);
    assert_eq!(native.keys, [file[0], file[3], file[9]]);
    assert_eq!(native.header, built.header);
    assert_eq!(native.state(), built.state());
}

#[test]
fn a_v3311_mode_1_save_is_not_compressed() {
    let mode_1 = NativeContainer::V3 {
        mode: V3Mode::V3311,
        salt: 0x54,
        byte11: 7,
        byte14: 13,
    };
    // A stream an LZ4 block would shrink, long enough that a span swap would move bytes.
    let built = NativeSave::new(
        synthetic_native().header,
        vec![0u8; 400],
        [0x71, 0x22, 0xd9],
    )
    .with_container(mode_1);
    let file = built.to_bytes();
    assert_eq!((file[6], file[8]), (V3_FLAG, 1));
    // The title record and the stream, byte for byte, behind the 20-byte header.
    let plain = NativeSaveCipher::decrypt_v3(&file).unwrap();
    assert_eq!(file.len(), NATIVE_HEADER_LEN + plain.len());
    assert!(plain.ends_with(built.state()));
    let native = NativeSave::parse(&file).unwrap();
    assert_eq!(native.container, mode_1);
    assert_eq!(native.keys, built.keys);
    assert_eq!(native.header, built.header);
    assert_eq!(native.state(), built.state());
    assert_eq!(native.to_bytes(), file);
}

#[test]
fn a_gameplay_save_of_the_engine_holds_its_store_after_the_state_records() {
    // The save a v2 game writes first: the map and the hero come before the variable store.
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
    let data = SaveData {
        camera: Some((0, 0)),
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 15],
            passability: vec![0],
        }),
        ..saved()
    };
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    let native = NativeSave::parse(&memory.file("Save/SaveData01.sav").unwrap()).unwrap();
    assert!(matches!(native.variable_record(), Ok(at) if at > 0));
    assert_eq!(native.get_int(2_000_000), Some(4));
    assert!(native.parse_variables().is_ok());
}

#[test]
fn a_0x7d_gameplay_save_holds_its_pictures_in_the_stream_without_a_sidecar() {
    use crate::picture::{PictureLook, PictureSource, PictureTraits, RestoredPicture};
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
    let look = PictureLook {
        x: 40,
        y: 50,
        opacity: 200,
        zoom_width: 120,
        zoom_height: 80,
        angle: 45,
        free_transform: Some([(1, 2), (3, 4), (5, 6), (7, 8)]),
        ..PictureLook::default()
    };
    let shown = |id, source| RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id,
        source,
        pattern: 2,
        look,
        z_order: 0,
        show_order: 0,
        traits: PictureTraits::default(),
    };
    let data = SaveData {
        camera: Some((0, 0)),
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 15],
            passability: vec![0],
        }),
        pictures: Some(vec![
            shown(1, PictureSource::File("Picture/A.png".to_owned())),
            shown(
                3,
                PictureSource::Window {
                    file: "Picture/W.png".to_owned(),
                    width: 48,
                    height: 24,
                },
            ),
        ]),
        ..saved()
    };
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    assert!(
        memory
            .file(&save_pictures::file_of("Save/SaveData01.sav"))
            .is_none(),
        "no sidecar"
    );
    let native = NativeSave::parse(&memory.file("Save/SaveData01.sav").unwrap()).unwrap();
    let stream = native.native_stream().unwrap();
    assert_eq!(stream.pictures.len(), 2);
    let file = &stream.pictures[0];
    assert_eq!(file.id, 1);
    assert_eq!(file.position[..2], [40, 50]);
    assert_eq!((file.opacity, file.pattern), (200, 2));
    assert_eq!(file.zoom[..2], [120, 80]);
    assert_eq!(file.angle, 45);
    assert_eq!(file.transform, 1);
    assert_eq!(file.corners[..8], [1, 3, 5, 7, 2, 4, 6, 8]);
    let window = &stream.pictures[1];
    assert_eq!((window.id, window.is_window), (3, 1));
    assert_eq!(window.window_size, (48, 24));
}

#[test]
fn a_decoded_save_is_reused_only_while_its_file_keeps_its_bytes() {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
    let var = 2_100_000;
    memory.write("Save/SaveData01.sav", &synthetic_native().to_bytes());
    // Read again and again, the file answers the same.
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, var), 7);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, var), 7);
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_000), "ab");
    // Another program rewrites the file: the next read sees it.
    let mut other = synthetic_native();
    assert!(other.set_int(var, 11));
    memory.write("Save/SaveData01.sav", &other.to_bytes());
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, var), 11);
    // The engine's own writes show at once, and so do a longer string and
    // the variables behind it.
    assert!(saves.set_int(1, DEFAULT_SAVE_PATH, var, 12));
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, var), 12);
    assert!(saves.set_string(1, DEFAULT_SAVE_PATH, 3_000_000, "longer"));
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_000), "longer");
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, var), 12);
    // A slot with no file reads empty, and a save of the engine's format
    // still answers from its own reader.
    assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, var), 0);
    memory.write("Save/SaveData03.sav", &saved().to_bytes());
    assert_eq!(saves.int(3, DEFAULT_SAVE_PATH, 2_000_000), 4);
    assert_eq!(saves.string(3, DEFAULT_SAVE_PATH, 3_000_000), "Hero");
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
/// at `store_at` behind a 4-byte generator state, as a v3 file lays it out.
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
    let mut wanted: rustc_hash::FxHashMap<(u32, u32), [i32; SELF_VARIABLE_COUNT]> =
        rustc_hash::FxHashMap::default();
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
    // Every cut inside the table (the generator state's end to the first bank count)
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
    // The first bank's length sits after the generator state, map count and bank count.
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

/// `store` after `before`, as the state of a save whose layout is not decoded (version magic
/// `0xFE`), so that only the scan can find the store; and where the store's sub-blocks start.
fn scanned_after(before: &NativeSave, store: &NativeSave) -> (NativeSave, usize) {
    let mut state = before.state().to_vec();
    let at = state.len() + 10 + RANDOM_STATE_LEN;
    state.extend_from_slice(store.state());
    let header = SaveHeaderRecord {
        title_raw: b"T\0".to_vec(),
        version_magic: 0xFE,
    };
    (NativeSave::new(header, state, store.keys), at)
}

#[test]
fn the_scan_takes_a_store_of_whole_banks_over_an_earlier_one_with_an_empty_bank() {
    // Records 1 and 2 of a real save read as a store whose banks include empty ones (the sweeps'
    // `[8, 4, 14, 0, 6, 0, 6, 512, 528, 15]`); the real store follows it.
    let empty_banks: [&[i32]; 10] = [&[1], &[1], &[1], &[], &[1], &[], &[1], &[1], &[1], &[1]];
    let false_store = native_with_banks(&empty_banks);
    let real_store = native_with_banks(&[&[1][..]; 10]);
    let (save, real_at) = scanned_after(&false_store, &real_store);
    assert_eq!(
        save.state_reader().map(drop),
        Err(StateError::UnsupportedVersion(0xFE))
    );
    assert_eq!(save.framed_variable_record(), None);
    assert_eq!(save.variable_record(), Ok(real_at));
    assert_eq!(save.variable_layout().unwrap().banks.len(), 10);
}

#[test]
fn the_scan_keeps_the_first_store_when_every_candidate_has_an_empty_bank() {
    let empty_banks: [&[i32]; 10] = [&[1], &[1], &[], &[1], &[1], &[1], &[1], &[1], &[1], &[1]];
    let first = native_with_banks(&empty_banks);
    let second = native_with_banks(&empty_banks);
    let (save, _) = scanned_after(&first, &second);
    // A game whose store really has an empty bank still opens, at the first match.
    assert_eq!(save.variable_record(), Ok(14));
}

#[test]
fn variable_store_decodes_banks_strings_and_common_selves() {
    let native = synthetic_native();
    let (variables, commons) = native.parse_variables().unwrap();
    assert_eq!(
        variables.globals,
        VarTable::from([(0, 5), (1, 6), (100_000, 7), (900_000, 8)])
    );
    assert_eq!(
        variables.strings,
        VarTable::from([(0, "ab".to_owned()), (1, String::new())])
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
    // The default is still Shift-JIS, which cannot hold an emoji, and which reads the UTF-8 bytes
    // of a name tag as mojibake.
    let mut sjis = synthetic_native();
    assert!(!sjis.set_string(3_000_000, "😀"));
    let mut utf8 = synthetic_native().with_encoding(WolfEncoding::Utf8);
    assert!(utf8.set_string(3_000_000, "ﾌﾛｰﾄﾁｬﾝ"));
    let unaware = NativeSave::new(utf8.header.clone(), utf8.state().to_vec(), utf8.keys);
    assert_ne!(unaware.get_string(3_000_000).as_deref(), Some("ﾌﾛｰﾄﾁｬﾝ"));
    assert_eq!(utf8.get_string(3_000_000).as_deref(), Some("ﾌﾛｰﾄﾁｬﾝ"));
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

#[test]
fn an_engine_save_keeps_the_hero_half_tile_and_the_followers_places() {
    let mut data = saved();
    data.position = (5, 7);
    data.hero_half_tile = Some(HalfPoint { x: 11, y: 15 });
    data.followers = (0..5)
        .map(|k| FollowerPlace {
            position: HalfPoint {
                x: 3 + 2 * k,
                y: 14 + k % 2,
            },
            direction: if k % 2 == 0 { 6 } else { 4 },
        })
        .collect();
    let loaded = SaveData::from_bytes(&data.to_bytes(), WolfEncoding::ShiftJis);
    assert_eq!(loaded, Some(data));
}

#[test]
fn an_engine_save_keeps_the_background_sounds_and_an_older_one_has_none() {
    let mut data = saved();
    data.bgs.insert(
        0,
        SavedBgs {
            file: "SE/[SE]ka.ogg".to_owned(),
            volume: 70,
            pitch: 90,
            pan: -20,
            number: None,
        },
    );
    data.bgs.insert(
        4,
        SavedBgs {
            file: "BGS/rain.ogg".to_owned(),
            volume: 100,
            pitch: 100,
            pan: 0,
            number: Some(3),
        },
    );
    let bytes = data.snapshot();
    assert!(bytes.starts_with(MAGIC), "version 3 holds them");
    assert_eq!(
        SaveData::from_bytes(&data.to_bytes(), WolfEncoding::ShiftJis),
        Some(data.clone())
    );
    // Without any sound the snapshot stays a version 2 one, as older builds wrote it.
    data.bgs.clear();
    assert!(data.snapshot().starts_with(MAGIC_V2));
    assert_eq!(
        SaveData::from_bytes(&data.to_bytes(), WolfEncoding::ShiftJis),
        Some(data)
    );
}

#[test]
fn a_version_1_snapshot_loads_with_no_half_tile_and_no_followers() {
    // Version 1 ended after the music: the extra fields of version 2 are the last five bytes
    // of a save that has neither (a flag byte and a count).
    let data = saved();
    let mut v1 = data.snapshot();
    v1.truncate(v1.len() - 5);
    v1[..MAGIC_V1.len()].copy_from_slice(MAGIC_V1);
    assert_eq!(
        SaveData::from_bytes(&v1, WolfEncoding::ShiftJis),
        Some(data.clone())
    );
    // Inside the container it loads as well.
    let encrypted = NativeSaveCipher::encrypt_v2(&v1, ENGINE_KEYS);
    assert_eq!(
        SaveData::from_bytes(&encrypted, WolfEncoding::ShiftJis),
        Some(data)
    );
}

#[test]
fn map_tiles_keep_the_stream_order_and_refuse_a_ragged_grid() {
    // Two layers of 3 columns by 2 rows, held row by row.
    let tiles: Vec<u32> = (0..12).collect();
    let map = MapTiles::from_rows((3, 2, 2), &tiles).unwrap();
    assert_eq!(map.ids, [0, 3, 1, 4, 2, 5, 6, 9, 7, 10, 8, 11]);
    assert_eq!(MapTiles::from_rows((3, 2, 2), &tiles[..11]), None);
    assert_eq!(MapTiles::from_rows((u32::MAX, u32::MAX, 2), &tiles), None);
    // No cell, no id.
    assert_eq!(MapTiles::from_rows((0, 5, 3), &[]).unwrap().ids, []);
    assert_eq!(MapTiles::from_rows((3, 2, 0), &[]).unwrap().ids, []);
    // An id the stream cannot hold.
    assert_eq!(MapTiles::from_rows((1, 1, 1), &[u32::MAX]), None);
}

#[test]
fn a_global_number_past_the_ids_is_none() {
    assert_eq!(global_number(0, 7), Some(7));
    assert_eq!(global_number(2, 5), Some(2 * BANK_SIZE + 5));
    assert_eq!(global_number(u32::MAX, 0), None);
    assert_eq!(global_number(0, u32::MAX), Some(u32::MAX));
    assert_eq!(global_number(1, u32::MAX), None);
}

/// A running game of a decoded layout, with the tiles and tileset a rebuild needs.
fn running_game() -> SaveData {
    SaveData {
        camera: Some((0, 0)),
        map_id: 5,
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 31],
            passability: vec![0],
        }),
        ..saved()
    }
}

#[test]
fn a_base_of_another_build_or_map_is_replaced_by_a_fresh_base() {
    let memory = MemorySaves::new();
    let data = running_game();
    // A save of the 0x9E build is in the folder; the game is the 0xA0 one.
    let first = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x9E));
    assert_eq!(
        first.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    let other_build = Saves::new(Rc::new(memory.clone()))
        .with_native_magic(Some(0x9E))
        .with_executable_magic(Some(0xA0));
    assert_eq!(
        other_build.write_save(2, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    let written = NativeSave::parse(&memory.file("Save/SaveData02.sav").unwrap()).unwrap();
    assert_eq!(written.header.version_magic, 0xA0);

    // Another map than the base's: the save is rebuilt, not a snapshot.
    let mut elsewhere = data.clone();
    elsewhere.map_id += 1;
    let same_build = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0xA0));
    let outcome = same_build.write_save(3, DEFAULT_SAVE_PATH, &elsewhere);
    assert!(
        matches!(outcome, SaveWrite::Native | SaveWrite::NativeRebuilt),
        "{outcome:?}"
    );
    // Without the tiles there is nothing to rebuild from: the snapshot stays.
    let mut bare = data;
    bare.tiles = None;
    assert_eq!(
        other_build.write_save(4, DEFAULT_SAVE_PATH, &bare),
        SaveWrite::Snapshot(NativeSkip::Map)
    );
}

#[test]
fn a_map_without_its_grid_in_the_file_is_still_written_as_a_native_save() {
    // The map file omits its grid: the tiles are empty but the size is known.
    let memory = MemorySaves::new();
    let mut data = running_game();
    data.tiles = Some(MapTiles {
        size: (20, 15, 3),
        ids: Vec::new(),
    });
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0xA0));
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    // The next write patches the same map in place, with no tile refusal.
    assert_eq!(
        saves.write_save(2, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Native
    );
    assert!(NativeSave::parse(&memory.file("Save/SaveData02.sav").unwrap()).is_ok());
}

/// The key repeat's waits (system variables 15 and 16) sit in the `0x7D` system record at bytes 133
/// and 137; an event reads them back from the save (command 221), not as 0.
#[test]
fn a_0x7d_save_reads_back_the_key_repeat_waits_through_command_221() {
    use crate::native_stream::{SystemPart, V200_SYSTEM_RUN};
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
    let data = SaveData {
        camera: Some((0, 0)),
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 15],
            passability: vec![0],
        }),
        ..saved()
    };
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    let file = "Save/SaveData01.sav";
    let native = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    let mut stream = native.native_stream().unwrap();
    let mut patched = false;
    for part in &mut stream.system.parts {
        if let SystemPart::Raw(raw) = part
            && raw.name == V200_SYSTEM_RUN
        {
            raw.bytes[133..137].copy_from_slice(&24i32.to_le_bytes());
            raw.bytes[137..141].copy_from_slice(&7i32.to_le_bytes());
            patched = true;
        }
    }
    assert!(patched);
    let rebuilt = NativeSave::new(native.header.clone(), stream.write(), native.keys);
    assert!(memory.write(file, &rebuilt.to_bytes()));

    let reread = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    assert_eq!(reread.get_int(9_000_015), Some(24));
    assert_eq!(reread.get_int(9_000_016), Some(7));
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_015), 24);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_016), 7);
}

/// The master volumes (system variables 100 to 102) of a `0x7D` save: written
/// by the save from the variable store, read through command 221, rewritten in place by command
/// 222 and restored with the variable store.
#[test]
fn a_0x7d_save_reads_and_writes_the_master_volumes() {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
    let mut data = SaveData {
        camera: Some((0, 0)),
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 15],
            passability: vec![0],
        }),
        ..saved()
    };
    for (n, value) in [(100, 80), (101, 60), (102, 40)] {
        data.variables.system.insert(n, value);
    }
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    let file = "Save/SaveData01.sav";
    for (n, value) in [(100, 80), (101, 60), (102, 40)] {
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_000 + n), value);
    }

    let mut native = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    let before = native.native_stream().unwrap().write();
    for (n, value) in [(100, 70), (101, 55), (102, 33)] {
        assert!(native.set_int(9_000_000 + n, value), "{n}");
    }
    assert_eq!(
        [9_000_100, 9_000_101, 9_000_102].map(|v| native.get_int(v)),
        [Some(70), Some(55), Some(33)]
    );
    // Only the twelve bytes of the three words change.
    let after = native.native_stream().unwrap().write();
    assert_eq!(before.len(), after.len());
    let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    assert!((1..=12).contains(&changed), "{changed}");
    let reread = NativeSave::parse(&native.to_bytes()).unwrap();
    let (variables, _) = reread.parse_variables().unwrap();
    for (n, value) in [(100, 70), (101, 55), (102, 33)] {
        assert_eq!(variables.system.get(&n), Some(&value));
    }

    // Through command 222 on the slot as well.
    assert!(saves.set_int(1, DEFAULT_SAVE_PATH, 9_000_101, 12));
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_101), 12);
}

/// A rebuilt `0xA0` (v3) native save in `memory` slot 1, and the `Saves` over it.
fn rebuilt_v3_save(data: &SaveData) -> (MemorySaves, Saves) {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0xA0));
    let data = SaveData {
        variables: data.variables.clone(),
        ..running_game()
    };
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    (memory, saves)
}

/// The master volumes (system variables 100 to 102) of a v3 save are read
/// through command 221 and restored with the variable store.
#[test]
fn a_v3_save_reads_back_the_master_volumes_through_command_221_and_the_load() {
    let mut data = saved();
    for (n, value) in [(100, 80), (101, 60), (102, 40)] {
        data.variables.system.insert(n, value);
    }
    let (memory, saves) = rebuilt_v3_save(&data);
    for (n, value) in [(100, 80), (101, 60), (102, 40)] {
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_000 + n), value);
    }
    let native = NativeSave::parse(&memory.file("Save/SaveData01.sav").unwrap()).unwrap();
    assert_eq!(native.get_int(9_000_101), Some(60));
    let (variables, _) = native.parse_variables().unwrap();
    for (n, value) in [(100, 80), (101, 60), (102, 40)] {
        assert_eq!(variables.system.get(&n), Some(&value));
    }
}

/// Command 222 on a system variable patches the system block in place: the audio volumes, the key
/// repeat wait and the play time read back through command 221, the rest of the stream stays.
#[test]
fn command_222_writes_system_variables_into_a_v3_save() {
    let (memory, saves) = rebuilt_v3_save(&saved());
    let file = "Save/SaveData01.sav";
    let before = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    let before_stream = before.native_stream().unwrap();
    let before_variables = before.parse_variables().unwrap().0;

    for (n, value) in [(100, 70), (101, 55), (102, 33), (15, 21), (29, 4321)] {
        assert!(
            saves.set_int(1, DEFAULT_SAVE_PATH, 9_000_000 + n, value),
            "{n}"
        );
    }
    for (n, value) in [(100, 70), (101, 55), (102, 33), (15, 21), (29, 4321)] {
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_000 + n), value, "{n}");
    }

    let after = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    // The variable record and the other system variables are untouched.
    let after_variables = after.parse_variables().unwrap().0;
    assert_eq!(after_variables.globals, before_variables.globals);
    assert_eq!(after_variables.strings, before_variables.strings);
    for (n, value) in &before_variables.system {
        if ![100, 101, 102, 15].contains(&n) {
            assert_eq!(after_variables.system.get(&n), Some(value), "{n}");
        }
    }
    let mut stream = after.native_stream().unwrap();
    // Putting the old values back gives the old stream bytes.
    for (n, value) in before_stream.system.system_variables() {
        assert!(stream.system.set_system_variable(n, value));
    }
    assert!(
        stream
            .system
            .set_system_variable(29, before_stream.system.play_seconds().unwrap())
    );
    assert_eq!(stream.write(), before_stream.write());
}

/// `NativeSave::set_int` writes a system variable its block holds and refuses (changing nothing)
/// one it does not; a normal variable is written as before.
#[test]
fn native_save_set_int_refuses_a_system_variable_the_stream_does_not_hold() {
    let (memory, saves) = rebuilt_v3_save(&saved());
    let file = "Save/SaveData01.sav";
    let mut native = NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    let state = native.to_bytes();
    // Variable 13 is computed and 12 is a global: neither is in the stream.
    assert!(!native.set_int(9_000_013, 5));
    assert!(!native.set_int(9_000_999, 5));
    assert_eq!(native.to_bytes(), state);

    assert!(native.set_int(9_000_100, -7));
    assert_eq!(native.get_int(9_000_100), Some(-7));
    assert!(native.set_int(2_000_000, 9));
    assert_eq!(native.get_int(2_000_000), Some(9));
    assert_eq!(native.get_int(9_000_100), Some(-7));
    // The file's slot is untouched until the save is written back.
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 2_000_000), 4);
}

/// A store that keeps nothing: every file is missing; `accepts` is what a write answers.
struct DroppingFiles {
    accepts: bool,
}

impl SaveFiles for DroppingFiles {
    fn read(&self, _file: &str) -> Option<Vec<u8>> {
        None
    }

    fn write(&self, _file: &str, _bytes: &[u8]) -> bool {
        self.accepts
    }
}

#[test]
fn the_builder_settings_read_back() {
    let saves = Saves::new(Rc::new(MemorySaves::new()));
    assert_eq!(saves.native_magic(), None);
    assert_eq!(format!("{saves:?}"), "Saves(installed)");
    assert_eq!(format!("{:?}", Saves::default()), "Saves(none)");
    let saves = saves
        .with_native_magic(Some(0x7D))
        .with_encoding(WolfEncoding::Utf8);
    assert_eq!(saves.native_magic(), Some(0x7D));
    assert_eq!(saves.encoding(), WolfEncoding::Utf8);
}

#[test]
fn a_write_to_a_missing_file_fails_when_the_store_does_not_keep_it() {
    // An engine save (no Game.exe layout): the fresh save cannot be written, or is written
    // and then cannot be read back.
    for accepts in [false, true] {
        let saves = Saves::new(Rc::new(DroppingFiles { accepts }));
        assert!(
            !saves.set_int(1, DEFAULT_SAVE_PATH, 0, 5),
            "accepts {accepts}"
        );
        assert!(
            !saves.set_string(1, DEFAULT_SAVE_PATH, 0, "x"),
            "accepts {accepts}"
        );
    }
}

#[test]
fn the_container_bytes_come_from_the_given_entropy() {
    let written = |byte: u8| {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_native_magic(Some(0x7D))
            .with_entropy(Rc::new(move || byte));
        // A write to a missing file starts from a fresh Game.exe save, whose container
        // draws random bytes.
        assert!(saves.set_int(1, DEFAULT_SAVE_PATH, 2_000_000, 9));
        memory.file("Save/SaveData01.sav").expect("written")
    };
    assert_eq!(written(0x11), written(0x11));
    assert_ne!(written(0x11), written(0x22));
    let native = NativeSave::parse(&written(0x22)).unwrap();
    assert_eq!(native.get_int(2_000_000), Some(9));
}

/// The last word of the save's `0x7D`-layout system record.
fn last_system_word(native: &NativeSave) -> [u8; 4] {
    use crate::native_stream::SystemPart;
    let stream = native.native_stream().unwrap();
    let SystemPart::Raw(raw) = &stream.system.parts[0] else {
        panic!("a v2 system block is one raw run");
    };
    *raw.bytes.last_chunk().unwrap()
}

#[test]
fn a_v220_save_the_engine_writes_carries_the_extra_word() {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone()))
        .with_native_magic(Some(0x7F))
        .with_screen_width(640);
    let data = SaveData {
        camera: Some((0, 0)),
        tiles: MapTiles::from_rows((2, 2, 3), &[0; 12]),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec![String::new(); 15],
            passability: vec![0],
        }),
        ..saved()
    };
    let file = "Save/SaveData01.sav";
    let written = || NativeSave::parse(&memory.file(file).unwrap()).unwrap();
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    assert_eq!(written().header.version_magic, 0x7F);
    assert_eq!(last_system_word(&written()), [10, 0, 0, 0]);
    // A save an earlier engine build wrote has no word: writing over it adds it.
    let without = written().native_stream().unwrap().with_version_magic(0x7D);
    let mut old = written();
    old.state = without.write();
    memory.write(file, &old.to_bytes());
    let before = written().state().len();
    assert!(matches!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Native | SaveWrite::NativeRebuilt
    ));
    assert_eq!(last_system_word(&written()), [10, 0, 0, 0]);
    assert_eq!(written().state().len(), before + 4);
}

#[test]
fn memory_saves_ignore_the_case_of_a_name() {
    let memory = MemorySaves::new();
    assert!(memory.write("Save/System.sav", b"one"));
    assert_eq!(memory.read("save/system.sav").as_deref(), Some(&b"one"[..]));
    assert!(memory.write("save/SYSTEM.sav", b"two"));
    assert_eq!(memory.file("Save/System.sav").as_deref(), Some(&b"two"[..]));
    let names: Vec<String> = memory.list("save").into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["Save/System.sav"]);
}

#[test]
fn a_version_4_snapshot_holds_the_random_state() {
    let mut data = saved();
    data.random_state = Some(0x0123_4567);
    for with_sound in [false, true] {
        if with_sound {
            data.bgs.insert(
                1,
                SavedBgs {
                    file: "BGS/rain.ogg".to_owned(),
                    volume: 100,
                    pitch: 100,
                    pan: 0,
                    number: None,
                },
            );
        }
        let bytes = data.snapshot();
        assert!(bytes.starts_with(MAGIC_V4));
        assert_eq!(
            SaveData::from_bytes(&data.to_bytes(), WolfEncoding::ShiftJis),
            Some(data.clone())
        );
        assert_eq!(SaveData::from_snapshot(&bytes[..bytes.len() - 1]), None);
    }
}

#[test]
fn snapshots_of_versions_1_to_3_load_with_no_random_state() {
    let data = saved();
    let v2 = data.snapshot();
    // Version 1 lacks version 2's last five bytes: a flag and a count.
    let mut v1 = v2[..v2.len() - 5].to_vec();
    v1[..MAGIC_V1.len()].copy_from_slice(MAGIC_V1);
    // Version 3 adds a count of background sounds, here none.
    let mut v3 = v2.clone();
    v3[..MAGIC.len()].copy_from_slice(MAGIC);
    v3.extend_from_slice(&0_u32.to_le_bytes());
    // A v2.0x game and a v3 one.
    for magic in [0x7D, 0x9B] {
        for snapshot in [&v1, &v2, &v3] {
            let memory = MemorySaves::new();
            memory.write(
                "Save/SaveData01.sav",
                &NativeSaveCipher::encrypt_v2(snapshot, ENGINE_KEYS),
            );
            let saves = Saves::new(Rc::new(memory)).with_native_magic(Some(magic));
            let loaded = saves.load(1, DEFAULT_SAVE_PATH);
            assert_eq!(loaded, Some(data.clone()), "{magic:#x} {}", snapshot[7]);
            assert_eq!(loaded.and_then(|save| save.random_state), None);
        }
    }
}
