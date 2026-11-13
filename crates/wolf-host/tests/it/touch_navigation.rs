//! `EASYWolf` host option: touch navigation of script screens. While the main event waits for the
//! basic keys (a menu, a shop, a battle select), a drag is direction presses and a tap is Confirm;
//! a two-finger tap is Cancel. The fingers go through the real `PointerInput`, as a front end feeds
//! them. Runs on the v3.691 sample game, whose start menu is a common event (id 127) keeping its
//! cursor in the common-self variable 21; skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::InputSnapshot;
use wolf_host::{AssetLoader, EngineHost, MappedPoint, PointerInput, Tap, open_dir_files};

const MAP_A: u32 = 1;
/// The common event of the start menu and the common-self variable of its cursor row.
const START_MENU: u32 = 127;
const MENU_CURSOR: usize = 21;
/// The common event of the shared window the item screen is built on.
const SELECT_WINDOW: u32 = 65;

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
    Some(host)
}

fn on_map(x: i32, y: i32) -> Option<EngineHost> {
    let mut host = sample()?;
    host.transfer(MAP_A, x, y).expect("SampleMapA");
    run(&mut host, 30);
    Some(host)
}

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// The start menu, opened with the cancel key and settled.
fn in_the_start_menu() -> Option<EngineHost> {
    let mut host = on_map(15, 8)?;
    host.input = InputSnapshot {
        cancel: true,
        ..InputSnapshot::NONE
    };
    run(&mut host, 2);
    host.input = InputSnapshot::NONE;
    run(&mut host, 40);
    Some(host)
}

fn cursor(host: &EngineHost) -> i32 {
    host.events.world.common_selves.int(START_MENU, MENU_CURSOR)
}

/// True once the item screen's shared window has been set up.
fn item_screen_is_up(host: &EngineHost) -> bool {
    (0..60).any(|n| host.events.world.common_selves.int(SELECT_WINDOW, n) != 0)
}

/// Fingers as a front end feeds them to the host.
struct Hand {
    pointer: PointerInput,
}

impl Hand {
    fn new() -> Self {
        let mut pointer = PointerInput::new();
        // 3 window pixels to the millimetre and a view that is the game's own size: a swipe step
        // of 8 mm is 24 game pixels.
        pointer.set_pixels_per_mm(3.0);
        Self { pointer }
    }

    fn at(x: i32, y: i32) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    /// One tick, with the pointer's mouse as the front ends hand it over.
    fn tick(&mut self, host: &mut EngineHost, count: usize) {
        for _ in 0..count {
            host.input.mouse = self.pointer.mouse();
            host.step();
            self.pointer.end_frame();
        }
    }

    fn touch_start(&mut self, host: &mut EngineHost, id: u64, (x, y): (i32, i32)) {
        self.pointer.touch_start(id, Self::at(x, y));
        self.tick(host, 1);
    }

    fn touch_move(&mut self, host: &mut EngineHost, id: u64, (x, y): (i32, i32)) {
        self.pointer.touch_move(id, Self::at(x, y));
        host.assist_drag(&mut self.pointer);
        self.tick(host, 1);
    }

    fn touch_end(&mut self, host: &mut EngineHost, id: u64) {
        self.pointer.touch_end(id);
        if let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        self.tick(host, 1);
    }

    /// A finger down and up at once.
    fn tap(&mut self, host: &mut EngineHost, at: (i32, i32)) {
        self.touch_start(host, 1, at);
        self.pointer.advance(std::time::Duration::from_millis(60));
        self.touch_end(host, 1);
        self.tick(host, 8);
    }

    fn two_finger_tap(&mut self, host: &mut EngineHost) {
        self.touch_start(host, 1, (100, 100));
        self.touch_start(host, 2, (160, 100));
        self.pointer.advance(std::time::Duration::from_millis(60));
        self.pointer.touch_end(2);
        self.touch_end(host, 1);
        self.tick(host, 8);
    }

    /// A finger dragged down `px` game pixels a frame for `frames` frames, as a front end feeds
    /// it: a move, one `assist_drag`, the frame's time on the pointer, one tick; no dwell. The
    /// presses (haptic ticks) it made are returned, with the right clicks the game saw.
    fn drag_down_timed(&mut self, host: &mut EngineHost, px: i32, frames: i32) -> (u32, u32) {
        let (x, y) = (200, 60);
        self.pointer.touch_start(1, Self::at(x, y));
        let (mut presses, mut right_clicks) = (0, 0);
        for frame in 1..=frames {
            self.pointer.touch_move(1, Self::at(x, y + px * frame));
            host.assist_drag(&mut self.pointer);
            self.pointer
                .advance(std::time::Duration::from_micros(16_700));
            host.input.mouse = self.pointer.mouse();
            right_clicks += u32::from(host.input.mouse.right);
            host.step();
            self.pointer.end_frame();
            presses += host.take_haptics();
        }
        (presses, right_clicks)
    }

    /// A finger dragged `dy` pixels down in steps of 6.
    fn drag_down(&mut self, host: &mut EngineHost, dy: i32) {
        let (x, y) = (200, 100);
        self.touch_start(host, 1, (x, y));
        for moved in (6..=dy).step_by(6) {
            self.touch_move(host, 1, (x, y + moved));
        }
        self.touch_end(host, 1);
        self.tick(host, 8);
    }
}

#[test]
fn the_start_menu_is_a_script_screen_and_the_walking_map_is_not() {
    let Some(mut host) = on_map(15, 8) else {
        return;
    };
    assert!(!host.events.is_busy());
    assert!(
        !host.script_ui_active(),
        "the map: a parallel event polls the keys, the main event does not"
    );
    assert!(host.events.world.basic_key_reads.parallel.is_some());
    assert!(host.events.world.basic_key_reads.main.is_none());

    host.input = InputSnapshot {
        cancel: true,
        ..InputSnapshot::NONE
    };
    run(&mut host, 2);
    host.input = InputSnapshot::NONE;
    run(&mut host, 40);
    assert!(host.events.is_busy());
    assert_eq!(
        host.events.interpreter.root_common_event(),
        Some(START_MENU)
    );
    assert!(host.events.interpreter.is_waiting_for_key());
    assert!(host.script_ui_active());
}

#[test]
fn a_swipe_down_moves_the_menu_cursor_by_one_per_step() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    assert_eq!(cursor(&host), 0);
    // One step of drag (24 pixels) is one row.
    hand.drag_down(&mut host, 24);
    assert_eq!(cursor(&host), 1);
    // A long drag repeats: two and a half steps, two rows.
    hand.drag_down(&mut host, 60);
    assert_eq!(cursor(&host), 3);
    // Under a step is no press.
    hand.drag_down(&mut host, 18);
    assert_eq!(cursor(&host), 3);
    assert!(host.script_ui_active());
}

#[test]
fn a_tap_confirms_the_entry_and_a_two_finger_tap_goes_back() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    // The second entry opens the item screen.
    hand.drag_down(&mut host, 24);
    assert_eq!(cursor(&host), 1);
    assert!(!item_screen_is_up(&host));
    hand.tap(&mut host, (320, 240));
    run(&mut host, 40);
    assert!(item_screen_is_up(&host), "the tap opened the sub-menu");
    assert!(host.script_ui_active(), "which waits for the keys too");
    // Cancel closes the sub-menu: the start menu is still up.
    hand.two_finger_tap(&mut host);
    run(&mut host, 40);
    assert!(host.script_ui_active());
    assert_eq!(
        host.events.interpreter.root_common_event(),
        Some(START_MENU)
    );
    // A second Cancel closes the start menu: the map again.
    hand.two_finger_tap(&mut host);
    run(&mut host, 80);
    assert!(!host.events.is_busy(), "the menu closed");
    assert!(!host.script_ui_active());
}

#[test]
fn a_tap_that_confirms_starts_no_tap_walk() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.tap(&mut host, (40, 400));
    assert!(!host.is_tap_walking());
}

#[test]
fn a_confirming_tap_may_open_a_message_which_is_not_a_script_screen() {
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    // The first entry shows a message.
    hand.tap(&mut host, (320, 240));
    run(&mut host, 20);
    assert!(host.events.shown_message().is_some());
    assert!(!host.script_ui_active(), "the message window owns the tap");
    // The message rules (tap anywhere confirms) close it; the menu returns.
    // The Talk entry shows more than one message.
    for _ in 0..6 {
        if host.events.shown_message().is_none() {
            break;
        }
        assert!(host.assist_tap(Tap::One((10, 10))));
        run(&mut host, 30);
    }
    assert!(host.events.shown_message().is_none());
    run(&mut host, 60);
    assert!(host.script_ui_active());
}

#[test]
fn on_the_map_a_tap_still_walks_and_a_drag_presses_nothing() {
    let Some(mut host) = on_map(15, 8) else {
        return;
    };
    let mut hand = Hand::new();
    let start = (host.player.tile_x, host.player.tile_y, host.player.facing);
    // The finger lands as a press, which is a tap walk's start: it is off here to see the drag
    // alone.
    host.tap_to_walk = false;
    hand.drag_down(&mut host, 120);
    assert_eq!(
        (host.player.tile_x, host.player.tile_y, host.player.facing),
        start,
        "the drag moved nothing"
    );
    assert!(!host.is_tap_walking());
    host.tap_to_walk = true;

    // A tap on a tile two to the left of the hero.
    let tile = host.tile_size as i32;
    let camera = host.events.world.variables.camera;
    let target = (
        (15 - 2) * tile + tile / 2 - camera.0,
        8 * tile + tile / 2 - camera.1,
    );
    hand.touch_start(&mut host, 1, target);
    assert!(host.is_tap_walking(), "the tap walk starts as before");
    hand.touch_end(&mut host, 1);
    hand.tick(&mut host, 60);
    assert_eq!(host.player.tile_x, 13);
}

#[test]
fn a_calm_drag_goes_on_pressing_past_half_a_second() {
    // 2 px a frame at 3 px/mm (a step is 24 px): 960 px in 8 s is 40 presses.
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    let (presses, right_clicks) = hand.drag_down_timed(&mut host, 2, 480);
    assert_eq!(right_clicks, 0, "a moving finger is no right click");
    assert!(
        presses >= 36,
        "the presses go on for the whole drag, got {presses}"
    );
}

#[test]
fn a_slow_drag_on_a_dense_screen_still_presses() {
    // 1 px a frame at 6 px/mm (a step is 48 px): the first press is 0.8 s into the drag.
    let Some(mut host) = in_the_start_menu() else {
        return;
    };
    let mut hand = Hand::new();
    hand.pointer.set_pixels_per_mm(6.0);
    let (presses, right_clicks) = hand.drag_down_timed(&mut host, 1, 240);
    assert_eq!(right_clicks, 0);
    assert!(presses >= 4, "got {presses} presses");
}
