//! `EASYWolf` host experiment: a tap on a script screen finds, by probing a copy of the game, the
//! key presses that bring the screen's cursor to the tapped point. Runs on the v3.691 Sample
//! Game's start menu (common event 127: six text pictures at `(40, 11 + 12 * row)` and a cursor
//! bar, a window picture, that stands on the selected row); skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::{InputSnapshot, MapCollision, PictureSource};
use wolf_host::{
    AssetLoader, EngineHost, ProbeBudget, ProbeFailure, ProbeResult, Swipe, Tap, open_dir_files,
    probe_tap_path,
};

const MAP_A: u32 = 1;
/// The common event of the start menu and the common-self variable of its cursor row.
const START_MENU: u32 = 127;
const MENU_CURSOR: usize = 21;
/// The start menu's rows are at `(40, FIRST_ROW_Y + ROW_HEIGHT * row)` (the Sample's data).
const FIRST_ROW_Y: i32 = 11;
const ROW_HEIGHT: i32 = 12;
const ROWS: i32 = 6;
/// The cursor bar's picture id in the Sample's data.
const CURSOR_BAR: i32 = 10002;
/// The first label of the system settings screen and its value text (the Sample's data).
const SETTINGS_FIRST_VALUE: i32 = 12050;

fn sample() -> Option<EngineHost> {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v3691_en/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    // What the touch front ends do, and the experiment.
    host.tap_assist = true;
    host.touch_navigation = true;
    host.probe_taps = true;
    Some(host)
}

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// A key held for `held` ticks, then the screen left to settle.
fn press(host: &mut EngineHost, key: InputSnapshot, held: usize) {
    host.input = key;
    run(host, held);
    host.input = InputSnapshot::NONE;
    run(host, 40);
}

const DOWN: InputSnapshot = InputSnapshot {
    down: true,
    ..InputSnapshot::NONE
};
const CONFIRM: InputSnapshot = InputSnapshot {
    action: true,
    ..InputSnapshot::NONE
};
const CANCEL: InputSnapshot = InputSnapshot {
    cancel: true,
    ..InputSnapshot::NONE
};

fn in_the_start_menu() -> Option<EngineHost> {
    let mut host = sample()?;
    host.transfer(MAP_A, 15, 8).expect("SampleMapA");
    run(&mut host, 30);
    press(&mut host, CANCEL, 2);
    assert!(host.script_ui_active(), "the start menu");
    Some(host)
}

fn cursor(host: &EngineHost) -> i32 {
    host.events.world.common_selves.int(START_MENU, MENU_CURSOR)
}

fn row_centre(row: i32) -> (i32, i32) {
    (40, FIRST_ROW_Y + ROW_HEIGHT * row)
}

fn bar(host: &EngineHost) -> (i32, i32) {
    let look = host.events.world.pictures.get(CURSOR_BAR).unwrap().target();
    (look.x, look.y)
}

/// What the screen is: the running common event, whether a message shows, the pictures with their
/// texts and where they end up.
type Signature = (Option<u32>, bool, Vec<(i32, i32, i32, String)>);

fn signature(host: &EngineHost) -> Signature {
    let pictures = host
        .events
        .world
        .pictures
        .iter()
        .map(|(id, picture)| {
            let look = picture.target();
            let text = match &picture.source {
                PictureSource::Text(text) => text.plain(),
                _ => String::new(),
            };
            (id, look.x, look.y, text)
        })
        .collect();
    (
        host.events.interpreter.root_common_event(),
        host.events.shown_message().is_some(),
        pictures,
    )
}

/// The screen a plain player gets: `row` Down presses, then Confirm.
fn by_keys(row: i32) -> EngineHost {
    let mut host = in_the_start_menu().expect("the Sample");
    for _ in 0..row {
        press(&mut host, DOWN, 2);
    }
    assert_eq!(cursor(&host), row);
    press(&mut host, CONFIRM, 2);
    run(&mut host, 40);
    host
}

#[test]
fn a_tap_on_each_start_menu_entry_moves_the_cursor_there_and_opens_it() {
    for row in 0..ROWS {
        let Some(mut host) = in_the_start_menu() else {
            return;
        };
        let before = (host.events.clone(), host.player.clone());
        assert!(host.assist_tap(Tap::One(row_centre(row))), "row {row}");
        assert!(
            host.events == before.0 && host.player == before.1,
            "row {row}: the probe changed the game"
        );
        assert_eq!(host.probe_log().runs, 1);
        let ticks = (0..400).take_while(|_| host.is_probe_replaying()).count();
        for _ in 0..ticks {
            host.step();
        }
        assert!(!host.is_probe_replaying(), "row {row} was pressed in time");
        assert_eq!(cursor(&host), row, "the real cursor is on the row");
        assert_eq!(bar(&host), row_centre(row));
        run(&mut host, 60);
        let reference = by_keys(row);
        assert_eq!(signature(&host), signature(&reference), "row {row} opened");
        if row == 0 {
            assert!(
                host.events.shown_message().is_some(),
                "Talk shows a message"
            );
        }
    }
}

#[test]
fn with_the_option_off_a_tap_is_a_plain_confirm_and_nothing_is_probed() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    host.probe_taps = false;
    assert!(host.assist_tap(Tap::One(row_centre(4))));
    run(&mut host, 60);
    assert_eq!(host.probe_log().runs, 0);
    assert!(!host.is_probe_replaying());
    assert_eq!(cursor(&host), 0, "the tap did not move the cursor");
    // The first entry's Confirm: its message.
    assert!(host.events.shown_message().is_some());
}

#[test]
fn the_keys_the_probe_found_give_the_cursor_it_predicted_when_replayed() {
    let Some(host) = in_the_start_menu() else {
        return;
    };
    let world = MapCollision::new(&host.map, &host.tileset);
    let result = probe_tap_path(
        &host.events,
        &host.player,
        &host.map.events,
        &world,
        row_centre(4),
        ProbeBudget::default(),
    );
    let ProbeResult::Found { keys, cursor, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(cursor.picture, CURSOR_BAR);
    assert_eq!(cursor.at, row_centre(4));
    // Replayed as the host presses them: one tick of the key, the screen left to settle.
    let mut real = host;
    for key in keys {
        let input = match key {
            Swipe::Up => InputSnapshot {
                up: true,
                ..InputSnapshot::NONE
            },
            Swipe::Down => DOWN,
            Swipe::Left => InputSnapshot {
                left: true,
                ..InputSnapshot::NONE
            },
            Swipe::Right => InputSnapshot {
                right: true,
                ..InputSnapshot::NONE
            },
        };
        press(&mut real, input, 1);
    }
    assert_eq!(bar(&real), cursor.at);
}

#[test]
fn a_second_tap_while_the_path_is_pressed_is_ignored_and_a_two_finger_tap_cancels_it() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    assert!(host.assist_tap(Tap::One(row_centre(4))));
    assert!(host.is_probe_replaying());
    run(&mut host, 2);
    assert!(host.assist_tap(Tap::One(row_centre(2))));
    assert_eq!(host.probe_log().runs, 1, "no second probe");
    assert!(host.assist_tap(Tap::Two));
    assert!(!host.is_probe_replaying());
    run(&mut host, 60);
    // The Cancel closed the menu (the first press may have moved it).
    assert!(
        !host.script_ui_active() || host.events.interpreter.root_common_event() != Some(START_MENU)
    );
}

#[test]
fn the_system_settings_screen_fails_with_a_reason_and_the_tap_still_confirms() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    for _ in 0..4 {
        press(&mut host, DOWN, 2);
    }
    press(&mut host, CONFIRM, 2);
    run(&mut host, 40);
    assert!(host.script_ui_active(), "the settings screen");
    let before = signature(&host);
    let text_of = |host: &EngineHost| match &host.events.world.pictures.get(SETTINGS_FIRST_VALUE) {
        Some(picture) => match &picture.source {
            PictureSource::Text(text) => text.plain(),
            _ => String::new(),
        },
        None => String::new(),
    };
    let first_value = text_of(&host);
    assert!(host.assist_tap(Tap::One((100, 40))));
    let record = host.probe_log().last.clone().expect("a probe ran");
    let ProbeResult::NotFound { reason, .. } = record.result else {
        panic!("{:?}", record.result)
    };
    assert!(
        matches!(
            reason,
            ProbeFailure::NoCursor
                | ProbeFailure::FadingCursor
                | ProbeFailure::AmbiguousCursor { .. }
        ),
        "{reason}"
    );
    assert!(!host.is_probe_replaying());
    run(&mut host, 30);
    // The plain Confirm toggled the first setting's value.
    assert!(host.script_ui_active());
    assert_ne!(text_of(&host), first_value);
    assert_ne!(signature(&host), before);
}
