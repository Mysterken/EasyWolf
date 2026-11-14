//! The camera after loading a Game.exe save, against the camera the save holds
//! (quarter pixels of the logical
//! screen). The game's own title and load screen run: no engine shortcut loads
//! the save. Skipped without the frozen fixtures (`.targets/fixtures/`).

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::NativeSave;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;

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
    (px(host.camera.x), px(host.camera.y))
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

/// Starts `target` with the frozen `save_dir`'s `.sav` files as its saves, plays `keys` on the title, and
/// returns the camera the engine shows `settle` ticks after the saved map is reached.
fn load(target: &str, save_dir: &str, keys: &[(Key, u32)], settle: u32) -> Option<Loaded> {
    let (data, save_dir) = (
        crate::fixtures::at(&format!("{target}/Data")),
        crate::fixtures::at(save_dir),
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
    let saves = MemorySaves::new();
    for entry in std::fs::read_dir(&save_dir).ok()?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sav") {
            saves.write(&format!("Save/{name}"), &std::fs::read(entry.path()).ok()?);
        }
    }
    host.set_save_files(Rc::new(saves));
    let state = NativeSave::parse(&std::fs::read(save_dir.join("SaveData01.sav")).ok()?)
        .ok()?
        .native_state()
        .ok()?;
    let map = u32::try_from(state.map.id).ok()?;

    for _ in 0..TITLE_TICKS {
        host.step();
    }
    for &(key, wait) in keys {
        press(&mut host, key, wait);
    }
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "{target}: the load did not reach map {map} (on map {})",
            host.events.map_id
        );
        host.step();
        ticks += 1;
    }
    for _ in 0..settle {
        host.step();
    }
    assert_eq!(host.events.map_id, map, "{target}: left the saved map");
    host.render();
    let scale = host.presentation().width as f32 / host.framebuffer.width as f32;
    Some(Loaded {
        shown: screen_camera(&host),
        saved: state.map.camera,
        map,
        scale,
    })
}

/// The saved camera in screen pixels: a quarter of a logical pixel, times the draw multiplier.
fn saved_screen_camera(quarter: (i32, i32), scale: f32) -> (i32, i32) {
    #[allow(clippy::cast_possible_truncation)]
    let px = |q: i32| (q as f32 / 4.0 * scale).round() as i32;
    (px(quarter.0), px(quarter.1))
}

#[test]
fn the_owner_save_loads_with_the_hero_centred_on_the_view() {
    // Snapshot: the owner's hand-made save of the sample game (`saves_owner/sample/saveA`,
    // frozen; no live `Save` folder is read): camera (96, 960) quarter pixels, hero tile (11, 25).
    // A 640 x 480 view of 32 px tiles centres the hero in x (the view's left is 11 * 32 + 16 - 320)
    // and is clamped at the bottom of the 30-row map in y (30 * 32 - 480).
    let keys = [(Key::Confirm, 150), (Key::Confirm, 0)];
    let Some(loaded) = load("sample_v3691_en", "saves_owner/sample/saveA", &keys, 300) else {
        return;
    };
    assert_eq!((loaded.map, loaded.saved), (1, (96, 960)));
    assert_eq!(loaded.scale, 2.0);
    assert_eq!(saved_screen_camera(loaded.saved, loaded.scale), (48, 480));
    assert_eq!(loaded.shown, (48, 480));
}

#[test]
fn the_golden_save_loads_with_the_camera_clamped_at_the_bottom_of_the_map() {
    // Camera (352, 960), hero tile (15, 23): the hero is 32 px below the view's centre because
    // the 40 x 30 tile map ends 480 px under the view's top (30 * 32 - 480).
    let keys = [(Key::Confirm, 150), (Key::Confirm, 0)];
    let Some(loaded) = load(
        "sample_v3691_en",
        "sample_v3691_en/goldens/Save",
        &keys,
        300,
    ) else {
        return;
    };
    assert_eq!((loaded.map, loaded.saved), (1, (352, 960)));
    assert_eq!(saved_screen_camera(loaded.saved, loaded.scale), (176, 480));
    assert_eq!(loaded.shown, (176, 480));
}

#[test]
fn the_v300_utf8_save_loads_on_a_map_that_fits_the_screen() {
    // Map 190 is 20 x 15 tiles of a 320 x 240 screen: camera (0, 0). The game's own events
    // move the hero off this map a few ticks after the load, so the camera is read on arrival.
    let keys = [
        (Key::Down, 30),
        (Key::Confirm, 354),
        (Key::Confirm, 354),
        (Key::Confirm, 0),
    ];
    let Some(loaded) = load("game_v300_utf8", "game_v300_utf8/goldens/Save", &keys, 0) else {
        return;
    };
    assert_eq!((loaded.map, loaded.saved), (190, (0, 0)));
    assert_eq!(saved_screen_camera(loaded.saved, loaded.scale), (0, 0));
    assert_eq!(loaded.shown, (0, 0));
}

#[test]
fn the_v3_build_save_loads_with_the_camera_clamped_like_the_sample_golden() {
    // Version 0xA0 layout, the same camera (352, 960) and hero tile (15, 23) on a 40 x 30 tile map.
    let keys = [(Key::Confirm, 150), (Key::Confirm, 0)];
    let Some(loaded) = load(
        "sample_v3733_ja",
        "sample_v3733_ja/goldens/Save",
        &keys,
        300,
    ) else {
        return;
    };
    assert_eq!((loaded.map, loaded.saved), (1, (352, 960)));
    assert_eq!(saved_screen_camera(loaded.saved, loaded.scale), (176, 480));
    assert_eq!(loaded.shown, (176, 480));
}
