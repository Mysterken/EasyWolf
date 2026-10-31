//! The play time (system variable 29) after loading a Game.exe save through the game's own
//! title and load screens: the load brings back the seconds the save holds, and the clock
//! counts on from them. Skipped without `.targets/`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::play_time::MonotonicClock;
use wolf_core::save::{NativeSave, SYSTEM_PLAY_TIME};
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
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

/// Loads slot 1 of `target`'s `save_dir` with the clock held still, then lets 3 seconds pass.
/// Returns (the seconds the save holds, variable 29 after the load, variable 29 3 s later).
fn load(target: &str, save_dir: &str) -> Option<(i32, i32, i32)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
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
    let clock = Rc::new(FakeClock::default());
    host.set_clock(clock.clone());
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
    let saved = state.play_seconds?;

    for _ in 0..TITLE_TICKS {
        host.step();
    }
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "{target}: the load did not reach map {map}"
        );
        host.step();
        ticks += 1;
    }
    for _ in 0..10 {
        host.step();
    }
    let loaded = host.events.world.variables.system_var(SYSTEM_PLAY_TIME);
    clock.0.set(3000);
    host.step();
    let later = host.events.world.variables.system_var(SYSTEM_PLAY_TIME);
    Some((saved, loaded, later))
}

#[test]
fn a_load_keeps_the_saved_play_time_and_counts_on_from_it() {
    for (target, dir) in [
        ("wolf_game", "goldens/Save"),
        ("wolf_game_v3", "goldens/Save"),
    ] {
        let Some((saved, loaded, later)) = load(target, dir) else {
            continue;
        };
        assert!(saved > 0, "{target}: the fixture holds a play time");
        assert_eq!(
            loaded, saved,
            "{target}: the load zeroed or changed variable 29"
        );
        assert_eq!(later, saved + 3, "{target}: the clock did not count on");
    }
}
