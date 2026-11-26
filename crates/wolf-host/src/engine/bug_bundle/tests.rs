// crates/wolf-host/src/engine/bug_bundle/tests.rs
//! Synthetic (Tier 1) tests of Developer Mode's recording and of the bug bundle: what the ZIP
//! holds, and that its pre-state with the recorded input runs on to the bundle's state.

use pretty_assertions::assert_eq;

use super::*;
use crate::engine::savestate::tests::{busy_game, fingerprint, run};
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
            BUNDLE_MOUSE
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
