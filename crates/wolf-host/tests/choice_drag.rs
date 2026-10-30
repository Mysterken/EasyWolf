//! `EASYWolf` host option: a drag on a choice window moves the cursor and never confirms. Runs on
//! the v3.691 sample game, whose title screen is a Show Choices window; skipped without
//! `.targets/`. The finger is the real `PointerInput`, fed as a front end feeds it: one move, one
//! `assist_drag`, the frame's time, one tick, no dwell.

use std::path::PathBuf;
use std::time::Duration;

use pretty_assertions::assert_eq;
use wolf_core::{ChoiceHitLayout, ChoiceHitSettings};
use wolf_host::{AssetLoader, EngineHost, MappedPoint, PointerInput, open_dir_files};

fn title() -> Option<EngineHost> {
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
    for _ in 0..90 {
        host.step();
    }
    assert!(
        host.events.interpreter.choices().is_some(),
        "the title screen shows its choices"
    );
    Some(host)
}

fn cursor(host: &EngineHost) -> Option<usize> {
    host.events
        .interpreter
        .choices()
        .map(|prompt| prompt.cursor)
}

fn layout(host: &EngineHost) -> ChoiceHitLayout {
    host.events
        .world
        .choice_hit
        .clone()
        .expect("a choice window is open")
}

/// The vertical span `[top, bottom)` the mouse hits for each option, in the window's column.
fn row_spans(host: &EngineHost) -> Vec<(i32, i32)> {
    let layout = layout(host);
    let settings = ChoiceHitSettings::of(&host.events.world.variables);
    let x = layout.x + layout.width / 2;
    let mut spans: Vec<Option<(i32, i32)>> = Vec::new();
    for y in 0..2000 {
        if let Some(option) = layout.option_at((x, y), settings) {
            if spans.len() <= option {
                spans.resize(option + 1, None);
            }
            let (top, _) = spans[option].unwrap_or((y, y));
            spans[option] = Some((top, y + 1));
        }
    }
    let spans: Vec<(i32, i32)> = spans.into_iter().flatten().collect();
    spans
}

fn column(host: &EngineHost) -> i32 {
    let layout = layout(host);
    layout.x + layout.width / 2
}

fn row_center(host: &EngineHost, row: usize) -> (i32, i32) {
    let (top, bottom) = row_spans(host)[row];
    (column(host), (top + bottom) / 2)
}

fn below_the_rows(host: &EngineHost, by: i32) -> (i32, i32) {
    let spans = row_spans(host);
    (column(host), spans.last().expect("rows").1 + by)
}

fn above_the_rows(host: &EngineHost, by: i32) -> (i32, i32) {
    (column(host), row_spans(host)[0].0 - by)
}

struct Finger {
    pointer: PointerInput,
    haptics: u32,
}

impl Finger {
    fn at(host: &mut EngineHost, at: (i32, i32)) -> Self {
        let mut pointer = PointerInput::new();
        // 3 window pixels to the millimetre and a view that is the game's own size: a swipe step
        // is 24 game pixels.
        pointer.set_pixels_per_mm(3.0);
        let mut finger = Self {
            pointer,
            haptics: 0,
        };
        finger.pointer.touch_start(1, Self::point(at));
        finger.frame(host);
        finger
    }

    fn point((x, y): (i32, i32)) -> Option<MappedPoint> {
        Some(MappedPoint {
            position: (x, y),
            inside: true,
        })
    }

    fn frame(&mut self, host: &mut EngineHost) {
        self.pointer.advance(Duration::from_micros(16_700));
        host.input.mouse = self.pointer.mouse();
        host.step();
        self.pointer.end_frame();
        self.haptics += host.take_haptics();
    }

    fn move_to(&mut self, host: &mut EngineHost, to: (i32, i32)) {
        self.pointer.touch_move(1, Self::point(to));
        host.assist_drag(&mut self.pointer);
        self.frame(host);
    }

    /// Travels to `to` in steps of at most `px` a frame.
    fn drag_to(&mut self, host: &mut EngineHost, from: (i32, i32), to: (i32, i32), px: i32) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let frames = (dx.abs().max(dy.abs()) / px).max(1);
        for frame in 1..=frames {
            self.move_to(
                host,
                (from.0 + dx * frame / frames, from.1 + dy * frame / frames),
            );
        }
    }

    fn lift(&mut self, host: &mut EngineHost) {
        self.pointer.touch_end(1);
        host.assist_drag(&mut self.pointer);
        if let Some(tap) = self.pointer.take_tap() {
            host.assist_tap(tap);
        }
        for _ in 0..30 {
            self.frame(host);
        }
    }
}

#[test]
fn a_drag_from_the_first_row_down_over_the_second_selects_it_and_never_confirms() {
    let Some(mut host) = title() else {
        return;
    };
    assert_eq!(cursor(&host), Some(0));
    let (first, second) = (row_center(&host, 0), row_center(&host, 1));
    let mut finger = Finger::at(&mut host, first);
    finger.drag_to(&mut host, first, second, 2);
    assert_eq!(cursor(&host), Some(1));
    finger.lift(&mut host);
    assert_eq!(cursor(&host), Some(1), "lifting leaves the cursor");
    assert!(
        host.events.interpreter.choices().is_some(),
        "no Confirm: the title still shows its choices"
    );
    assert!(finger.pointer.take_tap().is_none());
}

#[test]
fn a_drag_below_the_last_row_keeps_pressing_down_and_wraps() {
    let Some(mut host) = title() else {
        return;
    };
    let count = host
        .events
        .interpreter
        .choices()
        .map_or(0, |p| p.options.len());
    let last = row_center(&host, count - 1);
    let below = below_the_rows(&host, 6);
    let mut finger = Finger::at(&mut host, last);
    finger.drag_to(&mut host, last, below, 2);
    let mut seen = vec![cursor(&host)];
    // 3 s of travel straight down, 1 px a frame: 7 presses.
    for frame in 1..=180 {
        finger.move_to(&mut host, (below.0, below.1 + frame));
        seen.push(cursor(&host));
    }
    for _ in 0..8 {
        finger.frame(&mut host);
    }
    seen.push(cursor(&host));
    seen.dedup();
    assert!(
        seen.windows(2)
            .all(|pair| pair[1] == pair[0].map(|c| (c + 1) % count)),
        "each change is one Down, with the window's wrap: {seen:?}"
    );
    assert!(seen.len() > count, "it wrapped: {seen:?}");
    assert!(finger.haptics >= 7, "a tick per press: {}", finger.haptics);
    finger.lift(&mut host);
    assert!(host.events.interpreter.choices().is_some());
}

#[test]
fn a_drag_above_the_first_row_keeps_pressing_up() {
    let Some(mut host) = title() else {
        return;
    };
    let count = host
        .events
        .interpreter
        .choices()
        .map_or(0, |p| p.options.len());
    let first = row_center(&host, 0);
    let above = above_the_rows(&host, 6);
    let mut finger = Finger::at(&mut host, first);
    finger.drag_to(&mut host, first, above, 2);
    let mut seen = vec![cursor(&host)];
    for frame in 1..=120 {
        finger.move_to(&mut host, (above.0, above.1 - frame));
        seen.push(cursor(&host));
    }
    for _ in 0..8 {
        finger.frame(&mut host);
    }
    seen.push(cursor(&host));
    seen.dedup();
    assert!(
        seen.windows(2)
            .all(|pair| pair[1] == pair[0].map(|c| (c + count - 1) % count)),
        "each change is one Up, with the window's wrap: {seen:?}"
    );
    assert!(seen.len() >= 4, "it kept pressing: {seen:?}");
}

#[test]
fn a_three_second_up_and_down_drag_never_stops_following() {
    let Some(mut host) = title() else {
        return;
    };
    let top = above_the_rows(&host, 6);
    let bottom = below_the_rows(&host, 6);
    let mut finger = Finger::at(&mut host, top);
    let mut changes = 0;
    let mut last = cursor(&host);
    let mut at = top;
    // Three sweeps down and up at 8 px a frame: well over 3 s.
    for _ in 0..3 {
        for target in [bottom, top] {
            let from = at;
            let frames = 80;
            for frame in 1..=frames {
                let y = from.1 + (target.1 - from.1) * frame / frames;
                finger.move_to(&mut host, (from.0, y));
                if cursor(&host) != last {
                    changes += 1;
                    last = cursor(&host);
                }
            }
            at = target;
        }
    }
    assert!(
        finger.pointer.dragging().is_some(),
        "still a drag, not a long press"
    );
    assert!(changes >= 12, "the cursor followed all along: {changes}");
    finger.lift(&mut host);
    assert!(host.events.interpreter.choices().is_some(), "no Confirm");
}

#[test]
fn a_drag_that_starts_outside_the_window_snaps_to_the_row_it_enters() {
    let Some(mut host) = title() else {
        return;
    };
    let start = below_the_rows(&host, 60);
    let target = row_center(&host, 1);
    let mut finger = Finger::at(&mut host, start);
    finger.drag_to(&mut host, start, target, 3);
    assert_eq!(cursor(&host), Some(1));
    finger.lift(&mut host);
    assert!(host.events.interpreter.choices().is_some());
}

#[test]
fn left_and_right_swipes_press_nothing_on_the_title() {
    let Some(mut host) = title() else {
        return;
    };
    let start = below_the_rows(&host, 60);
    let mut finger = Finger::at(&mut host, start);
    finger.drag_to(&mut host, start, (start.0 + 150, start.1), 2);
    finger.drag_to(
        &mut host,
        (start.0 + 150, start.1),
        (start.0 - 150, start.1),
        2,
    );
    finger.lift(&mut host);
    assert_eq!(cursor(&host), Some(0));
    assert_eq!(finger.haptics, 0);
}

#[test]
fn with_the_tap_assist_off_or_variable_73_at_1_the_drag_does_nothing_new() {
    let Some(mut host) = title() else {
        return;
    };
    host.tap_assist = false;
    let (first, second, below) = (
        row_center(&host, 0),
        row_center(&host, 1),
        below_the_rows(&host, 60),
    );
    let mut finger = Finger::at(&mut host, first);
    finger.drag_to(&mut host, first, second, 2);
    finger.drag_to(&mut host, second, below, 2);
    assert_eq!(cursor(&host), Some(0), "tap assist off");
    assert_eq!(finger.haptics, 0);

    let Some(mut host) = title() else {
        return;
    };
    host.events
        .world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, 1);
    let (first, second, below) = (
        row_center(&host, 0),
        row_center(&host, 1),
        below_the_rows(&host, 60),
    );
    // The finger is the mouse: the window hovers (and a press answers) natively.
    let mut finger = Finger::at(&mut host, first);
    finger.drag_to(&mut host, first, second, 2);
    finger.drag_to(&mut host, second, below, 2);
    assert_eq!(finger.haptics, 0, "no tick of the assist: variable 73 is 1");
}

#[test]
fn one_haptic_tick_per_cursor_change_and_none_for_a_drag_over_the_same_row() {
    let Some(mut host) = title() else {
        return;
    };
    let first = row_center(&host, 0);
    let mut finger = Finger::at(&mut host, first);
    finger.drag_to(&mut host, first, (first.0 + 30, first.1), 2);
    finger.drag_to(
        &mut host,
        (first.0 + 30, first.1),
        (first.0 - 30, first.1 + 2),
        2,
    );
    assert_eq!(finger.haptics, 0, "the same row: nothing changed");
    let from = (first.0 - 30, first.1 + 2);
    let second = row_center(&host, 1);
    finger.drag_to(&mut host, from, second, 2);
    assert_eq!(finger.haptics, 1, "one change");
}
