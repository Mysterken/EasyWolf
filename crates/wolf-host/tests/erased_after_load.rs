// crates/wolf-host/tests/erased_after_load.rs
//! An event the save holds as erased stays erased after a native load, as Game.exe leaves it: the UTF-8 3.x game seed written after a map transfer holds
//! map 151's events 0 and 3 erased, so event 0's 1-in-16 shelf object (picture -1820) never appears,
//! whatever the roll. The game's own title and load screen run. Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::random::{RandomSource, SeededRandom};
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;
/// Ticks played on the loaded map.
const PLAYED_TICKS: u32 = 600;
/// Map 151 of the UTF-8 3.x game, the room the seed is saved in.
const ROOM: u32 = 151;
/// The shelf object event 0 shows on a roll of 1.
const SHELF_OBJECT: i32 = -1820;

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn press_confirm(host: &mut EngineHost, wait: u32) {
    host.input = InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    };
    for _ in 0..6 {
        host.step();
    }
    host.input = InputSnapshot::default();
    for _ in 0..wait {
        host.step();
    }
}

/// The first seed whose first roll of command 121's random 1 to 16 is a 1.
fn seed_rolling_one() -> u32 {
    (1..)
        .find(|&seed| {
            let mut random = SeededRandom::default();
            random.set_seed(seed);
            random.range_inclusive(1, 16) == 1
        })
        .unwrap()
}

/// Whether events 0 and 3 of the room are erased.
fn erased_events(host: &EngineHost) -> [bool; 2] {
    [0, 3].map(|id| {
        host.events
            .actors
            .iter()
            .find(|actor| actor.event_id == Some(id))
            .is_some_and(|actor| actor.is_erased())
    })
}

/// Loads the xfer seed through the title, sets `seed` (the default when `None`), plays
/// [`PLAYED_TICKS`] and returns whether the shelf object was ever shown and which of events 0 and 3
/// ended erased (they must already be on arrival). `None` without the game.
fn play(seed: Option<u32>) -> Option<(bool, [bool; 2])> {
    let root = targets().join("v300_utf8");
    let (data, save_dir) = (root.join("Data"), root.join("seeds_xfer/Save"));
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
    let saves = MemorySaves::new();
    for entry in std::fs::read_dir(&save_dir).ok()?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sav") {
            saves.write(&format!("Save/{name}"), &std::fs::read(entry.path()).ok()?);
        }
    }
    host.set_save_files(Rc::new(saves));

    for _ in 0..TITLE_TICKS {
        host.step();
    }
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != ROOM {
        assert!(
            ticks < LOAD_LIMIT,
            "the load did not reach map {ROOM} (on map {})",
            host.events.map_id
        );
        host.step();
        ticks += 1;
    }
    assert_eq!(erased_events(&host), [true, true], "erased on arrival");
    // Set on arrival: the title and the load roll numbers of their own.
    if let Some(seed) = seed {
        host.events.world.random().set_seed(seed);
    }
    let mut shown = false;
    for _ in 0..PLAYED_TICKS {
        host.step();
        shown |= host.events.world.pictures.get(SHELF_OBJECT).is_some();
    }
    Some((shown, erased_events(&host)))
}

#[test]
fn the_seed_keeps_its_erased_events_erased_with_the_default_seed() {
    let Some((shown, erased)) = play(None) else {
        return;
    };
    assert!(!shown, "the shelf object was shown");
    assert_eq!(erased, [true, true], "events 0 and 3 erased");
}

#[test]
fn the_seed_never_shows_the_shelf_object_even_when_the_first_roll_is_one() {
    let Some((shown, erased)) = play(Some(seed_rolling_one())) else {
        return;
    };
    assert!(!shown, "the shelf object was shown");
    assert_eq!(erased, [true, true], "events 0 and 3 erased");
}
