//! The camera after loading a save, against the camera the save holds (quarter pixels of the
//! logical screen). A sample game saves with the hero on a tile of its first map, a fresh host
//! loads that save through the game's own title and load screen: no engine shortcut loads the
//! save. A synthetic map smaller than the screen needs no sample. The samples are skipped when not
//! installed (`just setup-samples`).

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::NativeSave;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, MemoryFiles, open_dir_files};

use crate::support;
use crate::support::map_file::map_file;

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;
/// The ticks the hero has on the map before the game saves: the camera has come to rest.
const SETTLE_TICKS: u32 = 10;
/// The sample's first map, `SampleMapA`, and the slot the save goes to.
const MAP_A: u32 = 1;
const SAVE_FILE: &str = "Save/SaveData01.sav";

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

/// The engine's camera in screen pixels (logical pixels times the draw multiplier).
fn screen_camera(host: &EngineHost) -> (i32, i32) {
    let scale = host.presentation().width as f32 / host.framebuffer.width as f32;
    #[allow(clippy::cast_possible_truncation)]
    let px = |logical: f32| (logical * scale).round() as i32;
    (px(host.camera().x), px(host.camera().y))
}

/// What a load showed, and what the save held.
struct Loaded {
    /// The engine's camera in screen pixels.
    shown: (i32, i32),
    /// The camera the save holds, in quarter pixels.
    saved: (i32, i32),
    map: u32,
    /// The draw multiplier.
    scale: f32,
}

/// A host of the sample in `data` the way a front end runs it, with `saves` as its save folder.
fn host(data: &std::path::Path, saves: Rc<MemorySaves>) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    host.set_save_files(saves);
    host
}

/// The saves of a game whose hero stood on `tile` of `SampleMapA` when it saved.
fn saved_on(data: &std::path::Path, (x, y): (i32, i32)) -> Rc<MemorySaves> {
    let saves = Rc::new(MemorySaves::new());
    let mut first = host(data, saves.clone());
    first.transfer(MAP_A, x, y).expect("SampleMapA");
    for _ in 0..SETTLE_TICKS {
        first.step();
    }
    support::save_to(&mut first, 1);
    support::assert_native_write(&first);
    saves
}

/// Saves the sample in `data` with the hero on `tile`, starts a fresh host on the save, plays the
/// title's "load" and the first slot, and returns the camera the engine shows `settle` ticks after
/// the saved map is reached.
fn load(data: &std::path::Path, tile: (i32, i32), settle: u32) -> Loaded {
    let saves = saved_on(data, tile);
    let state = NativeSave::parse(&saves.read(SAVE_FILE).expect("the save was written"))
        .expect("a native save")
        .native_state()
        .expect("a native state");
    let map = u32::try_from(state.map.id).expect("a map id");
    let mut host = host(data, saves);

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
            "the load did not reach map {map} (on map {})",
            host.events.map_id
        );
        host.step();
        ticks += 1;
    }
    for _ in 0..settle {
        host.step();
    }
    assert_eq!(host.events.map_id, map, "left the saved map");
    host.render();
    let scale = host.presentation().width as f32 / host.framebuffer.width as f32;
    Loaded {
        shown: screen_camera(&host),
        saved: state.map.camera,
        map,
        scale,
    }
}

/// The saved camera in screen pixels: a quarter of a logical pixel, times the draw multiplier.
fn saved_screen_camera(quarter: (i32, i32), scale: f32) -> (i32, i32) {
    #[allow(clippy::cast_possible_truncation)]
    let px = |q: i32| (q as f32 / 4.0 * scale).round() as i32;
    (px(quarter.0), px(quarter.1))
}

#[test]
fn a_save_with_the_hero_left_of_the_map_centre_loads_with_the_hero_centred_in_x() {
    // Hero tile (11, 25): camera (96, 960) quarter pixels. A 640 x 480 view of 32 px tiles centres
    // the hero in x (the view's left is 11 * 32 + 16 - 320) and is clamped at the bottom of the
    // 30-row map in y (30 * 32 - 480).
    for sample in ["sample_ja", "sample_en"] {
        let Some(data) = crate::fixtures::path(&format!("{sample}/Data")) else {
            continue;
        };
        let loaded = load(&data, (11, 25), 300);
        assert_eq!((loaded.map, loaded.saved), (1, (96, 960)), "{sample}");
        assert_eq!(loaded.scale, 2.0, "{sample}");
        assert_eq!(
            saved_screen_camera(loaded.saved, loaded.scale),
            (48, 480),
            "{sample}"
        );
        assert_eq!(loaded.shown, (48, 480), "{sample}");
    }
}

#[test]
fn a_save_with_the_hero_near_the_bottom_loads_with_the_camera_clamped_at_the_bottom_of_the_map() {
    // Hero tile (15, 23): camera (352, 960). The hero is 32 px below the view's centre because the
    // 40 x 30 tile map ends 480 px under the view's top (30 * 32 - 480).
    for sample in ["sample_ja", "sample_en"] {
        let Some(data) = crate::fixtures::path(&format!("{sample}/Data")) else {
            continue;
        };
        let loaded = load(&data, (15, 23), 300);
        assert_eq!((loaded.map, loaded.saved), (1, (352, 960)), "{sample}");
        assert_eq!(
            saved_screen_camera(loaded.saved, loaded.scale),
            (176, 480),
            "{sample}"
        );
        assert_eq!(loaded.shown, (176, 480), "{sample}");
    }
}

#[test]
fn a_save_on_a_map_that_fits_the_screen_loads_with_the_camera_at_the_origin() {
    // A 10 x 8 map of 16 px tiles under a 320 x 240 screen: no scroll, camera (0, 0).
    let mut files = MemoryFiles::new();
    files.insert("MapData/Map001.mps", map_file(10, 8, &[]));
    let (mut host, saves) = support::native_host(files);
    host.step();
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    let state = NativeSave::parse(&saves.read(SAVE_FILE).expect("the save was written"))
        .expect("a native save")
        .native_state()
        .expect("a native state");
    assert_eq!((state.map.id, state.map.camera), (1, (0, 0)));

    support::load_from(&mut host, 1);
    support::run(&mut host, SETTLE_TICKS);
    assert_eq!(host.events.map_id, MAP_A);
    assert_eq!((host.camera().x, host.camera().y), (0.0, 0.0));
}
