//! The half-tile positions of a map's events at the start and after a save restores them, on the
//! official sample game's own map (the frozen `sample_ja` fixture, not checked in; skipped when
//! absent).

use pretty_assertions::assert_eq;
use wolf_core::SavedEvent;
use wolf_core::contact::HalfPoint;
use wolf_core::event::EventRunner;
use wolf_parsers::WolfMap;
use wolf_parsers::map::page_options;

fn sample_map() -> Option<WolfMap> {
    let bytes = crate::fixtures::read("sample_ja/Data/MapData/SampleMapA.mps")?;
    Some(WolfMap::from_bytes(&bytes).unwrap())
}

#[test]
fn an_event_starts_at_twice_the_map_tile_less_the_half_tile_options() {
    // The unit check of the spec's "half tiles": every event that has not moved stands at its map
    // tile doubled, less one half tile for the page's "Half-Tile Up" / "Left".
    let Some(map) = sample_map() else {
        return;
    };
    let mut runner = EventRunner::new();
    runner.reset_actors(&map.events);
    let mut placed = 0;
    for (index, event) in map.events.iter().enumerate() {
        let Some(page) = runner.actors[index].page else {
            continue;
        };
        let flags = event.pages[page].flags;
        let shift = |option| i32::from(flags & option != 0);
        let expected = HalfPoint {
            x: 2 * event.x - shift(page_options::HALF_TILE_LEFT),
            y: 2 * event.y - shift(page_options::HALF_TILE_UP),
        };
        assert_eq!(
            runner.actors[index].position(),
            expected,
            "event {}",
            event.id
        );
        placed += 1;
    }
    assert!(
        placed > 20,
        "{placed} events of {} are shown",
        map.events.len()
    );
}

#[test]
fn restored_events_stand_where_the_save_had_them() {
    let Some(map) = sample_map() else {
        return;
    };
    let mut runner = EventRunner::new();
    runner.reset_actors(&map.events);
    // Every event saved a tile and a half off where the map puts it, facing up.
    let saved: Vec<SavedEvent> = map
        .events
        .iter()
        .map(|event| SavedEvent {
            id: i32::try_from(event.id).unwrap(),
            position: (2 * event.x + 3, 2 * event.y + 1),
            graphic: String::new(),
            direction: 8,
            erased: false,
            live: None,
            route_index: None,
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: None,
        })
        .collect();
    runner.restore_events(&saved, &map.events);
    for (index, event) in map.events.iter().enumerate() {
        let at = HalfPoint {
            x: 2 * event.x + 3,
            y: 2 * event.y + 1,
        };
        assert_eq!(runner.actors[index].position(), at, "event {}", event.id);
    }
}
