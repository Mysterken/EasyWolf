//! What a Game.exe save holds beyond the map it was made on: the self variables of the events
//! of other maps and the play time. Skipped
//! without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::{DEFAULT_SAVE_PATH, SYSTEM_PLAY_TIME};
use wolf_core::{MemorySaves, SaveData, SaveFiles, Saves};
use wolf_parsers::{WolfEncoding, WolfMap};

fn target_file(path: &str) -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(path);
    let file = std::fs::read(&path).ok();
    if file.is_none() {
        eprintln!("skipped: {} not found", path.display());
    }
    file
}

/// The save the UTF-8 3.x game load script starts from: map 190, made after a minute of play.
fn v300_utf8_seed() -> Option<SaveData> {
    SaveData::from_bytes(
        &target_file("v300_utf8/load_seed/Save/SaveData01.sav")?,
        WolfEncoding::Utf8,
    )
}

#[test]
fn the_v300_utf8_seed_restores_the_self_variables_of_map_151() {
    let Some(save) = v300_utf8_seed() else {
        return;
    };
    let selves = &save.variables.self_vars;
    assert_eq!(selves[&(151, 0)], [0, 0, 0, 0, 0, 0, 11, 0, 0, 0]);
    assert_eq!(selves[&(151, 2)], [166, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(selves[&(151, 4)], [13, 10, 50, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(selves[&(151, 8)], [0; 10]);
    assert_eq!(selves[&(151, 11)], [1, 10, 0, 0, 0, 0, 0, 0, 12000, 12050]);
    // The two other maps that hold values, and nothing else: the events
    // without self variables restore nothing.
    assert_eq!(selves[&(186, 3)], [0, 163, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(selves[&(187, 5)], [-158, 101, 1, 0, 0, 0, 0, 0, 0, 0]);
    let mut keys: Vec<_> = selves.keys().copied().collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            (151, 0),
            (151, 2),
            (151, 4),
            (151, 8),
            (151, 11),
            (186, 2),
            (186, 3),
            (187, 0),
            (187, 2),
            (187, 4),
            (187, 5)
        ]
    );
    // The saved map's own events are in the character records, not here.
    assert!(selves.keys().all(|&(map, _)| map != save.map_id));
}

#[test]
fn a_table_entry_is_a_map_id_and_a_record_an_event_id() {
    // The table's entry 151 has 12 records; the map of that id has 12 events with ids 0 to 11,
    // and event 11 is its "初期イベント" autorun page, which opens on a branch that reads its
    // own self variable 0 (`1100000`): the table's value for that record is 1.
    let (Some(save), Some(map)) = (
        v300_utf8_seed(),
        target_file("v300_utf8/Data/MapData/Map151.mps"),
    ) else {
        return;
    };
    let map = WolfMap::from_bytes(&map).unwrap();
    let ids: Vec<u32> = map.events.iter().map(|event| event.id).collect();
    assert_eq!(ids, (0..12).collect::<Vec<_>>());
    let intro = map.events.iter().find(|event| event.id == 11).unwrap();
    assert_eq!(intro.pages[0].trigger_type, 1, "an autorun page");
    let branch = &intro.pages[0].commands[0];
    assert_eq!((branch.command_type, branch.int_args[1]), (111, 1_100_000));
    assert!(
        save.variables
            .self_vars
            .keys()
            .filter(|&&(map, _)| map == 151)
            .all(|&(_, event)| ids.contains(&event))
    );
    assert_eq!(save.variables.self_vars[&(151, 11)][0], 1);
}

#[test]
fn the_play_time_of_a_save_is_its_seconds_word() {
    // System variable 29, in seconds: the system block's word, which counts wall-clock
    // seconds (the spec's E7a trace). It is not / 60: the UTF-8 3.x game seed holds 3622
    // frames and 79 seconds, which the slot list shows as 0:01 (the common event splits the
    // seconds into hours and minutes).
    for (file, encoding, seconds) in [
        (
            "v300_utf8/load_seed/Save/SaveData01.sav",
            WolfEncoding::Utf8,
            79,
        ),
        (
            "wolf_game/goldens/Save/SaveData01.sav",
            WolfEncoding::Utf8,
            43,
        ),
        (
            "wolf_game_v3/goldens/Save/SaveData01.sav",
            WolfEncoding::Utf8,
            42,
        ),
    ] {
        let Some(bytes) = target_file(file) else {
            continue;
        };
        let save = SaveData::from_bytes(&bytes, encoding).unwrap();
        assert_eq!(
            save.variables.system.get(&SYSTEM_PLAY_TIME),
            Some(&seconds),
            "{file}"
        );
    }
}

#[test]
fn a_slot_reads_the_play_time_of_its_save() {
    let Some(bytes) = target_file("v300_utf8/load_seed/Save/SaveData01.sav") else {
        return;
    };
    let files = MemorySaves::new();
    files.write("Save/SaveData01.sav", &bytes);
    let saves = Saves::new(Rc::new(files)).with_encoding(WolfEncoding::Utf8);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 9_000_029), 79);
    assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, 9_000_029), 0, "no save");
}
