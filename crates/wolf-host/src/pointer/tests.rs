use super::*;
use pretty_assertions::assert_eq;

/// A 320 x 240 game drawn 3x in a 1280 x 720 window: 960 x 720, centred.
fn pillarboxed() -> ViewRect {
    ViewRect::from_pixels(160, 0, 960, 720)
}

const SCREEN: (u32, u32) = (320, 240);
/// A step in game pixels for the drags below.
const SWIPE_STEP: i32 = 24;

fn on_game(x: i32, y: i32) -> Option<MappedPoint> {
    Some(MappedPoint {
        position: (x, y),
        inside: true,
    })
}

fn in_margin(x: i32, y: i32) -> Option<MappedPoint> {
    Some(MappedPoint {
        position: (x, y),
        inside: false,
    })
}

#[test]
fn the_corners_and_centre_of_the_view_map_to_the_game_screen() {
    let view = pillarboxed();
    let at = |x, y| view.logical((x, y), SCREEN);
    assert_eq!(at(160.0, 0.0), Some((0, 0)), "top-left pixel");
    assert_eq!(at(640.0, 360.0), Some((160, 120)), "centre");
    assert_eq!(at(1119.0, 719.0), Some((319, 239)), "bottom-right pixel");
    // One pixel past each edge of the view is one pixel past the screen.
    assert_eq!(at(1120.0, 720.0), Some((320, 240)));
    assert_eq!(at(159.0, -1.0), Some((-1, -1)));
    // Three window pixels are one game pixel; fractions fall below.
    assert_eq!(at(162.9, 2.9), Some((0, 0)));
    assert_eq!(at(163.0, 3.0), Some((1, 1)));
}

#[test]
fn a_point_in_the_bars_is_held_to_the_edge_and_is_not_inside() {
    let view = pillarboxed();
    let map = |x, y| view.map((x, y), SCREEN).unwrap();
    let bar = map(10.0, 360.0);
    assert_eq!((bar.position, bar.inside), ((0, 120), false), "left bar");
    let bar = map(1270.0, 700.0);
    assert_eq!((bar.position, bar.inside), ((319, 233), false), "right bar");
    let on = map(160.0, 0.0);
    assert_eq!((on.position, on.inside), ((0, 0), true), "the corner");
    let past = map(1119.9, 719.9);
    assert_eq!((past.position, past.inside), ((319, 239), true));
    let beyond = map(1120.0, 720.0);
    assert_eq!((beyond.position, beyond.inside), ((319, 239), false));
    // A letterboxed window: bars above and below.
    let wide = ViewRect::from_pixels(0, 120, 640, 480);
    let above = wide.map((100.0, 60.0), (640, 480)).unwrap();
    assert_eq!((above.position, above.inside), ((100, 0), false));
}

#[test]
fn odd_window_sizes_and_fractional_views_stay_inside_the_screen() {
    // 1001 x 777 window, a 4:3 view of 1000 x 750 plus a rounding margin.
    let view = ViewRect {
        left: 0.5,
        top: 13.5,
        width: 1000.0,
        height: 750.0,
    };
    let at = |x, y| view.map((x, y), (640, 480)).unwrap();
    assert_eq!(at(0.5, 13.5).position, (0, 0));
    assert_eq!(at(1000.4, 763.4).position, (639, 479));
    assert!(at(1000.4, 763.4).inside);
    assert!(!at(1000.6, 763.4).inside);
    // The middle of the window is the middle of the screen.
    assert_eq!(at(500.5, 388.5).position, (320, 240));
}

#[test]
fn a_cropped_view_wider_than_the_window_maps_through_its_origin() {
    // A 2 x 2 window showing the middle of a 4 x 4 frame at 1x: the
    // view starts one pixel to the left of and above the window.
    let view = ViewRect::from_pixels(-1, -1, 4, 4);
    assert_eq!(view.logical((0.0, 0.0), (4, 4)), Some((1, 1)));
    assert_eq!(view.logical((1.0, 1.0), (4, 4)), Some((2, 2)));
}

#[test]
fn a_hidpi_window_maps_in_physical_pixels() {
    // The window reports physical pixels for its size and the pointer
    // alike, so a 2x display is the same view twice as large.
    let one = ViewRect::from_pixels(160, 0, 960, 720);
    let two = ViewRect::from_pixels(320, 0, 1920, 1440);
    for (x, y) in [(160.0, 0.0), (640.0, 360.0), (1100.0, 700.0)] {
        assert_eq!(
            one.logical((x, y), SCREEN),
            two.logical((x * 2.0, y * 2.0), SCREEN)
        );
    }
}

#[test]
fn a_view_with_no_area_or_a_point_that_is_not_a_number_maps_nowhere() {
    let empty = ViewRect::from_pixels(0, 0, 0, 0);
    assert_eq!(empty.logical((1.0, 1.0), SCREEN), None);
    assert_eq!(empty.map((1.0, 1.0), SCREEN), None);
    let view = pillarboxed();
    assert_eq!(view.logical((f64::NAN, 1.0), SCREEN), None);
    assert_eq!(view.logical((1.0, f64::INFINITY), SCREEN), None);
}

#[test]
fn a_pointer_reports_its_position_and_buttons() {
    let mut pointer = Pointer::default();
    assert_eq!(pointer.mouse(), MouseState::NONE);
    pointer.set((40, 50), POINTER_LEFT);
    let mouse = pointer.mouse();
    assert_eq!((mouse.x, mouse.y), (40, 50));
    assert_eq!(
        (mouse.left, mouse.right, mouse.middle),
        (true, false, false)
    );
    pointer.end_frame();
    pointer.set((41, 51), POINTER_RIGHT | POINTER_MIDDLE);
    let mouse = pointer.mouse();
    assert_eq!((mouse.left, mouse.right, mouse.middle), (false, true, true));
}

#[test]
fn a_click_shorter_than_a_frame_is_still_seen_once() {
    let mut pointer = Pointer::default();
    pointer.set((8, 9), POINTER_LEFT);
    pointer.set((8, 9), 0);
    assert!(pointer.mouse().left, "the press is kept for one frame");
    pointer.end_frame();
    assert!(!pointer.mouse().left, "and only that one");
    // A button still held stays held after the frame.
    pointer.set((8, 9), POINTER_LEFT);
    pointer.end_frame();
    assert!(pointer.mouse().left);
}

#[test]
fn a_mouse_click_on_the_game_is_a_press_then_a_release() {
    let mut input = PointerInput::new();
    input.cursor(on_game(10, 20));
    assert_eq!(
        input.mouse(),
        MouseState {
            x: 10,
            y: 20,
            inside: true,
            ..MouseState::NONE
        }
    );
    input.button(POINTER_LEFT, true, on_game(10, 20));
    assert!(input.mouse().left);
    input.end_frame();
    assert!(input.mouse().left, "held");
    input.button(POINTER_LEFT, false, on_game(10, 20));
    assert!(!input.mouse().left);
    input.button(POINTER_RIGHT, true, on_game(10, 20));
    input.button(POINTER_MIDDLE, true, on_game(10, 20));
    let mouse = input.mouse();
    assert_eq!((mouse.right, mouse.middle), (true, true));
}

#[test]
fn a_click_that_starts_in_a_margin_never_reaches_the_game() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, in_margin(0, 120));
    assert!(!input.mouse().left, "no press from the bar");
    // Sliding onto the game with the button still down is not a click.
    input.cursor(on_game(5, 120));
    assert!(!input.mouse().left);
    assert_eq!(input.mouse().x, 5, "but the pointer follows");
    input.button(POINTER_LEFT, false, on_game(5, 120));
    assert!(!input.mouse().left);
    // The press was never seen, so the release left no latched click.
    assert_eq!(
        input.mouse(),
        MouseState {
            x: 5,
            y: 120,
            inside: true,
            ..MouseState::NONE
        }
    );
}

#[test]
fn a_drag_off_the_game_keeps_its_button_and_the_edge_position() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(300, 100));
    input.end_frame();
    input.cursor(in_margin(319, 100));
    let mouse = input.mouse();
    assert_eq!((mouse.left, mouse.x, mouse.y), (true, 319, 100));
    // A release in the margin still lets go.
    input.button(POINTER_LEFT, false, in_margin(319, 100));
    assert!(!input.mouse().left);
}

#[test]
fn a_button_with_no_usable_position_still_changes() {
    let mut input = PointerInput::new();
    input.cursor(on_game(7, 8));
    input.button(POINTER_LEFT, true, None);
    assert!(!input.mouse().left, "unknown where: not on the game");
    input.button(POINTER_LEFT, true, on_game(7, 8));
    input.button(POINTER_LEFT, false, None);
    input.end_frame();
    assert!(!input.mouse().left, "a release always lets go");
    assert_eq!((input.mouse().x, input.mouse().y), (7, 8));
}

/// A pointer whose finger hovers before it clicks (the opt-in).
fn hover_input() -> PointerInput {
    let mut input = PointerInput::new();
    input.set_touch_hover(true);
    input
}

#[test]
fn a_hovering_finger_clicks_only_when_its_tap_lifts() {
    let mut input = hover_input();
    assert!(input.touch_start(1, on_game(100, 50)));
    let down = frame(&mut input);
    assert_eq!(
        (down.x, down.y, down.left, down.inside),
        (100, 50, false, true)
    );
    input.touch_move(1, on_game(104, 53));
    let moved = frame(&mut input);
    assert_eq!(
        (moved.x, moved.y, moved.left, moved.inside),
        (104, 53, false, true)
    );
    input.touch_end(1);
    for n in 0..TAP_CLICK_FRAMES {
        let lifted = frame(&mut input);
        assert_eq!((lifted.x, lifted.y), (104, 53));
        assert!(lifted.left && lifted.inside, "the click's frame {n}");
    }
    let after = frame(&mut input);
    assert!(!after.left, "two frames only");
    assert!(!after.inside, "no finger is over the game any more");
    assert_eq!(input.take_tap(), Some(Tap::One((104, 53))));
}

#[test]
fn a_taps_click_frame_is_no_place_to_measure_a_move_from() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    input.touch_end(1);
    // The next finger lands before a frame has seen the click.
    input.touch_start(2, on_game(200, 100));
    let seen = input.mouse();
    assert_eq!((seen.inside, seen.dx, seen.dy), (true, 0, 0));
}

#[test]
fn a_hovering_drag_past_the_slop_never_clicks() {
    let mut input = hover_input();
    input.touch_start(1, on_game(100, 50));
    let mut frames = vec![frame(&mut input)];
    input.touch_move(1, on_game(100, 150));
    frames.push(frame(&mut input));
    // Back where it landed: it has still been a drag.
    input.touch_move(1, on_game(100, 50));
    input.touch_end(1);
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (0, 0));
    assert_eq!((frames[1].x, frames[1].y), (100, 150), "it hovered");
}

#[test]
fn a_two_finger_scroll_whose_fingers_land_apart_never_clicks() {
    for driver_lifts_first in [true, false] {
        let mut input = hover_input();
        input.touch_start(1, on_game(100, 150));
        input.advance(MS(16));
        let mut frames = vec![frame(&mut input)];
        input.touch_start(2, on_game(150, 150));
        frames.push(frame(&mut input));
        input.touch_move(1, on_game(100, 50));
        input.touch_move(2, on_game(150, 50));
        let scrolled = frame(&mut input);
        assert!(scrolled.wheel > 0);
        frames.push(scrolled);
        let order = if driver_lifts_first { [1, 2] } else { [2, 1] };
        for id in order {
            input.touch_end(id);
            frames.push(frame(&mut input));
        }
        assert_eq!(press_edges(&frames), (0, 0));
    }
}

#[test]
fn a_two_finger_tap_never_presses_the_left_button() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    input.touch_start(2, on_game(60, 10));
    input.touch_end(2);
    input.touch_end(1);
    assert!(!frame(&mut input).left);
    assert_eq!(input.take_tap(), Some(Tap::Two));
}

#[test]
fn an_untaken_tap_does_not_click_again_when_the_next_driver_lifts_first() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    input.touch_end(1);
    assert!(frame(&mut input).left);
    // The first tap is still there to be taken.
    input.touch_start(2, on_game(20, 20));
    input.touch_start(3, on_game(60, 20));
    input.touch_end(2);
    assert!(!frame(&mut input).left);
}

#[test]
fn a_cancelled_hovering_finger_never_clicks() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    input.touch_cancel(1);
    assert!(!frame(&mut input).left);
}

#[test]
fn a_hovering_long_press_is_a_right_press_and_never_a_left_one() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    let mut frames = vec![frame(&mut input)];
    input.advance(LONG_PRESS);
    frames.push(frame(&mut input));
    input.touch_end(1);
    frames.push(frame(&mut input));
    assert!(frames[1].right);
    assert_eq!(press_edges(&frames), (0, 1));
}

#[test]
fn with_the_touch_conversion_off_a_finger_is_the_left_button_at_once() {
    let mut input = hover_input();
    input.set_touch_conversion(false);
    input.touch_start(1, on_game(10, 10));
    assert!(frame(&mut input).left);
    input.advance(LONG_PRESS);
    assert!(frame(&mut input).left);
    input.touch_end(1);
    assert!(!frame(&mut input).left);
}

#[test]
fn by_default_a_resting_finger_holds_the_left_button_from_the_hold_delay_to_the_long_press() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(TOUCH_HOLD_DELAY - MS(1));
    let down = frame(&mut input);
    assert_eq!((down.left, down.inside), (false, true), "a hover so far");
    input.advance(MS(1));
    for tick in 0..4 {
        assert!(frame(&mut input).left, "held on frame {tick}");
        input.advance(MS(16));
    }
    input.advance(LONG_PRESS - TOUCH_HOLD_DELAY - MS(65));
    assert!(frame(&mut input).left, "still just short of the long press");
    input.advance(MS(1));
    let turned = frame(&mut input);
    assert_eq!((turned.left, turned.right), (false, true));
    input.touch_end(1);
    assert!(!frame(&mut input).left, "no click after a long press");
    // A finger the game has seen held lets go with the lift.
    input.touch_start(2, on_game(40, 60));
    input.advance(TOUCH_HOLD_DELAY);
    assert!(frame(&mut input).left);
    assert!(frame(&mut input).left);
    input.touch_end(2);
    assert!(!frame(&mut input).left);
}

#[test]
fn the_first_finger_on_the_game_is_the_left_button() {
    let mut input = PointerInput::new();
    assert!(input.touch_start(7, on_game(100, 50)));
    input.advance(TOUCH_HOLD_DELAY);
    let mouse = input.mouse();
    assert_eq!((mouse.left, mouse.x, mouse.y), (true, 100, 50));
    input.touch_move(7, on_game(110, 60));
    let mouse = input.mouse();
    assert_eq!((mouse.left, mouse.x, mouse.y), (true, 110, 60));
    for _ in 0..TAP_CLICK_FRAMES {
        input.end_frame();
    }
    input.touch_end(7);
    let mouse = input.mouse();
    assert_eq!((mouse.left, mouse.x, mouse.y), (false, 110, 60), "lifted");
}

#[test]
fn a_tap_shorter_than_a_frame_still_clicks_once() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(20, 30));
    input.touch_end(1);
    let frames = [frame(&mut input), frame(&mut input), frame(&mut input)];
    assert_eq!(frames.map(|mouse| mouse.left), [true, true, false]);
}

#[test]
fn other_fingers_are_ignored_while_the_first_drives_the_pointer() {
    let mut input = PointerInput::new();
    assert!(input.touch_start(1, on_game(10, 10)));
    input.advance(TOUCH_HOLD_DELAY);
    run_frames(&mut input, usize::from(TAP_CLICK_FRAMES));
    assert!(!input.touch_start(2, on_game(200, 200)), "a second finger");
    input.touch_move(2, on_game(210, 210));
    assert_eq!((input.mouse().x, input.mouse().y), (10, 10));
    input.touch_end(2);
    assert!(input.mouse().left, "lifting it changes nothing");
    // Lifting the first lets go, though the second is still down: it
    // does not take over.
    input.touch_start(3, on_game(1, 1));
    input.touch_end(1);
    input.end_frame();
    assert!(!input.mouse().left);
    input.touch_move(3, on_game(5, 5));
    assert!(!input.mouse().left);
    assert_eq!(input.finger(), None);
}

#[test]
fn a_finger_that_lands_in_a_margin_does_not_drive_the_pointer() {
    let mut input = PointerInput::new();
    assert!(!input.touch_start(1, in_margin(0, 100)));
    assert!(!input.touch_start(2, None));
    assert_eq!(input.mouse(), MouseState::NONE);
    // The next finger on the game may.
    assert!(input.touch_start(3, on_game(4, 4)));
    // The same finger landing again keeps the pointer.
    assert!(input.touch_start(3, on_game(6, 6)));
    assert_eq!((input.mouse().x, input.mouse().y), (6, 6));
}

#[test]
fn a_finger_that_slides_off_the_game_keeps_the_edge_position() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(318, 100));
    input.advance(TOUCH_HOLD_DELAY);
    input.end_frame();
    input.touch_move(1, in_margin(319, 100));
    let mouse = input.mouse();
    assert_eq!((mouse.left, mouse.x), (true, 319));
}

/// What the game sees in one frame of `input`, which then ends it, as
/// a frontend's tick does.
fn frame(input: &mut PointerInput) -> MouseState {
    let seen = input.mouse();
    input.end_frame();
    seen
}

/// How often each button went down across `frames`: `(left, right)`.
fn press_edges(frames: &[MouseState]) -> (usize, usize) {
    let edges = |button: fn(&MouseState) -> bool| {
        let mut was = false;
        frames
            .iter()
            .filter(|mouse| {
                let edge = button(mouse) && !was;
                was = button(mouse);
                edge
            })
            .count()
    };
    (edges(|m| m.left), edges(|m| m.right))
}

const MS: fn(u64) -> Duration = Duration::from_millis;

#[test]
fn a_tap_is_one_left_press_at_the_touched_pixel() {
    let mut input = PointerInput::new();
    let mut frames = vec![frame(&mut input)];
    input.touch_start(1, on_game(40, 60));
    frames.push(frame(&mut input));
    input.advance(MS(80));
    input.touch_end(1);
    frames.extend([frame(&mut input), frame(&mut input), frame(&mut input)]);
    assert_eq!(press_edges(&frames), (1, 0));
    assert_eq!((frames[2].x, frames[2].y), (40, 60));
    assert_eq!(
        frames.iter().map(|mouse| mouse.left).collect::<Vec<_>>(),
        [false, false, true, true, false]
    );
}

#[test]
fn a_touch_held_for_the_long_press_is_one_right_press() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    let mut frames = vec![frame(&mut input)];
    input.advance(LONG_PRESS - MS(1));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (1, 0), "not yet");
    input.advance(MS(1));
    frames.push(frame(&mut input));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (1, 1));
    assert!(frames[2].right && !frames[2].left, "the touch turned right");
    input.touch_end(1);
    frames.push(frame(&mut input));
    assert!(!frames[4].right && !frames[4].left);
    assert_eq!(press_edges(&frames), (1, 1));
}

#[test]
fn with_the_conversion_off_a_resting_touch_stays_the_left_button() {
    let mut input = PointerInput::new();
    input.set_touch_conversion(false);
    input.touch_start(1, on_game(40, 60));
    input.advance(LONG_PRESS * 3);
    let mouse = frame(&mut input);
    assert!(mouse.left && !mouse.right, "no right click, however long");
    // The game turns it back on: a rested touch converts at the next tick.
    input.set_touch_conversion(true);
    input.advance(MS(1));
    let mouse = frame(&mut input);
    assert!(mouse.right && !mouse.left, "right again");
}

#[test]
fn the_mouse_reports_its_moves_and_whether_it_is_over_the_game() {
    let mut input = PointerInput::new();
    assert!(!input.mouse().inside, "no mouse seen yet");
    // Entering the game moves from nowhere: no delta, then the moves add up.
    input.cursor(on_game(10, 20));
    let seen = frame(&mut input);
    assert_eq!((seen.inside, seen.dx, seen.dy), (true, 0, 0));
    input.cursor(on_game(15, 18));
    input.cursor(on_game(25, 30));
    let seen = frame(&mut input);
    assert_eq!((seen.x, seen.y, seen.dx, seen.dy), (25, 30, 15, 10));
    let seen = frame(&mut input);
    assert_eq!((seen.dx, seen.dy), (0, 0), "seen once");
    // In the margin of the window the pointer is not over the game; coming back
    // starts no jump.
    input.cursor(in_margin(400, 400));
    assert!(!input.mouse().inside);
    input.cursor(None);
    assert!(!input.mouse().inside);
    input.cursor(on_game(30, 30));
    let seen = frame(&mut input);
    assert_eq!((seen.inside, seen.dx, seen.dy), (true, 0, 0));
    // A finger is over the game as well.
    input.cursor(None);
    input.touch_start(1, on_game(40, 60));
    assert!(input.mouse().inside);
}

#[test]
fn wheel_notches_reach_one_frame_and_add_up() {
    let mut input = PointerInput::new();
    input.add_wheel(1);
    input.add_wheel(2);
    assert_eq!(frame(&mut input).wheel, 3);
    assert_eq!(frame(&mut input).wheel, 0, "seen once");
    input.add_wheel(-1);
    input.touch_start(1, on_game(5, 5));
    assert_eq!(input.mouse().wheel, -1, "a pointer move keeps them");
    let mut pointer = Pointer::default();
    pointer.add_wheel(i32::MAX);
    pointer.add_wheel(1);
    assert_eq!(pointer.mouse().wheel, i32::MAX, "saturates");
}

#[test]
fn a_custom_long_press_time_moves_the_threshold_and_is_held_to_the_range() {
    let mut input = PointerInput::new();
    assert_eq!(input.long_press_ms(), 500);
    input.set_long_press_ms(1200);
    assert_eq!(input.long_press_ms(), 1200);
    input.touch_start(1, on_game(40, 60));
    let mut frames = vec![frame(&mut input)];
    input.advance(MS(1199));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (1, 0), "500 ms no longer turns it");
    input.advance(MS(1));
    frames.push(frame(&mut input));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (1, 1));
    input.set_long_press_ms(10);
    assert_eq!(input.long_press_ms(), 200);
    input.set_long_press_ms(99_999);
    assert_eq!(input.long_press_ms(), 2000);
}

#[test]
fn a_tap_must_be_shorter_than_the_custom_long_press_time() {
    let mut input = PointerInput::new();
    input.set_long_press_ms(1000);
    input.touch_start(1, on_game(5, 5));
    input.advance(MS(700));
    input.touch_end(1);
    assert_eq!(input.take_tap(), Some(Tap::One((5, 5))));
    let mut input = PointerInput::new();
    input.set_long_press_ms(200);
    input.touch_start(1, on_game(5, 5));
    input.advance(MS(300));
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "held past the shorter time");
}

#[test]
fn an_extended_frame_maps_the_margins_to_positions_outside_the_game_screen() {
    // A 320 x 240 game in the middle of a 533 x 240 scene, drawn twice as large.
    let view = ViewRect::from_pixels(0, 0, 1066, 480);
    let map = |x, y| view.map_extended((x, y), (533, 240), (320, 240)).unwrap();
    // The scene's left edge is 106 columns left of the game's.
    assert_eq!(map(0.0, 0.0).position, (-106, 0));
    assert!(map(0.0, 0.0).inside);
    // The game's own corner is where the middle starts.
    assert_eq!(map(212.0, 0.0).position, (0, 0));
    assert_eq!(map(212.0 + 640.0 - 1.0, 479.0).position, (319, 239));
    // The right margin is past the game's width.
    assert_eq!(map(1065.0, 100.0).position, (426, 50));
    // Beyond the frame: held to the scene, not inside.
    let outside = map(-20.0, 600.0);
    assert_eq!(outside.position, (-106, 239));
    assert!(!outside.inside);
    // A scene that is the screen maps as `map` does.
    let plain = ViewRect::from_pixels(10, 5, 640, 480);
    assert_eq!(
        plain.map_extended((330.0, 245.0), (320, 240), (320, 240)),
        plain.map((330.0, 245.0), (320, 240))
    );
    assert_eq!(view.map_extended((1.0, 1.0), (0, 0), (320, 240)), None);
}

#[test]
fn a_touch_lifted_before_the_long_press_never_turns_right() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(5, 5));
    input.advance(MS(300));
    input.touch_end(1);
    input.advance(MS(300));
    input.touch_start(1, on_game(5, 5));
    input.advance(MS(300));
    let frames = [frame(&mut input), frame(&mut input)];
    assert_eq!(press_edges(&frames), (1, 0), "the clock restarted");
    assert!(!frames[0].right);
}

fn drag_to(input: &mut PointerInput, points: &[(i32, i32)]) -> Vec<Swipe> {
    let mut swipes = Vec::new();
    for &(x, y) in points {
        input.touch_move(1, on_game(x, y));
        swipes.extend(input.take_swipes(SWIPE_STEP));
    }
    swipes
}

#[test]
fn a_drag_presses_once_per_step_along_its_dominant_axis() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    // Under a step: nothing. Then a step down, a little right.
    assert_eq!(drag_to(&mut input, &[(105, 120)]), []);
    assert_eq!(drag_to(&mut input, &[(110, 124)]), [Swipe::Down]);
    // Back up two and a half steps: two presses, half a step kept.
    assert_eq!(
        drag_to(&mut input, &[(110, 76), (110, 64)]),
        [Swipe::Up, Swipe::Up]
    );
}

#[test]
fn the_remainder_of_a_drag_carries_over() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    // 20 + 20 pixels right: no press at 20, one at 40 (step 24), and
    // 16 pixels are left over.
    assert_eq!(drag_to(&mut input, &[(120, 100)]), []);
    assert_eq!(drag_to(&mut input, &[(140, 100)]), [Swipe::Right]);
    assert_eq!(drag_to(&mut input, &[(147, 100)]), []);
    assert_eq!(drag_to(&mut input, &[(148, 100)]), [Swipe::Right]);
    // One long move is the same presses as many small ones.
    assert_eq!(
        drag_to(&mut input, &[(100, 100)]),
        [Swipe::Left, Swipe::Left]
    );
}

#[test]
fn a_drag_that_turns_a_corner_presses_the_new_direction_after_a_step() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    assert_eq!(drag_to(&mut input, &[(124, 100)]), [Swipe::Right]);
    assert_eq!(drag_to(&mut input, &[(124, 110)]), []);
    assert_eq!(drag_to(&mut input, &[(124, 124)]), [Swipe::Down]);
}

#[test]
fn a_tap_makes_no_swipe() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    // The slop of a tap is under a step: a tap never presses a direction.
    let edge = (100 + TAP_SLOP, 100 - TAP_SLOP);
    assert_eq!(drag_to(&mut input, &[edge]), []);
    input.touch_end(1);
    assert_eq!(input.take_tap(), Some(Tap::One(edge)));
    // A drag past the slop is no tap, and a step of it is a press.
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    assert_eq!(
        drag_to(&mut input, &[(100 + SWIPE_STEP, 100)]),
        [Swipe::Right]
    );
    input.touch_end(1);
    assert_eq!(input.take_tap(), None);
}

#[test]
fn a_long_press_and_a_second_finger_make_no_swipe() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.advance(LONG_PRESS);
    assert_eq!(drag_to(&mut input, &[(200, 100)]), []);
    // Two fingers together are the two-finger tap, not a drag.
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.touch_start(2, on_game(140, 100));
    assert_eq!(drag_to(&mut input, &[(200, 100)]), []);
    // A mouse that moves with no button down is no drag either.
    let mut input = PointerInput::new();
    input.cursor(on_game(100, 100));
    input.cursor(on_game(200, 100));
    assert_eq!(input.take_swipes(SWIPE_STEP), []);
    // Nor is a right-button drag.
    let mut input = PointerInput::new();
    input.button(POINTER_RIGHT, true, on_game(100, 100));
    input.cursor(on_game(200, 100));
    assert_eq!(input.take_swipes(SWIPE_STEP), []);
    assert_eq!(input.dragging(), None);
}

#[test]
fn a_left_mouse_drag_swipes_like_a_finger() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(100, 100));
    input.cursor(on_game(150, 100));
    assert_eq!(
        input.take_swipes(SWIPE_STEP),
        [Swipe::Right, Swipe::Right],
        "50 px is two 24 px steps"
    );
    input.cursor(on_game(150, 160));
    assert_eq!(input.take_swipes(SWIPE_STEP), [Swipe::Down, Swipe::Down]);
    input.button(POINTER_LEFT, false, on_game(150, 160));
    input.cursor(on_game(250, 160));
    assert_eq!(input.take_swipes(SWIPE_STEP), [], "released: no drag");
}

#[test]
fn a_drag_nobody_asked_about_is_dropped() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.touch_move(1, on_game(190, 100));
    // A host that has no use for swipes still calls it: a script screen
    // that opens later does not get the old drag.
    assert_eq!(input.take_swipes(0), []);
    assert_eq!(input.take_swipes(SWIPE_STEP), []);
    assert_eq!(drag_to(&mut input, &[(214, 100)]), [Swipe::Right]);
}

#[test]
fn a_drag_after_the_long_press_fires_nothing_more() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(10, 10));
    input.advance(TOUCH_HOLD_DELAY);
    let mut frames = vec![frame(&mut input)];
    input.touch_move(1, on_game(20, 25));
    input.advance(LONG_PRESS);
    frames.push(frame(&mut input));
    // The right click is made where the finger is.
    assert_eq!((frames[1].x, frames[1].y, frames[1].right), (20, 25, true));
    for (x, y) in [(30, 40), (60, 90), (100, 20)] {
        input.touch_move(1, on_game(x, y));
        input.advance(MS(100));
        frames.push(frame(&mut input));
    }
    assert_eq!(press_edges(&frames), (1, 1));
    assert!(frames[1..].iter().all(|mouse| mouse.right && !mouse.left));
    assert_eq!(
        (frames[4].x, frames[4].y),
        (100, 20),
        "the position follows"
    );
}

#[test]
fn a_tap_in_the_letterbox_is_no_click() {
    let mut input = PointerInput::new();
    assert!(!input.touch_start(1, in_margin(0, 100)));
    input.advance(LONG_PRESS * 2);
    let frames = [frame(&mut input), frame(&mut input)];
    assert_eq!(press_edges(&frames), (0, 0));
    assert_eq!(input.mouse(), MouseState::NONE);
}

#[test]
fn time_without_a_finger_or_with_a_second_finger_does_not_press() {
    let mut input = PointerInput::new();
    input.advance(LONG_PRESS * 2);
    input.touch_start(1, on_game(1, 1));
    input.touch_end(1);
    input.end_frame();
    input.touch_start(2, on_game(2, 2));
    input.advance(MS(400));
    input.touch_start(3, on_game(3, 3));
    input.advance(MS(99));
    assert!(!input.mouse().right, "the clock is the first finger's");
}

#[test]
fn a_finger_lifted_soon_and_still_is_one_tap_where_it_lifted() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(MS(120));
    input.touch_move(1, on_game(44, 63));
    input.touch_end(1);
    assert_eq!(input.take_tap(), Some(Tap::One((44, 63))));
    assert_eq!(input.take_tap(), None, "taken once");
}

#[test]
fn a_long_press_a_drag_a_cancel_or_a_letterbox_touch_is_no_tap() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(LONG_PRESS);
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "long press");

    input.touch_start(1, on_game(40, 60));
    input.touch_move(1, on_game(40 + TAP_SLOP + 1, 60));
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "dragged");

    input.touch_start(1, on_game(40, 60));
    input.touch_move(1, on_game(40 + TAP_SLOP, 60 - TAP_SLOP));
    input.touch_end(1);
    assert_eq!(
        input.take_tap(),
        Some(Tap::One((60, 40))),
        "within the slop"
    );

    input.touch_start(1, on_game(40, 60));
    input.touch_cancel(1);
    assert_eq!(input.take_tap(), None, "taken over by the system");

    input.touch_start(1, in_margin(0, 60));
    input.advance(LONG_PRESS);
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "rested in the letterbox");
    input.release_all();
    assert_eq!(input.take_tap(), None);
}

#[test]
fn two_fingers_down_together_and_lifted_soon_are_a_two_finger_tap() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(MS(30));
    input.touch_start(2, on_game(200, 100));
    input.advance(MS(60));
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "one is still down");
    input.touch_end(2);
    assert_eq!(input.take_tap(), Some(Tap::Two));
    // Two fingers resting, dragging, or a third are no tap.
    input.touch_start(1, on_game(40, 60));
    input.touch_start(2, on_game(200, 100));
    input.advance(LONG_PRESS);
    input.touch_end(1);
    input.touch_end(2);
    assert_eq!(input.take_tap(), None, "resting");
    input.touch_start(1, on_game(40, 60));
    input.touch_start(2, on_game(200, 100));
    input.touch_move(2, on_game(200, 100 + TAP_SLOP + 1));
    input.touch_end(1);
    input.touch_end(2);
    assert_eq!(input.take_tap(), None, "dragged");
    for id in 1..=3 {
        input.touch_start(id, on_game(40 + 30 * i32::try_from(id).unwrap(), 60));
    }
    for id in 1..=3 {
        input.touch_end(id);
    }
    assert_eq!(input.take_tap(), None, "three fingers are the HUD's");
}

#[test]
fn a_second_finger_does_not_take_the_pointer_from_the_first() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.touch_start(2, on_game(200, 100));
    assert_eq!((input.mouse().x, input.mouse().y), (40, 60));
    assert_eq!(input.finger(), Some(1));
}

#[test]
fn a_stationary_left_click_makes_a_tap() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(5, 5));
    assert_eq!(input.take_tap(), None, "nothing until it lifts");
    input.button(POINTER_LEFT, false, on_game(5, 5));
    assert_eq!(input.take_tap(), Some(Tap::One((5, 5))));
    assert_eq!(input.take_tap(), None, "once");
    // A little jitter inside the slop is still a click, made where it lifted.
    input.button(POINTER_LEFT, true, on_game(50, 50));
    input.cursor(on_game(50 + TAP_SLOP, 50));
    input.button(POINTER_LEFT, false, on_game(50 + TAP_SLOP, 50));
    assert_eq!(input.take_tap(), Some(Tap::One((50 + TAP_SLOP, 50))));
}

#[test]
fn a_stationary_right_click_makes_a_two_finger_tap() {
    let mut input = PointerInput::new();
    input.button(POINTER_RIGHT, true, on_game(5, 5));
    input.button(POINTER_RIGHT, false, on_game(5, 5));
    assert_eq!(input.take_tap(), Some(Tap::Two));
    input.button(POINTER_RIGHT, true, on_game(5, 5));
    input.cursor(on_game(5 + TAP_SLOP + 1, 5));
    input.button(POINTER_RIGHT, false, on_game(5 + TAP_SLOP + 1, 5));
    assert_eq!(input.take_tap(), None, "a drag is no click");
    // The middle button makes none.
    input.button(POINTER_MIDDLE, true, on_game(5, 5));
    input.button(POINTER_MIDDLE, false, on_game(5, 5));
    assert_eq!(input.take_tap(), None);
}

#[test]
fn a_click_that_starts_in_a_margin_or_drags_or_is_cancelled_makes_no_tap() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, in_margin(0, 5));
    input.cursor(on_game(1, 5));
    input.button(POINTER_LEFT, false, on_game(1, 5));
    assert_eq!(input.take_tap(), None, "pressed in the margin");
    input.button(POINTER_LEFT, true, on_game(100, 100));
    input.cursor(on_game(100 + TAP_SLOP + 1, 100));
    input.button(POINTER_LEFT, false, on_game(100 + TAP_SLOP + 1, 100));
    assert_eq!(input.take_tap(), None, "dragged");
    input.button(POINTER_LEFT, true, on_game(100, 100));
    input.cancel_tap();
    input.button(POINTER_LEFT, false, on_game(100, 100));
    assert_eq!(input.take_tap(), None, "cancelled by the host");
    // A mouse click while a finger drives the pointer is the finger's.
    input.touch_start(1, on_game(10, 10));
    input.button(POINTER_LEFT, true, on_game(100, 100));
    input.button(POINTER_LEFT, false, on_game(100, 100));
    assert_eq!(input.take_tap(), None);
    // Focus lost with the button down: no phantom click afterwards.
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(9, 9));
    input.release_all();
    input.button(POINTER_LEFT, false, on_game(9, 9));
    assert_eq!(input.take_tap(), None);
}

#[test]
fn a_mouse_over_the_game_hovers_until_a_button_or_finger_goes_down() {
    let mut input = PointerInput::new();
    assert_eq!(input.hover_point(), None, "no mouse seen yet");
    input.cursor(on_game(30, 40));
    assert_eq!(input.hover_point(), Some((30, 40)));
    assert_eq!(input.touch_point(), None);
    assert_eq!(input.dragging(), None);
    input.cursor(in_margin(0, 40));
    assert_eq!(input.hover_point(), None, "off the drawn game");
    input.cursor(on_game(60, 70));
    input.button(POINTER_LEFT, true, on_game(60, 70));
    assert_eq!(input.hover_point(), None, "a button is down");
    assert_eq!(
        input.touch_point(),
        Some((60, 70)),
        "from the moment it lands"
    );
    assert_eq!(input.dragging(), None, "a click in the making");
    input.button(POINTER_LEFT, false, on_game(60, 70));
    assert_eq!(input.hover_point(), Some((60, 70)));
    assert_eq!(input.touch_point(), None);
    input.touch_start(1, on_game(5, 5));
    assert_eq!(input.hover_point(), None, "a finger is down");
    assert_eq!(input.touch_point(), Some((5, 5)));
}

#[test]
fn a_left_mouse_drag_past_the_slop_is_dragging() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(100, 100));
    input.cursor(on_game(100 + TAP_SLOP, 100));
    assert_eq!(input.dragging(), None, "still a click in the making");
    input.cursor(on_game(100 + TAP_SLOP + 4, 100));
    assert_eq!(input.dragging(), Some((100 + TAP_SLOP + 4, 100)));
    input.button(POINTER_LEFT, false, on_game(100 + TAP_SLOP + 4, 100));
    assert_eq!(input.dragging(), None);
    assert_eq!(input.take_tap(), None);
    input.button(POINTER_LEFT, true, on_game(10, 10));
    assert_eq!(input.dragging(), None, "a new press starts afresh");
}

#[test]
fn a_touch_point_follows_a_finger_until_it_long_presses_or_a_second_lands() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(10, 10));
    assert_eq!(input.touch_point(), Some((10, 10)));
    input.touch_start(2, on_game(50, 50));
    assert_eq!(input.touch_point(), None, "two fingers");
    input.touch_end(2);
    input.touch_end(1);
    input.touch_start(3, on_game(20, 20));
    input.advance(LONG_PRESS);
    assert_eq!(input.touch_point(), None, "a long press");
    input.touch_end(3);
    input.touch_start(4, on_game(30, 30));
    input.cancel_tap();
    input.touch_end(4);
    assert_eq!(input.take_tap(), None, "cancelled by the host");
}

#[test]
fn releasing_everything_lets_go_without_a_phantom_click() {
    let mut input = PointerInput::new();
    input.button(POINTER_LEFT, true, on_game(9, 9));
    input.touch_start(4, on_game(9, 9));
    input.release_all();
    assert_eq!(
        input.mouse(),
        MouseState {
            x: 9,
            y: 9,
            ..MouseState::NONE
        }
    );
    assert_eq!(input.finger(), None);
    // The mouse and a finger hold the left button together.
    input.button(POINTER_LEFT, true, on_game(9, 9));
    input.touch_start(4, on_game(9, 9));
    input.advance(TOUCH_HOLD_DELAY);
    input.button(POINTER_LEFT, false, on_game(9, 9));
    input.end_frame();
    assert!(input.mouse().left, "the finger still holds it");
}

/// A phone: `pixels_per_mm` window pixels to the millimetre, a game of `screen` pixels drawn
/// `view_width` window pixels wide (the height keeps the shape).
fn phone(pixels_per_mm: f32, screen: (u32, u32), view_width: u32) -> PointerInput {
    let mut input = PointerInput::new();
    input.set_pixels_per_mm(pixels_per_mm);
    let view_height = view_width * screen.1 / screen.0;
    input.set_view(
        &ViewRect::from_pixels(0, 0, view_width, view_height),
        screen,
    );
    input
}

/// The presses a straight drag to the right of `mm` millimetres makes, in moves of 5 game
/// pixels, as a host reads them.
fn presses_for(input: &mut PointerInput, screen: (u32, u32), view_width: u32, mm: f64) -> usize {
    let per_game = f64::from(view_width) / f64::from(screen.0);
    let per_mm = f64::from(input.pixels_per_mm_milli) / 1000.0;
    #[allow(clippy::cast_possible_truncation)]
    let total = (mm * per_mm / per_game).round() as i32;
    input.touch_start(1, on_game(20, 20));
    let mut presses = 0;
    let mut moved = 0;
    while moved < total {
        moved = (moved + 5).min(total);
        input.touch_move(1, on_game(20 + moved, 20));
        presses += input.take_swipes(input.swipe_step()).len();
    }
    presses
}

#[test]
fn a_swipe_step_is_eight_millimetres_whatever_the_density_and_the_game_size() {
    // 420 dpi (16.5 px/mm), a 320 x 240 game drawn 1080 wide: 3.375 window pixels a game pixel.
    assert_eq!(phone(16.5, (320, 240), 1080).swipe_step(), 39);
    // 305 dpi (12 px/mm), a 640 x 480 game drawn 1440 wide: 2.25 window pixels a game pixel.
    assert_eq!(phone(12.0, (640, 480), 1440).swipe_step(), 43);
    // Nothing told: the CSS pixel's size, 96 dpi, and the window the size of the game.
    assert_eq!(PointerInput::new().swipe_step(), 30);
}

#[test]
fn the_same_physical_drag_presses_the_same_count_on_two_densities_and_two_resolutions() {
    // 44 mm is five steps and a half.
    let mut small = phone(16.5, (320, 240), 1080);
    assert_eq!(presses_for(&mut small, (320, 240), 1080, 44.0), 5);
    let mut large = phone(12.0, (640, 480), 1440);
    assert_eq!(presses_for(&mut large, (640, 480), 1440, 44.0), 5);
    // And 28 mm is three and a half.
    let mut small = phone(16.5, (320, 240), 1080);
    assert_eq!(presses_for(&mut small, (320, 240), 1080, 28.0), 3);
    let mut large = phone(12.0, (640, 480), 1440);
    assert_eq!(presses_for(&mut large, (640, 480), 1440, 28.0), 3);
}

#[test]
fn the_part_of_a_step_a_move_left_over_carries_to_the_next_move() {
    let mut input = phone(16.5, (320, 240), 1080);
    assert_eq!(input.swipe_step(), 39);
    input.touch_start(1, on_game(20, 20));
    let mut press = |x: i32| {
        input.touch_move(1, on_game(x, 20));
        input.take_swipes(39)
    };
    // 100 pixels are two steps and 22 over; 17 more complete the third.
    assert_eq!(press(60), [Swipe::Right]);
    assert_eq!(press(120), [Swipe::Right]);
    assert_eq!(press(136), []);
    assert_eq!(press(137), [Swipe::Right]);
}

#[test]
fn the_swipe_sensitivity_setting_scales_the_step_and_is_held_to_its_range() {
    let mut input = phone(16.5, (320, 240), 1080);
    assert_eq!(input.swipe_step_mm(), SWIPE_STEP_MM);
    assert_eq!(input.swipe_step(), 39);
    // 12 mm on 16.5 px/mm drawn 3.375x: 58.7 game pixels.
    input.set_swipe_step_mm(12.0);
    assert_eq!(input.swipe_step_mm(), 12.0);
    assert_eq!(input.swipe_step(), 59);
    // Past the range: held to 16 mm, 78.2 game pixels.
    input.set_swipe_step_mm(40.0);
    assert_eq!(input.swipe_step_mm(), SWIPE_STEP_MAX_MM);
    assert_eq!(input.swipe_step(), 78);
    // Under it: held to 4 mm, which is a tap's wander here, so the step stays one past it.
    input.set_swipe_step_mm(0.5);
    assert_eq!(input.swipe_step_mm(), SWIPE_STEP_MIN_MM);
    assert_eq!(input.swipe_step(), input.tap_slop() + 1);
    // No number: back to the host default.
    input.set_swipe_step_mm(f32::NAN);
    assert_eq!(input.swipe_step_mm(), SWIPE_STEP_MM);
    assert_eq!(input.swipe_step(), 39);
}

#[test]
fn a_swipe_step_is_never_under_a_taps_wander() {
    // A low density and a big game on a small view: 8 mm would be 8 game pixels.
    assert_eq!(phone(1.0, (320, 240), 320).swipe_step(), TAP_SLOP + 1);
}

#[test]
fn a_taps_slop_is_four_millimetres_and_never_under_twenty_game_pixels() {
    // 16 px/mm, a 1920 x 1080 game drawn 2400 wide: 64 window pixels are 51 game pixels.
    assert_eq!(phone(16.0, (1920, 1080), 2400).tap_slop(), 51);
    // 12 px/mm, 640 x 480 drawn 1440 wide: 48 window pixels are 21 game pixels.
    assert_eq!(phone(12.0, (640, 480), 1440).tap_slop(), 21);
    // A small game drawn large, and a front end that told nothing, keep the floor.
    assert_eq!(phone(12.0, (320, 240), 1440).tap_slop(), TAP_SLOP);
    assert_eq!(PointerInput::new().tap_slop(), TAP_SLOP);
}

#[test]
fn a_finger_and_a_mouse_wander_four_millimetres_on_a_large_game_and_still_tap() {
    let large = || phone(16.0, (1920, 1080), 2400);
    let slop = large().tap_slop();
    let (inside, past) = ((100 + slop, 100 - slop), (100 + slop + 1, 100));

    let mut finger = large();
    finger.touch_start(1, on_game(100, 100));
    finger.touch_move(1, on_game(inside.0, inside.1));
    assert_eq!(finger.dragging(), None);
    finger.touch_end(1);
    assert_eq!(finger.take_tap(), Some(Tap::One(inside)));
    finger.touch_start(1, on_game(100, 100));
    finger.touch_move(1, on_game(past.0, past.1));
    assert_eq!(finger.dragging(), Some(past));
    // The drag's first press is still a whole swipe step away.
    assert!(finger.swipe_step() > slop);
    assert_eq!(finger.take_swipes(finger.swipe_step()), []);
    finger.touch_end(1);
    assert_eq!(finger.take_tap(), None);

    let mut mouse = large();
    mouse.button(POINTER_LEFT, true, on_game(100, 100));
    mouse.cursor(on_game(inside.0, inside.1));
    mouse.button(POINTER_LEFT, false, on_game(inside.0, inside.1));
    assert_eq!(mouse.take_tap(), Some(Tap::One(inside)));
    mouse.button(POINTER_LEFT, true, on_game(100, 100));
    mouse.cursor(on_game(past.0, past.1));
    mouse.button(POINTER_LEFT, false, on_game(past.0, past.1));
    assert_eq!(mouse.take_tap(), None);
}

#[test]
fn a_density_that_is_not_a_number_above_zero_is_ignored() {
    let mut input = PointerInput::new();
    for bad in [0.0, -3.0, f32::NAN, f32::INFINITY] {
        input.set_pixels_per_mm(bad);
        assert_eq!(input.swipe_step(), 30, "{bad}");
    }
}

#[test]
fn a_finger_is_dragging_once_it_has_wandered_past_a_taps_slop() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    assert_eq!(input.dragging(), None);
    input.touch_move(1, on_game(100 + TAP_SLOP, 100));
    assert_eq!(input.dragging(), None, "still a tap in the making");
    input.touch_move(1, on_game(100 + TAP_SLOP + 4, 100));
    assert_eq!(input.dragging(), Some((100 + TAP_SLOP + 4, 100)));
    input.touch_end(1);
    assert_eq!(input.dragging(), None);
    // Two fingers and a long press are no drag.
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.touch_start(2, on_game(140, 100));
    input.touch_move(1, on_game(200, 100));
    assert_eq!(input.dragging(), None);
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.advance(LONG_PRESS);
    input.touch_move(1, on_game(200, 100));
    assert_eq!(input.dragging(), None);
}
/// A finger moved one `px` per frame for `frames` 60 Hz frames, the way a front end feeds it:
/// a move, then the frame's time.
fn drag_right(input: &mut PointerInput, from: i32, px: i32, frames: i32) {
    for frame in 1..=frames {
        input.touch_move(1, on_game(from + px * frame, 100));
        input.advance(Duration::from_micros(16_700));
    }
}

#[test]
fn a_drag_that_lasts_past_the_long_press_time_keeps_dragging_and_swiping() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(0, 100));
    drag_right(&mut input, 0, 2, 120);
    assert!(input.dragging().is_some(), "2 s of drag is still a drag");
    assert!(!input.mouse().right, "a moving finger is no right click");
    let swipes = input.take_swipes(24);
    assert_eq!(
        swipes,
        vec![Swipe::Right; 10],
        "240 px of travel, 24 px a press"
    );
}

#[test]
fn a_slow_drag_whose_first_step_takes_over_half_a_second_still_presses() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(0, 100));
    // 1 px a frame: the 48 px step takes 0.8 s.
    drag_right(&mut input, 0, 1, 60);
    assert_eq!(input.take_swipes(48), vec![Swipe::Right]);
}

#[test]
fn a_drift_cancels_the_long_press_for_the_whole_gesture() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(0, 100));
    input.touch_move(1, on_game(TAP_SLOP + 1, 100));
    input.advance(LONG_PRESS * 3);
    input.touch_move(1, on_game(0, 100));
    input.advance(LONG_PRESS * 3);
    assert!(
        !input.mouse().right,
        "back on the landing point, still no long press"
    );
    input.touch_end(1);
    // The next gesture starts clean: a still finger long-presses again.
    input.touch_start(1, on_game(0, 100));
    input.advance(LONG_PRESS);
    assert!(input.mouse().right);
}

/// Moves each `(finger, x, y)` on the game, in order.
fn move_fingers(input: &mut PointerInput, moves: &[(u64, i32, i32)]) {
    for &(id, x, y) in moves {
        input.touch_move(id, on_game(x, y));
    }
}

/// `count` fingers side by side at height 100, landed together.
fn fingers_down(count: u64) -> PointerInput {
    let mut input = PointerInput::new();
    for id in 1..=count {
        input.touch_start(id, on_game(column(id), 100));
    }
    input
}

fn column(id: u64) -> i32 {
    60 * i32::try_from(id).unwrap()
}

/// Moves fingers `1..=count` of [`fingers_down`] to `dy` below where they landed, and `dx`
/// beside it, one after the other.
fn slide(input: &mut PointerInput, count: u64, (dx, dy): (i32, i32)) {
    for id in 1..=count {
        input.touch_move(id, on_game(column(id) + dx, 100 + dy));
    }
}

fn lift(input: &mut PointerInput, count: u64) {
    for id in 1..=count {
        input.touch_end(id);
    }
}

#[test]
fn two_fingers_dragged_turn_the_wheel_up_for_up_and_make_no_tap() {
    for (direction, wheel) in [(-1, 1), (1, -1)] {
        let mut input = fingers_down(2);
        let step = input.swipe_step();
        slide(&mut input, 2, (0, direction * (step - 1)));
        assert_eq!(input.mouse().wheel, 0, "short of a step");
        slide(&mut input, 2, (0, direction * step));
        assert_eq!(input.mouse().wheel, wheel);
        lift(&mut input, 2);
        assert_eq!(input.take_tap(), None, "a scroll is no two-finger tap");
    }
}

#[test]
fn the_wheel_counts_one_notch_a_step_of_the_average_and_carries_the_remainder() {
    let mut input = fingers_down(2);
    let step = input.swipe_step();
    // One finger alone moves the average half as far.
    move_fingers(&mut input, &[(2, column(2), 100 - 2 * step + 1)]);
    assert_eq!(input.mouse().wheel, 0);
    move_fingers(&mut input, &[(2, column(2), 100 - 2 * step)]);
    assert_eq!(input.mouse().wheel, 1);
    input.end_frame();
    // Two and a half steps more, then the other half.
    slide(&mut input, 2, (0, -(3 * step + step / 2)));
    assert_eq!(input.mouse().wheel, 2);
    input.end_frame();
    slide(&mut input, 2, (0, -4 * step));
    assert_eq!(input.mouse().wheel, 1);
    input.end_frame();
    // Back down the way it came turns the wheel back.
    slide(&mut input, 2, (0, -2 * step));
    assert_eq!(input.mouse().wheel, -2);
}

#[test]
fn a_drag_across_or_of_one_or_three_fingers_turns_no_wheel() {
    for count in [1, 3] {
        let mut input = fingers_down(count);
        let step = input.swipe_step();
        slide(&mut input, count, (0, -3 * step));
        assert_eq!(input.mouse().wheel, 0, "{count} fingers");
    }
    let mut input = fingers_down(2);
    let step = input.swipe_step();
    slide(&mut input, 2, (3 * step, -2 * step));
    assert_eq!(input.mouse().wheel, 0, "more across than up");
    // A pinch moves no average.
    let mut input = fingers_down(2);
    move_fingers(
        &mut input,
        &[(1, column(1), 100 - step), (2, column(2), 100 + step)],
    );
    assert_eq!(input.mouse().wheel, 0, "a pinch");
    // Two left of three: the gesture had more.
    let mut input = fingers_down(3);
    input.touch_end(3);
    slide(&mut input, 2, (0, -3 * step));
    assert_eq!(input.mouse().wheel, 0, "after a third finger");
}

#[test]
fn two_fingers_in_a_side_bar_turn_the_wheel_and_click_nothing() {
    let mut input = PointerInput::new();
    let step = input.swipe_step();
    assert!(!input.touch_start(1, in_margin(0, 150)));
    assert!(!input.touch_start(2, in_margin(0, 190)));
    input.touch_move(1, in_margin(0, 150 - step));
    input.touch_move(2, in_margin(0, 190 - step));
    let mouse = input.mouse();
    assert_eq!((mouse.wheel, mouse.left, mouse.right), (1, false, false));
    assert_eq!((mouse.x, mouse.y), (0, 0), "the pointer stays");
    lift(&mut input, 2);
    assert_eq!(input.take_tap(), None);
}

#[test]
fn three_fingers_swiped_down_ask_for_the_settings_once_a_gesture() {
    let mut input = fingers_down(3);
    let step = input.swipe_step();
    slide(&mut input, 3, (0, 2 * step - 1));
    assert!(!input.take_settings_gesture(), "short of two steps");
    slide(&mut input, 3, (0, 2 * step));
    assert!(input.take_settings_gesture());
    assert!(!input.take_settings_gesture(), "taken once");
    slide(&mut input, 3, (0, 6 * step));
    assert!(!input.take_settings_gesture(), "once a gesture");
    lift(&mut input, 3);
    assert_eq!(input.take_tap(), None);
    assert_eq!(input.mouse().wheel, 0);
    // The next gesture may ask again.
    for id in 1..=3 {
        input.touch_start(id, on_game(column(id), 100));
    }
    slide(&mut input, 3, (0, 2 * step));
    assert!(input.take_settings_gesture());
}

#[test]
fn a_swipe_up_or_across_or_of_two_or_four_fingers_asks_for_no_settings() {
    for (count, travel) in [(3, (0, -3)), (3, (4, 3)), (2, (0, 3)), (4, (0, 3))] {
        let mut input = fingers_down(count);
        let step = input.swipe_step();
        slide(&mut input, count, (travel.0 * step, travel.1 * step));
        assert!(
            !input.take_settings_gesture(),
            "{count} fingers by {travel:?} steps"
        );
    }
    let mut input = fingers_down(3);
    let step = input.swipe_step();
    slide(&mut input, 3, (0, 3 * step));
    input.release_all();
    assert!(!input.take_settings_gesture(), "dropped with the focus");
}

#[test]
fn one_finger_tapping_a_margin_is_a_margin_tap_and_no_click() {
    let mut input = PointerInput::new();
    assert!(!input.touch_start(1, in_margin(0, 100)));
    let mut frames = vec![frame(&mut input)];
    input.advance(MS(80));
    input.touch_move(1, in_margin(0, 100 + TAP_SLOP));
    assert_eq!((input.finger(), input.dragging()), (None, None));
    assert_eq!((input.touch_point(), input.hover_point()), (None, None));
    input.touch_end(1);
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (0, 0));
    assert_eq!(frames[1], MouseState::NONE);
    assert_eq!(input.take_tap(), Some(Tap::Margin));
    assert_eq!(input.take_tap(), None, "taken once");
}

#[test]
fn a_margin_finger_that_drags_rests_or_is_cancelled_makes_no_tap() {
    let mut input = PointerInput::new();
    input.touch_start(1, in_margin(0, 100));
    input.touch_move(1, in_margin(0, 101 + TAP_SLOP));
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "dragged");
    input.touch_start(1, in_margin(0, 100));
    input.advance(LONG_PRESS);
    input.touch_end(1);
    assert_eq!(input.take_tap(), None, "rested");
    assert!(!input.mouse().right, "no long press from a margin");
    input.touch_start(1, in_margin(0, 100));
    input.touch_cancel(1);
    assert_eq!(input.take_tap(), None, "cancelled");
}

#[test]
fn a_two_finger_tap_counts_the_fingers_in_the_margins() {
    // One on the game and one in a margin, in either order, and both in margins.
    let places = [
        [on_game(40, 60), in_margin(319, 60)],
        [in_margin(0, 60), on_game(40, 60)],
        [in_margin(0, 60), in_margin(319, 60)],
    ];
    for [first, second] in places {
        let mut input = PointerInput::new();
        input.touch_start(1, first);
        input.advance(MS(30));
        input.touch_start(2, second);
        input.advance(MS(60));
        lift(&mut input, 2);
        assert_eq!(input.take_tap(), Some(Tap::Two), "{first:?} {second:?}");
    }
}

#[test]
fn a_thumb_resting_in_a_margin_takes_no_taps_away() {
    let mut input = PointerInput::new();
    input.touch_start(9, in_margin(0, 200));
    input.advance(LONG_PRESS);
    for _ in 0..2 {
        assert!(input.touch_start(1, on_game(40, 60)));
        input.advance(MS(80));
        input.touch_end(1);
        assert_eq!(input.take_tap(), Some(Tap::One((40, 60))));
    }
    // It is no part of anything any more: its moves and its lift do nothing.
    input.touch_move(9, in_margin(0, 100));
    input.touch_end(9);
    assert_eq!(input.take_tap(), None);
    // Nor does one keep another margin from being tapped.
    input.touch_start(9, in_margin(0, 200));
    input.advance(LONG_PRESS);
    input.touch_start(1, in_margin(319, 60));
    input.touch_end(1);
    assert_eq!(input.take_tap(), Some(Tap::Margin));
}

#[test]
fn a_palm_landing_in_a_margin_leaves_a_drag_or_a_long_press_alone() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.touch_move(1, on_game(100, 150));
    assert!(!input.touch_start(9, in_margin(0, 200)));
    assert_eq!(input.dragging(), Some((100, 150)), "still one finger");
    input.touch_cancel(9);
    input.touch_move(1, on_game(100, 190));
    assert_eq!(input.dragging(), Some((100, 190)));

    // A finger that has rested into the right button.
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.advance(LONG_PRESS);
    input.touch_start(9, in_margin(0, 200));
    input.touch_move(9, in_margin(0, 20));
    assert!(input.mouse().right);

    // A palm the system cancels does not spoil a tap it was no part of.
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 100));
    input.touch_cancel(9);
    input.touch_end(1);
    assert_eq!(input.take_tap(), Some(Tap::One((100, 100))));
}

/// `info`: what `Info(0x3000, 7)` would read on each frame, from whether the left button is
/// down on it: 2 on the down edge, 1 while held, 0 up.
fn left_states(frames: &[MouseState]) -> Vec<u8> {
    let mut was = false;
    frames
        .iter()
        .map(|mouse| {
            let state = match (was, mouse.left) {
                (_, false) => 0,
                (false, true) => 2,
                (true, true) => 1,
            };
            was = mouse.left;
            state
        })
        .collect()
}

/// `count` frames of `input`, each followed by a 60 Hz frame's time.
fn run_frames(input: &mut PointerInput, count: usize) -> Vec<MouseState> {
    (0..count)
        .map(|_| {
            let seen = frame(input);
            input.advance(Duration::from_micros(16_700));
            seen
        })
        .collect()
}

#[test]
fn the_hold_delay_is_shorter_than_any_long_press() {
    assert!(TOUCH_HOLD_DELAY < MS(u64::from(MIN_LONG_PRESS_MS)));
}

#[test]
fn a_clean_tap_is_two_frames_of_the_left_button_after_the_lift() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    let down = run_frames(&mut input, 5);
    assert!(down.iter().all(|mouse| !mouse.left && mouse.inside));
    assert!(down.iter().all(|mouse| (mouse.x, mouse.y) == (40, 60)));
    input.touch_end(1);
    let lifted = run_frames(&mut input, 3);
    assert_eq!(left_states(&lifted), [2, 1, 0]);
    for mouse in &lifted[..2] {
        assert_eq!((mouse.x, mouse.y, mouse.inside), (40, 60, true));
    }
    assert!(!lifted[2].inside);
    assert_eq!(press_edges(&[down, lifted].concat()), (1, 0));
}

#[test]
fn a_tap_lifted_just_past_the_hold_delay_is_the_same_two_frame_click() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    let mut frames = vec![frame(&mut input)];
    input.advance(MS(125));
    frames.push(frame(&mut input));
    input.touch_end(1);
    frames.extend(run_frames(&mut input, 3));
    assert_eq!(left_states(&frames), [0, 2, 1, 0, 0]);
    assert_eq!(press_edges(&frames), (1, 0));
}

#[test]
fn a_hold_lifted_before_any_frame_saw_it_is_still_two_frames() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(TOUCH_HOLD_DELAY);
    input.touch_end(1);
    assert_eq!(left_states(&run_frames(&mut input, 3)), [2, 1, 0]);
}

#[test]
fn a_deliberate_hold_is_down_from_the_hold_delay_to_the_lift() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    let mut frames = vec![frame(&mut input)];
    input.advance(TOUCH_HOLD_DELAY - MS(1));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (0, 0));
    input.advance(MS(1));
    frames.extend(run_frames(&mut input, 10));
    assert!(frames[2..].iter().all(|mouse| mouse.left && !mouse.right));
    input.touch_end(1);
    frames.extend(run_frames(&mut input, 3));
    assert!(frames[12..].iter().all(|mouse| !mouse.left), "no more");
    assert_eq!(press_edges(&frames), (1, 0));
}

#[test]
fn a_hold_then_a_drag_keeps_the_left_button_and_never_turns_right() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(TOUCH_HOLD_DELAY);
    let mut frames = vec![frame(&mut input)];
    input.touch_move(1, on_game(40 + TAP_SLOP + 10, 60));
    frames.push(frame(&mut input));
    input.advance(LONG_PRESS * 2);
    frames.push(frame(&mut input));
    assert!(frames.iter().all(|mouse| mouse.left && !mouse.right));
    assert_eq!(frames[2].x, 40 + TAP_SLOP + 10);
    input.touch_end(1);
    assert!(!frame(&mut input).left);
    assert_eq!(input.take_tap(), None);
}

#[test]
fn a_fast_drag_never_presses_a_button() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(40, 60));
    input.advance(MS(60));
    let mut frames = vec![frame(&mut input)];
    input.touch_move(1, on_game(40, 60 + TAP_SLOP + 10));
    frames.extend(run_frames(&mut input, 50));
    // Back where it landed: it has still been a drag.
    input.touch_move(1, on_game(40, 60));
    frames.extend(run_frames(&mut input, 3));
    input.touch_end(1);
    frames.extend(run_frames(&mut input, 3));
    assert_eq!(press_edges(&frames), (0, 0));
}

#[test]
fn a_two_finger_tap_or_scroll_whose_fingers_land_apart_never_clicks_left() {
    for apart in [16, 48, 80] {
        for scroll in [false, true] {
            for driver_lifts_first in [true, false] {
                let mut input = PointerInput::new();
                input.touch_start(1, on_game(100, 150));
                input.advance(MS(apart));
                let mut frames = vec![frame(&mut input)];
                input.touch_start(2, on_game(150, 150));
                input.advance(MS(60));
                frames.push(frame(&mut input));
                if scroll {
                    input.touch_move(1, on_game(100, 50));
                    input.touch_move(2, on_game(150, 50));
                    let scrolled = frame(&mut input);
                    assert!(scrolled.wheel > 0);
                    frames.push(scrolled);
                    // Long past the hold delay.
                    input.advance(MS(200));
                    frames.push(frame(&mut input));
                }
                let order = if driver_lifts_first { [1, 2] } else { [2, 1] };
                for id in order {
                    input.touch_end(id);
                    frames.extend(run_frames(&mut input, 3));
                }
                let case = (apart, scroll, driver_lifts_first);
                // A tap is one right click; a scroll clicks nothing.
                let right = usize::from(!scroll);
                assert_eq!(press_edges(&frames), (0, right), "{case:?}");
                let tap = (!scroll).then_some(Tap::Two);
                assert_eq!(input.take_tap(), tap, "{case:?}");
            }
        }
    }
}

#[test]
fn a_hovering_tap_is_two_frames_and_a_hovering_hold_is_only_the_right_button() {
    let mut input = hover_input();
    input.touch_start(1, on_game(10, 10));
    input.advance(MS(150));
    assert!(!frame(&mut input).left, "never held");
    input.touch_end(1);
    assert_eq!(left_states(&run_frames(&mut input, 3)), [2, 1, 0]);
    input.touch_start(2, on_game(10, 10));
    let mut frames = run_frames(&mut input, 40);
    input.touch_end(2);
    frames.extend(run_frames(&mut input, 3));
    assert_eq!(press_edges(&frames), (0, 1));
}

#[test]
fn with_the_conversion_off_the_left_button_goes_down_with_the_finger() {
    let mut input = PointerInput::new();
    input.set_touch_conversion(false);
    input.touch_start(1, on_game(10, 10));
    assert!(input.mouse().left, "no wait for the hold delay");
    let mut frames = vec![frame(&mut input)];
    input.advance(LONG_PRESS * 2);
    frames.push(frame(&mut input));
    assert!(frames.iter().all(|mouse| mouse.left && !mouse.right));
    input.touch_end(1);
    assert!(!frame(&mut input).left);
    // A tap between two frames is the pointer's one latched press, with nothing added.
    input.touch_start(2, on_game(10, 10));
    input.touch_end(2);
    assert_eq!(left_states(&run_frames(&mut input, 2)), [2, 0]);
}

#[test]
fn a_conversion_switched_under_a_resting_finger_does_not_press_twice() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(10, 10));
    let mut frames = vec![frame(&mut input)];
    input.set_touch_conversion(false);
    frames.push(frame(&mut input));
    assert!(frames[1].left, "the touch itself, at once");
    // Front ends set it again before every tick.
    input.set_touch_conversion(false);
    input.set_touch_conversion(true);
    input.advance(MS(16));
    frames.push(frame(&mut input));
    assert_eq!(press_edges(&frames), (1, 0));
    assert!(frames[2].left);
}

#[test]
fn a_new_finger_a_button_or_a_release_ends_a_taps_click() {
    let tapped = || {
        let mut input = PointerInput::new();
        input.touch_start(1, on_game(10, 10));
        input.touch_end(1);
        assert!(frame(&mut input).left, "the click's first frame");
        input
    };
    let mut input = tapped();
    input.touch_start(2, on_game(200, 100));
    let seen = frame(&mut input);
    assert_eq!((seen.x, seen.y, seen.left), (200, 100, false));
    assert_eq!((seen.dx, seen.dy), (0, 0));
    // So the second tap is a press of its own.
    input.touch_end(2);
    assert_eq!(left_states(&run_frames(&mut input, 3)), [2, 1, 0]);

    let mut input = tapped();
    input.button(POINTER_RIGHT, true, on_game(50, 50));
    let seen = frame(&mut input);
    assert_eq!((seen.x, seen.left, seen.right), (50, false, true));

    let mut input = tapped();
    input.release_all();
    assert!(!input.mouse().left);

    // A finger in a margin is not on the game: the click goes on.
    let mut input = tapped();
    input.touch_start(2, in_margin(0, 100));
    assert!(frame(&mut input).left);
}

#[test]
fn a_taps_click_keeps_the_wheel_and_a_cancelled_hold_is_not_drawn_out() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(10, 10));
    input.touch_end(1);
    input.add_wheel(2);
    let seen = frame(&mut input);
    assert_eq!((seen.left, seen.wheel), (true, 2));

    let mut input = PointerInput::new();
    input.touch_start(1, on_game(10, 10));
    input.advance(TOUCH_HOLD_DELAY);
    assert!(frame(&mut input).left);
    input.touch_cancel(1);
    assert!(!frame(&mut input).left);
}

/// Two fingers that land together on the game and stay still for `rest`, lifted in `order`:
/// the frames the game sees from the landing to three frames after the last lift.
fn two_finger_gesture(
    input: &mut PointerInput,
    rest: Duration,
    order: [u64; 2],
) -> Vec<MouseState> {
    input.touch_start(1, on_game(100, 150));
    input.touch_start(2, on_game(150, 150));
    let mut frames = vec![frame(input)];
    input.advance(rest);
    frames.push(frame(input));
    for id in order {
        input.touch_end(id);
        frames.extend(run_frames(input, 3));
    }
    frames
}

fn right_states(frames: &[MouseState]) -> Vec<bool> {
    frames.iter().map(|mouse| mouse.right).collect()
}

#[test]
fn a_two_finger_tap_is_two_frames_of_the_right_button_whichever_finger_lifts_last() {
    for order in [[1, 2], [2, 1]] {
        let mut input = PointerInput::new();
        let frames = two_finger_gesture(&mut input, MS(60), order);
        assert_eq!(press_edges(&frames), (0, 1), "{order:?}");
        assert!(frames.iter().all(|mouse| !mouse.left), "{order:?}");
        // Landing, resting, the first lift's three frames, then the tap's click.
        assert_eq!(right_states(&frames[5..]), [true, true, false], "{order:?}");
        assert!(frames[5].inside, "{order:?}");
        assert_eq!(input.take_tap(), Some(Tap::Two), "{order:?}");
    }
}

#[test]
fn a_two_finger_tap_clicks_nothing_with_the_two_finger_cancel_off() {
    for order in [[1, 2], [2, 1]] {
        let mut input = PointerInput::new();
        input.set_two_finger_cancel(false);
        let frames = two_finger_gesture(&mut input, MS(60), order);
        assert_eq!(press_edges(&frames), (0, 0), "{order:?}");
        assert_eq!(input.take_tap(), Some(Tap::Two), "the tap is still made");
    }
}

#[test]
fn a_two_finger_tap_clicks_nothing_with_the_conversion_off_but_the_finger_itself() {
    let mut input = PointerInput::new();
    input.set_touch_conversion(false);
    let frames = two_finger_gesture(&mut input, MS(60), [2, 1]);
    assert_eq!(
        press_edges(&frames),
        (1, 0),
        "only the raw finger's left button"
    );
}

#[test]
fn a_two_finger_long_hold_or_scroll_is_no_right_click() {
    for order in [[1, 2], [2, 1]] {
        let mut input = PointerInput::new();
        let frames = two_finger_gesture(&mut input, LONG_PRESS, order);
        // The driving finger's own long press may hold the right button while it rests, but
        // once both are up no two-finger click follows.
        assert!(
            frames[5..].iter().all(|mouse| !mouse.right),
            "held {order:?}"
        );
        assert_eq!(input.take_tap(), None);

        let mut input = PointerInput::new();
        input.touch_start(1, on_game(100, 150));
        input.touch_start(2, on_game(150, 150));
        let mut frames = vec![frame(&mut input)];
        input.touch_move(1, on_game(100, 50));
        input.touch_move(2, on_game(150, 50));
        let scrolled = frame(&mut input);
        assert!(scrolled.wheel > 0);
        frames.push(scrolled);
        for id in order {
            input.touch_end(id);
            frames.extend(run_frames(&mut input, 3));
        }
        assert_eq!(press_edges(&frames), (0, 0), "scrolled {order:?}");
        assert_eq!(input.take_tap(), None);
    }
}

#[test]
fn a_three_finger_tap_is_no_right_click() {
    let mut input = PointerInput::new();
    input.touch_start(1, on_game(100, 150));
    input.touch_start(2, on_game(150, 150));
    input.touch_start(3, on_game(200, 150));
    let mut frames = vec![frame(&mut input)];
    for id in [3, 2, 1] {
        input.touch_end(id);
        frames.extend(run_frames(&mut input, 3));
    }
    assert_eq!(press_edges(&frames), (0, 0));
}
