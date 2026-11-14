//! What a native save holds beyond the map it was made on: the self variables of the events of
//! other maps and the play time, on the saves the engine writes for each decoded build.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::native_stream::NativeStream;
use wolf_core::save::{DEFAULT_SAVE_PATH, NativeSave, SYSTEM_PLAY_TIME};
use wolf_core::{MemorySaves, SaveData, SaveFiles, Saves};

use crate::native_writer::{first_save, slots};

#[test]
fn the_play_time_of_a_save_is_its_seconds_word() {
    // System variable 29, in seconds: the system block's word, which counts wall-clock
    // seconds. It is not / 60: the frames are a counter of their own.
    for &(layout, magic, encoding) in &crate::native_writer::BUILDS {
        let bytes = first_save(layout, magic, encoding, |data| {
            data.variables.system.insert(SYSTEM_PLAY_TIME, 79);
        });
        let save = SaveData::from_bytes(&bytes, encoding).unwrap();
        assert_eq!(
            save.variables.system.get(&SYSTEM_PLAY_TIME),
            Some(&79),
            "{layout:?}"
        );
        let state = NativeSave::parse(&bytes)
            .unwrap()
            .with_encoding(encoding)
            .native_state()
            .unwrap();
        assert_eq!(state.play_seconds, Some(79), "{layout:?}");
    }
}

#[test]
fn a_slot_reads_the_play_time_of_its_save() {
    for slot in slots() {
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &slot.bytes);
        let saves = Saves::new(Rc::new(files)).with_encoding(slot.encoding);
        assert_eq!(
            saves.int(1, DEFAULT_SAVE_PATH, 9_000_029),
            45,
            "{}",
            slot.name
        );
        assert_eq!(
            saves.int(2, DEFAULT_SAVE_PATH, 9_000_029),
            0,
            "{}: no save",
            slot.name
        );
    }
}

#[test]
fn a_table_entry_is_a_map_id_and_a_record_an_event_id() {
    // The self variables of other maps are listed by map id, then by the event id: the engine's
    // `(map, event)` key reads the same record back.
    for slot in slots() {
        let stream: NativeStream = NativeSave::parse(&slot.bytes)
            .unwrap()
            .with_encoding(slot.encoding)
            .native_stream()
            .unwrap();
        assert_eq!(stream.variables.map_selves[3].len(), 1, "{}", slot.name);
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &slot.bytes);
        let saves = Saves::new(Rc::new(files))
            .with_encoding(slot.encoding)
            .with_native_magic(Some(slot.magic));
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).unwrap();
        data.variables
            .self_vars
            .insert((3, 0), [1, 10, 0, 0, 0, 0, 0, 0, 12_000, 12_050]);
        assert!(saves.save(2, DEFAULT_SAVE_PATH, &data), "{}", slot.name);
        let reloaded = saves.load(2, DEFAULT_SAVE_PATH).unwrap();
        assert_eq!(
            reloaded.variables.self_vars[&(3, 0)],
            [1, 10, 0, 0, 0, 0, 0, 0, 12_000, 12_050],
            "{}",
            slot.name
        );
        // The saved map's own events are in the character records, not in this table.
        assert!(
            reloaded
                .variables
                .self_vars
                .keys()
                .all(|&(map, _)| i64::from(map) != i64::from(reloaded.map_id)),
            "{}",
            slot.name
        );
    }
}
