//! The state a Game.exe save holds, against the Sample Game's own map data. Skipped when `.targets` is absent.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::contact::HalfPoint;
use wolf_core::event::EventRunner;
use wolf_core::{SaveData, SavedEvent};
use wolf_parsers::map::page_options;
use wolf_parsers::{WolfEncoding, WolfMap};

fn sample_file(path: &str) -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/wolf_game")
        .join(path);
    let file = std::fs::read(&path).ok();
    if file.is_none() {
        eprintln!("skipped: {} not found", path.display());
    }
    file
}

fn golden() -> Option<(SaveData, WolfMap)> {
    let save = SaveData::from_bytes(
        &sample_file("goldens/Save/SaveData01.sav")?,
        WolfEncoding::ShiftJis,
    )?;
    let map = WolfMap::from_bytes(&sample_file("Data/MapData/SampleMapA.mps")?).ok()?;
    Some((save, map))
}

#[test]
fn a_saved_half_tile_is_twice_the_map_tile_less_the_half_tile_options() {
    // The unit check of the spec's "half tiles": in the Sample golden save
    // (map 1, `SampleMapA.mps`) every event that has not moved stands at its
    // map tile doubled, less one half tile for "Half-Tile Up" / "Left".
    let Some((save, map)) = golden() else {
        return;
    };
    assert_eq!(save.map_id, 1);
    assert_eq!(save.events.len(), map.events.len());
    for saved in &save.events {
        let event = map
            .events
            .iter()
            .find(|event| i64::from(event.id) == i64::from(saved.id))
            .unwrap_or_else(|| panic!("event {} is not on the map", saved.id));
        let flags = event.pages[0].flags;
        let shift = |option| i32::from(flags & option != 0);
        let expected = (
            2 * event.x - shift(page_options::HALF_TILE_LEFT),
            2 * event.y - shift(page_options::HALF_TILE_UP),
        );
        assert_eq!(saved.position, expected, "event {}", saved.id);
    }
}

#[test]
fn the_owner_save_hero_stands_where_the_owner_left_it() {
    // The golden was saved after two steps down from the hero's start on Sample map 1: tile
    // (15, 23). The owner's hand-made save (`.targets/owner_saves/sample/saveA`, not the live
    // `Save` folder a Game.exe run rewrites) has the hero at tile (11, 25), half tile (22, 50).
    let Some(owner) = sample_file("../owner_saves/sample/saveA/SaveData01.sav")
        .and_then(|b| SaveData::from_bytes(&b, WolfEncoding::ShiftJis))
    else {
        return;
    };
    assert_eq!(owner.position, (11, 25));
    let Some((golden, _)) = golden() else {
        return;
    };
    assert_eq!(golden.position, (15, 23));
}

#[test]
fn restored_events_stand_where_the_save_had_them() {
    let Some((save, map)) = golden() else {
        return;
    };
    let mut runner = EventRunner::new();
    runner.reset_actors(&map.events);
    runner.restore_events(&save.events, &map.events);
    for (index, event) in map.events.iter().enumerate() {
        let saved: &SavedEvent = save
            .events
            .iter()
            .find(|saved| i64::from(saved.id) == i64::from(event.id))
            .unwrap();
        let at = HalfPoint {
            x: saved.position.0,
            y: saved.position.1,
        };
        assert_eq!(runner.actors[index].position(), at, "event {}", event.id);
    }
}
