//! Synthetic (Tier 1) tests of Developer Mode's recording and of the bug bundle: what the ZIP
//! holds, and that its pre-state with the recorded input runs on to the bundle's state.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::{MemorySaves, SaveFiles};

use super::*;
use crate::engine::savestate::tests::{busy_game, command, fingerprint, run};
use crate::sideload::{read_zip_directory, read_zip_entry};

/// The file `name` of the ZIP `bytes`.
fn zip_file(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let entries = read_zip_directory(bytes).unwrap();
    let entry = entries.iter().find(|entry| entry.name == name)?;
    Some(read_zip_entry(bytes, entry).unwrap())
}

#[test]
fn recording_takes_a_pre_state_every_180_ticks_and_keeps_the_older_one() {
    let mut host = busy_game();
    run(&mut host, 0..10);
    assert!(!host.developer_recording_enabled());
    assert_eq!(host.pre_state_tick(), None, "nothing is recorded while off");
    assert_eq!(host.recent_input_jsonl(None), "");

    host.set_developer_recording_enabled(true);
    run(&mut host, 10..11);
    assert_eq!(
        host.pre_state_tick(),
        Some(10),
        "the first pre-state at once"
    );
    run(&mut host, 11..190);
    assert_eq!(host.pre_state_tick(), Some(10), "the next is due at 190");
    run(&mut host, 190..400);
    assert_eq!(host.pre_state_tick(), Some(190), "the older of 190 and 370");
    // Switching it on again keeps what was recorded.
    host.set_developer_recording_enabled(true);
    assert_eq!(host.pre_state_tick(), Some(190));

    // A restored state, or a return to the title, starts the recording over.
    let state = host.capture_state_bytes();
    run(&mut host, 400..401);
    host.restore_state_bytes(&state).unwrap();
    assert_eq!(host.pre_state_tick(), None);
    assert_eq!(host.recent_input_jsonl(None), "");
    run(&mut host, 400..401);
    assert_eq!(host.pre_state_tick(), Some(400));
    host.return_to_title();
    assert_eq!(host.pre_state_tick(), None);

    host.set_developer_recording_enabled(false);
    assert!(!host.developer_recording_enabled());
}

#[test]
fn a_bug_bundle_holds_every_file_and_its_manifest_names_the_replay() {
    let mut host = busy_game();
    host.set_developer_recording_enabled(true);
    run(&mut host, 0..400);
    let bundle = host
        .build_bug_bundle_at("## Engine\nreport", b"\x89PNG fake", "9.9.9", 0)
        .unwrap();
    let names: Vec<String> = read_zip_directory(&bundle)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(
        names,
        [
            BUNDLE_MANIFEST,
            BUNDLE_STATE,
            BUNDLE_PRE_STATE,
            BUNDLE_SCREENSHOT,
            BUNDLE_REPORT,
            BUNDLE_INPUT,
            BUNDLE_MOUSE,
            BUNDLE_START_STATE,
            BUNDLE_START_INPUT,
            BUNDLE_START_MOUSE
        ]
    );
    let manifest = String::from_utf8(zip_file(&bundle, BUNDLE_MANIFEST).unwrap()).unwrap();
    for field in [
        "\"schema_version\": 1",
        "\"engine_version\": \"9.9.9\"",
        "\"timestamp_utc\": \"1970-01-01T00:00:00Z\"",
        "\"tick\": 400",
        "\"pre_state_tick\": 180",
        "\"map_id\": 7",
        "\"input_tick_base\": 180",
        "\"input_complete\": true",
        "\"replay_ticks\": 220",
        "\"no_clip\": false",
    ] {
        assert!(manifest.contains(field), "{field} in {manifest}");
    }
    assert_eq!(
        zip_file(&bundle, BUNDLE_SCREENSHOT).unwrap(),
        b"\x89PNG fake"
    );
    assert_eq!(
        zip_file(&bundle, BUNDLE_REPORT).unwrap(),
        b"## Engine\nreport"
    );
    // The input from tick 180 on, numbered from it: down is held at 180 (180 / 24 is odd), the
    // hero turns right at 192.
    let input = String::from_utf8(zip_file(&bundle, BUNDLE_INPUT).unwrap()).unwrap();
    let lines: Vec<&str> = input.lines().take(2).collect();
    assert_eq!(
        lines,
        [
            "{\"tick\": 0, \"down\": [\"down\"], \"up\": []}",
            "{\"tick\": 12, \"down\": [\"right\"], \"up\": [\"down\"]}"
        ]
    );
    assert_eq!(input, host.recent_input_jsonl(Some(180)));
    let mouse = String::from_utf8(zip_file(&bundle, BUNDLE_MOUSE).unwrap()).unwrap();
    assert_eq!(mouse.lines().count(), 1, "the pointer never moved: {mouse}");

    // The states read back, the bundle's and the pre-state.
    let state = extract_state_from_bundle(&bundle, false).unwrap();
    assert!(state.from_bundle && !state.from_pre_state);
    assert_eq!(state.manifest.as_deref(), Some(manifest.as_str()));
    assert_eq!(state.recent_input.as_deref(), Some(input.as_str()));
    assert_eq!(
        EngineHost::peek_state_meta(&state.state)
            .unwrap()
            .tick_count,
        400
    );
    let pre = extract_state_from_bundle(&bundle, true).unwrap();
    assert!(pre.from_pre_state);
    assert_eq!(
        EngineHost::peek_state_meta(&pre.state).unwrap().tick_count,
        180
    );
}

#[test]
fn the_pre_state_and_the_recorded_input_run_on_to_the_bundles_state() {
    let mut host = busy_game();
    host.set_developer_recording_enabled(true);
    run(&mut host, 0..400);
    let bundle = host.build_bug_bundle_at("", &[], "test", 0).unwrap();
    let expected = fingerprint(&mut host);

    let pre = extract_state_from_bundle(&bundle, true).unwrap();
    let mut replay = busy_game();
    replay.restore_state_bytes(&pre.state).unwrap();
    assert_eq!(replay.tick_count, 180);
    run(&mut replay, 180..400);
    let replayed = fingerprint(&mut replay);
    assert_eq!(replayed.0, expected.0, "the states differ");
    assert!(replayed.1 == expected.1, "the frames differ");
}

#[test]
fn a_bundle_without_recording_has_no_pre_state_and_empty_input() {
    let mut host = busy_game();
    run(&mut host, 0..5);
    let bundle = host.build_bug_bundle_at("r", &[], "v", 86_400).unwrap();
    assert_eq!(zip_file(&bundle, BUNDLE_PRE_STATE), None);
    assert_eq!(zip_file(&bundle, BUNDLE_INPUT).unwrap(), b"");
    let manifest = String::from_utf8(zip_file(&bundle, BUNDLE_MANIFEST).unwrap()).unwrap();
    assert!(manifest.contains("\"pre_state_tick\": null"), "{manifest}");
    assert!(manifest.contains("\"input_tick_base\": null"), "{manifest}");
    assert!(manifest.contains("\"timestamp_utc\": \"1970-01-02T00:00:00Z\""));
    assert_eq!(
        extract_state_from_bundle(&bundle, true).unwrap_err(),
        "the bundle has no pre_state.ewstate"
    );
}

#[test]
fn a_savestate_file_extracts_as_it_is() {
    let host = busy_game();
    let state = host.capture_state_bytes();
    assert!(!is_bug_bundle(&state));
    let extract = extract_state_from_bundle(&state, false).unwrap();
    assert_eq!(extract.state, state);
    assert!(!extract.from_bundle);
    assert!(extract_state_from_bundle(&state, true).is_err());
}

#[test]
fn json_strings_are_escaped() {
    assert_eq!(
        json_string("a\"b\\c\nd\u{1}é"),
        "\"a\\\"b\\\\c\\nd\\u0001é\""
    );
    assert_eq!(json_option(None), "null");
    assert_eq!(json_option(Some(3)), "3");
}

/// A game whose common event loads slot 1 while `V[20]` is 1, saves it while `V[21]` is 1, and
/// reads one variable of it (command 221) while `V[22]` is 1.
fn saving_game(saves: &MemorySaves) -> EngineHost {
    let mut host = busy_game();
    let event = |id, var: i32, commands| wolf_parsers::CommonEvent {
        id,
        condition_flags: 0x22,
        condition_variable: 2_000_000 + var,
        condition_value: 1,
        arg_num_count: 0,
        arg_str_count: 0,
        name: wolf_parsers::WolfString::new("test"),
        commands,
        description: wolf_parsers::WolfString::default(),
        memo: wolf_parsers::WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0; 5],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: wolf_parsers::WolfString::default(),
        return_value: None,
    };
    let once = |var, then| vec![command(121, &[2_000_000 + var, 0, 0, 0]), then];
    host.events.world.common_events = wolf_core::CommonEvents::new(&[
        event(1, 20, once(20, command(220, &[1, 1]))),
        event(2, 21, once(21, command(220, &[0, 1]))),
        event(3, 22, once(22, command(221, &[2_000_030, 1, 2_000_001, 0]))),
    ]);
    host.set_save_files(Rc::new(saves.clone()));
    host
}

fn poke(host: &mut EngineHost, var: u32) {
    host.events.world.variables.globals.insert(var, 1);
}

fn manifest(bundle: &[u8]) -> String {
    String::from_utf8(zip_file(bundle, BUNDLE_MANIFEST).unwrap()).unwrap()
}

fn bundled(host: &EngineHost) -> Vec<u8> {
    host.build_bug_bundle_at("", &[], "test", 0).unwrap()
}

/// A game that has saved slot 1, recording from its first tick.
fn saved_game(saves: &MemorySaves) -> EngineHost {
    let mut host = saving_game(saves);
    host.set_developer_recording_enabled(true);
    run(&mut host, 0..20);
    poke(&mut host, 21);
    run(&mut host, 20..40);
    assert!(
        saves.read("Save/SaveData01.sav").is_some(),
        "the game saved"
    );
    host
}

#[test]
fn a_load_moves_the_start_and_a_read_of_variables_does_not() {
    let saves = MemorySaves::new();
    let mut host = saved_game(&saves);
    poke(&mut host, 22);
    run(&mut host, 40..60);
    let bundle = bundled(&host);
    assert!(manifest(&bundle).contains("\"start\": {\"kind\": \"new_game\""));
    assert_eq!(extract_start_from_bundle(&bundle, false).unwrap().saves, []);

    poke(&mut host, 20);
    run(&mut host, 60..80);
    let text = manifest(&bundled(&host));
    assert!(
        text.contains("\"start\": {\"kind\": \"save\", \"save\": \"SaveData01.sav\""),
        "{text}"
    );
    assert!(
        text.contains("\"previous_start\": {\"kind\": \"new_game\""),
        "{text}"
    );
    assert!(text.contains("\"complete\": true"), "{text}");
}

#[test]
fn a_late_switch_on_and_a_restored_state_leave_the_start_unknown() {
    let saves = MemorySaves::new();
    let mut host = saving_game(&saves);
    run(&mut host, 0..5);
    host.set_developer_recording_enabled(true);
    run(&mut host, 5..10);
    let text = manifest(&bundled(&host));
    assert!(
        text.contains("\"start\": {\"kind\": \"unknown\"}"),
        "{text}"
    );
    assert_eq!(zip_file(&bundled(&host), BUNDLE_START_STATE), None);
    // A return to the title makes the start known again.
    host.return_to_title();
    run(&mut host, 10..12);
    assert!(manifest(&bundled(&host)).contains("\"kind\": \"new_game\""));
    let state = host.capture_state_bytes();
    host.restore_state_bytes(&state).unwrap();
    assert!(manifest(&bundled(&host)).contains("\"kind\": \"unknown\""));
}

#[test]
fn going_back_to_a_moment_starts_the_recording_again_from_it() {
    let files = crate::engine::moments::tests::Files::default();
    let mut host = crate::engine::savestate::tests::busy_game();
    host.set_developer_recording_enabled(true);
    for _ in 0..5 {
        host.step();
    }
    let taken = host.capture_moment(1).unwrap().encode();
    let name = crate::moments::add(&files, 1, crate::moments::MomentKind::Player, &taken).unwrap();
    for _ in 0..5 {
        host.step();
    }
    host.go_back_to_moment(&files, &name, 2, false).unwrap();
    host.step();
    let text = manifest(&bundled(&host));
    assert!(
        text.contains("\"start\": {\"kind\": \"moment\", \"save\": null, \"tick\": 5"),
        "{text}"
    );
}

#[test]
fn a_load_on_the_title_after_a_return_keeps_the_start_before_it() {
    let saves = MemorySaves::new();
    let mut host = saved_game(&saves);
    host.soft_reset();
    run(&mut host, 40..50);
    poke(&mut host, 20);
    run(&mut host, 50..70);
    let bundle = bundled(&host);
    let text = manifest(&bundle);
    assert!(text.contains("\"start\": {\"kind\": \"save\""), "{text}");
    // The new game of the first tick and the title it went back to, as one.
    assert!(
        text.contains("\"previous_start\": {\"kind\": \"new_game\", \"save\": null, \"tick\": 0, \"ticks\": 51"),
        "{text}"
    );
    let earlier = extract_start_from_bundle(&bundle, true).unwrap();
    assert!(
        earlier
            .input
            .unwrap()
            .contains("{\"tick\": 40, \"action\": \"f12\"}")
    );
}

#[test]
fn past_the_limit_the_save_stays_and_the_input_goes() {
    let saves = MemorySaves::new();
    let mut host = saved_game(&saves);
    poke(&mut host, 20);
    run(&mut host, 40..45);
    host.limit_start_recording(10, START_RECORDING_MAX_BYTES);
    run(&mut host, 45..70);
    let bundle = bundled(&host);
    let text = manifest(&bundle);
    assert!(text.contains("\"complete\": false}"), "{text}");
    assert!(text.contains("\"previous_start\": null"), "{text}");
    assert!(zip_file(&bundle, "start/Save/SaveData01.sav").is_some());
    assert!(zip_file(&bundle, BUNDLE_START_STATE).is_some());
    assert_eq!(zip_file(&bundle, BUNDLE_START_INPUT), None);
    assert_eq!(zip_file(&bundle, BUNDLE_START_MOUSE), None);

    // The memory limit does the same, and the next load starts afresh.
    host.limit_start_recording(u64::MAX, 1);
    poke(&mut host, 20);
    run(&mut host, 70..80);
    assert!(manifest(&bundled(&host)).contains("\"complete\": false"));
}

#[test]
fn a_bundle_without_a_start_still_opens() {
    // As the bundles of 0.1.0 are: no `start` entries at all.
    let host = busy_game();
    let bundle = host.build_bug_bundle_at("r", &[], "v", 0).unwrap();
    assert!(extract_state_from_bundle(&bundle, false).is_ok());
    assert!(extract_start_from_bundle(&bundle, false).is_err());
    assert!(extract_start_from_bundle(&bundle, true).is_err());
}

#[test]
fn the_new_entries_name_no_folder_of_the_player() {
    let saves = MemorySaves::new();
    let mut host = saved_game(&saves);
    poke(&mut host, 20);
    run(&mut host, 40..60);
    let bundle = bundled(&host);
    for entry in read_zip_directory(&bundle).unwrap() {
        let name = entry.name;
        assert!(
            !name.contains([':', '\\']) && !name.starts_with('/'),
            "{name}"
        );
    }
    let start = zip_file(&bundle, BUNDLE_START_INPUT).unwrap();
    let text = String::from_utf8_lossy(&start).into_owned() + &manifest(&bundle);
    assert!(!text.contains("Users") && !text.contains(":\\"), "{text}");
}

#[test]
fn a_switch_off_forgets_the_starts_and_asks_for_no_copy() {
    let saves = MemorySaves::new();
    let mut host = saved_game(&saves);
    assert!(host.events.world.load_copy.wanted);
    host.set_developer_recording_enabled(false);
    assert!(!host.events.world.load_copy.wanted);
    poke(&mut host, 20);
    run(&mut host, 40..60);
    assert_eq!(host.events.world.load_copy.files, None);
    assert!(manifest(&bundled(&host)).contains("\"start\": {\"kind\": \"unknown\"}"));
}

#[test]
fn an_action_reads_back_as_it_was_written() {
    use crate::text_entry::EntryKey;
    let mut host = busy_game();
    host.set_developer_recording_enabled(true);
    run(&mut host, 0..2);
    let text = EntryKey::Text("a \"b\"".to_owned());
    host.record_action(StartAction::Text(text.clone()));
    host.record_action(StartAction::Choice(2));
    let start = extract_start_from_bundle(&bundled(&host), false).unwrap();
    let input = start.input.unwrap();
    assert!(
        input.contains("\"key\": \"text\", \"text\": \"a \\\"b\\\"\""),
        "{input}"
    );
    assert_eq!(
        StartAction::from_fields("text", Some("text"), Some("a \"b\""), None),
        Some(StartAction::Text(text))
    );
    assert_eq!(
        StartAction::from_fields("choice", None, None, Some(2)),
        Some(StartAction::Choice(2))
    );
    assert_eq!(StartAction::from_fields("later", None, None, None), None);
}
