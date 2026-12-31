//! Unit tests of the tool.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wolf_core::clock_tape::{ClockReading, ClockTape, ClockTapeStats};
use wolf_core::{
    InputSnapshot, MemorySaves, SaveData, SaveFiles, TapeAlignment, TapeRestore, VariableStore,
};
use wolf_host::EngineHost;
use wolf_parsers::WolfEncoding;
use wolf_tools::golden_support;
use wolf_tools::golden_support::{
    SceneClass, Score, SettledKind, Verdict, WorstTile, frame_hash, frame_image, score_with,
    volatile_mask,
};

use super::*;
use crate::collect::*;
use crate::game::*;
use crate::keys::*;
use crate::options::*;
use crate::oracle::*;
use crate::replay::*;
use crate::results::*;
use crate::save_golden::*;
use crate::script::*;
use crate::state::*;
use crate::tapes::*;
use crate::targets::*;
use crate::timeline::*;
use wolf_core::MouseState;

#[test]
fn compare_gpu_is_off_unless_asked_for() {
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    assert!(!parse_options(&args(&[])).unwrap().compare_gpu);
    assert!(
        parse_options(&args(&["--compare-gpu"]))
            .unwrap()
            .compare_gpu
    );
}

#[test]
fn a_booted_game_waits_on_its_input_box() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wolf-parsers/tests/fixtures/blank_project/Data");
    let host = boot(&data, golden_support::GOLDEN_HOST_LOCALE).unwrap();
    assert!(host.interactive_text_input);
}

#[test]
fn waits_convert_at_the_scripts_native_ups_without_drift() {
    let mut sixty = WaitClock::new(60_000);
    assert_eq!(sixty.wait(3000), 180);
    let mut slow = WaitClock::new(45_000);
    assert_eq!(slow.wait(3000), 135);
    // 100 ms is 4.5 ticks: rounding each wait would give 5 every time (500 for
    // 100 waits); the running total gives 450.
    let total: u32 = (0..100).map(|_| slow.wait(100)).sum();
    assert_eq!(total, 450);
}

#[test]
fn a_released_key_is_seen_down_for_the_release_latency_and_a_tap_is_not() {
    // The ticks the game sees `key` down, `held` ticks after `key_down`, with a script that
    // declares `latency` ticks.
    let seen = |release: fn(&mut Keys, &str) -> Step, latency: u32, held: u32| {
        let mut keys = Keys::new(latency);
        keys.down("down").unwrap();
        let mut down = 0;
        for _ in 0..held {
            down += u32::from(keys.input.down);
            keys.tick();
        }
        release(&mut keys, "down").unwrap();
        for _ in 0..4 {
            down += u32::from(keys.input.down);
            keys.tick();
        }
        down
    };
    assert_eq!(seen(Keys::tap_up, 1, 16), 16);
    assert_eq!(seen(Keys::up, 0, 16), 16);
    assert_eq!(seen(Keys::up, 1, 16), 17);
    assert_eq!(seen(Keys::up, 3, 16), 19);
    // Pressed again before the late release is due, the key stays down.
    let mut keys = Keys::new(1);
    keys.down("down").unwrap();
    keys.up("down").unwrap();
    keys.down("down").unwrap();
    for _ in 0..4 {
        keys.tick();
    }
    assert!(keys.input.down);
}

#[test]
fn every_extra_key_holds_its_direct_input_code_and_releases_it() {
    for (key, dik) in [
        ("ctrl", 0x1D),
        ("alt", 0x38),
        ("tab", 0x0F),
        ("backspace", 0x0E),
        ("a", 0x1E),
        ("s", 0x1F),
        ("d", 0x20),
        ("q", 0x10),
        ("w", 0x11),
        ("e", 0x12),
        ("f", 0x21),
    ] {
        let mut input = InputSnapshot::default();
        set_key(&mut input, key, true).unwrap();
        assert!(input.keys.is_held(dik), "{key}");
        // Only Backspace is also a semantic key, as in the desktop's input map.
        let expected = InputSnapshot {
            cancel: key == "backspace",
            keys: input.keys,
            ..InputSnapshot::default()
        };
        assert_eq!(input, expected, "{key}");
        set_key(&mut input, key, false).unwrap();
        assert_eq!(input, InputSnapshot::default(), "{key}");
    }
}

#[test]
fn mouse_steps_parse_and_show_in_the_plan() {
    let script = parse_script(
        "[[step]]\nmouse_move = [12, 34]\n[[step]]\nmouse_down = \"left\"\n\
         [[step]]\nwait_ms = 100\n[[step]]\nmouse_up = \"middle\" # released\n",
    )
    .unwrap();
    let rows: Vec<String> = plan_rows(&script).into_iter().map(|row| row.1).collect();
    assert_eq!(
        rows,
        [
            "mouse_move 12 34",
            "mouse_down left",
            "wait 100 ms",
            "mouse_up middle",
            "end"
        ]
    );
    for bad in [
        "mouse_move = [1]",
        "mouse_move = [1, 2, 3]",
        "mouse_move = [-1, 2]",
        "mouse_move = 3",
        "mouse_down = \"thumb\"",
        "mouse_up = 1",
    ] {
        assert!(
            parse_script(&format!("[[step]]\n{bad}\n")).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn mouse_steps_move_the_pointer_and_hold_its_buttons() {
    let mut keys = Keys::new(0);
    assert_eq!(keys.input.mouse, MouseState::NONE);
    keys.move_to(10, 20);
    keys.move_to(15, 18);
    keys.button(MouseButton::Left, true);
    let expected = MouseState {
        x: 15,
        y: 18,
        dx: 15,
        dy: 18,
        left: true,
        inside: true,
        ..MouseState::NONE
    };
    assert_eq!(keys.input.mouse, expected);
    // A movement counts for one tick; the position and the button stay.
    keys.tick();
    assert_eq!(
        keys.input.mouse,
        MouseState {
            dx: 0,
            dy: 0,
            ..expected
        }
    );
    keys.button(MouseButton::Right, true);
    keys.button(MouseButton::Middle, true);
    keys.button(MouseButton::Left, false);
    let mouse = keys.input.mouse;
    assert_eq!((mouse.left, mouse.right, mouse.middle), (false, true, true));
}

#[test]
fn release_latency_ticks_is_a_script_key_that_defaults_to_zero() {
    let latency = |text: &str| parse_script(text).map(|script| script.release_latency_ticks);
    assert_eq!(latency("[[step]]\nwait_ms = 1\n"), Ok(0));
    assert_eq!(latency("release_latency_ticks = 1\n"), Ok(1));
    assert_eq!(latency("release_latency_ticks = 0 # none\n"), Ok(0));
    assert_eq!(
        latency(&format!(
            "release_latency_ticks = {MAX_RELEASE_LATENCY_TICKS}\n"
        )),
        Ok(MAX_RELEASE_LATENCY_TICKS)
    );
    for bad in [
        "release_latency_ticks = 9",
        "release_latency_ticks = -1",
        "release_latency_ticks = 1.5",
        "release_latency_ticks = \"1\"",
        "release_latency_ticks = true",
    ] {
        assert!(latency(&format!("{bad}\n")).is_err(), "{bad}");
    }
    // A key inside a step is not the script's.
    assert_eq!(
        latency("[[step]]\nrelease_latency_ticks = 3\nwait_ms = 1\n"),
        Ok(0)
    );
}

#[test]
fn tap_holds_and_waits_share_one_running_total() {
    let script = parse_script(
        "native_ups = 45.0\ntap_hold_ms = 100\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n\
         [[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n",
    )
    .unwrap();
    let rows = plan_rows(&script);
    // 100 ms is 4.5 -> 5 (total 5); 3100 ms is 139.5 -> 140 (+135); 3200 ms is 144 (+4, a hold of
    // 4 ticks since the running total, not each hold, is rounded); 6200 ms is 279.
    assert_eq!(rows[0].1, "tap z (5 ticks)");
    assert_eq!(rows[2].1, "tap z (4 ticks)");
    assert_eq!(rows.last().unwrap().0, 279);
}

#[test]
fn expect_change_on_a_tap_is_the_capture_driver_s_and_the_replay_ignores_it() {
    // The key is for the native capture's retry; the replay's tap and its timing are the same.
    let with = parse_script(
        "native_ups = 45.0\n[[step]]\ntap = \"z\"\nexpect_change = true\n[[step]]\nwait_ms = 3000\n",
    )
    .unwrap();
    let without =
        parse_script("native_ups = 45.0\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n")
            .unwrap();
    assert_eq!(plan_rows(&with), plan_rows(&without));
    assert_eq!(plan_rows(&with)[0].1, "tap z (5 ticks)");
}

#[test]
fn native_ups_is_a_top_level_decimal_defaulting_to_60() {
    let plain = parse_script("[[step]]\nwait_ms = 100\n").unwrap();
    assert_eq!(plain.ups_milli, 60_000);
    let slow = parse_script("native_ups = 45.0\n[[step]]\nwait_ms = 100\n").unwrap();
    assert_eq!(slow.ups_milli, 45_000);
    assert_eq!(
        parse_script("native_ups = 44.94\n").unwrap().ups_milli,
        44_940
    );
    assert!(parse_script("native_ups = 0\n").is_err());
}

#[test]
fn grab_ms_advances_game_time_after_every_checkpoint() {
    let script = parse_script(
        "native_ups = 45.0\ngrab_ms = 90\n[[step]]\ncheckpoint = \"a\"\n[[step]]\nwait_ms = 1000\n\
         [[step]]\ncheckpoint = \"b\"\n",
    )
    .unwrap();
    assert_eq!(script.grab_ms, 90);
    let rows = plan_rows(&script);
    // 90 ms is 4.05 -> 4 ticks; 1090 ms is 49.05 -> 49 (+45); the second grab: 1180 ms is 53.1 -> 53 (+4).
    assert_eq!(rows[1].0, 4);
    assert_eq!(rows[2].0, 49);
    assert_eq!(rows.last().unwrap().0, 53);
    assert_eq!(parse_script("[[step]]\nwait_ms = 1\n").unwrap().grab_ms, 0);
}

#[test]
fn hook_grab_ms_parses_and_defaults_to_zero() {
    let script = parse_script("grab_ms = 90\nhook_grab_ms = 3\n[[step]]\nwait_ms = 1\n").unwrap();
    assert_eq!((script.grab_ms, script.hook_grab_ms), (90, 3));
    let plain = parse_script("grab_ms = 90\n[[step]]\nwait_ms = 1\n").unwrap();
    assert_eq!(plain.hook_grab_ms, 0);
}

#[test]
fn the_goldens_method_line_selects_the_checkpoint_cost() {
    let text = "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 3\n[[step]]\ncheckpoint = \"a\"\n";
    let cost = |goldens: Option<&str>| {
        parse_script(text)
            .unwrap()
            .captured_with_goldens(goldens)
            .unwrap()
            .checkpoint_ms()
    };
    assert_eq!(
        cost(Some("captured_with = \"hook\"\n[[step]]\nwait_ms = 1\n")),
        3
    );
    assert_eq!(
        cost(Some(
            "captured_with = \"printwindow\"\n[[step]]\nwait_ms = 1\n"
        )),
        90
    );
    // A goldens folder from before the line, or with no copy at all, keeps the PrintWindow cost.
    assert_eq!(cost(Some("grab_ms = 90\n[[step]]\nwait_ms = 1\n")), 90);
    assert_eq!(cost(None), 90);
    // The method is a top-level key: the same words inside a step are not it.
    assert_eq!(cost(Some("[[step]]\ncaptured_with = \"hook\"\n")), 90);
}

#[test]
fn a_hooked_golden_advances_the_plan_by_hook_grab_ms() {
    let text =
        "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 100\n[[step]]\ncheckpoint = \"a\"\n";
    let end = |goldens: &str| {
        let script = parse_script(text)
            .unwrap()
            .captured_with_goldens(Some(goldens))
            .unwrap();
        plan_rows(&script).last().unwrap().0
    };
    // 100 ms is 4.5 -> 5 ticks (rounded half up); 90 ms is 4.05 -> 4 ticks.
    assert_eq!(end("captured_with = \"hook\"\n"), 5);
    assert_eq!(end("captured_with = \"printwindow\"\n"), 4);
}

#[test]
fn an_unknown_capture_method_is_refused() {
    assert!(parse_capture_method("captured_with = \"screenshot\"\n").is_err());
    assert_eq!(parse_capture_method("native_ups = 45.0\n"), Ok(None));
}

#[test]
fn a_tick_sweep_names_a_checkpoint_and_a_signed_range() {
    assert_eq!(
        parse_tick_sweep("03_message_window:-8:8"),
        Ok(("03_message_window".to_owned(), -8, 8))
    );
    assert!(parse_tick_sweep("03_message_window:8:-8").is_err());
    assert!(parse_tick_sweep(":-8:8").is_err());
    assert!(parse_tick_sweep("03_message_window:-8").is_err());
}

#[test]
fn a_checkpoint_carries_its_class_as_a_label() {
    let script = parse_script(
        "[[step]]\ncheckpoint = \"a\"\nclass = \"text\"\n\
         [[step]]\ncheckpoint = \"b\"\n",
    )
    .unwrap();
    assert_eq!(
        script.steps,
        [
            Op::Checkpoint(CheckpointSpec {
                name: "a".to_owned(),
                class: SceneClass::Text,
                masks: Vec::new(),
                settle_ms: None,
            }),
            Op::Checkpoint(CheckpointSpec {
                name: "b".to_owned(),
                class: SceneClass::Static,
                masks: Vec::new(),
                settle_ms: None,
            }),
        ]
    );
    assert!(parse_script("[[step]]\ncheckpoint = \"a\"\nclass = \"loud\"\n").is_err());
}

#[test]
fn a_checkpoint_declares_regions_for_the_mask_diagnostics() {
    let script = parse_script(
        "[[step]]\ncheckpoint = \"a\"\nclass = \"text\"\nmask = \"30,72,580,96; 0,0,4,2\"\n",
    )
    .unwrap();
    let Op::Checkpoint(spec) = &script.steps[0] else {
        panic!("a checkpoint")
    };
    assert_eq!(spec.masks, [(30, 72, 580, 96), (0, 0, 4, 2)]);
    assert!(is_masked(&spec.masks, 30, 72) && is_masked(&spec.masks, 609, 167));
    assert!(!is_masked(&spec.masks, 610, 100) && !is_masked(&spec.masks, 29, 72));
    assert!(parse_script("[[step]]\ncheckpoint = \"a\"\nmask = \"1,2,3\"\n").is_err());
}

/// A store with `V[7] = value`.
fn store(value: i32) -> VariableStore {
    let mut variables = VariableStore::default();
    variables.globals.insert(7, value);
    variables
}

#[test]
fn the_engine_is_compared_by_its_own_save_when_a_220_wrote_one() {
    // The v2 game writes `Save/AutoSave.sav` with `220 [0, S3]` at the
    // end of the nursery intro event; the events after it change the live
    // variables the oracle step would otherwise read (V[7] here).
    let saves = MemorySaves::new();
    let at_220 = SaveData {
        variables: store(0),
        ..SaveData::default()
    };
    assert!(saves.write("Save/AutoSave.sav", &at_220.to_bytes()));
    let (variables, snapshot) = engine_variables(
        &store(13),
        &saves,
        "AutoSave.sav",
        None,
        WolfEncoding::ShiftJis,
    );
    assert!(snapshot);
    assert_eq!(variables.globals.get(&7), Some(&0));
}

#[test]
fn the_engine_is_compared_live_without_a_save_of_its_own() {
    let saves = MemorySaves::new();
    let (variables, snapshot) = engine_variables(
        &store(13),
        &saves,
        "AutoSave.sav",
        None,
        WolfEncoding::ShiftJis,
    );
    assert!(!snapshot);
    assert_eq!(variables.globals.get(&7), Some(&13));
    // A file that is not a save does not count either.
    assert!(saves.write("Save/AutoSave.sav", b"not a save"));
    let (variables, snapshot) = engine_variables(
        &store(13),
        &saves,
        "AutoSave.sav",
        None,
        WolfEncoding::ShiftJis,
    );
    assert!(!snapshot);
    assert_eq!(variables.globals.get(&7), Some(&13));
}

/// A seed folder `<scratch>/seed/Save` holding `files`.
fn seed_folder(scratch: &Scratch, files: &[(&str, &[u8])]) {
    let save = scratch.0.join("seed/Save");
    std::fs::create_dir_all(&save).unwrap();
    for (name, bytes) in files {
        std::fs::write(save.join(name), bytes).unwrap();
    }
}

fn seeded_script() -> Script {
    script_of("seed_save = \"seed\"\n[[step]]\nwait_ms = 1\n")
}

#[test]
fn a_script_names_its_seed_save_and_its_goldens_folder() {
    let plain = script_of("[[step]]\nwait_ms = 1\n");
    assert_eq!((plain.seed_save, plain.goldens_dir), (None, None));
    let script = script_of(
        "seed_save = \"load_seed\"\ngoldens_dir = \"goldens_load\"\n[[step]]\nwait_ms = 1\n",
    );
    assert_eq!(script.seed_save.as_deref(), Some("load_seed"));
    assert_eq!(script.goldens_dir.as_deref(), Some("goldens_load"));
    assert_eq!(
        script_of("seed_save = \"a/b\"\n").seed_save.as_deref(),
        Some("a/b")
    );
}

#[test]
fn a_seed_save_or_goldens_folder_cannot_leave_the_target_folder() {
    for bad in [
        "seed_save = \"../x\"",
        "seed_save = \"/x\"",
        "seed_save = \"a/../x\"",
        "seed_save = \"a\\\\b\"",
        "seed_save = \"C:x\"",
        "seed_save = \"\"",
        "seed_save = 3",
        "goldens_dir = \"a/b\"",
        "goldens_dir = \"..\"",
        "goldens_dir = \"renders\"",
        "goldens_dir = 3",
    ] {
        assert!(parse_script(&format!("{bad}\n")).is_err(), "{bad}");
    }
}

#[test]
fn the_script_target_is_named_on_request_and_not_in_the_default_run() {
    assert_eq!(target_folder("sample_load"), Some("wolf_game"));
    assert_eq!(target_folder("sample"), Some("wolf_game"));
    assert_eq!(
        capture_command("sample_load"),
        "just golden-capture sample sample_load"
    );
    assert_eq!(capture_command("v3"), "just golden-capture v3 v3");
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let set = parse_options(&args(&[])).unwrap();
    assert_eq!(set.targets, ["sample", "v200", "v3", "v300_utf8"]);
    let named = parse_options(&args(&["--target", "sample_load"])).unwrap();
    assert_eq!(named.targets, ["sample_load"]);
    // The other two load scripts are registered the same way, in their own game's folder.
    assert_eq!(target_folder("v3_load"), Some("wolf_game_v3"));
    assert_eq!(target_folder("v300_utf8_load"), Some("v300_utf8"));
    assert_eq!(target_folder("v300_utf8_load_z"), Some("v300_utf8"));
    assert_eq!(
        capture_command("v300_utf8_load_z"),
        "just golden-capture v300_utf8 v300_utf8_load_z"
    );
    assert_eq!(capture_command("v3_load"), "just golden-capture v3 v3_load");
    assert_eq!(
        capture_command("v300_utf8_load"),
        "just golden-capture v300_utf8 v300_utf8_load"
    );
}

/// A reference-games-like folder with a catalog: `games` = (game folder, checkpoint names), each checkpoint holding
/// the two saves.
fn catalog_root(test: &str, games: &[(&str, &[&str])]) -> Scratch {
    let scratch = Scratch::new(test);
    for (folder, names) in games {
        std::fs::create_dir_all(scratch.0.join(folder).join("Data")).unwrap();
        for name in *names {
            let dir = scratch.0.join(folder).join(SAVE_GOLDENS_DIR).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SaveData01.sav"), format!("{folder}/{name}")).unwrap();
            std::fs::write(dir.join("System.sav"), b"system").unwrap();
        }
    }
    scratch
}

#[test]
fn a_checkpoint_resolves_without_a_compile_time_entry() {
    let root = catalog_root(
        "catalog_resolve",
        &[
            ("wolf_game", &["mapB_static", "mapA_static", "shared"]),
            ("v300_utf8", &["shared"]),
        ],
    );
    let found = find_save_golden(&root.0, "mapA_static").unwrap().unwrap();
    assert_eq!(found.folder, "wolf_game");
    assert_eq!(found.dir, root.0.join("wolf_game/save_goldens/mapA_static"));
    // A name two catalogs hold needs its game; the game may be an alias or the folder.
    assert!(find_save_golden(&root.0, "shared").is_err());
    for game in ["wolf_game", "sample"] {
        let named = find_save_golden(&root.0, &format!("{game}/shared"));
        assert_eq!(named.unwrap().unwrap().folder, "wolf_game", "{game}");
    }
    assert_eq!(find_save_golden(&root.0, "nowhere").unwrap(), None);
    // No path component leaves the catalog.
    for bad in [
        "..",
        "a/../b",
        "wolf_game/..",
        "wolf_game/a/b",
        "wolf_game\\x",
    ] {
        assert!(
            matches!(find_save_golden(&root.0, bad), Ok(None) | Err(_)),
            "{bad}"
        );
    }
}

#[test]
fn a_scripted_target_wins_over_a_checkpoint_of_its_name() {
    // `run_target` asks `target_folder` first: a catalog cannot shadow `sample_load`.
    let root = catalog_root("catalog_shadow", &[("wolf_game", &["sample_load"])]);
    assert_eq!(target_folder("sample_load"), Some("wolf_game"));
    assert!(find_save_golden(&root.0, "sample_load").unwrap().is_some());
}

#[test]
fn save_goldens_expands_to_the_sorted_checkpoints_and_leaves_the_default_run_alone() {
    let root = catalog_root(
        "catalog_expand",
        &[("wolf_game", &["b_static", "a_static"]), ("v300_utf8", &[])],
    );
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let mut options = parse_options(&args(&["--save-goldens", "wolf_game"])).unwrap();
    // The catalog alone: the four reference games are not added.
    assert!(options.targets.is_empty());
    assert!(
        expand_save_goldens(&root.0, &mut options)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        options.targets,
        ["wolf_game/a_static", "wolf_game/b_static"]
    );
    // Beside a `--target`, once each; a game without checkpoints is a skip, an unknown game an error.
    let mut options = parse_options(&args(&[
        "--target",
        "wolf_game/a_static",
        "--save-goldens",
        "sample",
        "--save-goldens",
        "v300_utf8",
    ]))
    .unwrap();
    let skipped = expand_save_goldens(&root.0, &mut options).unwrap();
    assert_eq!(
        options.targets,
        ["wolf_game/a_static", "wolf_game/b_static"]
    );
    assert_eq!(skipped.len(), 1);
    let mut options = parse_options(&args(&["--save-goldens", "nope"])).unwrap();
    assert!(expand_save_goldens(&root.0, &mut options).is_err());
    assert_eq!(
        parse_options(&args(&[])).unwrap().targets,
        ["sample", "v200", "v3", "v300_utf8"]
    );
}

#[test]
fn a_checkpoint_seeds_slot_one_and_the_system_data() {
    let root = catalog_root("catalog_seed", &[("wolf_game", &["a_static"])]);
    let save = find_save_golden(&root.0, "a_static").unwrap().unwrap();
    let seed = SeedSave::from_checkpoint(&save).unwrap();
    assert_eq!(
        seed.bytes("SaveData01.sav"),
        Some(&b"wolf_game/a_static"[..])
    );
    assert_eq!(seed.bytes("System.sav"), Some(&b"system"[..]));
    let saves = seeded_saves(Some(&seed));
    assert_eq!(
        saves.read("Save/SaveData01.sav").as_deref(),
        Some(&b"wolf_game/a_static"[..])
    );
    std::fs::remove_file(save.dir.join("System.sav")).unwrap();
    assert!(SeedSave::from_checkpoint(&save).is_err());
}

#[test]
fn a_checkpoint_script_takes_the_load_path_with_its_games_timing() {
    let scripts = scripts_dir();
    let save = |folder: &str| SaveGolden {
        name: "a_static".to_owned(),
        folder: folder.to_owned(),
        dir: PathBuf::from("x"),
    };
    let sample = save_golden_script(&save("wolf_game"), &scripts).unwrap();
    // Title, Continue, the slot list, Data 1, the settle wait, the one checkpoint: nothing else, no seed folder.
    let kinds: Vec<&str> = sample
        .steps
        .iter()
        .map(|op| match op {
            Op::Wait(_) => "wait",
            Op::Tap(key, _) if key == "z" => "z",
            Op::Checkpoint(spec) if spec.name == "a_static" => "checkpoint",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["wait", "z", "wait", "z", "wait", "checkpoint"]);
    assert_eq!((sample.seed_save, sample.goldens_dir), (None, None));
    // The timing keys are the game's: sample_load's 45 updates per second, the UTF-8 3.x game's key release latency
    // and its longer wait for the title.
    let sample_load = shipped_script("sample_load");
    assert_eq!(sample.ups_milli, sample_load.ups_milli);
    // Its script is not shipped here (it lives in the private scripts folder): checked when found.
    if read_script("v300_utf8_load").is_some() {
        let v300_utf8 = save_golden_script(&save("v300_utf8"), &scripts).unwrap();
        assert_eq!(v300_utf8.release_latency_ticks, 0);
        assert_eq!(v300_utf8.steps[0], Op::Wait(9000));
    }
    // A folder no script knows runs on the defaults.
    let other = save_golden_script(&save("unscripted"), &scripts).unwrap();
    assert_eq!(other.steps[0], Op::Wait(SAVE_GOLDEN_BOOT_MS));
    assert_eq!(other.ups_milli, 60_000);
}

/// The folders of the capture scripts, which every game's timing keys come from: the checkout's own, then the
/// local one (`EASYWOLF_PRIVATE_SCRIPTS_DIR`, else a local folder), which may be absent.
fn scripts_dir() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let private = std::env::var_os(PRIVATE_SCRIPTS_ENV)
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| root.join(PRIVATE_SCRIPTS_DIR), PathBuf::from);
    vec![root.join(SCRIPTS_DIR), private]
}

/// The script `name` if one of the folders holds it: the private scripts are not in a public checkout, and
/// the tests that read them check what they can and skip the rest.
fn read_script(name: &str) -> Option<Script> {
    let text = std::fs::read_to_string(find_script(&scripts_dir(), name)).ok()?;
    Some(parse_script(&text).unwrap())
}

/// A script this repository ships (`sample*.toml`).
fn shipped_script(name: &str) -> Script {
    read_script(name).unwrap_or_else(|| panic!("{name}.toml is shipped in {SCRIPTS_DIR}"))
}

#[test]
fn a_script_is_looked_up_in_the_public_folder_then_the_private_one() {
    let scratch = Scratch::new("script_lookup");
    let (public, private) = (scratch.0.join("public"), scratch.0.join("private"));
    std::fs::create_dir_all(&public).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    std::fs::write(public.join("both.toml"), "# public").unwrap();
    std::fs::write(private.join("both.toml"), "# private").unwrap();
    std::fs::write(private.join("only_private.toml"), "").unwrap();
    let dirs = [public.clone(), private.clone()];
    assert_eq!(find_script(&dirs, "both"), public.join("both.toml"));
    assert_eq!(
        find_script(&dirs, "only_private"),
        private.join("only_private.toml")
    );
    // A script found nowhere is named in the first (public) folder.
    assert_eq!(find_script(&dirs, "absent"), public.join("absent.toml"));
    assert_eq!(find_script(&[], "absent"), PathBuf::from("absent.toml"));
    // A catalog game takes its timing from the private script when only that one exists.
    let save = catalog_save("v300_utf8", "a_static");
    std::fs::write(
        private.join("v300_utf8_load.toml"),
        "tap_hold_ms = 77\n[[step]]\nwait_ms = 1234\n[[step]]\ntap = \"z\"\n",
    )
    .unwrap();
    let script = save_golden_script(&save, &dirs).unwrap();
    assert_eq!(script.steps[0], Op::Wait(1234));
    assert_eq!(script.steps[1], Op::Tap("z".to_owned(), 77));
    // Without it the defaults apply.
    let none = save_golden_script(&save, &[public]).unwrap();
    assert_eq!(none.steps[0], Op::Wait(SAVE_GOLDEN_BOOT_MS));
}

fn catalog_save(folder: &str, name: &str) -> SaveGolden {
    SaveGolden {
        name: name.to_owned(),
        folder: folder.to_owned(),
        dir: PathBuf::from("x"),
    }
}

#[test]
fn the_native_plan_awaits_the_load_in_the_frames() {
    let plan =
        save_golden_plan(&catalog_save("v300_utf8", "Map001_static"), &scripts_dir()).unwrap();
    let json: Vec<String> = plan.iter().map(PlanStep::json).collect();
    assert_eq!(
        json,
        [
            r#"{"op":"wait_settle","timeout_ms":30000}"#,
            r#"{"op":"tap","key":"z","hold_ms":100,"expect_change":true}"#,
            r#"{"op":"wait_settle","timeout_ms":10000,"cycle":true}"#,
            r#"{"op":"tap","key":"z","hold_ms":100,"expect_change":true}"#,
            r#"{"op":"wait_transition","phase":"dip_and_rise","timeout_ms":15000}"#,
            r#"{"op":"checkpoint","name":"Map001_static","class":"static","burst_ms":350}"#,
        ]
    );
    assert_eq!(
        save_golden_plan_json(&catalog_save("v300_utf8", "Map001_static"), &scripts_dir()).unwrap(),
        format!(
            r#"{{"target":"v300_utf8","checkpoint":"Map001_static","steps":[{}]}}"#,
            json.join(",")
        )
    );
}

#[test]
fn the_native_plan_takes_its_hold_from_the_games_own_script() {
    let scripts = scripts_dir();
    let hold_of = |folder: &str| {
        let base = save_golden_base(&catalog_save(folder, "a_static"), &scripts).unwrap();
        save_golden_hold(&base)
    };
    for folder in ["wolf_game", "wolf_game_v3", "v300_utf8", "unscripted"] {
        let plan = save_golden_plan(&catalog_save(folder, "a_static"), &scripts).unwrap();
        let holds: Vec<u32> = plan
            .iter()
            .filter_map(|step| match step {
                PlanStep::Tap { hold_ms, .. } => Some(*hold_ms),
                _ => None,
            })
            .collect();
        assert_eq!(holds, [hold_of(folder); 2], "{folder}");
    }
    // A game no script knows runs on the default; the target is then the folder.
    assert_eq!(hold_of("unscripted"), DEFAULT_TAP_HOLD_MS);
    let json = save_golden_plan_json(&catalog_save("unscripted", "a_static"), &scripts).unwrap();
    assert!(json.starts_with(r#"{"target":"unscripted","checkpoint":"a_static""#));
    assert!(
        save_golden_plan_json(&catalog_save("wolf_game", "a_static"), &scripts)
            .unwrap()
            .starts_with(r#"{"target":"sample","#)
    );
}

#[test]
fn the_native_plan_and_the_replay_press_the_same_keys() {
    let scripts = scripts_dir();
    for (folder, name) in [
        ("v300_utf8", "a_static"),
        ("unscripted", "a_Lady_talk3"),
        ("wolf_game", "a_menu"),
    ] {
        let save = catalog_save(folder, name);
        let replay = save_golden_script(&save, &scripts).unwrap().steps;
        let plan = save_golden_plan(&save, &scripts).unwrap();
        // The taps, in order, with their holds, and the checkpoint's name and class.
        let replay_taps: Vec<(String, u32)> = replay
            .iter()
            .filter_map(|op| match op {
                Op::Tap(key, hold) => Some((key.clone(), *hold)),
                _ => None,
            })
            .collect();
        let plan_taps: Vec<(String, u32)> = plan
            .iter()
            .filter_map(|step| match step {
                PlanStep::Tap { key, hold_ms, .. } => Some((key.clone(), *hold_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(plan_taps, replay_taps, "{name}");
        let Some(Op::Checkpoint(spec)) = replay.last() else {
            panic!("a checkpoint ends the replay");
        };
        assert_eq!(
            plan.last(),
            Some(&PlanStep::Checkpoint {
                name: spec.name.clone(),
                class: spec.class,
                burst_ms: SAVE_GOLDEN_BURST_MS
            }),
            "{name}"
        );
        // The replay sleeps after each action key; the native plan waits in the frames instead, once per
        // sleep of the replay.
        let replay_waits = replay[5..]
            .iter()
            .filter(|op| matches!(op, Op::Wait(_)))
            .count();
        let action_settles = plan[5..]
            .iter()
            .filter(|step| matches!(step, PlanStep::WaitSettle { .. }))
            .count();
        assert_eq!(action_settles, replay_waits, "{name}");
        // The three load waits come first, in the frames.
        assert_eq!(
            plan[..5]
                .iter()
                .filter(|s| matches!(
                    s,
                    PlanStep::WaitSettle { .. } | PlanStep::WaitTransition { .. }
                ))
                .count(),
            3
        );
    }
}

#[test]
fn a_step_plan_needs_the_saved_facing_and_a_talk_plan_waits_after_each_key() {
    let scripts = scripts_dir();
    let talk = save_golden_plan(&catalog_save("unscripted", "a_talk2"), &scripts).unwrap();
    let after_load: Vec<&str> = talk[5..]
        .iter()
        .map(|step| match step {
            PlanStep::Tap { key, .. } if key == "z" => "z",
            // The typewriter is done when the prompt arrow pulses: the rest is a cycle of states.
            PlanStep::WaitSettle {
                timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
                cycle: true,
            } => "settle",
            PlanStep::Checkpoint { class, .. } if *class == SceneClass::Text => "text",
            _ => "other",
        })
        .collect();
    assert_eq!(after_load, ["z", "settle", "z", "settle", "text"]);
    // Without its save the hero's facing is unknown: refused, not guessed.
    assert!(save_golden_plan(&catalog_save("unscripted", "a_step"), &scripts).is_err());
}

#[test]
fn a_step_is_held_for_eight_logic_ticks_and_then_awaited_at_rest() {
    let plan = action_plan(SaveAction::Step(2), 100, || Ok("left")).unwrap();
    let hold = PlanStep::HoldTicks {
        key: "left".to_owned(),
        ticks: 8,
        fallback_ms: SAVE_GOLDEN_STEP_HOLD_MS,
    };
    let rest = PlanStep::WaitSettle {
        timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
        cycle: true,
    };
    assert_eq!(plan, [hold.clone(), rest.clone(), hold, rest]);
    assert_eq!(
        plan[0].json(),
        r#"{"op":"hold_ticks","key":"left","ticks":8,"hold_ms":180}"#
    );
    assert_eq!(
        plan[1].json(),
        r#"{"op":"wait_settle","timeout_ms":5000,"cycle":true}"#
    );
    // The standing hero is not asked for until a step needs it.
    assert!(
        action_plan(SaveAction::Static, 100, || Err("no".to_owned()))
            .unwrap()
            .is_empty()
    );
    assert!(action_plan(SaveAction::Step(1), 100, || Err("no".to_owned())).is_err());
}

#[test]
fn a_menu_is_tapped_once_and_settles_on_its_pulsing_cursor() {
    let plan = action_plan(SaveAction::Menu, 120, || Err("no".to_owned())).unwrap();
    assert_eq!(
        plan,
        [
            PlanStep::Tap {
                key: "x".to_owned(),
                hold_ms: 120,
                expect_change: false
            },
            PlanStep::WaitSettle {
                timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
                cycle: true
            }
        ]
    );
}

#[test]
fn emit_plan_is_an_option() {
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let options = parse_options(&args(&["--emit-plan", "--target", "wolf_game/a_static"])).unwrap();
    assert!(options.emit_plan);
    assert_eq!(options.targets, ["wolf_game/a_static"]);
    assert!(!parse_options(&args(&[])).unwrap().emit_plan);
}

#[test]
fn a_checkpoint_name_ends_in_the_action_the_replay_takes() {
    for (name, action) in [
        ("a_static", SaveAction::Static),
        ("plain", SaveAction::Static),
        ("a_talk", SaveAction::Talk(1)),
        ("a_Lady_talk3", SaveAction::Talk(3)),
        ("a_talk0", SaveAction::Talk(1)),
        ("a_step", SaveAction::Step(1)),
        ("a_fight_step2", SaveAction::Step(2)),
        ("a_menu", SaveAction::Menu),
        // The suffix is the last word and the whole of it.
        ("a_talk_static", SaveAction::Static),
        ("a_talkative", SaveAction::Static),
        ("a_step2x", SaveAction::Static),
        ("a_menu2", SaveAction::Static),
        ("talk3", SaveAction::Static),
    ] {
        assert_eq!(SaveAction::of(name), action, "{name}");
    }
    assert_eq!(SaveAction::Talk(2).class(), SceneClass::Text);
    assert_eq!(SaveAction::Menu.class(), SceneClass::Text);
    assert_eq!(SaveAction::Step(2).class(), SceneClass::Static);
}

#[test]
fn the_hero_steps_the_way_the_save_faces() {
    let keys: Vec<_> = [2, 4, 6, 8].map(facing_key).into_iter().collect();
    assert_eq!(keys, [Ok("down"), Ok("left"), Ok("right"), Ok("up")]);
    assert!(facing_key(5).is_err());
}

#[test]
fn a_talk_or_menu_checkpoint_presses_its_key_and_waits_before_the_checkpoint() {
    let scripts = scripts_dir();
    let script = |name: &str| {
        let save = SaveGolden {
            name: name.to_owned(),
            folder: "unscripted".to_owned(),
            dir: PathBuf::from("x"),
        };
        save_golden_script(&save, &scripts).unwrap().steps
    };
    let load = script("a_static");
    let hold = DEFAULT_TAP_HOLD_MS;
    let tail = |steps: &[Op]| steps[load.len() - 1..steps.len() - 1].to_vec();
    let talk = script("a_Lady_talk3");
    assert_eq!(talk[..load.len() - 1], load[..load.len() - 1]);
    let press = [
        Op::Tap("z".to_owned(), hold),
        Op::Wait(SAVE_GOLDEN_TALK_WAIT_MS),
    ];
    assert_eq!(
        tail(&talk),
        press.iter().cloned().cycle().take(6).collect::<Vec<_>>()
    );
    let menu = script("a_menu");
    assert_eq!(
        tail(&menu),
        [
            Op::Tap("x".to_owned(), hold),
            Op::Wait(SAVE_GOLDEN_MENU_WAIT_MS)
        ]
    );
    for steps in [&talk, &menu] {
        let Some(Op::Checkpoint(spec)) = steps.last() else {
            panic!("a checkpoint ends the script");
        };
        assert_eq!(spec.class, SceneClass::Text);
    }
    // A step reads the save's facing: without the save it is refused, not guessed.
    let save = SaveGolden {
        name: "a_step".to_owned(),
        folder: "unscripted".to_owned(),
        dir: PathBuf::from("x"),
    };
    assert!(save_golden_script(&save, &scripts).is_err());
}

#[test]
fn a_checkpoint_needs_a_native_frame_or_burst_to_have_goldens() {
    let root = catalog_root("catalog_goldens", &[("wolf_game", &["a_static"])]);
    let dir = root.0.join("wolf_game/save_goldens/a_static");
    assert!(!has_golden(&dir, "a_static"));
    std::fs::write(dir.join("a_static.png"), b"").unwrap();
    assert!(has_golden(&dir, "a_static"));
}

#[test]
fn the_shipped_load_scripts_seed_a_save_and_keep_their_goldens_apart() {
    for (alias, checkpoints) in [
        ("sample_load", 5),
        ("v3_load", 5),
        // The title, the slot list, the arrival on map 190, the state after its autorun
        // transfer, the free map, the hero moved and the menu.
        ("v300_utf8_load", 7),
        // The same four checkpoints up to the transfer, then one after each of five `z` presses and a `down`.
        ("v300_utf8_load_z", 10),
    ] {
        // Only the sample's scripts are shipped; the others are read from the private folder when it is there.
        let Some(script) = read_script(alias) else {
            assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
            continue;
        };
        assert_eq!(script.seed_save.as_deref(), Some("load_seed"), "{alias}");
        // The `z` script keeps its goldens apart from v300_utf8_load's.
        let goldens = if alias == "v300_utf8_load_z" {
            "goldens_load_z"
        } else {
            "goldens_load"
        };
        assert_eq!(script.goldens_dir.as_deref(), Some(goldens), "{alias}");
        let count = script
            .steps
            .iter()
            .filter(|op| matches!(op, Op::Checkpoint(_)))
            .count();
        assert_eq!(count, checkpoints, "{alias}");
    }
}

#[test]
fn the_engine_seed_scripts_are_the_load_scripts_from_another_seed() {
    for alias in ["sample_load", "v3_load", "v300_utf8_load"] {
        let (Some(base), Some(engine)) = (read_script(alias), read_script(&format!("{alias}_eng")))
        else {
            assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
            continue;
        };
        assert_eq!(engine.seed_save.as_deref(), Some("seeds_engine"), "{alias}");
        assert_eq!(
            engine.goldens_dir.as_deref(),
            Some("goldens_load_eng"),
            "{alias}"
        );
        // The same steps at the same ticks: the two runs differ in the seed alone.
        assert_eq!(plan_rows(&engine), plan_rows(&base), "{alias}");
        assert_eq!(
            target_folder(&format!("{alias}_eng")),
            target_folder(alias),
            "{alias}"
        );
    }
}

#[test]
fn the_transfer_seed_scripts_land_on_another_map_from_their_own_seed() {
    for alias in ["sample_load", "v3_load", "v300_utf8_load"] {
        let (Some(base), Some(xfer)) = (read_script(alias), read_script(&format!("{alias}_xfer")))
        else {
            assert_ne!(alias, "sample_load", "sample_load.toml is shipped");
            continue;
        };
        assert_eq!(xfer.seed_save.as_deref(), Some("seeds_xfer"), "{alias}");
        assert_eq!(
            xfer.goldens_dir.as_deref(),
            Some("goldens_load_xfer"),
            "{alias}"
        );
        assert_eq!(
            target_folder(&format!("{alias}_xfer")),
            target_folder(alias),
            "{alias}"
        );
        // The Sample and v3 plans are the load scripts' (the saved map is another one, the steps
        // are the same); the UTF-8 3.x game's load no longer runs an autorun transfer and a dialogue, so it
        // has its own: the title, the slot list, the load, a few ticks on, the walk and the menu.
        if alias == "v300_utf8_load" {
            let count = |script: &Script, f: fn(&Op) -> bool| {
                script.steps.iter().filter(|op| f(op)).count()
            };
            assert_eq!(count(&xfer, |op| matches!(op, Op::Checkpoint(_))), 6);
            assert_eq!(count(&xfer, |op| matches!(op, Op::Oracle(_))), 1);
            assert_eq!(xfer.release_latency_ticks, base.release_latency_ticks);
        } else {
            assert_eq!(plan_rows(&xfer), plan_rows(&base), "{alias}");
        }
    }
}

#[test]
fn the_seed_is_read_from_the_save_folder_of_the_seed_save() {
    let scratch = Scratch::new("seed_read");
    seed_folder(
        &scratch,
        &[
            ("SaveData01.sav", b"one"),
            ("System.sav", b"sys"),
            ("Other.txt", b"no"),
        ],
    );
    let seed = SeedSave::load(&scratch.0, &seeded_script())
        .unwrap()
        .unwrap();
    let names: Vec<_> = seed.files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["SaveData01.sav", "System.sav"]);
    assert_eq!(seed.bytes("SaveData01.sav"), Some(&b"one"[..]));
    assert_eq!(seed.dir, scratch.0.join("seed/Save"));
    // The in-memory saves hold them under the names the game reads.
    let saves = seeded_saves(Some(&seed));
    assert_eq!(saves.file("Save/System.sav"), Some(b"sys".to_vec()));
    assert_eq!(saves.file("Save/Other.txt"), None);
    assert_eq!(seeded_saves(None).file("Save/System.sav"), None);
}

#[test]
fn the_seeded_saves_show_in_a_listing_of_the_save_folder() {
    let scratch = Scratch::new("seed_listing");
    seed_folder(
        &scratch,
        &[("SaveData01.sav", b"one"), ("System.sav", b"sys")],
    );
    let seed = SeedSave::load(&scratch.0, &seeded_script())
        .unwrap()
        .unwrap();
    let options = options_with_tape(None);
    let saves = seeded_saves(Some(&seed));
    let (host, _) = start_host(&blank_project(), saves, &options, None).unwrap();
    let listed = host.events.world.strings.list_folder("Save").unwrap();
    assert_eq!(listed, ["SaveData01.sav", "System.sav"]);
}

#[test]
fn a_seed_of_system_sav_alone_is_refused_and_no_key_is_no_seed() {
    let plain = script_of("[[step]]\nwait_ms = 1\n");
    assert!(SeedSave::load(Path::new("."), &plain).unwrap().is_none());
    let scratch = Scratch::new("seed_refused");
    assert!(
        SeedSave::load(&scratch.0, &seeded_script()).is_err(),
        "no folder"
    );
    seed_folder(&scratch, &[("System.sav", b"sys")]);
    assert!(
        SeedSave::load(&scratch.0, &seeded_script()).is_err(),
        "no save"
    );
}

/// The names `SeedSave::load` reads out of a seed folder holding `files`, checked against the in-memory saves.
fn loaded_seed_names(tag: &str, files: &[(&str, &[u8])]) -> Vec<String> {
    let scratch = Scratch::new(tag);
    seed_folder(&scratch, files);
    let seed = SeedSave::load(&scratch.0, &seeded_script())
        .unwrap()
        .unwrap();
    let saves = seeded_saves(Some(&seed));
    for (name, bytes) in &seed.files {
        assert_eq!(saves.file(&format!("Save/{name}")).as_ref(), Some(bytes));
    }
    seed.files.into_iter().map(|(name, _)| name).collect()
}

#[test]
fn a_seed_of_numbered_saves_alone_is_read() {
    let names = loaded_seed_names("seed_numbered", &[("SaveData01.sav", b"one")]);
    assert_eq!(names, ["SaveData01.sav"]);
}

#[test]
fn every_sav_file_of_a_seed_without_system_sav_is_read() {
    let names = loaded_seed_names(
        "seed_other_system",
        &[
            ("SystemData.sav", b"sys"),
            ("SaveData01.sav", b"one"),
            ("GalleryData.sav", b"cg"),
            ("Other.txt", b"no"),
        ],
    );
    assert_eq!(
        names,
        ["GalleryData.sav", "SaveData01.sav", "SystemData.sav"]
    );
}

#[test]
fn a_seed_folder_without_any_sav_file_is_refused() {
    let scratch = Scratch::new("seed_empty");
    std::fs::create_dir_all(scratch.0.join("seed/Save")).unwrap();
    let error = SeedSave::load(&scratch.0, &seeded_script()).unwrap_err();
    assert!(error.contains("*.sav"), "{error}");
}

#[test]
fn the_seed_in_the_saves_is_not_the_engines_own_save() {
    // A save the engine wrote itself is what the oracle compares; the seed's bytes, which
    // are what the game started with, are not.
    let bytes = SaveData {
        variables: store(0),
        ..SaveData::default()
    }
    .to_bytes();
    let seed = SeedSave {
        dir: PathBuf::new(),
        files: vec![("SaveData01.sav".to_owned(), bytes.clone())],
    };
    let saves = seeded_saves(Some(&seed));
    let (variables, snapshot) = engine_variables(
        &store(13),
        &saves,
        "SaveData01.sav",
        Some(&seed),
        WolfEncoding::ShiftJis,
    );
    assert!(!snapshot);
    assert_eq!(variables.globals.get(&7), Some(&13));
    // The same bytes without a seed are the engine's own save.
    let (_, snapshot) = engine_variables(
        &store(13),
        &saves,
        "SaveData01.sav",
        None,
        WolfEncoding::ShiftJis,
    );
    assert!(snapshot);
    // A file the engine wrote over the seed's is.
    let wrote = SaveData {
        variables: store(5),
        ..SaveData::default()
    };
    assert!(saves.write("Save/SaveData01.sav", &wrote.to_bytes()));
    let (variables, snapshot) = engine_variables(
        &store(13),
        &saves,
        "SaveData01.sav",
        Some(&seed),
        WolfEncoding::ShiftJis,
    );
    assert!(snapshot);
    assert_eq!(variables.globals.get(&7), Some(&5));
}

#[test]
fn results_json_lists_the_largest_clusters_and_the_slack() {
    let mut outcome = scored("sample", "05_main_menu", 97.0);
    outcome.clusters = [900, 15, 700, 500, 19, 400, 300, 200, 100, 50]
        .iter()
        .enumerate()
        .map(|(i, &pixels)| {
            let at = u32::try_from(i).unwrap() * 10;
            (pixels, (at, at, at + 5, at + 6))
        })
        .collect();
    outcome.class_mask = Some(PathBuf::from("renders/diff/05_main_menu_gold_mask.png"));
    let text = results_json(&[outcome], 45, None);
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("\"name\""))
            .count(),
        1
    );
    assert!(text.contains("\"tick_slack\":45"), "{text}");
    assert!(
        text.contains(
            "\"clusters\":[[900,0,0,5,6],[700,20,20,25,26],[500,30,30,35,36],[400,50,50,55,56],\
             [300,60,60,65,66],[200,70,70,75,76],[100,80,80,85,86],[50,90,90,95,96]]"
        ),
        "{text}"
    );
    assert!(
        text.contains("\"class_mask\":\"renders/diff/05_main_menu_gold_mask.png\""),
        "{text}"
    );
}

/// An outcome that scored `similarity`.
fn scored(target: &str, name: &str, similarity: f64) -> Outcome {
    let verdict = if similarity >= 98.0 {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    Outcome {
        target: target.to_owned(),
        name: name.to_owned(),
        class: SceneClass::Static,
        result: Ok(Score {
            total: 100,
            volatile: 0,
            exact_misses: 0,
            forgiven: 0,
            misses: 0,
            similarity,
            exact_similarity: similarity,
            judged_percent: 100.0,
            verdict,
        }),
        masked: None,
        mask: None,
        engine_at: String::new(),
        save_folder: None,
        best_run: None,
        probe: None,
        cluster_lines: Vec::new(),
        clusters: Vec::new(),
        class_mask: None,
        burst: None,
        last_frame_similarity: None,
        engine_frame: None,
        native_frame: None,
        worst_tile: None,
    }
}

// ---- bursts ----

/// A scratch folder that goes away with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("golden_compare_{test}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A black 32 x 32 frame with the white 4 x 4 block number `mark`.
fn marked(mark: u32) -> image::RgbaImage {
    let mut image = image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 255]));
    for y in (mark / 8) * 4..(mark / 8) * 4 + 4 {
        for x in (mark % 8) * 4..(mark % 8) * 4 + 4 {
            image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
        }
    }
    image
}

/// Writes a checkpoint's native side under `root`: `NAME.png` (the last frame) and a burst of
/// frames showing `marks`, counters `first_counter..`, `window_ms` long.
fn write_burst(root: &Path, name: &str, marks: &[u32], first_counter: Option<i64>, window_ms: u32) {
    write_burst_spaced(root, name, marks, first_counter, window_ms, 33);
}

/// [`write_burst`] with a frame every `spacing_ms`; the request is at the last frame.
fn write_burst_spaced(
    root: &Path,
    name: &str,
    marks: &[u32],
    first_counter: Option<i64>,
    window_ms: u32,
    spacing_ms: u64,
) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut rows = Vec::new();
    for (i, &mark) in marks.iter().enumerate() {
        let present = 100 + i as u64;
        marked(mark)
            .save(dir.join(format!("frame_{present:06}.png")))
            .unwrap();
        let counter = first_counter.map_or("null".to_owned(), |c| (c + i as i64).to_string());
        rows.push(format!(
            "[{present}, {}, {counter}]",
            1_000 + spacing_ms * i as u64
        ));
    }
    std::fs::write(
        dir.join("burst.json"),
        format!(
            "{{\"request_ms\": {}, \"window_ms\": {window_ms}, \"frames\": [{}]}}",
            1_000 + spacing_ms * (marks.len() as u64 - 1),
            rows.join(", ")
        ),
    )
    .unwrap();
    marked(marks[marks.len() - 1])
        .save(root.join(format!("{name}.png")))
        .unwrap();
}

fn script_of(text: &str) -> Script {
    parse_script(text).unwrap()
}

#[test]
fn the_checkpoint_ticks_are_the_plan_rows_checkpoints() {
    let script = script_of(
        "native_ups = 45.0\ngrab_ms = 90\nhook_grab_ms = 3\ntap_hold_ms = 100\n[[step]]\nwait_ms = 1000\n\
         [[step]]\ncheckpoint = \"a\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n[[step]]\ncheckpoint = \"b\"\n",
    );
    let from_rows: Vec<u64> = plan_rows(&script)
        .iter()
        .filter(|(_, row)| row.starts_with("checkpoint"))
        .map(|&(tick, _)| u64::from(tick))
        .collect();
    assert_eq!(checkpoint_ticks(&script), from_rows);
    assert_eq!(from_rows.len(), 2);
}

#[test]
fn a_checkpoints_taps_are_held_when_the_wait_after_them_can_give_the_slack_back() {
    // 45 updates a second: 2500 ms is 112 ticks, 400 ms is 18, 3000 ms is 135.
    let script = script_of(
        "native_ups = 45.0\ntap_hold_ms = 100\n\
         [[step]]\ncheckpoint = \"a\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 2500\n\
         [[step]]\ncheckpoint = \"b\"\n[[step]]\ntap = \"down\"\n[[step]]\nwait_ms = 400\n\
         [[step]]\ncheckpoint = \"c\"\n[[step]]\nkey_down = \"down\"\n[[step]]\nwait_ms = 3000\n\
         [[step]]\ncheckpoint = \"d\"\n[[step]]\ntap = \"z\"\n[[step]]\nwait_ms = 3000\n",
    );
    let (holds, gives) = input_holds(&script, |name| name != "d", 45);
    // `a`: held, its wait (op 2) gives 45 ticks back. `b`: the wait is too short. `c`: a key
    // goes down, not a tap. `d` has no burst.
    assert_eq!(holds.into_iter().collect::<Vec<_>>(), [0]);
    assert_eq!(gives.into_iter().collect::<Vec<_>>(), [(2, 45)]);
}

#[test]
fn a_held_window_takes_the_main_passs_frames_up_to_the_plan_tick_and_the_shadow_passs_after() {
    let scratch = Scratch::new("held");
    write_burst(&scratch.0, "a", &[1, 2], None, 3000);
    let script =
        script_of("native_ups = 45.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let held: BTreeSet<String> = ["a".to_owned()].into();
    let mut collector = Collector::plan_held(&script, &scratch.0, &scratch.0, 5, &held);
    let (t_c, hi) = (collector.windows[0].t_c, collector.windows[0].hi);
    assert!(collector.wants(t_c) && collector.wants(hi));
    assert!(!collector.wants_after(t_c) && collector.wants_after(t_c + 1));
    let frame = std::sync::Arc::new(marked(1));
    // The main pass's frames after the plan tick are dropped, and its last tick does not close
    // the window: the shadow pass's frames still have to come.
    collector.record(t_c, &frame);
    collector.record(t_c + 1, &frame);
    collector.record(hi, &frame);
    assert_eq!(collector.windows.len(), 1);
    assert_eq!(collector.windows[0].searched.pushed(), 1);
    collector.record_after(t_c + 1, &std::sync::Arc::new(marked(2)));
    assert_eq!(collector.windows[0].searched.pushed(), 2);
    assert_eq!(collector.last_held_tick(), Some(hi));
}

#[test]
fn a_window_renders_the_motion_span_and_the_slack_before_the_plan_tick_and_the_slack_after() {
    let scratch = Scratch::new("window");
    write_burst(&scratch.0, "a", &[1, 2], None, 3000);
    let script = script_of(
        "native_ups = 45.0\n[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\nscore_ms = 1200\n[[step]]\ncheckpoint = \"nope\"\n",
    );
    let collector = Collector::plan(&script, &scratch.0, &scratch.0, 45);
    // 5000 ms at 45 Hz is tick 225. The best tick is searched in the slack each side of it
    // (`score_ms` is read and ignored); the ticks of the last second before the search window
    // (45 at 45 Hz) are rendered too, for the motion check only. A burst-less checkpoint has no window.
    let window = &collector.windows[0];
    assert_eq!(
        (window.t_c, window.lo, window.search_lo, window.hi),
        (225, 225 - 45 - 45, 225 - 45, 225 + 45)
    );
    assert_eq!(collector.windows.len(), 1);
    assert!(
        !collector.wants(window.lo - 1) && collector.wants(window.lo) && collector.wants(window.hi)
    );
    assert!(!collector.wants(window.hi + 1));
    // The window never starts before the first tick.
    let early = Collector::plan(
        &script_of("[[step]]\nwait_ms = 100\n[[step]]\ncheckpoint = \"a\"\n"),
        &scratch.0,
        &scratch.0,
        45,
    );
    assert_eq!(early.windows[0].lo, 0);
}

/// Feeds frames showing `shown(tick)` for every tick of every window, as the replay does.
fn replay_marks(collector: &mut Collector, last_tick: u64, shown: impl Fn(u64) -> u32) {
    for tick in 0..=last_tick {
        if collector.wants(tick) {
            collector.record(tick, &std::sync::Arc::new(marked(shown(tick))));
        }
    }
    collector.finish();
}

/// `replay_marks` with every engine frame at twice the burst's size.
fn replay_doubled(collector: &mut Collector, last_tick: u64, mark: u32) {
    let doubled = std::sync::Arc::new(golden_support::resample(&marked(mark), (64, 64), false));
    for tick in 0..=last_tick {
        if collector.wants(tick) {
            collector.record(tick, &doubled);
        }
    }
    collector.finish();
}

#[test]
fn a_native_window_of_another_size_but_the_same_aspect_is_scored_resampled() {
    let scratch = Scratch::new("resampled");
    write_burst(&scratch.0, "a", &[25, 25, 25], Some(500), 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    replay_doubled(&mut collector, 80, 25);
    let found = collector.results[0].take().unwrap().unwrap();
    assert_eq!(found.score.verdict, Verdict::Pass);
    assert_eq!(found.engine.dimensions(), (32, 32));
    assert_eq!(found.report.scale, Some((1.0, 0.5)));
}

#[test]
fn a_native_window_of_another_aspect_is_not_scored() {
    let scratch = Scratch::new("aspect");
    write_burst(&scratch.0, "a", &[25, 25], Some(500), 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    let wide = std::sync::Arc::new(golden_support::resample(&marked(25), (64, 32), false));
    for tick in 0..=80 {
        if collector.wants(tick) {
            collector.record(tick, &wide);
        }
    }
    collector.finish();
    let why = collector.results[0].take().unwrap().err().unwrap();
    assert!(why.contains("differ in size"), "{why}");
}

#[test]
fn a_checkpoint_is_scored_by_the_best_engine_tick_against_the_last_native_frame() {
    let scratch = Scratch::new("pair");
    // Native frames show marks 20..26 at counters 500..506; the last frame (mark 25) is the checkpoint.
    write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    // The engine reaches the scene 8 ticks late: tick t shows mark t - 43, so mark 25 is at tick 68
    // instead of the plan tick 60.
    replay_marks(&mut collector, 80, |tick| {
        u32::try_from(tick.saturating_sub(43)).unwrap()
    });
    let found = collector.results[0].take().unwrap().unwrap();
    let report = &found.report;
    assert_eq!((report.best_tick, report.tick_offset), (68, 8));
    // The native frame is the last one (present 105, counter 505), which the counters put at the plan tick.
    assert_eq!((report.present, report.counter), (105, Some(505)));
    assert_eq!(
        (report.expected_tick, report.sync_residual),
        (Some(60), Some(8))
    );
    assert_eq!((report.native_frames, report.distinct_native), (6, 6));
    assert_eq!(
        (report.scored_native_frames, report.scored_distinct),
        (1, 1)
    );
    assert!(report.timing_suspect, "8 ticks is more than half of 10");
    assert_eq!(
        (found.score.misses, found.score.verdict),
        (0, Verdict::Pass)
    );
    assert_eq!(found.engine, marked(25));
    assert_eq!(found.native, marked(25));
}

#[test]
fn a_match_farther_than_half_the_slack_from_the_plan_tick_is_flagged() {
    let scratch = Scratch::new("suspect");
    write_burst(&scratch.0, "a", &[10, 11], None, 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    // Mark 11 first shows at tick 66, six ticks from the plan tick 60: more than half of 10.
    replay_marks(&mut collector, 80, |tick| if tick >= 66 { 11 } else { 3 });
    let found = collector.results[0].take().unwrap().unwrap();
    assert_eq!(found.report.tick_offset, 6);
    assert!(found.report.timing_suspect);
    // A burst without counters has no expectation to compare with.
    assert_eq!(
        (found.report.expected_tick, found.report.sync_residual),
        (None, None)
    );
}

#[test]
fn a_static_checkpoint_matches_at_offset_zero_and_a_missing_window_is_an_error() {
    let scratch = Scratch::new("static");
    write_burst(&scratch.0, "a", &[7, 7, 7], Some(1), 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 20);
    replay_marks(&mut collector, 100, |_| 7);
    let found = collector.results[0].take().unwrap().unwrap();
    assert_eq!(
        (
            found.report.tick_offset,
            found.report.distinct_native,
            found.report.distinct_engine
        ),
        (0, 1, 1)
    );
    assert_eq!(found.score.similarity, 100.0);
    // The replay stopped before the window opened: nothing to score.
    let mut never = Collector::plan(&script, &scratch.0, &scratch.0, 20);
    never.finish();
    assert!(never.results[0].take().unwrap().is_err());
}

#[test]
fn a_checkpoint_without_a_burst_has_no_result_and_keeps_the_single_frame_rule() {
    let scratch = Scratch::new("plain");
    marked(1).save(scratch.0.join("a.png")).unwrap();
    let script = script_of("[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 45);
    assert!(collector.windows.is_empty() && !collector.wants(60));
    collector.finish();
    assert!(collector.results[0].is_none());
    // Its number is the plain score of the engine frame at the plan tick.
    let golden = image::open(scratch.0.join("a.png")).unwrap().to_rgba8();
    let volatile = volatile_mask(&golden, &[]);
    let (burstless, _) = score_with(&marked(2), &golden, &volatile).unwrap();
    let (today, _) = golden_support::score(&marked(2), &golden, &[]).unwrap();
    assert_eq!(burstless, today);
}

#[test]
fn score_ms_is_still_read_and_checked_but_moves_nothing() {
    for ok in [
        "score_ms = 800\n[[step]]\ncheckpoint = \"a\"\n[[step]]\ncheckpoint = \"b\"\nscore_ms = 1200\n",
        "[[step]]\ncheckpoint = \"a\"\n",
    ] {
        assert!(parse_script(ok).is_ok(), "{ok:?}");
    }
    for bad in [
        "score_ms = 0\n",
        "score_ms = 40000\n",
        "score_ms = \"x\"\n",
        "[[step]]\ncheckpoint = \"a\"\nscore_ms = 0\n",
    ] {
        assert!(parse_script(bad).is_err(), "{bad:?}");
    }
    // score_ms is read for compatibility and moves nothing: the window is the slack each side.
    let scratch = Scratch::new("score_window");
    write_burst(&scratch.0, "b", &[1, 2], None, 3000);
    let collector = Collector::plan(
        &script_of("[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"b\"\nscore_ms = 1200\n"),
        &scratch.0,
        &scratch.0,
        10,
    );
    assert_eq!(collector.windows[0].search_lo, 300 - 10);
}

/// A 3 s burst with a frame every 100 ms: twenty-five of mark 5, then five of mark 9 (the last
/// 500 ms, the final frame). At 60 Hz the plan tick is 300.
fn history_burst(scratch: &Scratch, engine_shows: impl Fn(u64) -> u32) -> BurstMatch {
    let marks: Vec<u32> = (0..30).map(|i| if i < 25 { 5 } else { 9 }).collect();
    write_burst_spaced(&scratch.0, "a", &marks, None, 3000, 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    replay_marks(&mut collector, 320, engine_shows);
    collector.results[0].take().unwrap().unwrap()
}

#[test]
fn early_frames_that_match_the_engine_do_not_save_a_final_frame_that_does_not() {
    let scratch = Scratch::new("final_only");
    // The scene was still changing: the burst's history shows what the engine shows (mark 5), the
    // final frame (the golden) does not. Only the final frame counts, so the checkpoint fails.
    let found = history_burst(&scratch, |_| 5);
    assert_eq!(found.native, marked(9));
    assert_eq!(found.report.present, 129);
    assert_eq!(
        (
            found.report.native_frames,
            found.report.distinct_native,
            found.report.scored_native_frames,
            found.report.scored_distinct
        ),
        (30, 2, 1, 1)
    );
    assert_eq!(found.score.verdict, Verdict::Fail);
    assert!(found.score.similarity < 98.0, "{}", found.score.similarity);
    // The engine side absorbs timing: showing the final frame's mark five ticks late is a pass at offset 5.
    let late = history_burst(&scratch, |tick| if tick < 305 { 5 } else { 9 });
    assert_eq!(late.score.verdict, Verdict::Pass);
    assert_eq!(late.report.tick_offset, 5);
}

/// The report of a burst scored for settledness: a script of one checkpoint `a` of `class`,
/// `top` before the steps and `per` after the checkpoint line, the engine showing the last mark.
fn settled_report(
    scratch: &Scratch,
    (top, class, per): (&str, &str, &str),
    marks: &[u32],
    spacing_ms: u64,
) -> BurstReport {
    write_burst_spaced(&scratch.0, "a", marks, None, 3000, spacing_ms);
    let script = script_of(&format!(
        "native_ups = 60.0\n{top}[[step]]\nwait_ms = 5000\n[[step]]\ncheckpoint = \"a\"\nclass = \"{class}\"\n{per}"
    ));
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 10);
    let last = marks[marks.len() - 1];
    replay_marks(&mut collector, 320, |_| last);
    collector.results[0].take().unwrap().unwrap().report
}

#[test]
fn a_static_burst_has_been_settled_for_its_whole_length_and_is_not_flagged() {
    let scratch = Scratch::new("settled_static");
    // Four equal frames a second apart: no frame differs from the final one, so the scene has been
    // settled for as long as the burst reaches back (the oldest frame is 3000 ms before the request).
    let report = settled_report(&scratch, ("", "static", ""), &[7, 7, 7, 7], 1000);
    assert_eq!((report.settled_ms, report.unsettled), (3000, false));
    assert_eq!(report.settled_kind, SettledKind::Still);
}

#[test]
fn an_idle_loop_is_a_cycle_and_is_not_flagged_but_a_fade_is() {
    let scratch = Scratch::new("settled_cycle");
    // Two phases of 700 ms against a settle_ms of 1000: never unchanged for long enough, but the
    // final phase recurs 1400 ms earlier.
    let cycle = settled_report(
        &scratch,
        ("settle_ms = 1000\n", "static", ""),
        &[5, 9, 5, 9, 5],
        700,
    );
    assert_eq!(
        (cycle.settled_kind, cycle.settled_ms, cycle.unsettled),
        (SettledKind::Cycle, 700, false)
    );
    // Every frame a new picture (a fade): the final state is seen nowhere earlier.
    let fade = settled_report(
        &scratch,
        ("settle_ms = 1000\n", "text", ""),
        &[1, 2, 3, 4, 5, 6],
        100,
    );
    assert_eq!((fade.settled_kind, fade.unsettled), (SettledKind::No, true));
    // settle_ms = 0 exempts the fade from the flag but still reports it as not settled.
    let exempt = settled_report(&scratch, ("", "text", "settle_ms = 0\n"), &[1, 2, 3], 100);
    assert_eq!(
        (exempt.settled_kind, exempt.unsettled),
        (SettledKind::No, false)
    );
}

#[test]
fn a_late_change_gives_the_age_of_the_last_differing_frame() {
    let scratch = Scratch::new("settled_late");
    // Frames every 100 ms; the last two show mark 9. The newest frame that differs from the final
    // one is the fourth, 200 ms before the request.
    let marks = [5, 5, 5, 5, 9, 9];
    let report = settled_report(&scratch, ("", "static", ""), &marks, 100);
    assert_eq!((report.settled_ms, report.unsettled), (200, true));
    // A change on the very last frame but one.
    let report = settled_report(&scratch, ("", "text", ""), &[5, 5, 5, 9], 100);
    assert_eq!(report.settled_ms, 100);
}

#[test]
fn only_static_and_text_checkpoints_are_flagged_unsettled() {
    let scratch = Scratch::new("settled_class");
    let marks = [5, 5, 5, 5, 9, 9];
    let flagged: Vec<bool> = ["static", "text", "light", "particles"]
        .iter()
        .map(|class| settled_report(&scratch, ("", class, ""), &marks, 100).unsettled)
        .collect();
    assert_eq!(flagged, [true, true, false, false]);
    // The settled time is reported for every class.
    assert_eq!(
        settled_report(&scratch, ("", "particles", ""), &marks, 100).settled_ms,
        200
    );
}

#[test]
fn settle_ms_is_a_script_key_with_a_checkpoint_override_and_defaults_to_500() {
    let plain = script_of("[[step]]\ncheckpoint = \"a\"\n");
    assert_eq!(plain.settle_ms, 500);
    let script = script_of(
        "settle_ms = 800\n[[step]]\ncheckpoint = \"a\"\n[[step]]\ncheckpoint = \"b\"\nsettle_ms = 1200\n",
    );
    let ms: Vec<u32> = script
        .steps
        .iter()
        .filter_map(|op| match op {
            Op::Checkpoint(spec) => Some(script.settle_ms_of(spec)),
            _ => None,
        })
        .collect();
    assert_eq!((script.settle_ms, ms), (800, vec![800, 1200]));
    for bad in [
        "settle_ms = -1\n",
        "settle_ms = 40000\n",
        "settle_ms = \"x\"\n",
        "[[step]]\ncheckpoint = \"a\"\nsettle_ms = 40000\n",
    ] {
        assert!(parse_script(bad).is_err(), "{bad:?}");
    }
    // The flag compares against it: settled for 200 ms is unsettled at 201 and settled at 200.
    let scratch = Scratch::new("settle_override");
    let marks = [5, 5, 5, 5, 9, 9];
    let flag = |top: &str, per: &str| {
        settled_report(&scratch, (top, "static", per), &marks, 100).unsettled
    };
    assert!(!flag("settle_ms = 200\n", ""));
    assert!(flag("settle_ms = 201\n", ""));
    assert!(
        !flag("", "settle_ms = 100\n"),
        "the checkpoint's key wins over the default"
    );
    assert!(!flag("settle_ms = 5000\n", "settle_ms = 200\n"));
}

#[test]
fn a_settle_ms_of_zero_switches_the_unsettled_flag_off() {
    let scratch = Scratch::new("settle_zero");
    // The scene changed 200 ms before the request: settled_ms is still reported.
    let marks = [5, 5, 5, 5, 9, 9];
    let report = |top: &str, per: &str| settled_report(&scratch, (top, "static", per), &marks, 100);
    assert_eq!(
        (
            report("", "settle_ms = 0\n").unsettled,
            report("", "settle_ms = 0\n").settled_ms
        ),
        (false, 200)
    );
    assert!(
        !report("settle_ms = 0\n", "").unsettled,
        "a script-wide 0 exempts every checkpoint"
    );
    assert!(
        report("settle_ms = 0\n", "settle_ms = 1000\n").unsettled,
        "a checkpoint's own value wins"
    );
    assert!(!report("settle_ms = 1000\n", "settle_ms = 0\n").unsettled);
    assert!(report("", "").unsettled, "the default still flags it");
}

/// Native marks 20..26 at counters 500..506 (a frame every 33 ms, the last one the checkpoint).
fn counter_burst(scratch: &Scratch, slack: u32, engine_shows: impl Fn(u64) -> u32) -> BurstMatch {
    write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, slack);
    replay_marks(&mut collector, 120, engine_shows);
    collector.results[0].take().unwrap().unwrap()
}

#[test]
fn an_engine_in_step_with_the_native_scene_agrees_on_every_frame_of_the_last_second() {
    let scratch = Scratch::new("motion_lockstep");
    // Tick t shows mark t - 43: the engine plays the same sequence 8 ticks late, frame for frame.
    let found = counter_burst(&scratch, 10, |tick| {
        u32::try_from(tick.saturating_sub(43)).unwrap()
    });
    let report = &found.report;
    assert_eq!(report.best_tick, 68);
    assert_eq!(report.motion_agreement, Some(100.0));
    assert_eq!(report.motion_skipped, 0);
    let (worst, _) = report.motion_worst.unwrap();
    assert_eq!(worst, 100.0);
}

#[test]
fn an_engine_that_plays_the_sequence_at_another_pace_agrees_on_fewer_frames() {
    let scratch = Scratch::new("motion_shifted");
    // The engine advances one mark every two ticks: it shows mark 25 only from tick 73, and the
    // frames before it do not line up with the native ones.
    let found = counter_burst(&scratch, 20, |tick| {
        if tick < 63 {
            20
        } else {
            (20 + u32::try_from(tick - 63).unwrap() / 2).min(25)
        }
    });
    let report = &found.report;
    assert_eq!(report.best_tick, 73);
    let agreement = report.motion_agreement.unwrap();
    assert!((agreement - 100.0 * 2.0 / 6.0).abs() < 1e-9, "{agreement}");
    assert_eq!(report.motion_skipped, 0);
    let (worst, age) = report.motion_worst.unwrap();
    assert!(worst < 98.0, "{worst}");
    // The first lowest frame is the oldest of the burst (165 ms before the request).
    assert_eq!(age, 165);
    // The verdict itself does not depend on the motion: the best tick matches the final frame.
    assert_eq!(found.score.verdict, Verdict::Pass);
}

#[test]
fn a_small_slack_does_not_skip_motion_frames_because_the_span_is_rendered_anyway() {
    let scratch = Scratch::new("motion_span");
    // On time (mark 25 at the plan tick 60), slack 2: the search window is ticks 58..62, but the
    // frames expected at ticks 55, 56 and 57 are rendered for the motion check, so none is skipped.
    let found = counter_burst(&scratch, 2, |tick| {
        u32::try_from(tick.saturating_sub(35)).unwrap()
    });
    let report = &found.report;
    assert_eq!(report.best_tick, 60);
    assert_eq!(
        (report.motion_skipped, report.motion_agreement),
        (0, Some(100.0))
    );
    // The report describes the searched window, not the span.
    assert_eq!((report.window, report.engine_ticks), ((58, 62), 5));
}

#[test]
fn a_motion_frame_before_the_first_tick_is_skipped_and_counted() {
    let scratch = Scratch::new("motion_before_start");
    write_burst(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], Some(500), 100);
    // 50 ms at 60 Hz is tick 3: the frames 5 and 4 updates before the last one would be ticks -2 and -1.
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 50\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 2);
    replay_marks(&mut collector, 20, |tick| u32::try_from(tick + 22).unwrap());
    let found = collector.results[0].take().unwrap().unwrap();
    assert_eq!(found.report.best_tick, 3);
    assert_eq!(found.report.motion_skipped, 2);
    assert_eq!(found.report.motion_agreement, Some(100.0));
}

#[test]
fn the_extra_motion_ticks_never_decide_the_verdict() {
    let scratch = Scratch::new("motion_not_verdict");
    // The final frame (mark 25) is shown only at ticks 20..40, inside the motion span (plan tick
    // 60, slack 10, search window 50..70) but outside the search window: the checkpoint must fail.
    let found = counter_burst(
        &scratch,
        10,
        |tick| {
            if (20..40).contains(&tick) { 25 } else { 3 }
        },
    );
    assert!(found.report.best_tick >= 50, "{}", found.report.best_tick);
    assert_eq!(found.score.verdict, Verdict::Fail);
    assert_eq!(found.report.window, (50, 70));
    assert_eq!(found.report.engine_ticks, 21);
}

#[test]
fn a_burst_without_counters_aligns_the_frames_by_elapsed_time_at_sixty_ticks_a_second() {
    let scratch = Scratch::new("motion_ms");
    write_burst_spaced(&scratch.0, "a", &[20, 21, 22, 23, 24, 25], None, 3000, 100);
    let script =
        script_of("native_ups = 60.0\n[[step]]\nwait_ms = 1000\n[[step]]\ncheckpoint = \"a\"\n");
    let mut collector = Collector::plan(&script, &scratch.0, &scratch.0, 40);
    // A mark every 100 ms is every 6 ticks: mark 25 at ticks 60..65, mark 20 at 30..35.
    replay_marks(&mut collector, 120, |tick| {
        (20 + u32::try_from(tick.saturating_sub(30)).unwrap() / 6).min(25)
    });
    let found = collector.results[0].take().unwrap().unwrap();
    assert_eq!(found.report.best_tick, 60);
    assert_eq!(found.report.motion_agreement, Some(100.0));
    assert_eq!(found.report.motion_skipped, 0);
}

#[test]
fn the_results_file_keeps_its_old_fields_and_adds_the_burst_ones() {
    let mut found = scored("sample", "01_title", 98.5);
    found.last_frame_similarity = Some(93.25);
    found.burst = Some(BurstReport {
        best_tick: 244,
        tick_offset: -3,
        expected_tick: Some(270),
        sync_residual: Some(-26),
        present: 254,
        counter: Some(303),
        native_frames: 90,
        distinct_native: 56,
        scored_native_frames: 23,
        scored_distinct: 17,
        engine_ticks: 226,
        distinct_engine: 116,
        window: (90, 315),
        timing_suspect: true,
        settled_ms: 300,
        settled_kind: SettledKind::No,
        unsettled: true,
        motion_agreement: Some(87.5),
        motion_worst: Some((91.25, 480)),
        motion_skipped: 2,
        scale: None,
    });
    found.worst_tile = Some(WorstTile {
        share: 12.5,
        x: 64,
        y: 96,
    });
    found.mask = Some(PathBuf::from("renders/diff/01_title_gold_diff.png"));
    found.engine_at = "tick  396, map 2 (16, 14) Down, step 8 ticks; busy false".to_owned();
    let text = results_json(
        &[found, scored("sample", "02", 97.0)],
        DEFAULT_TICK_SLACK,
        None,
    );
    let first = text.lines().nth(1).unwrap();
    assert!(first.starts_with("{\"target\":\"sample\",\"name\":\"01_title\",\"similarity\":98.50,\"exact_similarity\":98.50,\"judged_percent\":100.0,\"verdict\":\"pass\""), "{first}");
    for field in [
        "\"burst\":true",
        "\"last_frame_similarity\":93.25",
        "\"best_tick\":244",
        "\"tick_offset\":-3",
        "\"expected_tick\":270",
        "\"sync_residual\":-26",
        "\"native_present\":254",
        "\"native_counter\":303",
        "\"native_frames\":90",
        "\"distinct_native_frames\":56",
        "\"engine_ticks\":226",
        "\"distinct_engine_frames\":116",
        "\"timing_suspect\":true",
        "\"scored_native_frames\":23",
        "\"scored_distinct\":17",
        "\"settled_ms\":300",
        "\"settled_kind\":\"no\"",
        "\"unsettled\":true",
        "\"motion_agreement\":87.50",
        "\"motion_worst_similarity\":91.25",
        "\"motion_worst_age_ms\":480",
        "\"motion_skipped\":2",
        "\"worst_tile_share\":12.50",
        "\"worst_tile_x\":64",
        "\"worst_tile_y\":96",
        "\"engine_at\":\"tick  396, map 2 (16, 14) Down, step 8 ticks; busy false\"",
        "\"diff\":\"renders/diff/01_title_gold_diff.png\"",
    ] {
        assert!(first.contains(field), "{field} missing from {first}");
    }
    assert!(text.lines().nth(2).unwrap().contains("\"burst\":false"));
    assert!(!text.lines().nth(2).unwrap().contains("engine_at"));
    assert!(!text.lines().nth(2).unwrap().contains("save_folder"));
    // The old reader still finds the old numbers, not the new similarity-named field.
    assert_eq!(
        baseline(&text),
        [
            ("sample".to_owned(), "01_title".to_owned(), 98.5),
            ("sample".to_owned(), "02".to_owned(), 97.0)
        ]
    );
}

#[test]
fn a_save_checkpoint_says_which_game_it_is_of() {
    let mut found = scored("SampleMapA_static", "SampleMapA_static", 99.0);
    found.save_folder = Some("wolf_game".to_owned());
    let mut broken = scored("SampleMapA_menu", "SampleMapA_menu", 0.0);
    broken.result = Err("no golden frame".to_owned());
    broken.save_folder = Some("wolf_game".to_owned());
    let text = results_json(&[found, broken], DEFAULT_TICK_SLACK, None);
    for row in text.lines().skip(1).take(2) {
        assert!(
            row.contains("\"save_folder\":\"wolf_game\""),
            "no folder in {row}"
        );
        assert!(row.starts_with("{\"target\":\"SampleMapA_"), "{row}");
    }
}

#[test]
fn the_options_take_a_native_folder_and_a_tick_slack() {
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let plain = parse_options(&args(&[])).unwrap();
    assert_eq!((plain.tick_slack, plain.native_dir), (45, None));
    let set = parse_options(&args(&["--native-dir", "x/y", "--tick-slack", "12"])).unwrap();
    assert_eq!(
        (set.tick_slack, set.native_dir),
        (12, Some(PathBuf::from("x/y")))
    );
    assert!(parse_options(&args(&["--tick-slack", "many"])).is_err());
}

#[test]
fn a_game_folder_runs_under_the_target_name_game() {
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let set = parse_options(&args(&["--game-dir", "g/x", "--render-dir", "r"])).unwrap();
    assert_eq!(set.targets, vec!["game".to_owned()]);
    assert_eq!(
        (set.game_dir, set.render_dir),
        (Some(PathBuf::from("g/x")), Some(PathBuf::from("r")))
    );
    assert!(parse_options(&args(&["--game-dir"])).is_err());
}

#[test]
fn the_results_file_reads_back_as_a_baseline() {
    let mut outcomes = vec![
        scored("v200", "01_title", 99.583),
        scored("v3", "q\"x", 96.2),
    ];
    outcomes.push(Outcome {
        result: Err("size mismatch: engine 4x4, native 5x5".to_owned()),
        ..scored("sample", "gone", 0.0)
    });
    let text = results_json(&outcomes, DEFAULT_TICK_SLACK, None);
    assert!(text.contains("\"similarity\":99.58"), "{text}");
    assert_eq!(
        baseline(&text),
        [
            ("v200".to_owned(), "01_title".to_owned(), 99.58),
            ("v3".to_owned(), "q\"x".to_owned(), 96.2),
        ],
        "an uncomparable checkpoint has no similarity to compare against"
    );
}

#[test]
fn a_drop_of_more_than_half_a_point_is_a_regression() {
    let before = [
        ("v200".to_owned(), "a".to_owned(), 99.0),
        ("v200".to_owned(), "b".to_owned(), 99.0),
        ("v200".to_owned(), "c".to_owned(), 90.0),
        ("v200".to_owned(), "absent".to_owned(), 99.0),
    ];
    let outcomes = [
        scored("v200", "a", 98.5),  // exactly half a point: allowed
        scored("v200", "b", 98.49), // more than half a point
        scored("v200", "c", 95.0),  // improved
    ];
    let found = regressions(&before, &outcomes);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("v200") && found[0].contains(" b:"),
        "{found:?}"
    );
}

#[test]
fn the_run_dependent_variables_are_not_oracle_failures() {
    let mismatches: Vec<String> = [
        "V[0] native 23, engine 84",
        "V[3] native 209, engine 56",
        "V[44] native 4, engine 79",
        "V[440] native 1, engine 2",
        "V[12] native 1, engine 2",
    ]
    .map(str::to_owned)
    .to_vec();
    let (real, run_dependent) = split_run_dependent(&mismatches);
    assert_eq!(run_dependent.len(), 3);
    assert_eq!(
        real,
        ["V[440] native 1, engine 2", "V[12] native 1, engine 2"]
    );
}

// ---- rng tape ----

/// A recorded tape as the capture hook writes it, with fields the replay does not read.
fn tape_file(dir: &Scratch, version: u32, rolls: &[u32]) -> PathBuf {
    let rows: Vec<String> = rolls
        .iter()
        .map(|v| format!("{{\"c\":1,\"p\":2,\"v\":{v},\"r\":\"0x1\"}}"))
        .collect();
    let path = dir.0.join("rng_tape.json");
    std::fs::write(
        &path,
        format!(
            "{{\"schema_version\":{version},\"rng_fn_va\":\"0x2\",\"initial_seed\":1,\"dropped\":0,\
             \"rolls\":[{}],\"seeds\":[{{\"c\":0,\"p\":0,\"op\":\"init\",\"v\":1}}]}}",
            rows.join(",")
        ),
    )
    .unwrap();
    path
}

fn blank_project() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../wolf-parsers/tests/fixtures/blank_project/Data")
}

fn options_with_tape(tape: Option<&Path>) -> Options {
    let mut options = parse_options(&args(&["--target", "game"])).unwrap();
    options.tape = tape.map(|path| load_rng_tape(path).unwrap());
    options
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| (*a).to_owned()).collect()
}

/// The run folder files that date a tape: `latency` ms to attach, presents 100 ms apart.
fn hook_files(dir: &Scratch, latency: u32) {
    std::fs::write(
        dir.0.join("hook_ready.json"),
        format!("{{\"hook_latency_ms\":{latency}}}"),
    )
    .unwrap();
    std::fs::write(
        dir.0.join("hook_presents.json"),
        "{\"ms\":[1000,1100,1200]}",
    )
    .unwrap();
}

#[test]
fn the_script_starts_at_the_recorded_count_only_when_the_boot_was_watched() {
    let dir = Scratch::new("recorded_start");
    let start = |present: usize, counter: &str| {
        std::fs::write(
            dir.0.join("first_frame.json"),
            format!("{{\"present\":{present},\"ms\":1000}}"),
        )
        .unwrap();
        std::fs::write(
            dir.0.join("hook_presents.json"),
            format!("{{\"ms\":[],\"counter\":[{counter}]}}"),
        )
        .unwrap();
        recorded_start(&dir.0)
    };
    assert_eq!(start(0, "1,2,3"), Some(1), "watched from the first update");
    assert_eq!(
        start(2, "0,0,7,8"),
        Some(7),
        "seen before the first picture"
    );
    assert_eq!(start(0, "19,20"), None, "attached to a running game");
    assert_eq!(start(2, "-1,-1,-1"), None, "no update counter");
    assert_eq!(start(2, "0,0,0"), None, "a counter that never moves");

    let mut options = options_with_tape(None);
    options.native_dir = Some(dir.0.clone());
    start(2, "0,0,7,8");
    assert_eq!(lead_ticks(&options, 4), 3);
    assert_eq!(lead_ticks(&options, 9), 0, "the engine cannot run back");
    options.pre_ticks = Some(2);
    assert_eq!(lead_ticks(&options, 4), 2, "--pre-ticks wins");
    options.pre_ticks = None;
    start(0, "19,20");
    assert_eq!(lead_ticks(&options, 4), NATIVE_SYNC_LAG_TICKS);
}

#[test]
fn a_tape_whose_first_roll_came_after_the_attach_time_holds_the_earlier_rolls() {
    // `tape_file` puts its rolls at present 2, 200 ms after the recorder's first.
    let dir = Scratch::new("tape_start");
    let path = tape_file(&dir, 1, &[42]);
    let held = |path: &Path| load_rng_tape(path).unwrap().held_ticks(60_000);
    assert_eq!(held(&path), 0, "no attach time, no evidence");
    hook_files(&dir, 150);
    assert_eq!(held(&path), 9);
    assert!(load_rng_tape(&path).unwrap().start.contains("150 ms"));
    hook_files(&dir, 200);
    assert_eq!(held(&path), 0, "the first roll was made as it attached");
    assert!(load_rng_tape(&path).unwrap().start.contains("in order"));

    hook_files(&dir, 150);
    let options = options_with_tape(Some(&path));
    let (host, _) = start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
    let random = host.events.world.random();
    random.roll();
    assert_eq!(random.tape_stats(), Some((0, 1, 0)));
    assert_eq!(random.tape_alignment().unwrap().held_rolls, 1);
}

#[test]
fn the_report_says_what_moved_the_tape() {
    let alignment = TapeAlignment {
        held_rolls: 1,
        restores: [(0, Some(3)), (4, Some(1)), (2, Some(2)), (5, None)]
            .map(|(from, to)| TapeRestore { from, to })
            .to_vec(),
    };
    let lines = alignment_lines("start", Some(&alignment));
    assert_eq!(lines.len(), 6);
    assert!(lines[1].starts_with("1 roll(s) took nothing"));
    assert!(lines[2].contains("3 entry(ies) after entry 0 left out"));
    assert!(lines[3].contains("back from entry 4 to entry 1"));
    assert!(lines[5].contains("stays at entry 5"));
    assert_eq!(alignment_lines("start", None), ["start"]);
}

/// A blank host waiting on its input box, with `initial` in it.
fn typing_host(initial: &str) -> EngineHost {
    let mut host = boot(&blank_project(), golden_support::GOLDEN_HOST_LOCALE).unwrap();
    host.text_entry = Some(wolf_host::TextEntry::new(&wolf_core::TextInputRequest {
        max_chars: 20,
        initial: Some(initial.to_owned()),
        cancellable: true,
    }));
    host
}

#[test]
fn a_scripted_key_edits_the_open_input_box_and_not_the_game() {
    let mut host = typing_host("Ed");
    let mut keys = Keys::new(0);
    for key in ["left", "backspace", "z", "space", "up"] {
        press(&mut host, &mut keys, key).unwrap();
    }
    // "d" stays: the cursor went left of it, and no letter or space was typed.
    assert_eq!(host.text_entry.as_ref().unwrap().text(), "d");
    assert_eq!(keys.input, InputSnapshot::default());
    assert!(press(&mut host, &mut keys, "nokey").is_err());
    press(&mut host, &mut keys, "enter").unwrap();
    assert!(host.text_entry.is_none());
    assert_eq!(keys.input, InputSnapshot::default());
    // The box closed: the next press is the game's.
    press(&mut host, &mut keys, "z").unwrap();
    assert!(keys.input.action);

    let mut host = typing_host("Ed");
    press(&mut host, &mut keys, "esc").unwrap();
    assert!(host.text_entry.is_none());
}

#[test]
fn an_opening_box_lets_keys_go() {
    let mut keys = Keys::new(1);
    keys.down("z").unwrap();
    keys.button(MouseButton::Left, true);
    keys.up("down").unwrap();
    keys.release_all();
    assert!(!keys.input.action && !keys.input.mouse.left && keys.input.mouse.inside);
    assert!(keys.releasing.is_empty());
}

/// Adds an event that walks at random, with no wait between steps.
fn add_random_walker(host: &mut EngineHost) {
    let event = wolf_parsers::map::WolfMapEvent {
        id: 90,
        name: wolf_parsers::WolfString::new("walker"),
        x: 8,
        y: 8,
        pages: vec![wolf_parsers::map::WolfEventPage {
            graphic_tile_id: -1,
            graphic_name: wolf_parsers::WolfString::new("CharaChip/Npc.png"),
            direction: 2,
            frame: 0,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3, 3, 0],
            move_type: wolf_core::actor::MOVE_TYPE_RANDOM,
            flags: 0,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        }],
    };
    host.map.events.push(event);
    host.events.reset_actors(&host.map.events);
}

/// The walker's position and the frame at every tick of a replay host started with `tape`, and
/// the tape's `(consumed, total, fallbacks)`.
fn walk(tape: Option<&Path>) -> (Vec<String>, Option<(usize, usize, usize)>) {
    let options = options_with_tape(tape);
    let (mut host, _) = start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
    add_random_walker(&mut host);
    let trail = (0..300)
        .map(|_| {
            host.step();
            host.render();
            let walker = host.events.actors.last().unwrap();
            format!(
                "{:?} {}",
                walker.position(),
                frame_hash(&frame_image(host.presentation()))
            )
        })
        .collect();
    (trail, host.events.world.random().tape_stats())
}

#[test]
fn the_host_locale_option_overrides_the_stamp_and_rejects_other_names() {
    let plain = parse_options(&args(&[])).unwrap();
    assert_eq!(plain.host_locale, None);
    assert_eq!(plain.host.get(), wolf_core::HostLocale::English);
    let set = parse_options(&args(&["--host-locale", "ja"])).unwrap();
    assert_eq!(set.host_locale, Some(wolf_core::HostLocale::Japanese));
    assert!(parse_options(&args(&["--host-locale", "fr"])).is_err());
    assert!(parse_options(&args(&["--host-locale"])).is_err());
}

#[test]
fn a_replay_boots_the_host_its_golden_resolved_to() {
    for locale in [
        wolf_core::HostLocale::English,
        wolf_core::HostLocale::Japanese,
    ] {
        let options = parse_options(&args(&["--target", "game"])).unwrap();
        options.host.set(locale);
        let (host, _) = start_host(&blank_project(), seeded_saves(None), &options, None).unwrap();
        assert_eq!(host.host_locale(), locale);
    }
}

#[test]
fn a_clock_tape_is_loaded_and_another_schema_refused() {
    let dir = Scratch::new("clock_load");
    let path = dir.0.join("clock_tape.json");
    let write = |version: u32| {
        let text = format!(
            "{{\"schema_version\":{version},\"reader\":\"v3\",\"reads\":[\
             {{\"c\":-1,\"p\":74,\"s\":29,\"v\":125,\"r\":\"a\",\"n\":0}}]}}"
        );
        std::fs::write(&path, text).unwrap();
    };
    write(1);
    let reading = ClockReading {
        variable: 29,
        value: 125,
        rolls_before: 0,
        update: (-1, 74),
    };
    assert_eq!(
        load_clock_tape(&path).unwrap(),
        ClockTape::new(vec![reading])
    );
    write(2);
    assert!(
        load_clock_tape(&path)
            .unwrap_err()
            .contains("schema_version 2")
    );
    assert!(load_clock_tape(&dir.0.join("absent.json")).is_err());
}

#[test]
fn the_report_says_where_the_replay_left_the_clock_tape() {
    let mut stats = ClockTapeStats {
        used: 2,
        total: 5,
        parted: None,
    };
    assert_eq!(clock_lines(&stats), ["used 2/5 reading(s)"]);
    stats.parted = Some("read 3 (variable 30): why".to_owned());
    assert!(clock_lines(&stats)[1].contains("read 3 (variable 30): why"));
}

#[test]
fn the_clock_tape_option_is_parsed() {
    let set = parse_options(&args(&["--clock-tape", "runs/run1/clock_tape.json"])).unwrap();
    assert_eq!(
        set.clock_tape,
        Some(PathBuf::from("runs/run1/clock_tape.json"))
    );
    assert!(parse_options(&args(&[])).unwrap().clock_tape.is_none());
    assert!(parse_options(&args(&["--clock-tape"])).is_err());
}

#[test]
fn the_rng_tape_option_is_parsed() {
    let set = parse_options(&args(&["--rng-tape", "runs/run1/rng_tape.json"])).unwrap();
    assert_eq!(set.rng_tape, Some(PathBuf::from("runs/run1/rng_tape.json")));
    assert!(parse_options(&args(&[])).unwrap().rng_tape.is_none());
    assert!(parse_options(&args(&["--rng-tape"])).is_err());
}

#[test]
fn a_tape_file_is_loaded_and_another_schema_refused() {
    let dir = Scratch::new("tape_load");
    let tape = load_rng_tape(&tape_file(&dir, 1, &[16_807, 42])).unwrap();
    assert_eq!((tape.rolls, tape.initial_seed), (vec![16_807, 42], Some(1)));
    let error = load_rng_tape(&tape_file(&dir, 2, &[1])).unwrap_err();
    assert!(error.contains("schema_version 2"), "{error}");
    assert!(load_rng_tape(&dir.0.join("absent.json")).is_err());
    std::fs::write(
        dir.0.join("never.json"),
        r#"{"schema_version":1,"initial_seed":null,"rolls":[]}"#,
    )
    .unwrap();
    let never = load_rng_tape(&dir.0.join("never.json")).unwrap();
    assert_eq!((never.rolls.len(), never.initial_seed), (0, None));
}

#[test]
fn a_replay_host_draws_the_recorded_values_then_falls_back() {
    let dir = Scratch::new("tape_values");
    let path = tape_file(&dir, 1, &[1_234_567, 7, 1_999_999_999]);
    let (host, _) = start_host(
        &blank_project(),
        seeded_saves(None),
        &options_with_tape(Some(&path)),
        None,
    )
    .unwrap();
    let random = host.events.world.random();
    let drawn = [random.roll(), random.roll(), random.roll()];
    assert_eq!(drawn, [1_234_567, 7, 1_999_999_999]);
    // The file's initial seed is 1: the fallback generator's first roll.
    assert_eq!(random.roll(), 16_807);
    assert_eq!(random.tape_stats(), Some((3, 3, 1)));
}

#[test]
fn two_replays_of_one_tape_walk_and_draw_alike() {
    let dir = Scratch::new("tape_walk");
    let mut source = wolf_core::SeededRandom::new(1234);
    let rolls: Vec<u32> = (0..2_000)
        .map(|_| wolf_core::RandomSource::next_u32(&mut source))
        .collect();
    let path = tape_file(&dir, 1, &rolls);
    let (trail, stats) = walk(Some(&path));
    let (consumed, total, fallbacks) = stats.unwrap();
    assert!(consumed > 0, "the walker drew from the tape");
    assert_eq!((total, fallbacks), (2_000, 0));
    assert_eq!(walk(Some(&path)), (trail, stats));
}

#[test]
fn a_tape_that_runs_out_keeps_the_replay_going_the_same_way() {
    let dir = Scratch::new("tape_short");
    let path = tape_file(&dir, 1, &[5]);
    let (trail, stats) = walk(Some(&path));
    let (consumed, total, fallbacks) = stats.unwrap();
    assert_eq!((consumed, total), (1, 1));
    assert!(fallbacks > 0);
    assert_eq!(walk(Some(&path)), (trail, stats));
}

#[test]
fn without_a_tape_the_replay_rolls_as_before() {
    let (trail, stats) = walk(None);
    assert_eq!(stats, None);
    assert_eq!(walk(None).0, trail);
    assert_eq!(
        results_json(&[], 45, None),
        "{\"metric\":1,\"checkpoints\":[\n\n]}\n"
    );
}

#[test]
fn the_results_name_the_tape_and_how_much_of_it_was_drawn() {
    let report = TapeReport {
        path: PathBuf::from(r"a\rng_tape.json"),
        consumed: 3,
        total: 5,
        fallbacks: 1,
    };
    let text = results_json(&[], 45, Some(&report));
    assert!(
        text.starts_with(
            "{\"metric\":1,\"rng_tape\":{\"tape_rolls\":5,\"consumed\":3,\"fallbacks\":1,\"path\":\"a\\\\rng_tape.json\"},\"checkpoints\":["
        ),
        "{text}"
    );
    assert_eq!(baseline(&text).len(), 0);
}

// ---- state snapshot ----

fn blank_host() -> EngineHost {
    let options = options_with_tape(None);
    start_host(&blank_project(), seeded_saves(None), &options, None)
        .unwrap()
        .0
}

fn picture_at(id: i32, x: i32, opacity: i32) -> wolf_core::picture::RestoredPicture {
    wolf_core::picture::RestoredPicture {
        id,
        source: wolf_core::picture::PictureSource::File("Picture/a.png".to_owned()),
        pattern: 1,
        look: wolf_core::picture::PictureLook {
            x,
            y: 7,
            opacity,
            ..Default::default()
        },
        z_order: 0,
        show_order: 0,
        traits: wolf_core::PictureTraits::default(),
        auto_pattern: None,
        shift: Default::default(),
    }
}

#[test]
fn the_variable_hash_is_fnv1a_over_little_endian_i32s() {
    assert_eq!(fnv1a_i32(&[0; 100]), "0xec3e6705");
    assert_eq!(fnv1a_i32(&[1, -1, 42]), "0xaf05d56a");
}

#[test]
fn a_checkpoint_snapshot_holds_the_engine_state_in_schema_v1() {
    let mut host = blank_host();
    host.events
        .world
        .pictures
        .replace([picture_at(12, 40, 128), picture_at(3, -5, 255)]);
    let globals = &mut host.events.world.variables.globals;
    globals.insert(0, 5);
    globals.insert(12, -42);
    globals.insert(13, 0);
    globals.insert(100, 9);
    host.player.warp_to(wolf_core::HalfPoint { x: 31, y: 42 });
    host.player.facing = wolf_core::Direction::Left;
    let json = state_json(&[capture_state(&host, "d01", 77)]);
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["source"], "easywolf");
    assert_eq!(value["exe_sha256_12"], "");
    assert!(value["pic_id_off"].is_null() && value["pic_stride"].is_null());
    let point = &value["checkpoints"][0];
    assert_eq!(point["name"], "d01");
    assert_eq!(point["tick"], 77);
    assert!(point["counter"].is_null() && point["present"].is_null());
    assert_eq!(point["map_id"], host.events.map_id);
    let half = i32::try_from(host.tile_size() / 2).unwrap();
    assert_eq!(
        point["player"],
        serde_json::json!({
            "tile_x": 15, "tile_y": 21, "half_x": 31, "half_y": 42,
            "px_x": 31 * half, "px_y": 42 * half, "facing": 4
        })
    );
    assert_eq!(
        point["pictures"],
        serde_json::json!([
            {"id": 3, "x": -5, "y": 7, "w": null, "h": null, "opacity": 255, "visible": true},
            {"id": 12, "x": 40, "y": 7, "w": null, "h": null, "opacity": 128, "visible": true}
        ])
    );
    assert_eq!(point["parallel_ces"], serde_json::json!([]));
    assert_eq!(
        point["vars_v0_99_nonzero"],
        serde_json::json!({"0": 5, "12": -42})
    );
    let mut expected = [0; 100];
    (expected[0], expected[12]) = (5, -42);
    assert_eq!(point["vars_v0_99_fnv1a"], fnv1a_i32(&expected));
    let database = host.events.world.databases.variable.as_ref().unwrap();
    let rows: Vec<usize> = database.types.iter().map(|t| t.data.len()).collect();
    assert!(!rows.is_empty());
    assert_eq!(point["cdb_row_counts"], serde_json::json!(rows));
}

#[test]
fn a_snapshot_keeps_at_most_256_pictures() {
    let mut host = blank_host();
    host.events
        .world
        .pictures
        .replace((0..300).map(|id| picture_at(id, 0, 255)));
    let state = capture_state(&host, "d01", 0);
    let ids: Vec<i32> = state.pictures.unwrap().iter().map(|p| p.id).collect();
    assert_eq!(ids, (0..256).collect::<Vec<_>>());
}

#[test]
fn a_replay_snapshots_every_checkpoint_at_its_plan_tick_only_when_asked() {
    let script = script_of(
        "[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"a\"\n[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"b\"\n",
    );
    let dir = Scratch::new("state_replay");
    let run = |extra: &[&str]| {
        let mut list = vec!["--target", "game"];
        list.extend_from_slice(extra);
        let options = parse_options(&args(&list)).unwrap();
        replay(&blank_project(), &dir.0, &dir.0, &script, None, &options).unwrap()
    };
    let asked = run(&["--state-json", "state.json"]);
    let seen: Vec<(&str, Option<u64>)> = asked
        .states
        .iter()
        .map(|state| (state.name.as_str(), state.tick))
        .collect();
    assert_eq!(seen, [("a", Some(30)), ("b", Some(60))]);
    assert!(run(&[]).states.is_empty());
}

#[test]
fn the_state_option_is_parsed() {
    let set = parse_options(&args(&["--state-json", "s.json"])).unwrap();
    assert_eq!(set.state_json, Some(PathBuf::from("s.json")));
    assert!(parse_options(&args(&[])).unwrap().state_json.is_none());
    assert!(parse_options(&args(&["--state-json"])).is_err());
}

// ---- audio events ----

#[test]
fn the_timeline_keeps_every_audio_call_in_order_with_its_tick_and_percentages() {
    use wolf_core::{AudioEngine, BgmTrack, SoundEffect};
    let audio = TimelineAudio::default();
    let mut bgm = BgmTrack::from_percents("BGM/a.ogg".to_owned(), 25, 150);
    bgm.pan = -1.0;
    bgm.start = 3;
    let mut se = SoundEffect::from_percents("SE/b.ogg".to_owned(), 80, 90, 0.0);
    (se.delay, se.channel) = (6, 2);
    audio.play_bgm(&bgm);
    audio.tick.set(4);
    audio.play_sound(&se);
    audio.play_bgs(
        1,
        &BgmTrack::from_percents("SE/rain.ogg".to_owned(), 100, 100),
    );
    audio.set_bgm_level(0.5);
    audio.tick.set(9);
    audio.stop_bgm();
    audio.stop_bgs(1);
    audio.stop_sounds(None);
    audio.stop_sounds(Some(5));
    let value: serde_json::Value = serde_json::from_str(&audio.to_json()).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["source"], "easywolf");
    assert_eq!(value["audio_era"], "none");
    for va in ["sound_play_va", "sound_register_va", "sound_obj_va"] {
        assert_eq!(value[va], "0x0", "{va}");
    }
    assert_eq!(value["dropped"], 0);
    let event = |tick: u64,
                 kind: &str,
                 name: Option<&str>,
                 levels: Option<(i32, i32, i32)>,
                 fade_or_delay: Option<u32>,
                 start: Option<i32>,
                 channel: i32| {
        serde_json::json!({
            "c": null, "p": null, "tick": tick, "kind": kind,
            "num": name.is_none().then_some(-1), "name": name,
            "volume": levels.map(|l| l.0), "pitch": levels.map(|l| l.1),
            "pan": levels.map(|l| l.2), "fade_or_delay": fade_or_delay,
            "start": start, "channel": channel
        })
    };
    assert_eq!(
        value["events"],
        serde_json::json!([
            event(
                0,
                "bgm_play",
                Some("BGM/a.ogg"),
                Some((25, 150, -255)),
                None,
                Some(3),
                0
            ),
            event(
                4,
                "se_play",
                Some("SE/b.ogg"),
                Some((80, 90, 0)),
                Some(6),
                None,
                2
            ),
            event(
                4,
                "bgs_play",
                Some("SE/rain.ogg"),
                Some((100, 100, 0)),
                None,
                Some(0),
                1
            ),
            event(9, "bgm_stop", None, None, None, None, 0),
            event(9, "bgs_stop", None, None, None, None, 1),
            event(9, "se_stop", None, None, None, None, -1),
            event(9, "se_stop", None, None, None, None, 5),
        ])
    );
    // The calls still reach the recording the host's checks read.
    assert_eq!(audio.inner.log().bgm_levels, [0.5]);
    assert_eq!(audio.inner.log().sounds.len(), 1);
}

#[test]
fn the_timeline_counts_what_it_drops_past_its_cap() {
    use wolf_core::AudioEngine;
    let audio = TimelineAudio::default();
    for _ in 0..MAX_AUDIO_EVENTS + 2 {
        audio.stop_bgm();
    }
    let timeline = audio.timeline.borrow();
    assert_eq!(
        (timeline.events.len(), timeline.dropped),
        (MAX_AUDIO_EVENTS, 2)
    );
}

#[test]
fn a_replay_host_records_its_sounds_on_the_timeline() {
    let audio = TimelineAudio::default();
    let options = options_with_tape(None);
    let (mut host, _) =
        start_host(&blank_project(), seeded_saves(None), &options, Some(&audio)).unwrap();
    host.events
        .world
        .audio_requests
        .push(wolf_core::audio::AudioRequest::StopSounds {
            channel: 2,
            delay: 0,
        });
    audio.tick.set(1);
    host.step();
    let timeline = audio.timeline.borrow();
    let seen: Vec<(u64, &str, i32)> = timeline
        .events
        .iter()
        .map(|event| (event.tick, event.kind, event.channel))
        .collect();
    assert_eq!(seen, [(1, "se_stop", 2)]);
}

#[test]
fn a_replay_keeps_the_audio_only_when_asked() {
    let script = script_of("[[step]]\nwait_ms = 500\n[[step]]\ncheckpoint = \"a\"\n");
    let dir = Scratch::new("audio_replay");
    let run = |extra: &[&str]| {
        let mut list = vec!["--target", "game"];
        list.extend_from_slice(extra);
        let options = parse_options(&args(&list)).unwrap();
        replay(&blank_project(), &dir.0, &dir.0, &script, None, &options).unwrap()
    };
    assert!(run(&["--audio-json", "audio.json"]).audio.is_some());
    assert!(run(&[]).audio.is_none());
}

#[test]
fn the_audio_option_is_parsed() {
    let set = parse_options(&args(&["--audio-json", "a.json"])).unwrap();
    assert_eq!(set.audio_json, Some(PathBuf::from("a.json")));
    assert!(parse_options(&args(&[])).unwrap().audio_json.is_none());
    assert!(parse_options(&args(&["--audio-json"])).is_err());
}

#[test]
fn trace_message_may_be_given_again() {
    let options = parse_options(&args(&[
        "--trace-message",
        "3:9:2",
        "--trace-message",
        "20:21:0",
    ]))
    .unwrap();
    assert_eq!(options.trace_message, [(3, 9, 2), (20, 21, 1)]);
}
