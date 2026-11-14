//! A slot menu built from pictures and a key wait: the selected slot's picture blinks (command 290,
//! Blink A) as a triangle of twice its interval, a cursor move restarts the blink at its top on the
//! new slot, and a held `down` moves the cursor on the schedule of the key repeat (system
//! variables 15 and 16), which a native load restores: a game that leaves them alone reads the
//! constructor's 16 and 5.
//!
//! The menu is a parallel event that waits for `down` (command 123), moves the cursor and moves
//! the blink with it; the bands' brightness is read off the rendered frame at one pixel each.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::OPCODE_KEY_PERMISSIONS;
use wolf_core::system_info::{SYSTEM_KEY_REPEAT_FIRST, SYSTEM_KEY_REPEAT_NEXT};
use wolf_core::{EventScope, InputSnapshot, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};

use crate::support::{self, command, command_with_strings, parallel_event};

/// Command 290's header for a Blink A (type 5).
const BLINK: i32 = 0x50;
/// Ticks of the blink's interval: the pulse is twice that.
const INTERVAL: i32 = 15;
/// Ticks of one pulse: falling to rest, then rising back.
const PERIOD: usize = 30;
/// The tint of the blink's peak: a channel parameter of 20 is +51 on each channel.
const BLINK_COLOR: i32 = 20;
/// A band's own colour, per channel, and the sum of its three channels at rest.
const BAND_GRAY: u8 = 80;
const REST: i32 = 3 * BAND_GRAY as i32;
/// The pictures: four bands of this size, `BAND_STEP` pixels apart, the first at `BAND_TOP`.
const BAND_SIZE: (u32, u32) = (200, 30);
const BAND_TOP: i32 = 20;
const BAND_STEP: i32 = 50;
const BAND_LEFT: i32 = 60;
const SLOTS: usize = 4;
/// The first slot's picture; slot `k` is picture `FIRST_PICTURE + k`.
const FIRST_PICTURE: i32 = 1;
/// The cursor: the picture of the selected slot.
const CURSOR: i32 = 2_000_001;
/// The variable the key wait stores into.
const KEY: i32 = 2_000_002;
/// Command 123's flags for a wait on "Down Only".
const WAIT_FOR_DOWN: i32 = 0x84;
/// Command 126 turning the hero's four direction keys off.
const MOVEMENT_KEYS_OFF: i32 = 0x1F0;
/// The key repeat a save holds: ticks before the first repeat and between the next ones.
const SAVED_REPEAT: (i32, i32) = (14, 8);
/// The engine's key repeat when nothing sets it.
const DEFAULT_REPEAT: (i32, i32) = (16, 5);
/// The most the two flanks of a pulse may differ at the same distance from rest, in the sum of three
/// channels (the tint truncates toward 0 on each of them).
const TOLERANCE: i32 = 3;
/// A band is blinking when its sum of channels is this far above rest.
const LIFT: i32 = 30;
/// The first step of the blink from its top, in the sum of three channels.
const TOP_STEP: i32 = 6;

fn band_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(
        BAND_SIZE.0,
        BAND_SIZE.1,
        image::Rgba([BAND_GRAY, BAND_GRAY, BAND_GRAY, 255]),
    );
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("a PNG in memory");
    bytes
}

/// The menu's event: wait for `down`, then move the cursor and the blink.
fn menu_event() -> wolf_parsers::map::WolfMapEvent {
    let blink = |interval: i32, picture: i32| {
        command(
            290,
            &[
                BLINK,
                interval,
                picture,
                picture,
                BLINK_COLOR,
                BLINK_COLOR,
                BLINK_COLOR,
            ],
        )
    };
    parallel_event(
        1,
        (1, 1),
        vec![
            command(123, &[KEY, WAIT_FOR_DOWN]),
            command(121, &[CURSOR, 1, 0, 0x100]),
            // Every slot stops blinking, the selected one starts.
            command(
                290,
                &[
                    BLINK,
                    0,
                    FIRST_PICTURE,
                    FIRST_PICTURE + 3,
                    BLINK_COLOR,
                    BLINK_COLOR,
                    BLINK_COLOR,
                ],
            ),
            blink(INTERVAL, CURSOR),
        ],
    )
}

/// A session of the game with the band image and the menu event on its map.
fn session(saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let mut files = MemoryFiles::new();
    files.insert("Picture/band.png", band_png());
    let (mut host, own_saves) = support::native_host(files);
    support::place_events(&mut host, vec![menu_event()]);
    // A tick takes the first snapshot of the map, which a native save is written from.
    host.step();
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    (host, saves)
}

/// The menu open: the four bands shown, the first slot selected and blinking, the hero's keys off.
fn open_menu(host: &mut EngineHost) {
    let mut commands = vec![command(OPCODE_KEY_PERMISSIONS, &[MOVEMENT_KEYS_OFF])];
    for slot in 0..4 {
        commands.push(command_with_strings(
            150,
            &[
                0,
                FIRST_PICTURE + slot,
                0,
                1,
                1,
                1,
                255,
                BAND_LEFT,
                BAND_TOP + BAND_STEP * slot,
                100,
                0,
            ],
            &["Picture/band.png"],
        ));
    }
    commands.push(command(121, &[CURSOR, FIRST_PICTURE, 0, 0]));
    commands.push(command(
        290,
        &[
            BLINK,
            INTERVAL,
            FIRST_PICTURE,
            FIRST_PICTURE,
            BLINK_COLOR,
            BLINK_COLOR,
            BLINK_COLOR,
        ],
    ));
    support::fire(host, &commands);
}

struct Menu {
    host: EngineHost,
}

impl Menu {
    /// A menu on a game that has set the key repeat to `repeat`, saved, and loaded that save into a
    /// fresh game (`Some`), or on a fresh game whose repeat is the engine's (`None`).
    fn open(repeat: Option<(i32, i32)>) -> Self {
        let (mut host, saves) = session(None);
        if let Some((first, next)) = repeat {
            support::fire(
                &mut host,
                &[
                    command(121, &[9_000_015, first, 0, 0]),
                    command(121, &[9_000_016, next, 0, 0]),
                ],
            );
            support::save_to(&mut host, 1);
            support::assert_native_write(&host);
            let (fresh, _) = session(Some(saves));
            host = fresh;
            assert_eq!(key_repeat(&host), DEFAULT_REPEAT, "a fresh game's repeat");
            support::load_from(&mut host, 1);
            assert_eq!(key_repeat(&host), (first, next), "the load restores it");
        }
        open_menu(&mut host);
        Self { host }
    }

    /// Steps `ticks` times with `held` down and returns the sums of the four bands after each.
    fn run(&mut self, ticks: u32, held: InputSnapshot) -> Vec<[i32; SLOTS]> {
        (0..ticks)
            .map(|_| {
                self.host.input = held;
                self.host.step();
                self.host.render();
                self.bands()
            })
            .collect()
    }

    /// The sum of the three channels at one pixel of each band.
    fn bands(&self) -> [i32; SLOTS] {
        let frame = self.host.presentation();
        let x = u32::try_from(BAND_LEFT + 60).expect("on the screen");
        [0, 1, 2, 3].map(|k| {
            let y = u32::try_from(BAND_TOP + BAND_STEP * k + 15).expect("on the screen");
            let c = frame.pixels[(y * frame.width + x) as usize];
            i32::from(c.r) + i32::from(c.g) + i32::from(c.b)
        })
    }

    /// The picture of the selected slot.
    fn cursor(&self) -> i32 {
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: 0,
        };
        self.host.events.world.variables.get_int(scope, CURSOR)
    }
}

fn key_repeat(host: &EngineHost) -> (i32, i32) {
    let system = |n| host.events.world.variables.system_var(n);
    (
        system(SYSTEM_KEY_REPEAT_FIRST),
        system(SYSTEM_KEY_REPEAT_NEXT),
    )
}

const DOWN: InputSnapshot = InputSnapshot {
    down: true,
    ..InputSnapshot::NONE
};

/// The first tick of `sums` that holds its maximum.
fn peak_at(sums: &[i32]) -> usize {
    let peak = *sums.iter().max().expect("ticks ran");
    sums.iter().position(|&sum| sum == peak).expect("the peak")
}

#[test]
fn the_selected_slot_pulses_as_a_triangle_of_thirty_ticks() {
    let mut menu = Menu::open(None);
    let bands = menu.run(3 * 30, InputSnapshot::NONE);
    // Slots 2 to 4 stay at rest.
    for (tick, sums) in bands.iter().enumerate() {
        assert_eq!(sums[1..], [REST; 3], "tick {tick}: unselected bands");
    }
    let selected: Vec<i32> = bands.iter().map(|sums| sums[0]).collect();
    // The pulse repeats every thirty ticks.
    for (i, sum) in selected.iter().enumerate().skip(PERIOD) {
        assert_eq!(
            *sum,
            selected[i - PERIOD],
            "tick {i} against a period before"
        );
    }
    // It falls from its peak to rest and rises back: a triangle.
    let peak = *selected.iter().max().expect("ticks ran");
    assert!(peak >= REST + LIFT, "the peak {peak} against rest {REST}");
    assert_eq!(
        *selected.iter().min().expect("ticks ran"),
        REST,
        "it reaches rest"
    );
    let from_peak: Vec<i32> = selected[peak_at(&selected)..][..=PERIOD].to_vec();
    let (fall, rise) = from_peak.split_at(PERIOD / 2);
    // The tint truncates toward zero, so the last few ticks above rest hold still.
    assert!(
        fall.windows(2).all(|pair| pair[1] <= pair[0]),
        "falls for fifteen ticks: {from_peak:?}"
    );
    assert!(
        rise.windows(2).all(|pair| pair[1] >= pair[0]),
        "rises for fifteen ticks: {from_peak:?}"
    );
    assert_eq!(from_peak[0], peak, "starts at the peak");
    assert_eq!(from_peak[PERIOD], peak, "and is back at it a period later");
    assert_eq!(from_peak[PERIOD / 2], REST, "rest is half a period in");
    assert!(
        from_peak[PERIOD / 4] > REST && from_peak[PERIOD / 4] < peak,
        "a quarter period in it is between: {from_peak:?}"
    );
    // The two flanks are the same height at the same distance from the rest point.
    for k in 1..PERIOD / 2 {
        let before = from_peak[PERIOD / 2 - k];
        let after = from_peak[PERIOD / 2 + k];
        assert!(
            (before - after).abs() <= TOLERANCE,
            "{k} ticks either side of rest: {before} and {after}"
        );
    }
}

#[test]
fn a_cursor_move_restarts_the_pulse_at_its_top() {
    let mut menu = Menu::open(None);
    // The first slot's pulse from its start, for reference.
    let first = menu.run(2 * 30, InputSnapshot::NONE);
    let first: Vec<i32> = first.iter().map(|sums| sums[0]).collect();
    let peak = *first.iter().max().expect("ticks ran");
    let near_top = |sums: &[i32]| sums.iter().position(|&sum| sum >= peak - TOP_STEP);
    let first_top = near_top(&first).expect("the first slot reaches its top");
    assert!(
        first_top <= 1,
        "the first slot starts at its top: {first_top}"
    );

    // A tap: one move; the second slot's pulse starts where it lands.
    let mut bands = menu.run(3, DOWN);
    bands.extend(menu.run(60, InputSnapshot::NONE));
    assert_eq!(menu.cursor(), FIRST_PICTURE + 1, "the cursor moved once");
    let second: Vec<i32> = bands.iter().map(|sums| sums[1]).collect();
    let landed = second
        .iter()
        .position(|&sum| sum > REST + LIFT)
        .expect("the cursor lands on slot 2");
    assert_eq!(
        near_top(&second),
        Some(landed),
        "the pulse starts at its top, not partway: {second:?}"
    );
    assert_eq!(
        second[landed..][..PERIOD],
        first[first_top..][..PERIOD],
        "the same pulse as the first slot's"
    );
    // The first slot stopped blinking.
    assert!(bands[landed..].iter().all(|sums| sums[0] == REST));
}

/// The ticks, counted from the first one `down` is held, at which the cursor moves while `down` is
/// held for `held` ticks.
fn moves(repeat: Option<(i32, i32)>, held: u32) -> Vec<u32> {
    let mut menu = Menu::open(repeat);
    let mut moved = Vec::new();
    let mut cursor = menu.cursor();
    for tick in 0..held + 40 {
        menu.host.input = if tick < held {
            DOWN
        } else {
            InputSnapshot::NONE
        };
        menu.host.step();
        let now = menu.cursor();
        if now != cursor {
            moved.push(tick);
            cursor = now;
        }
    }
    moved
}

/// The ticks of `ticks` at which a held `down` moved the cursor: the first move comes a tick or two
/// after the press (the event takes the key a tick after the host reads it), and `lead` is its tick.
fn lead(repeat: Option<(i32, i32)>) -> u32 {
    let first = moves(repeat, 5)[0];
    assert!(first <= 2, "the first move is on tick {first}");
    first
}

/// A held `down` moves the cursor on the press, then `first` ticks later, then every `next`.
fn assert_repeat_schedule(repeat: Option<(i32, i32)>, (first, next): (i32, i32)) {
    let (first, next) = (
        u32::try_from(first).expect("a delay"),
        u32::try_from(next).expect("a delay"),
    );
    let lead = lead(repeat);
    let second = lead + first;
    // The event reads the key a tick after the host takes it: a move on tick `t` needs the key
    // held through `t` ticks.
    assert_eq!(
        moves(repeat, second - 1),
        [lead],
        "held one tick short of the first repeat: none"
    );
    assert_eq!(
        moves(repeat, second),
        [lead, second],
        "the first repeat comes {first} ticks after the press"
    );
    assert_eq!(
        moves(repeat, second + next - 1),
        [lead, second],
        "one tick short of the next one: none"
    );
    assert_eq!(
        moves(repeat, second + next),
        [lead, second, second + next],
        "then every {next}"
    );
}

#[test]
fn a_held_down_repeats_on_the_schedule_a_native_load_restored() {
    assert_repeat_schedule(Some(SAVED_REPEAT), SAVED_REPEAT);
}

#[test]
fn a_game_that_sets_no_key_repeat_reads_the_engine_s() {
    assert_repeat_schedule(None, DEFAULT_REPEAT);
}
