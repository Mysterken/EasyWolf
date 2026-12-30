//! A save written on another map than the one it was loaded on: a save the sample wrote is
//! loaded, the hero is transferred to another map, the engine saves, and the map record, hero,
//! variables and changeable database of the written file are the engine's. Skipped without the
//! samples (`just setup-samples`).

use std::rc::Rc;

use wolf_core::MemorySaves;
use wolf_core::SaveFiles;
use wolf_core::native_stream::NativeStream;
use wolf_core::save::{MapTiles, NativeSave, SaveWrite};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

use crate::support;

const WRITTEN_FILE: &str = "Save/SaveData02.sav";
/// The sample's first map, `SampleMapA`, where its save is made.
const MAP_A: u32 = 1;
/// The tile of `SampleMapA` the first session's hero stands on when it saves.
const BASE_TILE: (i32, i32) = (15, 23);

/// What the run leaves to check.
struct Run {
    host: EngineHost,
    written: Vec<u8>,
    how: SaveWrite,
    lost: Vec<String>,
}

fn sample_host(data: &std::path::Path, saves: Rc<MemorySaves>) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    host.set_save_files(saves);
    host
}

/// Saves slot 1 on `SampleMapA` at [`BASE_TILE`], loads it in a fresh host of `sample`, transfers
/// the hero to tile `to` of map `other`, edits V[3], and saves as slot 2.
fn run(sample: &str, other: u32, to: (i32, i32)) -> Option<Run> {
    let data = crate::fixtures::path(&format!("{sample}/Data"))?;
    let saves = Rc::new(MemorySaves::new());
    let mut first = sample_host(&data, saves.clone());
    first
        .transfer(MAP_A, BASE_TILE.0, BASE_TILE.1)
        .expect("SampleMapA");
    support::run(&mut first, 10);
    support::save_to(&mut first, 1);
    support::assert_native_write(&first);

    let mut host = sample_host(&data, saves.clone());
    host.step();
    support::load_from(&mut host, 1);
    assert_eq!(host.events.map_id, MAP_A, "{sample}: the load's map");
    host.transfer(other, to.0, to.1).expect("the transfer");
    host.events.world.variables.globals.insert(3, 42);
    // A tick refreshes the snapshot of the new map the save reads, and the transfer's transition
    // holds the interpreters until it is over.
    host.step();
    support::settle(&mut host);
    support::save_to(&mut host, 2);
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
        host.tileset().base_tileset_file.as_str()
    );
    assert_eq!(
        stream
            .map
            .autotile_chips
            .iter()
            .map(text)
            .collect::<Vec<_>>(),
        host.tileset()
            .auto_tile_files
            .iter()
            .map(|file| file.as_str().to_owned())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        stream.map.tag_table,
        host.tileset()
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
            assert_eq!(variables.globals.get(&n), Some(value), "V[{n}]");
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
    for sample in ["sample_ja", "sample_en"] {
        let Some(run) = run(sample, 2, (5, 5)) else {
            continue;
        };
        let files = open_dir_files(&crate::fixtures::at(&format!("{sample}/Data")));
        assert!(
            AssetLoader::map_file_name(&*files, 2).is_some_and(|name| name != "SampleMapA"),
            "{sample}"
        );
        assert_eq!(run.how, SaveWrite::NativeRebuilt, "{sample}");
        eprintln!("{sample}: {:?}, not in the stream: {:?}", run.how, run.lost);
        check_engine_fields(&run, 2);
    }
}

/// `Game.exe` warps the followers to the hero on a transfer, so after one every follower stands on the
/// hero's half-tile, even when the hero lands on the tile the base had it on: the base's followers
/// (a trail behind the hero) are then on another map.
#[test]
fn followers_stand_on_the_hero_after_a_transfer_onto_the_bases_own_tile() {
    // The sample's own save holds the hero at tile (15, 23) and the first follower a tile behind.
    for sample in ["sample_ja", "sample_en"] {
        let Some(run) = run(sample, 2, BASE_TILE) else {
            continue;
        };
        assert_eq!(run.how, SaveWrite::NativeRebuilt, "{sample}");
        let save = NativeSave::parse(&run.written)
            .expect("a native save")
            .with_encoding(run.host.events.world.text_encoding);
        let state = save.native_state().expect("a state stream");
        assert_eq!(state.hero.half_tile, (30, 46), "{sample}");
        assert_eq!(state.followers.len(), 5, "{sample}");
        for follower in &state.followers {
            assert_eq!(follower.half_tile, state.hero.half_tile, "{sample}");
        }
    }
}
