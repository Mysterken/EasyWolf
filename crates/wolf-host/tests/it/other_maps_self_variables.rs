//! What a Game.exe save holds beyond its own map is the game's after a load: the self variables
//! of the events of other maps (the intro of the UTF-8 3.x game's map 151 is an autorun event that runs
//! once, and the saved game has run it) and the play time the slot list shows. The game's own title and load screen run.
//! Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::picture::PictureSource;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach a map.
const LOAD_LIMIT: u32 = 1200;
/// The map the intro of the UTF-8 3.x game save plays on.
const ROOM: u32 = 151;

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

/// The UTF-8 3.x game at its title, `save` (the seed's bytes) in slot 1; `None` without the game.
fn start_v300_utf8(save: impl Fn(Vec<u8>) -> Vec<u8>) -> Option<EngineHost> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v300_utf8");
    let data = root.join("Data");
    let seed = std::fs::read(root.join("load_seed/Save/SaveData01.sav")).ok()?;
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = MemorySaves::new();
    saves.write("Save/SaveData01.sav", &save(seed));
    saves.write(
        "Save/System.sav",
        &std::fs::read(root.join("load_seed/Save/System.sav")).ok()?,
    );
    host.set_save_files(Rc::new(saves));
    for _ in 0..TITLE_TICKS {
        host.step();
    }
    Some(host)
}

/// The UTF-8 3.x game loaded through the title's つづきから and the first slot.
fn load_v300_utf8(save: impl Fn(Vec<u8>) -> Vec<u8>) -> Option<EngineHost> {
    let mut host = start_v300_utf8(save)?;
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    Some(host)
}

/// Steps until the host is on `map`.
fn run_to_map(host: &mut EngineHost, map: u32) {
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "never reached map {map} (on map {})",
            host.events.map_id
        );
        host.step();
        ticks += 1;
    }
}

/// The ticks, of the 600 after the first 10 in the room, that an event holds the game.
fn busy_ticks_in_the_room(host: &mut EngineHost) -> Vec<u32> {
    run_to_map(host, ROOM);
    // The transfer's own transition is over by then.
    for _ in 0..10 {
        host.step();
    }
    (0..600)
        .filter(|_| {
            host.step();
            host.events.is_busy()
        })
        .collect()
}

#[test]
fn the_saved_game_does_not_replay_the_intro_of_map_151() {
    // Event 11 of map 151, "初期イベント", is an autorun page that opens on a branch reading its
    // own self variable 0; the save holds 1 there (the table of other maps' self variables), so
    // the page's branch is skipped and the room is free from the first tick.
    let Some(mut host) = load_v300_utf8(|seed| seed) else {
        return;
    };
    run_to_map(&mut host, 190);
    assert_eq!(
        host.events
            .world
            .variables
            .self_vars
            .get(&(ROOM, 11))
            .map(|v| v[0]),
        Some(1),
        "a load puts the save's self variables in place"
    );
    assert_eq!(busy_ticks_in_the_room(&mut host), Vec::<u32>::new());
}

#[test]
fn with_self_variable_0_of_event_11_at_zero_the_room_plays_its_intro() {
    // The same load with that one self variable of event 11 at 0, as a fresh game has it (the
    // engine had it so before the table was read): the autorun page plays the dialogue.
    let Some(mut host) = load_v300_utf8(|seed| seed) else {
        return;
    };
    run_to_map(&mut host, 190);
    host.events
        .world
        .variables
        .self_vars
        .get_mut(&(ROOM, 11))
        .unwrap()[0] = 0;
    let busy = busy_ticks_in_the_room(&mut host);
    assert!(
        busy.len() > 300,
        "the intro held the game for {} ticks",
        busy.len()
    );
}

#[test]
fn the_slot_list_shows_the_play_time_of_the_save() {
    // The seed's play counter reads 3622 frames, 60 seconds: the common event that draws the slot
    // splits system variable 29 into 0 hours and 1 minute.
    let Some(mut host) = start_v300_utf8(|seed| seed) else {
        return;
    };
    press_confirm(&mut host, 200);
    let texts: Vec<String> = host
        .events
        .world
        .pictures
        .iter()
        .filter_map(|(_, picture)| match &picture.source {
            PictureSource::Text(text) => Some(text.lines[0].text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&" 0：01".to_owned()), "{texts:?}");
}
