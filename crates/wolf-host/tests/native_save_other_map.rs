// crates/wolf-host/tests/native_save_other_map.rs
//! A save written on another map than the one it was loaded on
//! (item 4): a real save is loaded, the
//! hero is transferred to another map, the engine saves, and the map record,
//! hero, variables and changeable database of the written file are the
//! engine's. Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::interpreter::{ControlInput, OPCODE_SAVE_LOAD};
use wolf_core::native_stream::NativeStream;
use wolf_core::save::{MapTiles, NativeSave, SaveWrite};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

const LOAD_LIMIT: u32 = 1200;
const BOOT_TICKS: u32 = 5;
const SAVE_MODE_SAVE: i32 = 0;
const SAVE_MODE_LOAD: i32 = 1;
const SLOT_FILE: &str = "Save/SaveData01.sav";
const WRITTEN_FILE: &str = "Save/SaveData02.sav";

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn command(mode: i32, slot: i32) -> EventCommand {
    EventCommand {
        command_type: OPCODE_SAVE_LOAD,
        int_args: vec![mode, slot],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// What the run leaves to check.
struct Run {
    host: EngineHost,
    written: Vec<u8>,
    how: SaveWrite,
    lost: Vec<String>,
}

/// Loads slot 1 of `save_dir` on `target`, transfers the hero to tile `to` of map `other`, edits
/// V[3], and saves as slot 2.
fn run(target: &str, save_dir: &str, other: u32, to: (i32, i32)) -> Option<Run> {
    let root = targets();
    let (data, save_dir) = (
        root.join(target).join("Data"),
        root.join(target).join(save_dir),
    );
    if !data.is_dir() || !save_dir.is_dir() {
        eprintln!(
            "skipped: {} or {} not found",
            data.display(),
            save_dir.display()
        );
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = Rc::new(MemorySaves::new());
    saves.write(
        SLOT_FILE,
        &std::fs::read(save_dir.join("SaveData01.sav")).unwrap(),
    );
    host.set_save_files(saves.clone());
    let saved_map = NativeSave::parse(&saves.read(SLOT_FILE).unwrap())
        .unwrap()
        .native_state()
        .unwrap()
        .map
        .id;
    let saved_map = u32::try_from(saved_map).unwrap();
    assert_ne!(saved_map, other, "the test needs another map");

    for _ in 0..BOOT_TICKS {
        host.step();
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.input = InputSnapshot::default();
    host.events
        .interpreter
        .start(scope, &[command(SAVE_MODE_LOAD, 1)]);
    for tick in 0.. {
        if host.events.map_id == saved_map {
            break;
        }
        assert!(
            tick < LOAD_LIMIT,
            "{target}: the load did not reach map {saved_map}"
        );
        host.step();
    }
    host.transfer(other, to.0, to.1).expect("the transfer");
    host.events.world.variables.globals.insert(3, 42);
    // The transition of the load holds the interpreters; the save runs on the first tick it is
    // over, and a tick refreshes the snapshot of the new map the save reads.
    let mut held = 0;
    host.step();
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        assert!(
            held < LOAD_LIMIT,
            "{target}: the load's transition did not end"
        );
        host.step();
        held += 1;
    }
    host.events
        .interpreter
        .start(scope, &[command(SAVE_MODE_SAVE, 2)]);
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    let (how, report) = host
        .events
        .world
        .saves
        .last_write()
        .expect("the save command ran");
    let written = saves.read(WRITTEN_FILE).expect("the engine wrote the slot");
    Some(Run {
        host,
        written,
        how,
        lost: report.differences(),
    })
}

/// Everything the E.3 table calls "engine" in the written file equals the engine's state.
fn check_engine_fields(run: &Run, other: u32) {
    let host = &run.host;
    let encoding = host.events.world.text_encoding;
    let save = NativeSave::parse(&run.written)
        .expect("a native save")
        .with_encoding(encoding);
    let state = save.native_state().expect("a state stream");
    let tail = save.native_tail().expect("a tail");
    let stream: NativeStream = save.native_stream().expect("a stream");

    // §B: map id, size, layers, camera, tiles, chip names and the passability table.
    assert_eq!(u32::try_from(state.map.id).unwrap(), other);
    let map = &host.map;
    assert_eq!(state.map.size, (map.width, map.height, map.layer_count));
    let camera = host.events.world.map_info.camera;
    assert_eq!(state.map.camera, (camera.0 * 4, camera.1 * 4));
    let tiles = MapTiles::from_rows((map.width, map.height, map.layer_count), &map.tiles).unwrap();
    assert_eq!(stream.map.tiles, tiles.ids, "tiles");
    let text = |t: &wolf_core::native_stream::RawText| t.text(encoding);
    assert_eq!(
        text(&stream.map.tileset_chip),
        host.tileset.base_tileset_file.as_str()
    );
    assert_eq!(
        stream
            .map
            .autotile_chips
            .iter()
            .map(text)
            .collect::<Vec<_>>(),
        host.tileset
            .auto_tile_files
            .iter()
            .map(|file| file.as_str().to_owned())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        stream.map.tag_table,
        host.tileset
            .passability_flags
            .iter()
            .map(|f| f.cast_signed())
            .collect::<Vec<_>>()
    );

    // §C rows 1, 2, 3, 9, 12 of every map event, and the event tail's name.
    assert!(
        !map.events.is_empty(),
        "the other map has no events to check"
    );
    eprintln!(
        "map {other}: {} events, {}x{}, hero at {:?}",
        map.events.len(),
        map.width,
        map.height,
        state.hero.half_tile
    );
    assert_eq!(state.map.events.len(), map.events.len());
    assert_eq!(stream.map.events.len(), map.events.len());
    for ((event, actor), (saved, native)) in map
        .events
        .iter()
        .zip(&host.events.actors)
        .zip(state.map.events.iter().zip(&stream.map.events))
    {
        let page = actor.page.and_then(|i| event.pages.get(i));
        let position = actor.position();
        assert_eq!(saved.id, i32::try_from(event.id).unwrap());
        assert_eq!(
            saved.half_tile,
            (position.x, position.y),
            "event {}",
            event.id
        );
        let sheet = page.map_or("", |page| actor.sprite_name(page));
        assert_eq!(saved.graphic, sheet, "event {}", event.id);
        assert_eq!(
            saved.direction, actor.body.facing as i16,
            "event {}",
            event.id
        );
        if let Some(tail) = &native.tail {
            assert_eq!(text(&tail.name), event.name.as_str(), "event {}", event.id);
        }
    }

    // §F: the hero's tile, facing and sheet; the followers on its tile.
    assert_eq!(
        (state.hero.half_tile.0 / 2, state.hero.half_tile.1 / 2),
        (host.player.tile_x, host.player.tile_y)
    );
    assert_eq!(state.hero.direction, host.player.facing as i16);
    assert_eq!(state.hero.graphic, host.events.world.party.sprite(0));
    assert!(
        state
            .followers
            .iter()
            .all(|f| f.half_tile == state.hero.half_tile)
    );

    // §D: the play time (system variable 29, seconds) and the music.
    let seconds = host.events.world.variables.system_var(29);
    assert_eq!(state.play_seconds, Some(seconds));

    // §E: the variable block is the engine's, to the length of the base's banks.
    let (variables, commons) = save.parse_variables().expect("the variable block");
    let engine = &host.events.world.variables;
    assert_eq!(variables.globals.get(&3), Some(&42), "V[3]");
    for (n, value) in &engine.globals {
        if *value != 0 {
            assert_eq!(variables.globals.get(n), Some(value), "V[{n}]");
        }
    }
    assert_eq!(variables.strings, {
        let mut strings = engine.strings.clone();
        strings.retain(|_, s| !s.is_empty());
        strings
    });
    assert_eq!(commons, host.events.world.common_selves);

    // The changeable database.
    assert_eq!(
        Some(tail.cdb),
        host.events.world.databases.variable_records()
    );
}

#[test]
fn a_sample_save_written_on_another_map_holds_the_engines_state() {
    // SampleMapB: the Sample Game's second map.
    let Some(run) = run("wolf_game", "goldens/Save", 2, (5, 5)) else {
        return;
    };
    let files = open_dir_files(&targets().join("wolf_game/Data"));
    assert!(AssetLoader::map_file_name(&*files, 2).is_some_and(|name| name != "SampleMapA"));
    assert_eq!(run.how, SaveWrite::NativeRebuilt);
    eprintln!("sample: {:?}, not in the stream: {:?}", run.how, run.lost);
    check_engine_fields(&run, 2);
}

#[test]
fn a_v3_save_written_on_another_map_holds_the_engines_state() {
    let Some(run) = run("wolf_game_v3", "goldens/Save", 2, (5, 5)) else {
        return;
    };
    assert_eq!(run.how, SaveWrite::NativeRebuilt);
    eprintln!("v3: {:?}, not in the stream: {:?}", run.how, run.lost);
    check_engine_fields(&run, 2);
}

/// `Game.exe` warps the followers to the hero on a transfer, so after one every follower stands on the
/// hero's half-tile, even when the hero lands on the tile the base had it on: the base's followers
/// (a trail behind the hero) are then on another map.
#[test]
fn followers_stand_on_the_hero_after_a_transfer_onto_the_bases_own_tile() {
    // The golden Sample and v3 saves hold the hero at tile (15, 23) and the first follower a tile behind.
    for (target, base_tile) in [("wolf_game", (15, 23)), ("wolf_game_v3", (15, 23))] {
        let Some(run) = run(target, "goldens/Save", 2, base_tile) else {
            return;
        };
        assert_eq!(run.how, SaveWrite::NativeRebuilt, "{target}");
        let save = NativeSave::parse(&run.written)
            .expect("a native save")
            .with_encoding(run.host.events.world.text_encoding);
        let state = save.native_state().expect("a state stream");
        assert_eq!(state.hero.half_tile, (30, 46), "{target}");
        assert_eq!(state.followers.len(), 5, "{target}");
        for follower in &state.followers {
            assert_eq!(follower.half_tile, state.hero.half_tile, "{target}");
        }
    }
}
