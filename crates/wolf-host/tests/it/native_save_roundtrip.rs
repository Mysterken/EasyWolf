//! The state a native save holds comes back whole: the music and background sound, the pictures
//! with their link, blend and anchor, the changeable database and the variables. Run on a map
//! with its grid and on one whose file omits it (an empty tile list), for every layout the engine
//! writes; the write must be native, never the engine's own snapshot. Synthetic games only.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::event::TRIGGER_ACTION_KEY;
use wolf_core::interpreter::{OPCODE_PICTURE, OPCODE_SOUND};
use wolf_core::picture::{Anchor, BlendMode};
use wolf_core::{BgmTrack, EventScope, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::{
    DbDataEntry, DbFieldSchema, DbType, DbValueIndex, EventCommand, WolfDatabase, WolfString,
};

use crate::support::map_file::map_file;
use crate::support::{self, command_with_strings, event, page};

const BUILDS: [u16; 4] = [0x7D, 0x9B, 0x9E, 0xA0];
const THEME: &str = "BGM/theme.ogg";
const HUM: &str = "BGS/hum.ogg";
/// Command 150 header bits: link to scroll.
/// A map event whose self variable the save must hold.
const EVENT: u32 = 7;
const LINKED: i32 = 0x0200_0000;
const SCOPE: EventScope = EventScope {
    map_id: support::START_MAP,
    event_id: 0,
};
const EVENT_SCOPE: EventScope = EventScope {
    map_id: support::START_MAP,
    event_id: EVENT,
};

fn cdb() -> WolfDatabase {
    let field = |name: &str, value_index| DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    };
    WolfDatabase {
        is_utf8: true,
        types: vec![DbType {
            name: WolfString::new("Flags"),
            description: WolfString::default(),
            fields: vec![
                field("Count", DbValueIndex::Int(0)),
                field("Label", DbValueIndex::String(0)),
            ],
            data: vec![DbDataEntry {
                name: WolfString::new("row"),
                int_values: vec![0],
                string_values: vec![WolfString::default()],
            }],
            name_source: 0,
            index_infos: Vec::new(),
        }],
    }
}

fn session(magic: u16, saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let mut files = MemoryFiles::new();
    files.insert(
        "MapData/Map001.mps",
        map_file(
            10,
            8,
            &[event(EVENT, (3, 3), page(TRIGGER_ACTION_KEY, Vec::new()))],
        ),
    );
    let (mut host, own_saves) = support::native_host_with(files, magic, |game| {
        game.databases.variable = Some(cdb());
        game.databases.variable_rows = vec![1];
    });
    host.set_audio(Box::new(wolf_core::RecordingAudio::new()));
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    (host, saves)
}

fn sound(kind: i32, file: &str, volume: i32, pitch: i32, channel: i32) -> EventCommand {
    command_with_strings(
        OPCODE_SOUND,
        &[0x0200_0000 | kind, 0, 0, 0, volume, pitch, 0, 0, channel],
        &[file],
    )
}

/// Shows picture `id` from a file: blend code in bits 8-11, anchor code in bits 12-15.
fn show(id: i32, file: &str, blend: i32, anchor: i32, linked: bool) -> EventCommand {
    let header = (blend << 8) | (anchor << 12) | if linked { LINKED } else { 0 };
    command_with_strings(
        OPCODE_PICTURE,
        &[header, id, 0, 1, 1, 1, 255, 40, 30, 100, 0],
        &[file],
    )
}

/// What a save must hold: everything the test sets before it saves.
fn set_state(host: &mut EngineHost) {
    support::fire(
        host,
        &[
            sound(0x00, THEME, 90, 100, 0),
            sound(0x10, HUM, 60, 90, 0),
            show(1, "Picture/a.png", 3, 1, true),
            show(2, "Picture/b.png", 1, 6, false),
        ],
    );
    let world = &mut host.events.world;
    world.variables.set_int(SCOPE, 2_000_003, 42);
    world.variables.set_int(EVENT_SCOPE, 1_100_000, 9);
    world.variables.set_string(3_000_002, "kept text");
    let variable = world.databases.variable.as_mut().expect("a CDB");
    variable.types[0].data[0].int_values[0] = 17;
    variable.types[0].data[0].string_values[0] = WolfString::new("cdb text");
    support::run(host, 2);
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    bgm: Option<BgmTrack>,
    bgs: Option<BgmTrack>,
    pictures: Vec<(i32, bool, BlendMode, Anchor)>,
    cdb_int: i32,
    cdb_text: String,
    global: i32,
    own: i32,
    text: String,
}

fn snapshot(host: &mut EngineHost) -> Snapshot {
    support::run(host, 300);
    let world = &host.events.world;
    let variable = world.databases.variable.as_ref().expect("a CDB");
    Snapshot {
        bgm: host.mixer.bgm().cloned(),
        bgs: host.mixer.bgs(0).cloned(),
        pictures: [1, 2]
            .iter()
            .filter_map(|&id| {
                world
                    .pictures
                    .get(id)
                    .map(|p| (id, p.link_to_scroll, p.blend, p.anchor))
            })
            .collect(),
        cdb_int: variable.types[0].data[0].int_values[0],
        cdb_text: variable.types[0].data[0].string_values[0]
            .as_str()
            .to_owned(),
        global: world.variables.get_int(SCOPE, 2_000_003),
        own: world.variables.get_int(EVENT_SCOPE, 1_100_000),
        text: world.variables.string(2).to_owned(),
    }
}

fn round_trip(omit_grid: bool) {
    for magic in BUILDS {
        let (mut host, saves) = session(magic, None);
        set_state(&mut host);
        if omit_grid {
            host.map.tiles.clear();
        }
        let before = snapshot(&mut host);
        assert_eq!(before.pictures.len(), 2, "{magic:#x}: pictures shown");
        support::save_to(&mut host, 1);
        support::assert_native_write(&host);

        let (mut host, _) = session(magic, Some(saves));
        support::load_from(&mut host, 1);
        let after = snapshot(&mut host);
        assert_eq!(after, before, "{magic:#x}, grid omitted: {omit_grid}");
        assert_eq!(
            after.pictures,
            [
                (1, true, BlendMode::Multiply, Anchor::Center),
                (2, false, BlendMode::Add, Anchor::BottomCenter),
            ],
            "{magic:#x}"
        );
    }
}

#[test]
fn a_native_save_of_a_map_with_its_grid_comes_back_whole() {
    round_trip(false);
}

#[test]
fn a_native_save_of_a_map_without_its_grid_comes_back_whole() {
    round_trip(true);
}
