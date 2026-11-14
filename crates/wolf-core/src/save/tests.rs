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
        .join("../../.targets/owner_saves/v200/System.sav");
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
        .join("../../.targets/owner_saves/v200/SaveData01.sav");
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
