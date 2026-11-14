//! A save the engine writes right after the game loaded a save of its own through the game's own
//! title and load screen is that save again: the engine reads its state back into the base
//! stream and every field but the known gaps equals the base. The sample games write the first
//! save themselves. Skipped without the samples (`just setup-samples`).

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::NativeSave;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

use crate::support;

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;
/// The slot the title's "continue" entry opens.
const SLOT: i32 = 1;
const SAVE_FILE: &str = "Save/SaveData01.sav";
/// The sample's first map, `SampleMapA`, and the tile its hero stands on when it first saves.
const MAP_A: u32 = 1;
const START_TILE: (i32, i32) = (15, 23);

#[derive(Clone, Copy)]
enum Key {
    Down,
    Confirm,
}

fn press(host: &mut EngineHost, key: Key, wait: u32) {
    host.input = InputSnapshot {
        down: matches!(key, Key::Down),
        action: matches!(key, Key::Confirm),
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

fn sample_host(data: &std::path::Path, saves: Rc<MemorySaves>) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    host.set_save_files(saves);
    host
}

/// Saves `sample` as slot 1 with the hero on [`START_TILE`], loads that save through the title in
/// a fresh host, saves again with no change, and returns the fields of the stream that differ
/// from the base.
fn resave(sample: &str) -> Option<Vec<String>> {
    let data = crate::fixtures::path(&format!("{sample}/Data"))?;
    let saves = Rc::new(MemorySaves::new());
    let mut first = sample_host(&data, saves.clone());
    first
        .transfer(MAP_A, START_TILE.0, START_TILE.1)
        .expect("SampleMapA");
    support::run(&mut first, 10);
    support::save_to(&mut first, SLOT);
    support::assert_native_write(&first);
    let base_bytes = saves.read(SAVE_FILE).expect("the first save was written");
    let map = NativeSave::parse(&base_bytes)
        .unwrap()
        .native_state()
        .unwrap()
        .map
        .id;
    let map = u32::try_from(map).unwrap();

    let mut host = sample_host(&data, saves.clone());
    for _ in 0..TITLE_TICKS {
        host.step();
    }
    // "Continue", then the first slot.
    for (key, wait) in [(Key::Down, 30), (Key::Confirm, 150), (Key::Confirm, 0)] {
        press(&mut host, key, wait);
    }
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "{sample}: the load did not reach map {map}"
        );
        host.step();
        ticks += 1;
    }
    // The load's screen transition holds the event interpreters, so the save command would not
    // run: saved on the first tick it is over. The game runs on until then (events move, parallel
    // common events count), and a later save would differ for that, not the writer.
    support::settle(&mut host);
    support::save_to(&mut host, SLOT);
    support::assert_native_write(&host);

    let written = saves.read(SAVE_FILE).expect("the save was written");
    let encoding = host.events.world.text_encoding;
    let stream = |bytes: &[u8]| {
        NativeSave::parse(bytes)
            .expect("a native save")
            .with_encoding(encoding)
            .native_stream()
            .expect("a stream")
    };
    Some(stream(&base_bytes).differences(&stream(&written)))
}

/// What a save of the samples differs in after a load. The music: a save made in silence
/// loads into a map whose own event starts the town music, so the engine writes it back. The
/// followers' trail stands, since the hero has not moved.
fn is_known_gap(name: &str) -> bool {
    name == "system: +0xa40"
}

#[test]
fn a_sample_save_saved_again_after_a_ui_load_differs_only_in_the_known_gaps() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(differing) = resave(sample) else {
            continue;
        };
        let unexplained: Vec<_> = differing.iter().filter(|n| !is_known_gap(n)).collect();
        assert_eq!(
            unexplained,
            Vec::<&String>::new(),
            "{sample}: fields that differ"
        );
    }
}
