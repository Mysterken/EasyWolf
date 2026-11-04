//! `EASYWolf` host option: on a script screen a tap selects the item under the finger and a tap on
//! the selected item confirms; a drag moves the selection with the finger; a tap the probe cannot
//! resolve does nothing. The fingers go through the real `PointerInput`, as a front end feeds them,
//! and the screens are the v3.691 Sample Game's (the start menu, the item list, the save slots, the
//! system settings and the shop), read by probing copies of the game; skipped without `.targets/`.
//!
//! The shop is reached the way the measurement example reaches it: a synthetic main event of calls
//! to its common events (draw, select, stock), because the Sample's maps call none. The screens are
//! the game's own; the way in is not.

use std::path::PathBuf;
use std::time::Duration;

use pretty_assertions::assert_eq;
use wolf_core::database::{DbAddress, DbCell};
use wolf_core::{DbKind, InputSnapshot, MapCollision, PictureSource};
use wolf_host::{
    AssetLoader, EngineHost, Explored, Explorer, MappedPoint, POINTER_LEFT, PointerInput,
    ProbeBudget, ProbeCursor, ProbeFailure, ProbeResult, REPLAY_TICKS_PER_STEP, Swipe, Tap,
    open_dir_files, probe_tap_path,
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
/// The system settings screen's value texts (the Sample's data).
const SETTINGS_VALUES: std::ops::Range<i32> = 12050..12060;
/// The shop's merchandise: common events 33, 34 (twice) and 35.
const SHOP: &str = "33;34,1,1,2,3;34,2,1,2,3;35,3";

fn sample() -> Option<EngineHost> {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v3691_en/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    // What the touch front ends do.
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

fn key(held: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
    let mut input = InputSnapshot::NONE;
    held(&mut input);
    input
}

/// A key held for two ticks, then the screen left to settle.
fn press(host: &mut EngineHost, input: InputSnapshot) {
    host.input = input;
    run(host, 2);
    host.input = InputSnapshot::NONE;
    run(host, 40);
}

fn press_swipe(host: &mut EngineHost, swipe: Swipe) {
    press(
        host,
        key(|input| match swipe {
            Swipe::Up => input.up = true,
            Swipe::Down => input.down = true,
            Swipe::Left => input.left = true,
            Swipe::Right => input.right = true,
        }),
    );
}

/// Plays `keys` (U, D, C for Confirm, X for Cancel; one press each).
fn play(host: &mut EngineHost, keys: &str) {
    for letter in keys.chars() {
        match letter {
            'U' => press_swipe(host, Swipe::Up),
            'D' => press_swipe(host, Swipe::Down),
            'C' => press(host, key(|input| input.action = true)),
            _ => press(host, key(|input| input.cancel = true)),
        }
    }
}

/// Sets one cell of the Sample's variable database: type, row, field (indices of its data).
fn set_cell(host: &mut EngineHost, type_index: i32, row: i32, field: i32, value: i32) {
    let address = DbAddress {
        type_name: None,
        type_index,
        data_name: None,
        data_index: row,
        field_name: None,
        field_index: field,
    };
    host.events
        .world
        .databases
        .set(DbKind::Variable, &address, DbCell::Int(value));
}

/// Items, weapons and armor in the party and a stronger first ally, through the cells the game reads
/// (the variable database's "Owned Items" / "Owned Weapons" / "Owned Armors", types 7, 8 and 9, and
/// the first ally's "Level", field 4 of type 0).
fn stock_the_party(host: &mut EngineHost) {
    for row in 0..6 {
        set_cell(host, 7, row, 0, 3);
    }
    for row in 1..5 {
        set_cell(host, 8, row, 0, 1);
    }
    set_cell(host, 9, 0, 0, 1);
    set_cell(host, 0, 0, 4, 30);
}

fn on_the_map() -> Option<EngineHost> {
    let mut host = sample()?;
    stock_the_party(&mut host);
    host.transfer(MAP_A, 15, 8).expect("the first map");
    run(&mut host, 30);
    Some(host)
}

fn in_the_start_menu() -> Option<EngineHost> {
    let mut host = on_the_map()?;
    play(&mut host, "X");
    assert!(host.script_ui_active(), "the start menu");
    Some(host)
}

/// The start menu, then `keys`.
fn after_keys(keys: &str) -> Option<EngineHost> {
    let mut host = in_the_start_menu()?;
    play(&mut host, keys);
    assert!(host.script_ui_active(), "a script screen after {keys}");
    Some(host)
}

/// A main event of calls to the common events `script` lists ("33;34,1,1,2;35,3": a common event id
/// and its number arguments, calls separated by `;`), started on `host`, which is on the first map.
fn after_script(mut host: EngineHost, script: &str) -> EngineHost {
    let commands: Vec<wolf_parsers::EventCommand> = script
        .split(';')
        .map(|call| {
            let numbers: Vec<i32> = call
                .split(',')
                .map(|n| n.parse().expect("a number"))
                .collect();
            let mut int_args = vec![
                500_000 + numbers[0],
                i32::try_from(numbers.len() - 1).unwrap(),
            ];
            int_args.extend(&numbers[1..]);
            wolf_parsers::EventCommand {
                command_type: 210,
                int_args,
                branch_depth: 0,
                str_args: Vec::new(),
                route: None,
            }
        })
        .collect();
    let scope = wolf_core::EventScope {
        map_id: MAP_A,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &commands);
    run(&mut host, 90);
    assert!(host.script_ui_active(), "the shop");
    host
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

/// The screen and the item its cursor stands on: a selection that is a row's effects, not its place,
/// is no part of the pictures' targets.
fn view(host: &EngineHost) -> (Signature, ProbeCursor) {
    (signature(host), selected(host))
}

/// The screen's whole map as the probe finds it, by a probe of its own.
fn explore(host: &EngineHost) -> Explorer {
    let world = MapCollision::new(&host.map, &host.tileset);
    let mut explorer = Explorer::start(
        &host.events,
        &host.player,
        &host.map.events,
        &world,
        None,
        ProbeBudget::for_map(),
    )
    .expect("a cursor");
    assert_eq!(
        explorer.step(&host.map.events, &world, u32::MAX),
        Explored::Complete
    );
    explorer
}

/// Where the cursor of the real game stands, read the way a probe reads it.
fn selected(host: &EngineHost) -> ProbeCursor {
    explore(host).first_seat().cursor
}

/// Every cursor position of the screen: the middle of its hit rectangle and the position.
fn items(host: &EngineHost) -> Vec<((i32, i32), ProbeCursor)> {
    let explorer = explore(host);
    (0..explorer.positions())
        .map(|index| {
            let seat = explorer.seat(index);
            (seat.rect.middle(), seat.cursor)
        })
        .collect()
}

/// The same items from the top of the screen to the bottom, then left to right.
fn items_by_row(host: &EngineHost) -> Vec<((i32, i32), ProbeCursor)> {
    let mut all = items(host);
    all.sort_by_key(|((x, y), _)| (*y, *x));
    all
}

/// Fingers as a front end feeds them to the host.
struct Hand {
    pointer: PointerInput,
    /// Whether the host ever said a move or a lift pressed or started something.
    acted: bool,
}

impl Hand {
    fn new() -> Self {
        let mut pointer = PointerInput::new();
        // 3 window pixels to the millimetre and a view the size of the game: a swipe step of 8 mm
        // is 24 game pixels.
        pointer.set_pixels_per_mm(3.0);
        Self {
            pointer,
            acted: false,
        }
    }

    fn at((x, y): (i32, i32)) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    /// Ticks, with the pointer's mouse as the front ends hand it over.
    fn tick(&mut self, host: &mut EngineHost, count: usize) {
        for _ in 0..count {
            host.input.mouse = self.pointer.mouse();
            host.step();
            self.pointer.end_frame();
        }
    }

    fn touch_start(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.pointer.touch_start(1, Self::at(at));
        self.tick(host, 1);
    }

    fn touch_move(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.pointer.touch_move(1, Self::at(at));
        self.acted |= host.assist_drag(&mut self.pointer);
        self.tick(host, 1);
    }

    fn touch_end(&mut self, host: &mut EngineHost) {
        self.pointer.touch_end(1);
        self.acted |= host.assist_drag(&mut self.pointer);
        if let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        self.tick(host, 1);
    }

    /// The mouse moves over the game with no button down: one move, one `assist_drag`, one tick.
    fn mouse_move(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.pointer.cursor(Self::at(at));
        self.acted |= host.assist_drag(&mut self.pointer);
        self.tick(host, 1);
    }

    /// The mouse presses or releases its left button at `at`; a release is handed to the host as
    /// the tap it made, if any.
    fn mouse_left(&mut self, host: &mut EngineHost, pressed: bool, at: (i32, i32)) {
        self.pointer.button(POINTER_LEFT, pressed, Self::at(at));
        self.acted |= host.assist_drag(&mut self.pointer);
        if !pressed && let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        self.tick(host, 1);
    }

    /// The mouse clicks at `at` (the pointer is already there).
    fn mouse_click(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.mouse_left(host, true, at);
        self.mouse_left(host, false, at);
        self.settle(host);
    }

    /// The finger lands and lifts at once. Nothing is waited for: see [`Self::settle`].
    fn touch_tap(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.touch_start(host, at);
        self.pointer.advance(Duration::from_millis(60));
        self.touch_end(host);
    }

    /// Ticks until the presses of a path are made and the screen is still.
    fn settle(&mut self, host: &mut EngineHost) {
        let mut guard = 0;
        while host.is_probe_replaying() && guard < 600 {
            self.tick(host, 1);
            guard += 1;
        }
        assert!(!host.is_probe_replaying(), "the path was pressed in time");
        self.tick(host, 40);
    }

    fn tap(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.touch_tap(host, at);
        self.settle(host);
    }

    /// A finger down at `from`, dragged to each of `via` in steps of 6 pixels with a dwell on each,
    /// and lifted.
    fn drag(&mut self, host: &mut EngineHost, from: (i32, i32), via: &[(i32, i32)]) {
        self.touch_start(host, from);
        let mut at = from;
        for &to in via {
            while at != to {
                at.0 += (to.0 - at.0).clamp(-6, 6);
                at.1 += (to.1 - at.1).clamp(-6, 6);
                self.touch_move(host, at);
            }
            // The presses are made at the game's pace: the finger waits for them.
            self.tick(host, 80);
        }
        self.touch_end(host);
        self.settle(host);
    }
}

#[test]
fn a_tap_on_another_start_menu_entry_moves_the_cursor_there_and_does_not_open_it() {
    // Row 0 holds the cursor: a tap there is the second tap, which opens it.
    for row in 1..ROWS {
        let Some(mut host) = in_the_start_menu() else {
            return;
        };
        let game = (host.events.clone(), host.player.clone());
        assert!(host.assist_tap(Tap::One(row_centre(row))), "row {row}");
        assert!(
            host.events == game.0 && host.player == game.1,
            "row {row}: the probe changed the game"
        );
        let mut hand = Hand::new();
        hand.settle(&mut host);
        assert_eq!(cursor(&host), row, "the real cursor is on the row");
        assert_eq!(bar(&host), row_centre(row));
        // Selected, not opened.
        assert!(host.script_ui_active(), "row {row}");
        assert_eq!(
            host.events.interpreter.root_common_event(),
            Some(START_MENU),
            "row {row} is not opened"
        );
        assert!(host.events.shown_message().is_none(), "row {row}");
    }
}

#[test]
fn hovering_the_mouse_over_a_start_menu_row_moves_the_cursor_there_without_opening_it() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    // The first move builds the screen's map; the cursor follows once it is ready.
    for row in [3, 5, 2] {
        hand.mouse_move(&mut host, row_centre(row));
        hand.settle(&mut host);
        assert_eq!(cursor(&host), row, "the hovered row");
        assert_eq!(bar(&host), row_centre(row));
        assert!(host.script_ui_active(), "row {row}");
        assert_eq!(
            host.events.interpreter.root_common_event(),
            Some(START_MENU),
            "row {row} is not opened"
        );
        assert!(host.events.shown_message().is_none(), "row {row}");
    }
}

#[test]
fn hovering_outside_the_start_menu_rows_presses_nothing() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.mouse_move(&mut host, row_centre(1));
    hand.settle(&mut host);
    assert_eq!(cursor(&host), 1);
    let below = FIRST_ROW_Y + ROW_HEIGHT * ROWS + 3 * STEP;
    for frame in 0..120 {
        hand.mouse_move(&mut host, (40, below + frame % 30));
    }
    hand.settle(&mut host);
    assert_eq!(cursor(&host), 1, "stepping by distance is a drag's");
}

#[test]
fn clicking_the_hovered_start_menu_row_opens_it_on_the_first_click() {
    for row in [0, 3] {
        let Some(mut host) = in_the_start_menu() else {
            return;
        };
        let mut hand = Hand::new();
        hand.mouse_move(&mut host, row_centre(row));
        hand.settle(&mut host);
        assert_eq!(cursor(&host), row);
        hand.mouse_click(&mut host, row_centre(row));
        run(&mut host, 60);
        // The screen a plain player gets: `row` Down presses, then Confirm.
        let mut reference = in_the_start_menu().expect("the Sample");
        play(&mut reference, &"D".repeat(usize::try_from(row).unwrap()));
        play(&mut reference, "C");
        run(&mut reference, 60);
        assert_eq!(signature(&host), signature(&reference), "row {row} opened");
    }
}

#[test]
fn a_mouse_dragged_over_the_start_menu_rows_selects_them_like_a_finger_and_lifting_leaves_it() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.mouse_move(&mut host, row_centre(0));
    hand.mouse_left(&mut host, true, row_centre(0));
    let mut at = row_centre(0);
    while at != row_centre(3) {
        at.1 += (row_centre(3).1 - at.1).clamp(-6, 6);
        hand.mouse_move(&mut host, at);
    }
    hand.tick(&mut host, 80);
    hand.mouse_left(&mut host, false, at);
    hand.settle(&mut host);
    assert_eq!(cursor(&host), 3, "the row under the mouse when it lifted");
    assert_eq!(
        host.events.interpreter.root_common_event(),
        Some(START_MENU),
        "lifting confirmed nothing"
    );
    assert!(host.events.shown_message().is_none());
}

#[test]
fn a_second_tap_on_the_selected_start_menu_entry_opens_it() {
    for row in [0, 4] {
        let Some(mut host) = in_the_start_menu() else {
            return;
        };
        let mut hand = Hand::new();
        hand.tap(&mut host, row_centre(row));
        assert_eq!(cursor(&host), row);
        hand.tap(&mut host, row_centre(row));
        run(&mut host, 60);
        // The screen a plain player gets: `row` Down presses, then Confirm.
        let mut reference = in_the_start_menu().expect("the Sample");
        play(&mut reference, &"D".repeat(usize::try_from(row).unwrap()));
        play(&mut reference, "C");
        run(&mut reference, 60);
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
fn a_tap_far_from_every_row_does_nothing_and_says_why() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    let before = signature(&host);
    hand.tap(&mut host, (300, 200));
    assert_eq!(signature(&host), before);
    assert_eq!(cursor(&host), 0);
    assert_eq!(host.take_haptics(), 0, "no tick for a tap that did nothing");
    let record = host.probe_log().last.clone().expect("probed");
    let ProbeResult::NotFound { reason, .. } = record.result else {
        panic!("a tap outside the rows is not found: {:?}", record.result)
    };
    assert!(
        matches!(reason, ProbeFailure::Unreachable { .. }),
        "{reason}"
    );
}

#[test]
fn with_the_option_off_a_tap_is_a_plain_confirm_and_nothing_is_probed() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    host.probe_taps = false;
    let mut hand = Hand::new();
    hand.tap(&mut host, row_centre(4));
    assert_eq!(host.probe_log().runs, 0);
    assert_eq!(cursor(&host), 0, "the tap did not move the cursor");
    // The first entry's Confirm: its message.
    assert!(host.events.shown_message().is_some());
    assert_eq!(host.take_haptics(), 0, "a Confirm is no tick");
}

#[test]
fn a_tap_that_moves_the_cursor_is_one_haptic_tick_and_a_confirm_is_none() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    assert_eq!(host.take_haptics(), 0);
    hand.tap(&mut host, row_centre(3));
    assert_eq!(
        host.take_haptics(),
        1,
        "one tick for the path, not one per key"
    );
    hand.tap(&mut host, row_centre(3));
    assert_eq!(host.take_haptics(), 0, "the second tap confirms: no tick");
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
    let mut real = host;
    for swipe in keys {
        press_swipe(&mut real, swipe);
    }
    assert_eq!(bar(&real), cursor.at);
}

#[test]
fn a_second_tap_while_the_path_is_pressed_is_ignored_and_a_two_finger_tap_cancels_it() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    // The pace of a held pad: a batch would finish the path before the second tap.
    host.replay_ticks_per_step = 1;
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
fn on_the_save_screen_a_tap_selects_a_slot_and_a_second_tap_confirms() {
    let Some(mut host) = after_keys("DDDDDC") else {
        return;
    };
    let slots = items_by_row(&host);
    assert_eq!(slots.len(), 4, "four save slots");
    let third = slots[2];
    assert_ne!(selected(&host), third.1, "the cursor starts elsewhere");
    let mut hand = Hand::new();
    let before = view(&host);
    let databases = host.events.world.databases.clone();
    hand.tap(&mut host, third.0);
    assert_eq!(selected(&host), third.1, "the slot under the finger");
    assert_eq!(host.take_haptics(), 1);
    // Selected, not confirmed: the screen is the one `DD` makes.
    let mut moved = after_keys("DDDDDC").expect("the Sample");
    play(&mut moved, "DD");
    assert_ne!(view(&moved), before);
    assert_eq!(view(&host), view(&moved));
    assert_eq!(host.events.world.databases, databases);
    // The second tap is the slot's Confirm.
    play(&mut moved, "C");
    hand.tap(&mut host, third.0);
    assert_eq!(signature(&host), signature(&moved));

    assert_eq!(host.take_haptics(), 0, "a Confirm is no tick");
}

#[test]
fn on_the_save_screen_a_drag_selects_the_slot_under_the_finger_and_lifting_leaves_it() {
    let Some(mut host) = after_keys("DDDDDC") else {
        return;
    };
    let slots = items_by_row(&host);
    let (first, second, third) = (slots[0], slots[1], slots[2]);
    let mut hand = Hand::new();
    let before = view(&host);
    hand.drag(&mut host, first.0, &[second.0, third.0]);
    assert_eq!(selected(&host), third.1, "the slot the finger lifted on");
    assert!(host.script_ui_active());
    assert_eq!(host.take_haptics(), 2, "a tick per node change");
    // Lifting confirmed nothing: the screen is the one three presses of Down make.
    let mut moved = after_keys("DDDDDC").expect("the Sample");
    play(&mut moved, "DD");
    assert_eq!(view(&host), view(&moved));
    assert_ne!(view(&host), before);
    // A drag back up selects the second slot.
    hand.drag(&mut host, third.0, &[second.0]);
    assert_eq!(selected(&host), second.1);
}

#[test]
fn on_the_item_list_a_tap_in_the_second_column_selects_and_a_second_tap_confirms() {
    let Some(mut host) = after_keys("DC") else {
        return;
    };
    let cells = items_by_row(&host);
    let first = selected(&host);
    let column = |cursor: ProbeCursor| cursor.at.0;
    let right = *cells
        .iter()
        .find(|(_, cell)| column(*cell) != column(first))
        .expect("a cell in the second column");
    let mut hand = Hand::new();
    let before = view(&host);
    hand.tap(&mut host, right.0);
    assert_eq!(selected(&host), right.1, "the cell under the finger");
    assert_ne!(view(&host), before);
    assert!(host.events.shown_message().is_none(), "selected, not used");
    // The screen a plain player gets: the keys to the cell, then Confirm.
    let selected_only = view(&host);
    let items_before = host.events.world.databases.clone();
    hand.tap(&mut host, right.0);
    assert_ne!(
        (signature(&host), host.events.world.databases.clone()),
        (selected_only.0, items_before),
        "the second tap confirmed"
    );
}

#[test]
fn in_the_shop_a_tap_selects_an_item_and_does_not_buy_it_and_the_second_tap_buys() {
    // Buy / Sell first, then the buy list.
    let build = || {
        let mut host = on_the_map()?;
        // Gold (variable database type 6, "Party", field 0) for the purchase.
        set_cell(&mut host, 6, 0, 0, 5000);
        let mut host = after_script(host, SHOP);
        play(&mut host, "C");
        Some(host)
    };
    let Some(mut host) = build() else {
        return;
    };
    let stock = items_by_row(&host);
    assert!(stock.len() >= 2, "a list of merchandise");
    let other = stock[1];
    assert_ne!(selected(&host), other.1);
    // The two screens a plain player gets: the cursor moved, and moved then confirmed.
    let mut moved = build().expect("the Sample");
    play(&mut moved, "D");
    assert_eq!(selected(&moved), other.1);
    let mut bought = build().expect("the Sample");
    play(&mut bought, "DC");
    assert_ne!(
        bought.events.world.databases, moved.events.world.databases,
        "Confirm on the item buys it"
    );
    let mut hand = Hand::new();
    hand.tap(&mut host, other.0);
    assert_eq!(selected(&host), other.1, "the item under the finger");
    // Moving the cursor writes the shop's own selection cells; buying more.
    assert_eq!(
        host.events.world.databases, moved.events.world.databases,
        "nothing bought"
    );
    assert_eq!(view(&host), view(&moved));
    hand.tap(&mut host, other.0);
    assert_eq!(
        host.events.world.databases, bought.events.world.databases,
        "the second tap bought it"
    );
    assert_eq!(signature(&host), signature(&bought));
}

#[test]
fn the_system_settings_are_left_alone_a_tap_does_nothing_and_a_swipe_still_moves() {
    let Some(mut host) = after_keys("DDDDC") else {
        return;
    };
    let values = |host: &EngineHost| -> Vec<(i32, String)> {
        SETTINGS_VALUES
            .filter_map(|id| {
                let picture = host.events.world.pictures.get(id)?;
                match &picture.source {
                    PictureSource::Text(text) => Some((id, text.plain())),
                    _ => None,
                }
            })
            .collect()
    };
    let before = (signature(&host), values(&host));
    let snapshot = host.events.clone();
    // A tap: the probe fails (Left / Right change a value here), nothing is pressed, not even
    // Confirm, and the game is exactly as it was.
    assert!(host.assist_tap(Tap::One((100, 40))));
    let record = host.probe_log().last.clone().expect("probed");
    let ProbeResult::NotFound { reason, .. } = record.result else {
        panic!("the settings screen is not read: {:?}", record.result)
    };
    assert_eq!(reason, ProbeFailure::ValueScreen);
    assert!(
        host.events == snapshot,
        "a failed probe leaves the real runner as it was"
    );
    let mut hand = Hand::new();
    hand.tick(&mut host, 60);
    assert_eq!((signature(&host), values(&host)), before);
    assert_eq!(host.take_haptics(), 0);
    // A drag is the stepped swipe: Up and Down only, so no value changes.
    hand.drag(&mut host, (100, 40), &[(100, 100)]);
    assert_eq!(
        host.take_haptics(),
        2,
        "a tick per swipe press: 60 pixels, 24 to a step"
    );
    assert_eq!(values(&host), before.1, "Left and Right were never pressed");
    assert_ne!(signature(&host), before.0, "the cursor moved");
    // The player's own horizontal swipe is the stepped swipe: one step (36 pixels, 24 to a step)
    // presses Right once, and the value under the cursor changes. Only the probe is kept from
    // Left and Right.
    let unchanged = values(&host);
    hand.drag(&mut host, (100, 100), &[(136, 100)]);
    assert_ne!(
        values(&host),
        unchanged,
        "a swipe to the right changes a value"
    );
}

#[test]
fn a_failed_probe_leaves_the_real_game_equal_to_a_snapshot_taken_before_it() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let before = (host.events.clone(), host.player.clone());
    assert!(host.assist_tap(Tap::One((300, 200))));
    assert!(host.events == before.0 && host.player == before.1);
    assert!(!host.is_probe_replaying());
}

#[test]
fn a_drag_on_another_screen_selects_by_that_screens_own_items() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.drag(&mut host, row_centre(0), &[row_centre(2)]);
    assert_eq!(cursor(&host), 2);
    // The item list opens over the menu: the map of the menu is not the list's.
    play(&mut host, "UC");
    assert!(host.script_ui_active());
    let cells = items_by_row(&host);
    let (first, last) = (cells[0], *cells.last().expect("cells"));
    hand.drag(&mut host, first.0, &[last.0]);
    assert_eq!(selected(&host), last.1);
}

// ---- B8a: a drag anywhere, and screens with nothing to choose --------------------------------

/// The start menu's rows hold x 5..75; this is far from them, in the part of the screen that has
/// no row.
const EMPTY_X: i32 = 200;
/// Game pixels to a swipe step on `Hand`'s pointer (3 window pixels to the millimetre, 8 mm).
const STEP: i32 = 24;

#[test]
fn a_drag_in_the_empty_part_of_the_start_menu_moves_the_cursor_a_row_per_step() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.drag(&mut host, (EMPTY_X, 100), &[(EMPTY_X, 100 + 3 * STEP)]);
    assert_eq!(cursor(&host), 3, "three steps down, three rows");
    assert_eq!(host.take_haptics(), 3, "a tick per press");
    assert_eq!(
        host.events.interpreter.root_common_event(),
        Some(START_MENU),
        "lifting confirmed nothing"
    );
    // And back up.
    hand.drag(&mut host, (EMPTY_X, 200), &[(EMPTY_X, 200 - 2 * STEP)]);
    assert_eq!(cursor(&host), 1);
}

#[test]
fn a_long_drag_up_and_down_in_the_empty_part_never_stops_following() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    let (top, bottom) = (10, 10 + 9 * STEP);
    hand.touch_start(&mut host, (EMPTY_X, top));
    let mut expected = 0;
    let mut presses = 0;
    for leg in 0..4 {
        let (from, to) = if leg % 2 == 0 {
            (top, bottom)
        } else {
            (bottom, top)
        };
        let mut at = from;
        while at != to {
            at += (to - at).clamp(-6, 6);
            hand.touch_move(&mut host, (EMPTY_X, at));
        }
        hand.tick(&mut host, 80);
        presses += 9;
        expected = if leg % 2 == 0 {
            (expected + 9) % ROWS
        } else {
            (expected + ROWS * 2 - 9 % ROWS) % ROWS
        };
        assert_eq!(cursor(&host), expected, "leg {leg}: still following");
        assert_eq!(host.take_haptics(), 9, "leg {leg}");
    }
    assert_eq!(presses, 36, "18 presses in each direction");
    hand.touch_end(&mut host);
    hand.settle(&mut host);
    assert!(host.script_ui_active(), "lifting confirmed nothing");
}

#[test]
fn a_drag_that_crosses_the_rows_snaps_to_the_row_under_the_finger_and_steps_outside_them() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    // From well below the rows: three steps up outside them (the finger waits there for the
    // presses), then into the rows and on to the second one.
    let below = FIRST_ROW_Y + ROW_HEIGHT * ROWS + 3 * STEP;
    hand.touch_start(&mut host, (40, below));
    let mut at = below;
    while at > below - 3 * STEP {
        at -= 6;
        hand.touch_move(&mut host, (40, at));
    }
    hand.tick(&mut host, 80);
    assert_eq!(
        host.take_haptics(),
        3,
        "a press for each step outside the rows"
    );
    assert_eq!(
        cursor(&host),
        ROWS - 3,
        "three Up presses from the first row, round the wrap"
    );
    while at > row_centre(1).1 {
        at -= 6.min(at - row_centre(1).1);
        hand.touch_move(&mut host, (40, at));
    }
    hand.tick(&mut host, 80);
    hand.touch_end(&mut host);
    hand.settle(&mut host);
    assert_eq!(cursor(&host), 1, "the row under the finger when it lifted");
    assert_eq!(
        host.events.interpreter.root_common_event(),
        Some(START_MENU)
    );
    assert!(host.events.shown_message().is_none());
}

#[test]
fn a_drag_past_the_last_row_keeps_pressing_down() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    // The finger goes to the last row, then on down the screen.
    let last = row_centre(ROWS - 1);
    hand.touch_start(&mut host, (40, last.1 - 24));
    let mut at = last.1 - 24;
    while at < last.1 {
        at += 6.min(last.1 - at);
        hand.touch_move(&mut host, (40, at));
    }
    hand.tick(&mut host, 80);
    assert_eq!(cursor(&host), ROWS - 1, "snapped to the last row");
    host.take_haptics();
    let to = last.1 + 6 * STEP;
    while at < to {
        at += 6;
        hand.touch_move(&mut host, (40, at));
    }
    hand.tick(&mut host, 120);
    let presses = i32::try_from(host.take_haptics()).unwrap();
    assert!(presses >= 5, "the presses went on: {presses}");
    assert_eq!(cursor(&host), (ROWS - 1 + presses) % ROWS, "each was Down");
    hand.touch_end(&mut host);
    hand.settle(&mut host);
}

/// The Skills chooser ("Who will use ..."): one member, nothing for a cursor to move over.
fn in_the_chooser() -> Option<EngineHost> {
    after_keys("DDC")
}

#[test]
fn the_skills_chooser_has_nothing_to_choose_and_a_tap_anywhere_confirms() {
    for tap in [(10, 10), (160, 120), (300, 200)] {
        let Some(mut host) = in_the_chooser() else {
            return;
        };
        let mut hand = Hand::new();
        hand.tap(&mut host, tap);
        let record = host.probe_log().last.clone().expect("probed");
        let ProbeResult::NotFound { reason, .. } = record.result else {
            panic!("the chooser has no cursor: {:?}", record.result)
        };
        assert_eq!(reason, ProbeFailure::NothingToChoose, "{tap:?}");
        assert_eq!(host.take_haptics(), 0, "a Confirm is no tick");
        // The screen a plain player gets: Confirm.
        let mut reference = in_the_chooser().expect("the Sample");
        play(&mut reference, "C");
        run(&mut host, 60);
        run(&mut reference, 60);
        assert_eq!(signature(&host), signature(&reference), "{tap:?} confirmed");
        assert_ne!(
            signature(&host),
            signature(&in_the_chooser().expect("the Sample")),
            "{tap:?}: the next screen opened"
        );
    }
}

#[test]
fn on_the_skills_chooser_swipes_and_drags_press_nothing_and_give_no_tick() {
    let Some(mut host) = in_the_chooser() else {
        return;
    };
    let mut hand = Hand::new();
    let before = signature(&host);
    hand.drag(&mut host, (100, 40), &[(100, 160), (220, 160), (100, 40)]);
    assert!(!hand.acted, "the drag pressed or started nothing");
    assert_eq!(host.take_haptics(), 0, "no tick");
    assert_eq!(signature(&host), before);
    assert!(host.script_ui_active());
}

#[test]
fn a_two_finger_tap_cancels_the_skills_chooser() {
    let Some(mut host) = in_the_chooser() else {
        return;
    };
    assert!(host.assist_tap(Tap::Two));
    run(&mut host, 60);
    let mut reference = in_the_chooser().expect("the Sample");
    play(&mut reference, "X");
    run(&mut reference, 60);
    assert_eq!(signature(&host), signature(&reference));
    assert_eq!(cursor(&host), 2, "back on Skills in the start menu");
}

#[test]
fn a_screen_that_is_not_nothing_to_choose_still_does_nothing_for_a_tap() {
    // Settings (a value screen): the B7 rule stays. Its test above checks the Confirm is absent;
    // here the reason is not the new one.
    let Some(mut host) = after_keys("DDDDC") else {
        return;
    };
    assert!(host.assist_tap(Tap::One((100, 40))));
    let record = host.probe_log().last.clone().expect("probed");
    let ProbeResult::NotFound { reason, .. } = record.result else {
        panic!("{:?}", record.result)
    };
    assert_ne!(reason, ProbeFailure::NothingToChoose);
    // The start menu has a cursor: a far tap does nothing, it is not a Confirm.
    let Some(mut menu) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.tap(&mut menu, (300, 200));
    assert_eq!(
        menu.events.interpreter.root_common_event(),
        Some(START_MENU)
    );
    assert!(menu.events.shown_message().is_none());
}

// ---- B8b: the presses of a path run in a batch ------------------------------------------------

/// The start menu, with `ticks` ticks of the game allowed to one call of `step`.
fn start_menu(ticks: u32) -> Option<EngineHost> {
    let mut host = in_the_start_menu()?;
    host.replay_ticks_per_step = ticks;
    Some(host)
}

/// The row three presses of Up from the cursor (the menu wraps round).
const THREE_PRESSES: i32 = 3;

/// Taps `at` and calls `step` until the path is pressed: how many calls it took.
fn tap_and_step(host: &mut EngineHost, at: (i32, i32)) -> u32 {
    assert!(host.assist_tap(Tap::One(at)));
    let mut calls = 0;
    while host.is_probe_replaying() {
        host.step();
        calls += 1;
        assert!(calls < 600, "the path was pressed in time");
    }
    run(host, 40);
    calls
}

#[test]
fn a_path_is_pressed_in_one_call_when_it_fits_the_cap_and_over_several_when_it_does_not() {
    let at = row_centre(THREE_PRESSES);
    let mut slow = start_menu(1).expect("the Sample");
    let walked = tap_and_step(&mut slow, at);
    assert_eq!(cursor(&slow), THREE_PRESSES, "one tick a call lands too");
    assert!(walked > 6, "the walk took {walked} ticks");
    let mut fast = start_menu(REPLAY_TICKS_PER_STEP).expect("the Sample");
    let calls = tap_and_step(&mut fast, at);
    assert_eq!(cursor(&fast), THREE_PRESSES);
    assert_eq!(calls, walked.div_ceil(REPLAY_TICKS_PER_STEP));
    assert_eq!(calls, 1, "three presses fit one frame");
    assert_eq!(
        fast.take_haptics(),
        1,
        "one tick for the path, not one per press"
    );
    // A cap shorter than the path: it goes on in the next frames and ends right.
    let mut short = start_menu(4).expect("the Sample");
    let calls = tap_and_step(&mut short, at);
    assert_eq!(calls, walked.div_ceil(4));
    assert!(calls > 3, "{calls} calls at 4 ticks each");
    assert_eq!(cursor(&short), THREE_PRESSES);
    assert!(short.script_ui_active());
    assert!(short.events.shown_message().is_none(), "selected, not used");
    assert_eq!(short.take_haptics(), 1);
}

#[test]
fn the_game_sees_the_same_ticks_whether_a_path_is_batched_or_not() {
    let at = row_centre(THREE_PRESSES);
    let mut slow = start_menu(1).expect("the Sample");
    assert!(slow.assist_tap(Tap::One(at)));
    // The game after each tick of the unbatched replay, and ten more.
    let mut trace = std::collections::HashMap::new();
    trace.insert(slow.tick_count, (slow.events.clone(), slow.player.clone()));
    let mut after = 0;
    while after < 10 {
        slow.step();
        trace.insert(slow.tick_count, (slow.events.clone(), slow.player.clone()));
        if !slow.is_probe_replaying() {
            after += 1;
        }
    }
    // A batched host, whatever the cap, ends each call on a tick the other one passed, with the
    // same game: the same keys on the same ticks.
    for cap in [REPLAY_TICKS_PER_STEP, 7, 2] {
        let mut fast = start_menu(cap).expect("the Sample");
        assert!(fast.assist_tap(Tap::One(at)));
        let mut compared = 0;
        while fast.tick_count < slow.tick_count {
            fast.step();
            let (events, player) = trace.get(&fast.tick_count).expect("a tick of the walk");
            assert!(
                fast.events == *events && fast.player == *player,
                "cap {cap}, tick {}: the game differs",
                fast.tick_count
            );
            compared += 1;
        }
        assert!(compared >= 1, "{compared} calls compared");
        assert_eq!(cursor(&fast), THREE_PRESSES);
    }
}

#[test]
fn the_cursor_sound_is_requested_once_for_a_multi_row_replay() {
    let play = |ticks: u32| {
        let mut host = start_menu(ticks)?;
        let log = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(log.clone()));
        tap_and_step(&mut host, row_centre(THREE_PRESSES));
        Some(log.log().sounds)
    };
    let (Some(each), Some(once), Some(split)) = (play(1), play(REPLAY_TICKS_PER_STEP), play(4))
    else {
        return;
    };
    assert_eq!(each.len(), 3, "a sound per press unbatched");
    assert_eq!(once, each[..1], "one request, the first kept");
    assert_eq!(
        split, once,
        "one for the whole replay, though it took many calls"
    );
}

#[test]
fn a_cursor_that_lands_elsewhere_stops_the_presses_and_confirms_nothing() {
    let Some(mut host) = start_menu(3) else {
        return;
    };
    let screen = signature(&host).0;
    assert!(host.assist_tap(Tap::One(row_centre(THREE_PRESSES))));
    // After the first press something else moves the game's own cursor.
    let mut calls = 0;
    while cursor(&host) == 0 {
        host.step();
        calls += 1;
        assert!(calls < 100);
    }
    host.events
        .world
        .common_selves
        .get_mut(START_MENU)
        .set_int(MENU_CURSOR, 1);
    while host.is_probe_replaying() {
        host.step();
        calls += 1;
        assert!(calls < 600);
    }
    run(&mut host, 60);
    assert_eq!(host.probe_log().replays_diverged, 1, "the mismatch is told");
    let (stopped_at, view) = (cursor(&host), signature(&host));
    assert_ne!(
        stopped_at, THREE_PRESSES,
        "the game did not land where predicted"
    );
    // Nothing more is pressed, and nothing was confirmed.
    run(&mut host, 200);
    assert_eq!(cursor(&host), stopped_at);
    assert_eq!(signature(&host), view);
    assert_eq!(host.events.interpreter.root_common_event(), screen);
    assert!(host.events.shown_message().is_none());
    assert!(host.script_ui_active());
}

#[test]
fn a_batch_ends_when_the_screen_closes() {
    let Some(mut host) = start_menu(REPLAY_TICKS_PER_STEP) else {
        return;
    };
    assert!(host.assist_tap(Tap::One(row_centre(THREE_PRESSES))));
    // The event ends under the replay.
    host.events.interpreter = wolf_core::EventInterpreter::new();
    let before = host.tick_count;
    host.step();
    assert!(!host.is_probe_replaying(), "the replay is gone");
    assert!(
        host.tick_count - before <= 2,
        "the batch stopped at once: {} ticks",
        host.tick_count - before
    );
}
