//! The developer's savestate and bug bundle keys and the launch options, driven without a
//! window and with the files kept in memory.

use std::cell::RefCell;
use std::collections::HashMap;

use pretty_assertions::assert_eq;
use wolf_host::PlayerSettings;

use super::*;
use crate::app::tests::{Rig, rig, rig_with};

thread_local! {
    static FILES: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
    static CLIPBOARD: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn memory_write(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    FILES.with(|files| files.borrow_mut().insert(name.to_owned(), bytes.to_vec()));
    Ok(PathBuf::from("/memory").join(name))
}

fn memory_read(name: &str) -> Result<Vec<u8>, String> {
    FILES
        .with(|files| files.borrow().get(name).cloned())
        .ok_or_else(|| format!("no {name}"))
}

fn memory_clip(text: &str) -> Result<(), String> {
    CLIPBOARD.with(|clip| *clip.borrow_mut() = Some(text.to_owned()));
    Ok(())
}

const MEMORY: DebugIo = DebugIo {
    write: memory_write,
    read: memory_read,
    clip: memory_clip,
};

/// A rig with Developer Mode on and the files in memory (none yet).
fn developer_rig(tag: &str) -> Rig {
    let mut rig = rig_with(
        tag,
        PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        },
    );
    rig.app.debug_io = MEMORY;
    FILES.with(|files| files.borrow_mut().clear());
    CLIPBOARD.with(|clip| clip.borrow_mut().take());
    rig
}

fn note(app: &DesktopApp) -> Option<&str> {
    app.title_flash.as_ref().map(|(note, _)| note.as_ref())
}

#[test]
fn shift_f6_saves_and_shift_f7_loads_back_without_the_pause_or_the_pictures_tab() {
    let mut rig = developer_rig("quicksave");
    let app = &mut rig.app;
    app.run_ticks(5, Instant::now());
    app.shift_held = true;
    assert!(
        app.debug_tool_input(KeyCode::F6, true, false),
        "Shift+F6 is taken"
    );
    assert!(!app.debug_paused, "Shift+F6 does not pause");
    assert_eq!(note(app), Some("[STATE SAVED]"));
    assert!(memory_read(QUICKSAVE_FILE).is_ok());
    // A repeat is taken but saves nothing more.
    FILES.with(|files| files.borrow_mut().clear());
    assert!(app.debug_tool_input(KeyCode::F6, true, true));
    assert!(memory_read(QUICKSAVE_FILE).is_err());
    assert!(app.debug_tool_input(KeyCode::F6, true, false));

    app.shift_held = false;
    app.run_ticks(10, Instant::now());
    assert_eq!(app.host.tick_count, 15);
    app.shift_held = true;
    assert!(
        app.debug_tool_input(KeyCode::F7, true, false),
        "Shift+F7 is taken"
    );
    assert!(!app.host.hud.is_open(), "Shift+F7 opens no tab");
    assert_eq!(app.host.tick_count, 5, "the game is back at the save");
    assert_eq!(note(app), Some("[STATE LOADED]"));
    // The releases are taken too.
    assert!(app.debug_tool_input(KeyCode::F7, false, false));

    // Without Shift, F6 and F7 are the pause and the tab again.
    app.shift_held = false;
    assert!(!app.debug_tool_input(KeyCode::F6, true, false));
    assert!(!app.debug_tool_input(KeyCode::F7, true, false));
    assert!(app.debug_key(KeyCode::F6, true, false));
    assert!(app.debug_paused);
}

#[test]
fn a_quick_load_without_a_save_changes_nothing() {
    let mut rig = developer_rig("quickload-missing");
    let app = &mut rig.app;
    app.run_ticks(3, Instant::now());
    app.shift_held = true;
    assert!(app.debug_tool_input(KeyCode::F7, true, false));
    assert_eq!(app.host.tick_count, 3);
    assert_eq!(note(app), Some("[STATE LOAD FAILED]"));
}

#[test]
fn f10_saves_a_bug_bundle_and_puts_its_path_on_the_clipboard() {
    let mut rig = developer_rig("bundle");
    let app = &mut rig.app;
    app.run_ticks(4, Instant::now());
    app.host.render();
    assert!(app.debug_tool_input(KeyCode::F10, true, false));
    assert_eq!(note(app), Some("[BUG BUNDLE SAVED]"));
    let (name, bundle) = FILES.with(|files| {
        let files = files.borrow();
        let (name, bytes) = files.iter().next().expect("one file");
        (name.clone(), bytes.clone())
    });
    assert!(
        name.starts_with("easywolf-bug-test-") && name.ends_with(".ewbug.zip"),
        "{name}"
    );
    assert_eq!(
        CLIPBOARD.with(|clip| clip.borrow().clone()),
        Some(PathBuf::from("/memory").join(&name).display().to_string())
    );
    let state = wolf_host::extract_state_from_bundle(&bundle, false).unwrap();
    assert!(state.manifest.unwrap().contains("\"tick\": 4"));
    let pre = wolf_host::extract_state_from_bundle(&bundle, true).unwrap();
    assert!(pre.from_pre_state, "Developer Mode recorded a pre-state");
    let entries = wolf_host::sideload::read_zip_directory(&bundle).unwrap();
    let screenshot = entries
        .iter()
        .find(|entry| entry.name == wolf_host::BUNDLE_SCREENSHOT)
        .unwrap();
    let png = wolf_host::sideload::read_zip_entry(&bundle, screenshot).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn shift_f9_says_in_the_title_why_it_did_not_start_a_test() {
    let mut rig = developer_rig("test-start");
    let app = &mut rig.app;
    app.run_ticks(4, Instant::now());
    app.shift_held = true;
    let tick = app.host.tick_count;
    assert!(app.debug_tool_input(KeyCode::F9, true, false));
    let shown = note(app).unwrap().to_owned();
    assert!(shown.starts_with("[TEST REFUSED: "), "{shown}");
    assert_eq!(app.host.tick_count, tick);
    assert!(
        FILES.with(|files| files.borrow().is_empty()),
        "nothing is written"
    );
}

#[test]
fn the_tools_are_locked_without_developer_mode() {
    let mut rig = rig("tools-locked");
    rig.app.debug_io = MEMORY;
    rig.app.shift_held = true;
    for code in [KeyCode::F6, KeyCode::F7, KeyCode::F9, KeyCode::F10] {
        assert!(!rig.app.debug_tool_input(code, true, false), "{code:?}");
    }
}

#[test]
fn load_state_and_paused_restore_the_state_and_hold_its_frame() {
    let dir = std::env::temp_dir().join(format!(
        "easywolf-load-state-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut source = developer_rig("load-state-source");
    source.app.run_ticks(7, Instant::now());
    let state_path = dir.join("a.ewstate");
    std::fs::write(&state_path, source.app.host.capture_state_bytes()).unwrap();
    source.app.run_ticks(2, Instant::now());
    let bundle = source.app.host.build_bug_bundle("", &[], "test").unwrap();
    let bundle_path = dir.join("b.ewbug.zip");
    std::fs::write(&bundle_path, bundle).unwrap();

    let mut target = rig("load-state-target");
    let app = &mut target.app;
    assert!(!app.debug_keys_unlocked());
    app.apply_debug_launch(&DebugLaunch {
        load_state: Some(state_path),
        paused: true,
    })
    .unwrap();
    assert_eq!(app.host.tick_count, 7);
    assert!(app.debug_paused && app.has_stepped);
    assert!(app.debug_keys_unlocked(), "the launch unlocks the keys");
    app.ensure_first_tick();
    app.run_ticks(3, Instant::now());
    assert_eq!(app.host.tick_count, 7, "held on the loaded frame");
    assert!(app.debug_key(KeyCode::Period, true, false));
    app.run_ticks(1, Instant::now());
    assert_eq!(app.host.tick_count, 8, ". steps one tick");

    app.apply_debug_launch(&DebugLaunch {
        load_state: Some(bundle_path),
        paused: false,
    })
    .unwrap();
    assert_eq!(app.host.tick_count, 9, "a bundle's state.ewstate");
    assert!(
        app.apply_debug_launch(&DebugLaunch {
            load_state: Some(dir.join("missing.ewstate")),
            paused: false,
        })
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paused_without_a_state_stops_after_the_first_tick() {
    let mut rig = rig("paused-first-tick");
    let app = &mut rig.app;
    app.apply_debug_launch(&DebugLaunch {
        load_state: None,
        paused: true,
    })
    .unwrap();
    app.ensure_first_tick();
    assert_eq!(app.host.tick_count, 1, "the first frame is after a tick");
    assert!(app.debug_paused);
    app.run_ticks(2, Instant::now());
    assert_eq!(app.host.tick_count, 1);
}

#[test]
fn a_title_note_goes_once_its_time_is_up() {
    let mut rig = rig("title-flash");
    let app = &mut rig.app;
    app.flash_title("[STATE SAVED]");
    app.expire_title_flash();
    assert_eq!(note(app), Some("[STATE SAVED]"), "still in its time");
    app.title_flash = Some(("[STATE SAVED]".into(), Instant::now()));
    app.expire_title_flash();
    assert_eq!(note(app), None);
}

#[test]
fn bundle_names_keep_the_title_readable_and_safe() {
    assert_eq!(
        bundle_file_name("Sample Game: Part 2!", 86_400 + 3_661),
        "easywolf-bug-Sample_Game_Part_2-19700102-010101.ewbug.zip"
    );
    assert_eq!(sanitize_file_part("サンプル"), "game");
    assert_eq!(sanitize_file_part("a/../b"), "a_b");
    assert_eq!(sanitize_file_part(&"x".repeat(80)).len(), 40);
}
