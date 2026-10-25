//! A save written right after a Game.exe save loaded through the game's own
//! title and load screen is that save again (stage E2): the engine reads its state back into the base stream and every
//! field but the known gaps equals the base. Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::{ControlInput, OPCODE_SAVE_LOAD};
use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;
/// The slot the title's first "load" entry opens.
const SLOT: i32 = 1;
const SAVE_FILE: &str = "Save/SaveData01.sav";

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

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

/// Loads `save_dir`'s slot 1 of `target` with `keys` on the title, saves again with no change, and
/// returns the fields of the stream that differ from the base.
fn resave(target: &str, save_dir: &str, keys: &[(Key, u32)]) -> Option<Vec<String>> {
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
    for entry in std::fs::read_dir(&save_dir).unwrap().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sav") {
            saves.write(
                &format!("Save/{name}"),
                &std::fs::read(entry.path()).unwrap(),
            );
        }
    }
    host.set_save_files(saves.clone());
    let base_bytes = std::fs::read(save_dir.join("SaveData01.sav")).unwrap();
    let map = NativeSave::parse(&base_bytes)
        .unwrap()
        .native_state()
        .unwrap()
        .map
        .id;
    let map = u32::try_from(map).unwrap();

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
            "{target}: the load did not reach map {map}"
        );
        host.step();
        ticks += 1;
    }
    // The load's screen transition holds the event interpreters, so the save command
    // would not run: saved on the first tick it is over. The game runs on until then (events
    // move, parallel common events count), and a later save would differ for that, not the
    // writer.
    let mut held = 0;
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

    let command = EventCommand {
        command_type: OPCODE_SAVE_LOAD,
        int_args: vec![0, SLOT],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    let scope = EventScope {
        map_id: map,
        event_id: 0,
    };
    host.events.interpreter.start(scope, &[command]);
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);

    let written = saves.read(SAVE_FILE).expect("the save was written");
    assert_ne!(written, base_bytes, "{target}: nothing was written");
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

/// What a save of the Sample and v3 builds differs in after a load. The goblin of event 21: a native
/// load resumes it at its route pointer, so it walks on during the load's transition,
/// which holds the event interpreters and the hero, not the characters' routes. The music: a golden saved in silence loads into a map whose own event starts the town music, so
/// the engine writes it back. The followers' trail stands, since the hero has not moved.
fn is_known_gap(name: &str) -> bool {
    name == "system: +0xa40" || name.starts_with("event 21: ")
}

#[test]
fn the_sample_golden_saved_again_after_a_ui_load_differs_only_in_the_known_gaps() {
    let keys = [(Key::Confirm, 150), (Key::Confirm, 0)];
    let Some(differing) = resave("wolf_game", "goldens/Save", &keys) else {
        return;
    };
    let unexplained: Vec<_> = differing.iter().filter(|n| !is_known_gap(n)).collect();
    assert_eq!(unexplained, Vec::<&String>::new(), "fields that differ");
}

#[test]
fn the_v3_golden_saved_again_after_a_ui_load_differs_only_in_the_known_gaps() {
    let keys = [(Key::Confirm, 150), (Key::Confirm, 0)];
    let Some(differing) = resave("wolf_game_v3", "goldens/Save", &keys) else {
        return;
    };
    let unexplained: Vec<_> = differing.iter().filter(|n| !is_known_gap(n)).collect();
    assert_eq!(unexplained, Vec::<&String>::new(), "fields that differ");
}

#[test]
fn the_mayoroba_golden_saved_again_after_a_ui_load_is_the_loaded_save() {
    let keys = [
        (Key::Down, 30),
        (Key::Confirm, 354),
        (Key::Confirm, 354),
        (Key::Confirm, 0),
    ];
    let Some(differing) = resave("mayoroba", "goldens/Save", &keys) else {
        return;
    };
    assert_eq!(differing, Vec::<String>::new(), "fields that differ");
}
