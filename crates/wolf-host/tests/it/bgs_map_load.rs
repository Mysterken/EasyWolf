//! The background sound (BGS) across map loads, saves and loads. A map load follows the map's
//! "BGS Number" setting: -1 stops every channel, -2 leaves them playing, a list row plays on
//! channel 0; a transfer within the map changes nothing. A save holds the channels playing and a
//! load puts exactly those back, stopping any that were playing before it. Synthetic games only.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::OPCODE_SOUND;
use wolf_core::{BgmTrack, HalfPoint, MemorySaves, RecordingAudio};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::{
    DbDataEntry, DbFieldSchema, DbType, DbValueIndex, EventCommand, WolfDatabase, WolfString,
};

use crate::support::map_file::map_file;
use crate::support::{self, command, command_with_strings};

/// The map the game starts on: its BGS setting says "no change".
const START: u32 = support::START_MAP;
/// A map whose BGS setting is -1.
const SILENT: u32 = 2;
/// A map whose BGS setting is -2, "no change".
const KEEPING: u32 = 3;
/// A map whose BGS setting is list row 0.
const RAINY: u32 = 4;
/// The save magics of the layouts the engine decodes.
const BUILDS: [u16; 4] = [0x7D, 0x9B, 0x9E, 0xA0];
const HUM: &str = "BGS/hum.ogg";
const LIST_ROW_FILE: &str = "BGS/rain.ogg";

fn field(name: &str, value_index: DbValueIndex) -> DbFieldSchema {
    DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    }
}

fn entry(ints: Vec<i32>, strings: &[&str]) -> DbDataEntry {
    DbDataEntry {
        name: WolfString::default(),
        int_values: ints,
        string_values: strings.iter().map(|&s| WolfString::new(s)).collect(),
    }
}

/// The system database: map settings (a row per map ID) and a BGS list of one row.
fn system_database() -> WolfDatabase {
    let empty = |name: &str| DbType {
        name: WolfString::new(name),
        description: WolfString::default(),
        fields: Vec::new(),
        data: Vec::new(),
        name_source: 0,
        index_infos: Vec::new(),
    };
    let mut maps = empty("Map Settings");
    maps.fields = vec![
        field("Map Filename", DbValueIndex::String(0)),
        field("BGM Number (From List)", DbValueIndex::Int(0)),
        field("BGS Number (From List)", DbValueIndex::Int(1)),
        field("Loop", DbValueIndex::Int(2)),
        field("Background Number", DbValueIndex::Int(3)),
        field("BGM Filename (Number=-3)", DbValueIndex::String(1)),
        field("BGS Filename (Number=-3)", DbValueIndex::String(2)),
    ];
    // One row per map ID (row 0 is unused); the BGM column (-2) leaves the music as it is.
    let map = |bgs| entry(vec![-2, bgs, 0, -1], &["", "", ""]);
    maps.data = vec![map(-2), map(-2), map(-1), map(-2), map(0)];
    let mut list = empty("BGS List");
    list.fields = vec![
        field("Filename", DbValueIndex::String(0)),
        field("Volume", DbValueIndex::Int(0)),
        field("Pitch", DbValueIndex::Int(1)),
    ];
    list.data = vec![entry(vec![80, 100], &[LIST_ROW_FILE])];
    WolfDatabase {
        is_utf8: true,
        types: vec![maps, empty("BGM List"), list],
    }
}

fn session(magic: u16, saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let mut files = MemoryFiles::new();
    for id in [START, SILENT, KEEPING, RAINY] {
        files.insert(&format!("MapData/Map{id:03}.mps"), map_file(10, 8, &[]));
    }
    let (mut host, own_saves) = support::native_host_as(files, magic);
    host.events.world.databases.system = Some(system_database().into());
    host.set_audio(Box::new(RecordingAudio::new()));
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    (host, saves)
}

/// Command 140 playing `file` on BGS channel `channel` at `volume` %, pitch 90 %.
fn play(file: &str, volume: i32, channel: i32) -> EventCommand {
    command_with_strings(
        OPCODE_SOUND,
        &[0x0200_0010, 0, 0, 0, volume, 90, 0, 0, channel],
        &[file],
    )
}

/// Command 140 stopping every BGS channel.
fn stop_all() -> EventCommand {
    command(OPCODE_SOUND, &[0x00FF_FF10, 0, 0, 0, 0, 0, 0, 0, -1])
}

/// The track on BGS channel `channel` once the fades have run out (a load's fade is 20 frames).
fn bgs(host: &mut EngineHost, channel: i32) -> Option<BgmTrack> {
    support::run(host, 30);
    host.mixer().bgs(channel).cloned()
}

fn hum(volume: i32) -> BgmTrack {
    BgmTrack::from_percents(HUM.to_owned(), volume, 90)
}

#[test]
fn a_transfer_to_a_map_without_background_sound_stops_it() {
    let (mut host, _) = session(support::NATIVE_MAGIC, None);
    support::fire(&mut host, &[play(HUM, 60, 0), play(HUM, 40, 2)]);
    assert_eq!(bgs(&mut host, 0), Some(hum(60)));
    assert_eq!(bgs(&mut host, 2), Some(hum(40)));
    host.transfer(SILENT, 4, 4).expect("the silent map");
    assert_eq!(bgs(&mut host, 0), None);
    assert_eq!(bgs(&mut host, 2), None);
    assert!(host.events.world.playing_bgs.is_empty());
}

#[test]
fn a_map_that_says_no_change_and_a_transfer_within_the_map_keep_it() {
    let (mut host, _) = session(support::NATIVE_MAGIC, None);
    support::fire(&mut host, &[play(HUM, 60, 0)]);
    assert_eq!(bgs(&mut host, 0), Some(hum(60)));
    host.transfer(START, 5, 5).expect("the same map");
    assert_eq!(bgs(&mut host, 0), Some(hum(60)), "within the map");
    host.transfer(KEEPING, 4, 4).expect("the keeping map");
    assert_eq!(bgs(&mut host, 0), Some(hum(60)), "no change");
}

#[test]
fn a_map_with_a_list_row_plays_it_on_channel_0() {
    let (mut host, _) = session(support::NATIVE_MAGIC, None);
    support::fire(&mut host, &[play(HUM, 60, 0), play(HUM, 40, 2)]);
    support::run(&mut host, 2);
    host.transfer(RAINY, 4, 4).expect("the rainy map");
    assert_eq!(
        bgs(&mut host, 0),
        Some(BgmTrack::from_percents(LIST_ROW_FILE.to_owned(), 80, 100))
    );
    assert_eq!(bgs(&mut host, 2), None, "the other channels stop");
}

#[test]
fn a_load_puts_back_the_background_sounds_the_save_held() {
    for magic in BUILDS {
        // The channels a `0x7D` record holds are channel 0 only.
        let channels: &[(i32, i32)] = if magic == 0x7D {
            &[(0, 60)]
        } else {
            &[(0, 60), (2, 40)]
        };
        let (mut host, saves) = session(magic, None);
        let plays: Vec<_> = channels.iter().map(|&(c, v)| play(HUM, v, c)).collect();
        support::fire(&mut host, &plays);
        support::run(&mut host, 2);
        support::save_to(&mut host, 1);
        support::assert_native_write(&host);

        // A new session that is playing something else when it loads: the load stops it and
        // starts what the save held.
        let (mut host, _) = session(magic, Some(saves));
        support::fire(&mut host, &[play(LIST_ROW_FILE, 100, 5)]);
        support::run(&mut host, 2);
        support::load_from(&mut host, 1);
        for &(channel, volume) in channels {
            assert_eq!(bgs(&mut host, channel), Some(hum(volume)), "{magic:#x}");
        }
        assert_eq!(bgs(&mut host, 5), None, "{magic:#x}: not in the save");
    }
}

#[test]
fn a_load_of_a_save_without_background_sound_stops_what_plays() {
    for magic in BUILDS {
        let (mut host, saves) = session(magic, None);
        // The map's state reaches the world on a tick, and a save needs it.
        support::run(&mut host, 2);
        support::save_to(&mut host, 1);
        support::assert_native_write(&host);

        let (mut host, _) = session(magic, Some(saves));
        support::fire(&mut host, &[play(HUM, 60, 0)]);
        assert_eq!(bgs(&mut host, 0), Some(hum(60)), "{magic:#x}");
        support::load_from(&mut host, 1);
        assert_eq!(bgs(&mut host, 0), None, "{magic:#x}");
    }
}

#[test]
fn a_stopped_sound_is_not_saved() {
    let (mut host, saves) = session(support::NATIVE_MAGIC, None);
    support::fire(&mut host, &[play(HUM, 60, 0), stop_all()]);
    support::run(&mut host, 2);
    support::save_to(&mut host, 1);

    let (mut host, _) = session(support::NATIVE_MAGIC, Some(saves));
    support::load_from(&mut host, 1);
    assert_eq!(bgs(&mut host, 0), None);
}

/// Command 140 playing `file` as the BGM at `volume` %, pitch 90 %.
fn play_bgm(file: &str, volume: i32) -> EventCommand {
    command_with_strings(
        OPCODE_SOUND,
        &[0x0200_0000, 0, 0, 0, volume, 90, 0, 0, 0],
        &[file],
    )
}

/// The system database of [`system_database`] with `rows` as the BGM and BGS columns of map IDs
/// 0, 1, 2, ... (-1 stops, -2 keeps).
fn database_with_columns(rows: &[(i32, i32)]) -> WolfDatabase {
    let mut database = system_database();
    database.types[0].data = rows
        .iter()
        .map(|&(bgm, bgs)| entry(vec![bgm, bgs, 0, -1], &["", "", ""]))
        .collect();
    database
}

#[test]
fn a_transfer_resets_passability_and_applies_the_maps_music_columns() {
    let (mut host, _) = session(support::NATIVE_MAGIC, None);
    // Map IDs 0 (unused), START, SILENT, KEEPING: (BGM, BGS) columns.
    host.events.world.databases.system =
        Some(database_with_columns(&[(-2, -2), (-2, -2), (-1, -1), (-2, -2)]).into());
    support::fire(&mut host, &[play_bgm(HUM, 70), play(HUM, 60, 0)]);
    support::run(&mut host, 30);
    let baseline = host.tileset().passability_flags.clone();
    assert!(!baseline.is_empty());

    // Command 240 rewrites a slot; the map transfer drops it and the "-2" columns keep the sound.
    host.events.world.tile_passability.change(1, 1, 0x10);
    support::run(&mut host, 2);
    assert_eq!(host.tileset().passability_flags[1], 0x10);
    host.transfer_to(KEEPING, HalfPoint::of_tile(4, 4))
        .expect("the keeping map");
    support::run(&mut host, 30);
    assert_eq!(
        host.tileset().passability_flags,
        baseline,
        "reset by the load"
    );
    assert_eq!(host.events.world.tile_passability.live(), baseline);
    assert_eq!(host.mixer().bgm().cloned(), Some(hum(70)), "BGM -2 keeps");
    assert_eq!(host.mixer().bgs(0).cloned(), Some(hum(60)), "BGS -2 keeps");

    // A second change, then a map whose columns are -1: the BGS stops, the BGM is kept.
    host.events.world.tile_passability.change(1, 1, 0x10);
    support::run(&mut host, 2);
    host.transfer_to(SILENT, HalfPoint::of_tile(4, 4))
        .expect("the silent map");
    support::run(&mut host, 30);
    assert_eq!(host.tileset().passability_flags, baseline, "reset again");
    // A map naming no music (-1) keeps the current track; only BGS stops.
    assert_eq!(host.mixer().bgm().cloned(), Some(hum(70)), "BGM -1 keeps");
    assert_eq!(host.mixer().bgs(0), None, "BGS -1 stops");
}
