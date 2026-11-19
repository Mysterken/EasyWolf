//! The state a native save holds comes back whole: the music and background sound, the pictures
//! with their link, blend and anchor, the changeable database and the variables. Run on a map
//! with its grid and on one whose file omits it (an empty tile list), for every layout the engine
//! writes; the write must be native, never the engine's own snapshot. Synthetic games only.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::Direction;
use wolf_core::event::TRIGGER_ACTION_KEY;
use wolf_core::interpreter::{OPCODE_PICTURE, OPCODE_SOUND, OPCODE_WRITE_SAVE};
use wolf_core::picture::{Anchor, BlendMode};
use wolf_core::{BgmTrack, EventScope, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::map::WolfMapEvent;
use wolf_parsers::{
    DbDataEntry, DbFieldSchema, DbType, DbValueIndex, EventCommand, WolfDatabase, WolfString,
};

use crate::support::map_file::map_file;
use crate::support::{self, command, command_with_strings, event, page};

const BUILDS: [u16; 4] = [0x7D, 0x9B, 0x9E, 0xA0];
const THEME: &str = "BGM/theme.ogg";
const HUM: &str = "BGS/hum.ogg";
/// A map event whose self variable, position and facing the save must hold.
const EVENT: u32 = 7;
/// Command 150 header bits: link to scroll.
const LINKED: i32 = 0x0200_0000;
/// The common event whose self variables the save must hold.
const COMMON: u32 = 5;
const SYSTEM_SAV: &str = "Save/System.sav";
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

fn map_event() -> WolfMapEvent {
    event(EVENT, (3, 3), page(TRIGGER_ACTION_KEY, Vec::new()))
}

fn session(magic: u16, saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let mut files = MemoryFiles::new();
    files.insert("MapData/Map001.mps", map_file(10, 8, &[map_event()]));
    let (mut host, own_saves) = support::native_host_with(files, magic, |game| {
        game.databases.variable = Some(cdb());
        game.databases.variable_rows = vec![1];
    });
    support::place_events(&mut host, vec![map_event()]);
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

/// Where and how a test picture is shown.
#[derive(Clone, Copy)]
struct Look {
    opacity: i32,
    x: i32,
    y: i32,
    zoom: i32,
    angle: i32,
}

/// Shows picture `id` from a file: blend code in bits 8-11, anchor code in bits 12-15; zoom mode 0
/// (header bits 20..24) applies the one zoom to width and height.
fn show(id: i32, file: &str, blend: i32, anchor: i32, linked: bool, look: Look) -> EventCommand {
    let header = (blend << 8) | (anchor << 12) | if linked { LINKED } else { 0 };
    command_with_strings(
        OPCODE_PICTURE,
        &[
            header,
            id,
            0,
            1,
            1,
            1,
            look.opacity,
            look.x,
            look.y,
            look.zoom,
            look.angle,
        ],
        &[file],
    )
}

/// Command 222 writing `value` (a variable reference or a literal) into `var` of the save named
/// by string variable `file`.
fn write_save(value: i32, file: i32, var: i32) -> EventCommand {
    command(OPCODE_WRITE_SAVE, &[value, file, var, 0])
}

/// What a save must hold: everything the test sets before it saves.
fn set_state(host: &mut EngineHost) {
    support::fire(
        host,
        &[
            sound(0x00, THEME, 90, 100, 0),
            sound(0x10, HUM, 60, 90, 0),
            show(
                1,
                "Picture/a.png",
                3,
                1,
                true,
                Look {
                    opacity: 200,
                    x: 40,
                    y: 30,
                    zoom: 150,
                    angle: 450,
                },
            ),
            show(
                2,
                "Picture/b.png",
                1,
                6,
                false,
                Look {
                    opacity: 90,
                    x: 120,
                    y: 66,
                    zoom: 75,
                    angle: 1800,
                },
            ),
        ],
    );
    host.player.tile_x = 6;
    host.player.target_x = 6;
    host.player.tile_y = 4;
    host.player.target_y = 4;
    host.player.facing = Direction::Left;
    host.player.move_speed = 5;
    host.events.hero.move_speed = 5;
    let actor = &mut host.events.actors[0];
    actor.body.tile_x = 8;
    actor.body.target_x = 8;
    actor.body.tile_y = 5;
    actor.body.target_y = 5;
    actor.body.facing = Direction::Up;
    actor.move_speed = 2;
    let world = &mut host.events.world;
    world.variables.set_int(SCOPE, 2_000_003, 42);
    world.variables.set_int(EVENT_SCOPE, 1_100_000, 9);
    world.variables.set_string(3_000_002, "kept text");
    world.common_selves.get_mut(COMMON).set_int(3, 11);
    world
        .common_selves
        .get_mut(COMMON)
        .set_string(5, "cself text");
    let variable = world.databases.variable.as_mut().expect("a CDB");
    variable.types[0].data[0].int_values[0] = 17;
    variable.types[0].data[0].string_values[0] = WolfString::new("cdb text");
    support::run(host, 2);
}

#[derive(Debug, PartialEq)]
struct PictureState {
    id: i32,
    link_to_scroll: bool,
    blend: BlendMode,
    anchor: Anchor,
    x: i32,
    y: i32,
    zoom: (i32, i32),
    angle: i32,
    opacity: i32,
}

/// A character's tile, facing and move speed.
type Body = (i32, i32, Direction, u8);

#[derive(Debug, PartialEq)]
struct Snapshot {
    bgm: Option<BgmTrack>,
    bgs: Option<BgmTrack>,
    pictures: Vec<PictureState>,
    cdb_int: i32,
    cdb_text: String,
    global: i32,
    own: i32,
    text: String,
    hero: Body,
    event: Body,
    cself_int: i32,
    cself_text: String,
}

fn snapshot(host: &mut EngineHost) -> Snapshot {
    support::run(host, 300);
    let world = &host.events.world;
    let variable = world.databases.variable.as_ref().expect("a CDB");
    let actor = &host.events.actors[0];
    let cself = world.common_selves.get(COMMON);
    Snapshot {
        bgm: host.mixer.bgm().cloned(),
        bgs: host.mixer.bgs(0).cloned(),
        pictures: [1, 2]
            .iter()
            .filter_map(|&id| {
                world.pictures.get(id).map(|p| PictureState {
                    id,
                    link_to_scroll: p.link_to_scroll,
                    blend: p.blend,
                    anchor: p.anchor,
                    x: p.look.x,
                    y: p.look.y,
                    zoom: (p.look.zoom_width, p.look.zoom_height),
                    angle: p.look.angle,
                    opacity: p.look.opacity,
                })
            })
            .collect(),
        cdb_int: variable.types[0].data[0].int_values[0],
        cdb_text: variable.types[0].data[0].string_values[0]
            .as_str()
            .to_owned(),
        global: world.variables.get_int(SCOPE, 2_000_003),
        own: world.variables.get_int(EVENT_SCOPE, 1_100_000),
        text: world.variables.string(2).to_owned(),
        hero: (
            host.player.tile_x,
            host.player.tile_y,
            host.player.facing,
            host.player.move_speed,
        ),
        event: (
            actor.body.tile_x,
            actor.body.tile_y,
            actor.body.facing,
            actor.move_speed,
        ),
        cself_int: cself.map_or(0, |c| c.int(3)),
        cself_text: cself.map_or_else(String::new, |c| c.string(5).to_owned()),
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

        // `System.sav` is written after the slot, as a game writes its settings after saving.
        let (mut host, saves) = session(magic, Some(saves));
        host.events
            .world
            .variables
            .set_string(3_000_010, SYSTEM_SAV);
        host.events
            .world
            .variables
            .set_string(3_000_011, "system text");
        support::fire(
            &mut host,
            &[
                write_save(7, 3_000_010, 2_000_004),
                write_save(3_000_011, 3_000_010, 3_000_004),
            ],
        );

        let (mut host, _) = session(magic, Some(saves));
        assert_eq!(
            host.events.world.saves.int(0, SYSTEM_SAV, 2_000_004),
            7,
            "{magic:#x}: System.sav number"
        );
        assert_eq!(
            host.events.world.saves.string(0, SYSTEM_SAV, 3_000_004),
            "system text",
            "{magic:#x}: System.sav text"
        );
        support::load_from(&mut host, 1);
        let after = snapshot(&mut host);
        assert_eq!(after, before, "{magic:#x}, grid omitted: {omit_grid}");
        let picture =
            |id, link_to_scroll, blend, anchor, x, y, zoom, angle, opacity| PictureState {
                id,
                link_to_scroll,
                blend,
                anchor,
                x,
                y,
                zoom: (zoom, zoom),
                angle,
                opacity,
            };
        assert_eq!(
            after.pictures,
            [
                picture(
                    1,
                    true,
                    BlendMode::Multiply,
                    Anchor::Center,
                    40,
                    30,
                    150,
                    450,
                    200
                ),
                picture(
                    2,
                    false,
                    BlendMode::Add,
                    Anchor::BottomCenter,
                    120,
                    66,
                    75,
                    1800,
                    90
                ),
            ],
            "{magic:#x}"
        );
        assert_eq!(after.hero, (6, 4, Direction::Left, 5), "{magic:#x}: hero");
        assert_eq!(after.event, (8, 5, Direction::Up, 2), "{magic:#x}: event");
        assert_eq!(
            (after.cself_int, after.cself_text.as_str()),
            (11, "cself text")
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
