use super::*;
use pretty_assertions::assert_eq;
use wolf_host::custom_controls::TouchPreset;
use wolf_host::settings::{ButtonLayout, PlayerSettings};

/// A 2400 x 1080 landscape phone.
const W: u32 = 2400;
const H: u32 = 1080;

fn tracker() -> TouchTracker {
    TouchTracker::new(W, H)
}

/// A point `dx`, `dy` pixels from the D-pad's center.
fn from_dpad(t: &TouchTracker, dx: f64, dy: f64) -> (f64, f64) {
    let c = t.layout().dpad;
    (c.x + dx, c.y + dy)
}

fn center(circle: Circle) -> (f64, f64) {
    (circle.x, circle.y)
}

/// The game keys alone, without the keyboard bits.
fn buttons(snapshot: InputSnapshot) -> InputSnapshot {
    InputSnapshot {
        keys: InputSnapshot::default().keys,
        ..snapshot
    }
}

fn key_held(snapshot: &InputSnapshot, name: &str) -> bool {
    snapshot.keys.is_held(wolf_core::dik_code(name).unwrap())
}

fn reading(sub: bool, button_4: bool, keyboard: bool) -> wolf_core::KeyRequirements {
    wolf_core::KeyRequirements {
        confirm: true,
        cancel: true,
        sub,
        button_4,
        keyboard,
        ..wolf_core::KeyRequirements::NONE
    }
}

#[test]
fn the_pad_follows_what_the_game_reads() {
    assert_eq!(PadMode::of(&reading(false, false, false)), PadMode::Two);
    assert_eq!(PadMode::of(&reading(true, false, false)), PadMode::Three);
    assert_eq!(PadMode::of(&reading(true, true, false)), PadMode::Four);
    // The keyboard may want Shift: every button stays.
    assert_eq!(PadMode::of(&reading(false, false, true)), PadMode::Classic);
    let extended = wolf_core::KeyRequirements {
        extended_buttons: true,
        ..reading(false, false, false)
    };
    assert_eq!(PadMode::of(&extended), PadMode::Four);
}

#[test]
fn a_packs_button_layout_names_the_pad_and_auto_names_none() {
    assert_eq!(PadMode::from_layout(PadButtonLayout::Auto), None);
    assert_eq!(
        PadMode::from_layout(PadButtonLayout::Two),
        Some(PadMode::Two)
    );
    assert_eq!(
        PadMode::from_layout(PadButtonLayout::Three),
        Some(PadMode::Three)
    );
    assert_eq!(
        PadMode::from_layout(PadButtonLayout::Four),
        Some(PadMode::Four)
    );
    assert_eq!(
        PadMode::from_layout(PadButtonLayout::Classic),
        Some(PadMode::Classic)
    );
    // Every layout but Auto has a pad.
    for layout in PadButtonLayout::ALL {
        assert_eq!(
            PadMode::from_layout(layout).is_some(),
            layout != PadButtonLayout::Auto,
            "{layout:?}"
        );
    }
}

#[test]
fn a_pad_shows_only_the_buttons_of_its_mode() {
    let shown = |mode: PadMode| {
        let layout = HudLayout::new(W, H).with_mode(mode);
        TouchControl::BUTTONS
            .into_iter()
            .filter(|&control| layout.button(control).is_some())
            .collect::<Vec<_>>()
    };
    use TouchControl::{Cancel, Confirm, Dash, Sub};
    assert_eq!(shown(PadMode::Classic), [Confirm, Cancel, Sub, Dash]);
    assert_eq!(shown(PadMode::Two), [Confirm, Cancel]);
    assert_eq!(shown(PadMode::Three), [Confirm, Cancel, Sub]);
    assert_eq!(shown(PadMode::Four), [Confirm, Cancel, Sub, Dash]);
}

#[test]
fn a_button_that_is_gone_is_the_game() {
    let mut t = tracker();
    let dash = center(t.layout().dash);
    t.set_mode(PadMode::Two);
    assert_eq!(t.layout().classify(dash.0, dash.1), TouchControl::GameArea);
    assert_eq!(t.mode(), PadMode::Two);
    // The mode outlives a resize and a change of the player's options.
    t.resize(W / 2, H / 2);
    assert_eq!(t.layout().mode, PadMode::Two);
    t.set_options(PadOptions {
        scale: 1.2,
        ..PadOptions::default()
    });
    assert_eq!(t.layout().mode, PadMode::Two);
}

#[test]
fn a_new_pad_waits_for_the_finger_on_a_button_it_would_change() {
    // The controls scan ends while the player holds Shift: it must not become button 4, and it
    // must not be let go of either.
    for next in [PadMode::Two, PadMode::Three, PadMode::Four] {
        let mut t = tracker();
        let dash = center(t.layout().dash);
        t.press(1, dash.0, dash.1);
        let held = t.snapshot();
        t.set_mode(next);
        assert_eq!(t.snapshot(), held, "{next:?}");
        t.release(1);
        assert_eq!(t.mode(), next);
        assert_eq!(t.layout().mode, next);
        assert!(!t.snapshot().sub);
    }
}

#[test]
fn a_new_pad_waits_for_a_latched_dash() {
    let mut t = tracker();
    t.set_preset(TouchPreset::DashStaysOn);
    let dash = center(t.layout().dash);
    t.press(1, dash.0, dash.1);
    t.release(1);
    t.set_mode(PadMode::Four);
    assert!(t.snapshot().sub, "still Dash");
    assert_eq!(t.snapshot().pad_buttons & 0b1000, 0);
    t.press(1, dash.0, dash.1);
    t.release(1);
    assert_eq!(t.mode(), PadMode::Four);
    assert_eq!(t.snapshot().pad_buttons, 0);
}

#[test]
fn a_new_pad_leaves_confirm_and_cancel_held_where_they_are() {
    for preset in [
        TouchPreset::Automatic,
        TouchPreset::Simple,
        TouchPreset::DashStaysOn,
        TouchPreset::TapToWalk,
    ] {
        for (left_handed, confirm_right) in [(false, false), (false, true), (true, false)] {
            for next in [PadMode::Two, PadMode::Three, PadMode::Four] {
                let mut t = tracker();
                t.set_preset(preset);
                t.set_options(PadOptions {
                    left_handed,
                    confirm_right,
                    ..PadOptions::default()
                });
                let confirm = center(t.layout().confirm);
                let cancel = center(t.layout().cancel);
                t.press(1, confirm.0, confirm.1);
                t.press(2, cancel.0, cancel.1);
                let held = buttons(t.snapshot());
                t.set_mode(next);
                assert_eq!(buttons(t.snapshot()), held, "{preset:?} {next:?}");
                assert_eq!(t.mode(), next, "nothing held would change");
                assert_eq!(center(t.layout().confirm), confirm);
                assert_eq!(center(t.layout().cancel), cancel);
            }
        }
    }
}

#[test]
fn the_fourth_button_is_pad_button_4_and_not_dash() {
    let mut t = tracker();
    t.set_mode(PadMode::Four);
    let fourth = center(t.layout().dash);
    t.press(1, fourth.0, fourth.1);
    let snapshot = t.snapshot();
    assert_eq!(snapshot.pad_buttons, 0b1000);
    assert!(!snapshot.sub, "button 4 is not Sub");
    assert!(!key_held(&snapshot, "ShiftLeft"));

    // In the classic pad that circle is Dash, which is Sub for the game.
    let mut t = tracker();
    let dash = center(t.layout().dash);
    t.press(1, dash.0, dash.1);
    let snapshot = t.snapshot();
    assert!(snapshot.sub && key_held(&snapshot, "ShiftLeft"));
    assert_eq!(snapshot.pad_buttons, 0);
}

#[test]
fn the_buttons_are_pad_buttons_1_to_3() {
    let mut t = tracker();
    for (id, circle, bit) in [
        (1, t.layout().confirm, 0b001),
        (2, t.layout().cancel, 0b010),
        (3, t.layout().sub, 0b100),
    ] {
        let at = center(circle);
        t.press(id, at.0, at.1);
        assert_eq!(t.snapshot().pad_buttons, bit);
        t.release(id);
    }
}

#[test]
fn controls_sit_in_the_lower_corners() {
    let layout = HudLayout::new(W, H);
    let (w, h) = (f64::from(W), f64::from(H));
    assert!(layout.dpad.x < w / 4.0 && layout.dpad.y > h / 2.0);
    for control in TouchControl::BUTTONS {
        let c = layout.button(control).unwrap();
        assert!(c.x > w * 0.75 && c.y > h / 2.0, "{control:?}");
        assert!(c.x + c.radius <= w && c.y + c.radius <= h, "{control:?}");
    }
    assert!(layout.dpad.x - layout.dpad.radius >= 0.0);
    assert!(layout.dpad.y + layout.dpad.radius <= h);
}

#[test]
fn controls_stop_growing_past_the_thumb_limit() {
    let phone = HudLayout::new(1080, 2400);
    // The unfolded 2156 x 2344 screen is sized as a 1080 unit, not 2156.
    let tablet = HudLayout::new(2156, 2344);
    assert_eq!(tablet.dpad.radius, phone.dpad.radius);
    assert_eq!(tablet.confirm.radius, phone.confirm.radius);
    // Still anchored to the bottom corners.
    let (w, h) = (2156.0, 2344.0);
    assert!(tablet.dpad.x < w / 4.0 && tablet.dpad.y > h * 0.75);
    assert!(tablet.dash.x > w * 0.75 && tablet.confirm.y > h * 0.75);
    // Below the limit the layout still follows the shorter side.
    assert!(HudLayout::new(720, 1600).dpad.radius < phone.dpad.radius);
}

#[test]
fn buttons_form_a_diamond() {
    let l = HudLayout::new(W, H);
    // Confirm below, Cancel right, Dash left (beside Confirm), Sub above, one distance apart.
    assert_eq!(l.confirm.x, l.sub.x);
    assert_eq!(l.cancel.y, l.dash.y);
    assert!(l.sub.y < l.cancel.y && l.cancel.y < l.confirm.y);
    assert!(l.dash.x < l.sub.x && l.sub.x < l.cancel.x);
    let arm = l.confirm.y - l.cancel.y;
    for reach in [
        l.cancel.x - l.confirm.x,
        l.confirm.x - l.dash.x,
        l.cancel.y - l.sub.y,
    ] {
        assert!((reach - arm).abs() < 1e-9);
    }
}

#[test]
fn confirm_on_the_right_swaps_confirm_and_cancel_and_nothing_else() {
    let settings = PlayerSettings {
        button_layout: ButtonLayout::ConfirmRight,
        ..PlayerSettings::default()
    };
    for left_handed in [false, true] {
        let standard = PadOptions::from_settings(&PlayerSettings {
            left_handed,
            ..PlayerSettings::default()
        });
        let right = PadOptions::from_settings(&PlayerSettings {
            left_handed,
            ..settings.clone()
        });
        let (s, r) = (
            HudLayout::with_options(W, H, &standard),
            HudLayout::with_options(W, H, &right),
        );
        assert_eq!((r.confirm, r.cancel), (s.cancel, s.confirm));
        assert_eq!((r.sub, r.dash, r.dpad), (s.sub, s.dash, s.dpad));
    }
}

#[test]
fn dpad_reads_the_dominant_axis() {
    let layout = HudLayout::new(W, H);
    let at = |dx: f64, dy: f64| layout.dpad_direction(layout.dpad.x + dx, layout.dpad.y + dy);
    assert_eq!(at(100.0, 0.0), Some(Direction::Right));
    assert_eq!(at(-100.0, 0.0), Some(Direction::Left));
    assert_eq!(at(0.0, 100.0), Some(Direction::Down));
    assert_eq!(at(0.0, -100.0), Some(Direction::Up));
    // Screen y grows downward; the larger offset decides.
    assert_eq!(at(100.0, 60.0), Some(Direction::Right));
    assert_eq!(at(60.0, -100.0), Some(Direction::Up));
    assert_eq!(at(-60.0, 100.0), Some(Direction::Down));
    assert_eq!(at(-100.0, -60.0), Some(Direction::Left));
}

#[test]
fn dpad_diagonal_tie_goes_vertical() {
    let layout = HudLayout::new(W, H);
    let at = |dx: f64, dy: f64| layout.dpad_direction(layout.dpad.x + dx, layout.dpad.y + dy);
    assert_eq!(at(80.0, 80.0), Some(Direction::Down));
    assert_eq!(at(80.0, -80.0), Some(Direction::Up));
    assert_eq!(at(-80.0, 80.0), Some(Direction::Down));
}

#[test]
fn dpad_dead_zone_reads_nothing() {
    let layout = HudLayout::new(W, H);
    let dead = layout.dpad.radius * DEAD_ZONE;
    let at = |dx: f64, dy: f64| layout.dpad_direction(layout.dpad.x + dx, layout.dpad.y + dy);
    assert_eq!(at(0.0, 0.0), None);
    assert_eq!(at(dead - 1.0, 0.0), None);
    assert_eq!(at(0.0, -(dead - 1.0)), None);
    // The radius is measured, not each axis: a corner of the box inside it.
    let diagonal = (dead - 1.0) * 0.7;
    assert_eq!(at(diagonal, diagonal), None);
    // Just past the boundary it reads.
    assert_eq!(at(dead + 0.5, 0.0), Some(Direction::Right));
    assert_eq!(at(0.0, dead + 1.0), Some(Direction::Down));
}

#[test]
fn dpad_reads_past_its_edge_once_held() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, 10.0, -50.0);
    t.press(1, x, y);
    assert_eq!(t.dpad_direction(), Some(Direction::Up));
    // Dragged far outside the pad: still held, now pointing right.
    let (x, y) = from_dpad(&t, 900.0, 5.0);
    t.moved(1, x, y);
    assert_eq!(t.dpad_direction(), Some(Direction::Right));
    t.release(1);
    assert_eq!(t.dpad_direction(), None);
}

#[test]
fn dpad_dragged_into_the_dead_zone_lets_go_of_the_direction() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, 100.0, 0.0);
    t.press(1, x, y);
    let (x, y) = from_dpad(&t, 1.0, 1.0);
    t.moved(1, x, y);
    assert_eq!(buttons(t.snapshot()), InputSnapshot::default());
    // Still on the pad: sliding back out reads again.
    let (x, y) = from_dpad(&t, -100.0, 0.0);
    t.moved(1, x, y);
    assert_eq!(t.dpad_direction(), Some(Direction::Left));
}

#[test]
fn a_touch_in_the_dead_zone_does_not_move_the_hero() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, 3.0, -3.0);
    t.press(1, x, y);
    // The finger is on the pad, so it is not a tap on the game either.
    assert_eq!(t.layout().classify(x, y), TouchControl::Dpad);
    assert!(!t.is_held(TouchControl::Dpad));
    assert_eq!(t.snapshot(), InputSnapshot::default());
}

#[test]
fn each_button_drives_its_field_and_key() {
    let cases = [
        (TouchControl::Confirm, "KeyZ"),
        (TouchControl::Cancel, "KeyX"),
        (TouchControl::Sub, "KeyC"),
        (TouchControl::Dash, "ShiftLeft"),
    ];
    for (control, key) in cases {
        let mut t = tracker();
        let (x, y) = center(t.layout().button(control).unwrap());
        t.press(7, x, y);
        assert!(t.is_held(control), "{control:?}");
        let s = t.snapshot();
        assert_eq!(s.action, control == TouchControl::Confirm, "{control:?}");
        assert_eq!(s.cancel, control == TouchControl::Cancel, "{control:?}");
        assert_eq!(
            s.sub,
            matches!(control, TouchControl::Sub | TouchControl::Dash),
            "{control:?}"
        );
        assert!(key_held(&s, key), "{control:?}");
        assert!(!s.up && !s.down && !s.left && !s.right, "{control:?}");
        t.release(7);
        assert_eq!(t.snapshot(), InputSnapshot::default(), "{control:?}");
    }
}

#[test]
fn sub_and_dash_each_hold_sub_until_both_lift() {
    let mut t = tracker();
    let (sx, sy) = center(t.layout().sub);
    let (dx, dy) = center(t.layout().dash);
    t.press(1, sx, sy);
    t.press(2, dx, dy);
    t.release(1);
    let s = t.snapshot();
    assert!(s.sub, "Dash still holds it");
    assert!(key_held(&s, "ShiftLeft") && !key_held(&s, "KeyC"));
    t.release(2);
    assert!(!t.snapshot().sub);
}

#[test]
fn a_tap_between_buttons_takes_the_nearest() {
    let mut t = tracker();
    let l = *t.layout();
    // Between Confirm (below) and Cancel (left), nearer Cancel.
    let x = l.cancel.x + (l.confirm.x - l.cancel.x) * 0.3;
    let y = l.cancel.y + (l.confirm.y - l.cancel.y) * 0.3;
    assert_eq!(l.classify(x, y), TouchControl::Cancel);
    t.press(1, x, y);
    assert!(t.snapshot().cancel);
}

#[test]
fn a_touch_on_the_game_is_the_mouse_only() {
    let mut t = tracker();
    let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 3.0);
    t.press(1, x, y);
    assert!(t.is_held(TouchControl::GameArea));
    assert_eq!(t.snapshot(), InputSnapshot::default());
    t.press(2, x + 100.0, y);
    assert_eq!(t.snapshot(), InputSnapshot::default(), "two fingers too");
    t.release(2);
    t.release(1);
    assert_eq!(t.snapshot(), InputSnapshot::default());
}

#[test]
fn the_game_area_leaves_a_held_button_alone() {
    let mut t = tracker();
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    t.press(2, 1000.0, 300.0);
    t.press(3, 1100.0, 300.0);
    let s = t.snapshot();
    assert!(s.action && !s.cancel, "only the button's own press");
}

#[test]
fn fingers_net_independently() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, 0.0, -120.0);
    t.press(10, x, y);
    let (x, y) = center(t.layout().confirm);
    t.press(11, x, y);
    let (x, y) = center(t.layout().dash);
    t.press(12, x, y);
    let s = buttons(t.snapshot());
    assert_eq!(
        s,
        InputSnapshot {
            up: true,
            action: true,
            sub: true,
            // Confirm is pad button 1; Dash is no pad button.
            pad_buttons: 0b1,
            keyed_pad_buttons: 0b1,
            ..InputSnapshot::default()
        }
    );
    // Lifting the middle finger leaves the others held.
    t.release(11);
    let s = buttons(t.snapshot());
    assert!(s.up && s.sub && !s.action);
    t.release(10);
    t.release(12);
    assert_eq!(t.snapshot(), InputSnapshot::default());
}

#[test]
fn a_finger_keeps_the_control_it_landed_on() {
    let mut t = tracker();
    let (x, y) = center(t.layout().cancel);
    t.press(1, x, y);
    // Slid off onto the game and over the D-pad: still Cancel.
    t.moved(1, f64::from(W) / 2.0, 100.0);
    assert!(t.snapshot().cancel);
    let (x, y) = from_dpad(&t, 100.0, 0.0);
    t.moved(1, x, y);
    let s = buttons(t.snapshot());
    assert!(s.cancel && !s.right);
}

#[test]
fn the_first_finger_on_the_dpad_steers() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, 100.0, 0.0);
    t.press(5, x, y);
    let (x, y) = from_dpad(&t, -100.0, 0.0);
    t.press(6, x, y);
    assert_eq!(t.dpad_direction(), Some(Direction::Right));
    t.release(5);
    assert_eq!(t.dpad_direction(), Some(Direction::Left));
}

#[test]
fn dpad_sets_one_direction_and_its_arrow_key() {
    let mut t = tracker();
    let (x, y) = from_dpad(&t, -90.0, 10.0);
    t.press(1, x, y);
    let s = t.snapshot();
    assert!(s.left && !s.right && !s.up && !s.down);
    assert!(key_held(&s, "ArrowLeft") && !key_held(&s, "ArrowRight"));
}

#[test]
fn release_and_move_ignore_unknown_fingers() {
    let mut t = tracker();
    t.release(99);
    t.moved(99, 5.0, 5.0);
    assert_eq!(t.snapshot(), InputSnapshot::default());
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    t.release(2);
    assert!(t.snapshot().action);
}

#[test]
fn pressing_an_id_again_replaces_the_touch() {
    let mut t = tracker();
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    let (x, y) = center(t.layout().cancel);
    t.press(1, x, y);
    let s = t.snapshot();
    assert!(s.cancel && !s.action);
    t.release(1);
    assert_eq!(
        t.snapshot(),
        InputSnapshot::default(),
        "one release is enough"
    );
}

#[test]
fn release_all_lets_go_of_everything() {
    let mut t = tracker();
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    let (x, y) = from_dpad(&t, 100.0, 0.0);
    t.press(2, x, y);
    t.release_all();
    assert_eq!(t.snapshot(), InputSnapshot::default());
}

#[test]
fn disabling_releases_and_ignores_touches() {
    let mut t = tracker();
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    t.set_enabled(false);
    assert!(!t.is_enabled());
    assert_eq!(t.snapshot(), InputSnapshot::default());
    t.press(2, x, y);
    t.press(3, f64::from(W) / 2.0, 100.0);
    assert_eq!(t.snapshot(), InputSnapshot::default());
    t.set_enabled(true);
    t.press(4, x, y);
    assert!(t.snapshot().action);
}

#[test]
fn resizing_relays_the_controls_and_keeps_the_fingers() {
    let mut t = tracker();
    let (x, y) = center(t.layout().confirm);
    t.press(1, x, y);
    t.resize(1080, 2400);
    assert_eq!(*t.layout(), HudLayout::new(1080, 2400));
    assert!(t.snapshot().action);
}

#[test]
fn portrait_layout_fits_the_screen() {
    let l = HudLayout::new(1080, 2400);
    assert!(l.dpad.x - l.dpad.radius >= 0.0 && l.dpad.y + l.dpad.radius <= 2400.0);
    for control in TouchControl::BUTTONS {
        let c = l.button(control).unwrap();
        assert!(
            c.x + c.radius <= 1080.0 && c.y + c.radius <= 2400.0,
            "{control:?}"
        );
        assert!(c.x - c.radius >= 0.0, "{control:?}");
    }
    // The D-pad and the diamond do not overlap.
    let (left, right) = (l.dpad.x + l.dpad.radius, l.cancel.x - l.cancel.radius);
    assert!(left < right);
}

#[test]
fn the_controls_fit_and_stay_apart_on_every_screen_both_ways_up() {
    for (w, h) in [(1060, 2376), (1080, 2400), (1344, 2992), (720, 1280)]
        .into_iter()
        .flat_map(|(w, h)| [(w, h), (h, w)])
    {
        let l = HudLayout::new(w, h);
        let circles = [l.dpad, l.confirm, l.cancel, l.sub, l.dash];
        for c in circles {
            assert!(c.x - c.radius >= 0.0 && c.y - c.radius >= 0.0, "{w}x{h}");
            assert!(
                c.x + c.radius <= f64::from(w) && c.y + c.radius <= f64::from(h),
                "{w}x{h}"
            );
        }
        for (at, a) in circles.iter().enumerate() {
            for b in &circles[at + 1..] {
                assert!(
                    (a.x - b.x).hypot(a.y - b.y) >= a.radius + b.radius - 0.001,
                    "{w}x{h}: controls overlap"
                );
            }
        }
        // What is drawn is what is pressed.
        assert_eq!(l.classify(l.dpad.x, l.dpad.y), TouchControl::Dpad);
        for control in TouchControl::BUTTONS {
            let c = l.button(control).unwrap();
            assert_eq!(l.classify(c.x, c.y), control, "{w}x{h}");
        }
        assert_eq!(
            l.classify(f64::from(w) / 2.0, f64::from(h) / 2.0),
            TouchControl::GameArea,
            "{w}x{h}: the middle of the screen is the game"
        );
    }
}

#[test]
fn degenerate_window_sizes_do_not_panic() {
    let mut t = TouchTracker::new(0, 0);
    t.press(1, 0.0, 0.0);
    let _ = t.snapshot();
    t.resize(1, 1);
    t.press(2, 0.5, 0.5);
    let _ = t.snapshot();
}

/// Three fingers on the game area, down and up again.
fn three_finger_tap(t: &mut TouchTracker, ticks: u32) {
    for id in 1..=3 {
        t.press(id, 1000.0 + 40.0 * id as f64, 300.0);
    }
    t.advance(ticks);
    for id in 1..=3 {
        t.release(id);
    }
}

#[test]
fn three_fingers_tapped_together_are_a_hud_tap_taken_once() {
    let mut t = tracker();
    three_finger_tap(&mut t, 5);
    assert!(t.take_hud_tap());
    assert!(!t.take_hud_tap(), "taken once");
}

#[test]
fn the_gamepad_reads_nothing_during_a_hud_tap() {
    let mut t = tracker();
    for id in 1..=3 {
        t.press(id, 1000.0 + 40.0 * id as f64, 300.0);
    }
    assert_eq!(
        t.snapshot(),
        InputSnapshot::default(),
        "no cancel from 3 fingers"
    );
    for id in 1..=3 {
        t.release(id);
    }
    t.press(4, 1000.0, 300.0);
    assert_eq!(
        t.snapshot(),
        InputSnapshot::default(),
        "one finger is the mouse"
    );
}

#[test]
fn two_fingers_a_slow_hold_or_a_drag_are_no_hud_tap() {
    let mut t = tracker();
    t.press(1, 1000.0, 300.0);
    t.press(2, 1100.0, 300.0);
    t.release(1);
    t.release(2);
    assert!(!t.take_hud_tap(), "two fingers");

    three_finger_tap(&mut t, HUD_TAP_TICKS + 1);
    assert!(!t.take_hud_tap(), "held too long");

    for id in 1..=3 {
        t.press(id, 1000.0 + 40.0 * id as f64, 300.0);
    }
    t.moved(2, 1200.0, 400.0);
    for id in 1..=3 {
        t.release(id);
    }
    assert!(!t.take_hud_tap(), "dragged");
}

#[test]
fn fingers_landing_apart_still_tap_and_a_release_all_cancels() {
    let mut t = tracker();
    t.press(1, 1000.0, 300.0);
    t.advance(10);
    t.press(2, 1100.0, 300.0);
    t.press(3, 1200.0, 300.0);
    t.release_all();
    assert!(!t.take_hud_tap(), "released all: no lift to complete it");
    t.press(1, 1000.0, 300.0);
    t.press(2, 1100.0, 300.0);
    t.press(3, 1200.0, 300.0);
    t.release(3);
    t.release(2);
    t.release(1);
    assert!(t.take_hud_tap());
}

// The player's gamepad: size, side, and what shows.

fn options() -> PadOptions {
    PadOptions::default()
}

#[test]
fn the_default_options_are_the_layout_the_gamepad_always_had() {
    for (w, h) in [(W, H), (1080, 2400), (2156, 2344)] {
        assert_eq!(
            HudLayout::with_options(w, h, &options()),
            HudLayout::new(w, h)
        );
    }
    assert!(HudLayout::new(W, H).visible);
}

#[test]
fn left_handed_swaps_the_clusters_and_keeps_each_whole() {
    let right = HudLayout::new(W, H);
    let left = HudLayout::with_options(
        W,
        H,
        &PadOptions {
            left_handed: true,
            ..options()
        },
    );
    // The D-pad is on the right now and the buttons on the left, mirrored about the middle.
    assert!(right.dpad.x < right.confirm.x);
    assert!(left.dpad.x > left.confirm.x);
    assert!((left.dpad.x - (f64::from(W) - right.dpad.x)).abs() < 1e-9);
    assert!((left.confirm.x - (f64::from(W) - right.confirm.x)).abs() < 1e-9);
    assert_eq!(left.dpad.y, right.dpad.y);
    assert_eq!(left.dpad.radius, right.dpad.radius);
    // The diamond keeps its shape: Dash left of Confirm's column, Cancel right of it.
    assert!(left.dash.x < left.confirm.x && left.confirm.x < left.cancel.x);
    assert_eq!(left.sub.x, left.confirm.x);
    // The same margins from the edges, on the other side.
    assert!(
        (left.dpad.x + left.dpad.radius - (f64::from(W) - (right.dpad.x - right.dpad.radius)))
            .abs()
            < 1e-9
    );
}

#[test]
fn a_touch_lands_on_the_control_where_the_options_put_it() {
    let left = PadOptions {
        left_handed: true,
        ..options()
    };
    let mut t = TouchTracker::new(W, H);
    t.set_options(left);
    let l = *t.layout();
    assert_eq!(l.classify(l.dpad.x, l.dpad.y), TouchControl::Dpad);
    assert_eq!(l.classify(l.confirm.x, l.confirm.y), TouchControl::Confirm);
    // Where the D-pad used to be is the game now.
    let old = HudLayout::new(W, H).dpad;
    assert_eq!(l.classify(old.x, old.y), TouchControl::GameArea);
    t.press(1, l.dpad.x + l.dpad.radius * 0.6, l.dpad.y);
    assert!(t.snapshot().right);
}

#[test]
fn the_scale_sizes_the_controls_and_keeps_them_on_the_screen() {
    let standard = HudLayout::new(W, H);
    for scale in [0.6_f32, 1.0, 1.5] {
        let layout = HudLayout::with_options(W, H, &PadOptions { scale, ..options() });
        let factor = f64::from(scale);
        assert!((layout.dpad.radius - standard.dpad.radius * factor).abs() < 1e-9);
        assert!((layout.confirm.radius - standard.confirm.radius * factor).abs() < 1e-9);
        for circle in [
            layout.dpad,
            layout.confirm,
            layout.cancel,
            layout.sub,
            layout.dash,
        ] {
            assert!(circle.x - circle.radius >= 0.0, "{scale}");
            assert!(circle.y - circle.radius >= 0.0, "{scale}");
            assert!(circle.x + circle.radius <= f64::from(W), "{scale}");
            assert!(circle.y + circle.radius <= f64::from(H), "{scale}");
        }
        // The clusters stay apart, so a thumb on one never lands on the other.
        let gap = layout.confirm.x - layout.cancel.radius * 2.0 - layout.dpad.x;
        assert!(gap > layout.dpad.radius, "{scale}");
    }
    // A scale out of range, or no number, cannot break the layout.
    for scale in [0.0_f32, 100.0, f32::NAN, f32::INFINITY, -2.0] {
        let layout = HudLayout::with_options(W, H, &PadOptions { scale, ..options() });
        assert!(
            layout.dpad.radius.is_finite() && layout.dpad.radius > 0.0,
            "{scale}"
        );
    }
}

#[test]
fn off_leaves_every_finger_on_the_game() {
    let mut t = TouchTracker::new(W, H);
    let before = *t.layout();
    t.set_options(PadOptions {
        layout: PadLayout::Off,
        ..options()
    });
    assert!(!t.layout().visible && !t.shows_controls());
    // Where the D-pad and the buttons were is the game.
    for circle in [before.dpad, before.confirm, before.cancel] {
        assert_eq!(
            t.layout().classify(circle.x, circle.y),
            TouchControl::GameArea
        );
    }
    t.press(1, before.dpad.x + before.dpad.radius * 0.6, before.dpad.y);
    assert_eq!(buttons(t.snapshot()), InputSnapshot::default());
    assert!(!t.is_held(TouchControl::Dpad));
}

#[test]
fn the_pad_scale_alone_sizes_the_controls() {
    let mut t = TouchTracker::new(W, H);
    let standard = *t.layout();
    t.set_options(PadOptions {
        scale: 0.6,
        ..options()
    });
    let small = *t.layout();
    assert!(small.visible && t.shows_controls());
    let ratio = |small: Circle, big: Circle| small.radius / big.radius;
    assert!((ratio(small.dpad, standard.dpad) - 0.6).abs() < 1e-6);
    assert!((ratio(small.confirm, standard.confirm) - 0.6).abs() < 1e-6);
    // The clusters keep their margins from the screen's corners.
    let left_edge = |c: Circle| c.x - c.radius;
    let bottom_edge = |c: Circle| c.y + c.radius;
    assert!((left_edge(small.dpad) - left_edge(standard.dpad)).abs() < 1e-9);
    assert!((bottom_edge(small.dpad) - bottom_edge(standard.dpad)).abs() < 1e-9);
    assert_eq!(
        small.classify(small.confirm.x, small.confirm.y),
        TouchControl::Confirm
    );
    // The ground the standard D-pad covered beyond the small one is the game.
    let far = standard.dpad.x + standard.dpad.radius * 0.9;
    assert_eq!(small.classify(far, standard.dpad.y), TouchControl::GameArea);
    t.press(1, small.dpad.x + small.dpad.radius * 0.6, small.dpad.y);
    assert!(t.snapshot().right && t.is_held(TouchControl::Dpad));
}

#[test]
fn opacity_scales_the_alpha_in_every_layout() {
    let at = |layout| {
        PadOptions {
            layout,
            opacity: 0.8,
            ..options()
        }
        .alpha_factor()
    };
    assert_eq!(at(PadLayout::Classic), 1.6);
    assert_eq!(at(PadLayout::Off), 1.6);
}

#[test]
fn hiding_the_controls_lets_go_of_the_fingers_that_held_them() {
    let mut t = tracker();
    let l = *t.layout();
    t.press(1, l.dpad.x + l.dpad.radius * 0.6, l.dpad.y);
    t.press(2, l.confirm.x, l.confirm.y);
    t.press(3, 1200.0, 100.0);
    assert!(t.snapshot().right && t.snapshot().action);
    t.set_options(PadOptions {
        layout: PadLayout::Off,
        ..options()
    });
    assert_eq!(buttons(t.snapshot()), InputSnapshot::default());
    // The finger on the game is still down.
    t.set_options(options());
    assert_eq!(buttons(t.snapshot()), InputSnapshot::default());
    t.release(3);
    assert!(t.options().shows_controls());
}

#[test]
fn the_alpha_factor_is_one_at_the_default_opacity() {
    assert_eq!(options().alpha_factor(), 1.0);
    let at = |opacity| {
        PadOptions {
            opacity,
            ..options()
        }
        .alpha_factor()
    };
    assert_eq!(at(1.0), 2.0);
    assert!((at(0.1) - 0.2).abs() < 1e-6);
    assert_eq!(at(f32::NAN), 1.0);
    assert_eq!(at(7.0), 2.0, "past opaque is opaque");
    assert_eq!(at(-1.0), 0.0);
}

#[test]
fn the_options_follow_the_player_settings() {
    let settings = PlayerSettings {
        pad_layout: PadLayout::Off,
        dpad_style: DpadStyle::Joystick,
        pad_opacity: 0.8,
        pad_scale: 1.2,
        left_handed: true,
        button_layout: ButtonLayout::ConfirmRight,
        ..PlayerSettings::default()
    };
    assert_eq!(
        PadOptions::from_settings(&settings),
        PadOptions {
            layout: PadLayout::Off,
            style: DpadStyle::Joystick,
            opacity: 0.8,
            scale: 1.2,
            left_handed: true,
            confirm_right: true,
            // Settings say nothing of the pack's layout.
            touch_layout: TouchLayoutConfig::default(),
        }
    );
    // A resize keeps the player's options.
    let mut t = tracker();
    t.set_options(PadOptions::from_settings(&settings));
    t.resize(1080, 2400);
    assert!(t.options().left_handed);
    assert_eq!(
        *t.layout(),
        HudLayout::with_options(1080, 2400, &PadOptions::from_settings(&settings))
    );
}

/// A tracker whose pad is `style`.
fn styled(style: DpadStyle) -> TouchTracker {
    let mut t = tracker();
    t.set_options(PadOptions {
        style,
        ..PadOptions::default()
    });
    t
}

/// The arrows held by a finger `degrees` clockwise from the right of the D-pad's middle,
/// `fraction` of its radius out.
fn held_at(style: DpadStyle, degrees: f64, fraction: f64) -> DpadDirections {
    let layout = *styled(style).layout();
    let angle = degrees.to_radians();
    let reach = layout.dpad.radius * fraction;
    layout.dpad_directions(
        layout.dpad.x + angle.cos() * reach,
        layout.dpad.y + angle.sin() * reach,
    )
}

fn arrows(up: bool, down: bool, left: bool, right: bool) -> DpadDirections {
    DpadDirections {
        up,
        down,
        left,
        right,
    }
}

#[test]
fn the_octagon_and_the_joystick_read_eight_sectors_of_45_degrees() {
    // The middle of each sector, clockwise from the right (screen y grows downward).
    let sectors = [
        (0.0, arrows(false, false, false, true)),
        (45.0, arrows(false, true, false, true)),
        (90.0, arrows(false, true, false, false)),
        (135.0, arrows(false, true, true, false)),
        (180.0, arrows(false, false, true, false)),
        (225.0, arrows(true, false, true, false)),
        (270.0, arrows(true, false, false, false)),
        (315.0, arrows(true, false, false, true)),
    ];
    for style in [DpadStyle::Octagon8Way, DpadStyle::Joystick] {
        for (degrees, expected) in sectors {
            // Anywhere in the sector, up to 22 degrees either side of its middle.
            for offset in [-22.0, -10.0, 0.0, 10.0, 22.0] {
                for fraction in [0.3, 0.8, 1.6] {
                    assert_eq!(
                        held_at(style, degrees + offset, fraction),
                        expected,
                        "{style:?} at {degrees} + {offset} degrees, {fraction} out"
                    );
                }
            }
        }
    }
}

#[test]
fn the_sectors_change_at_22_and_a_half_degrees() {
    let right = arrows(false, false, false, true);
    let down_right = arrows(false, true, false, true);
    assert_eq!(held_at(DpadStyle::Octagon8Way, 22.0, 0.8), right);
    assert_eq!(held_at(DpadStyle::Octagon8Way, 23.0, 0.8), down_right);
    // Across the half turn: left owns 157.5 to 202.5 degrees.
    let left = arrows(false, false, true, false);
    assert_eq!(held_at(DpadStyle::Joystick, 158.0, 0.8), left);
    assert_eq!(held_at(DpadStyle::Joystick, 202.0, 0.8), left);
    assert_ne!(held_at(DpadStyle::Joystick, 156.0, 0.8), left);
    assert_ne!(held_at(DpadStyle::Joystick, 204.0, 0.8), left);
}

#[test]
fn eight_way_and_joystick_read_nothing_inside_the_dead_zone() {
    for style in [DpadStyle::Octagon8Way, DpadStyle::Joystick] {
        for degrees in [0.0, 45.0, 135.0, 270.0] {
            let inside = held_at(style, degrees, DEAD_ZONE * 0.9);
            assert_eq!(inside, DpadDirections::NONE, "{style:?} {degrees}");
            let outside = held_at(style, degrees, DEAD_ZONE * 1.1);
            assert!(outside.any(), "{style:?} {degrees}");
        }
    }
}

#[test]
fn the_cross_keeps_to_four_directions() {
    for degrees in (0..360).step_by(5) {
        let held = held_at(DpadStyle::Cross4Way, f64::from(degrees), 0.8);
        let count = [held.up, held.down, held.left, held.right]
            .iter()
            .filter(|&&h| h)
            .count();
        assert_eq!(count, 1, "{degrees} degrees: {held:?}");
    }
}

#[test]
fn a_diagonal_finger_holds_two_arrows_in_the_snapshot() {
    let mut t = styled(DpadStyle::Octagon8Way);
    let d = t.layout().dpad;
    let reach = d.radius * 0.7 * std::f64::consts::FRAC_1_SQRT_2;
    // Up-left, then down-right, then straight up.
    t.press(1, d.x - reach, d.y - reach);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (true, false, true, false));
    assert!(key_held(&s, "ArrowUp") && key_held(&s, "ArrowLeft"));
    assert!(!key_held(&s, "ArrowDown") && !key_held(&s, "ArrowRight"));
    assert!(t.is_held(TouchControl::Dpad));
    assert_eq!(
        t.dpad_direction(),
        None,
        "a diagonal is no single direction"
    );
    t.moved(1, d.x + reach, d.y + reach);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (false, true, false, true));
    t.moved(1, d.x, d.y - d.radius * 0.7);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (true, false, false, false));
    assert_eq!(t.dpad_direction(), Some(Direction::Up));
    t.release(1);
    assert!(!t.snapshot().up);
}

#[test]
fn the_joystick_reads_diagonals_like_the_octagon() {
    let mut t = styled(DpadStyle::Joystick);
    let d = t.layout().dpad;
    t.press(1, d.x + d.radius * 0.5, d.y - d.radius * 0.5);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (true, false, false, true));
}

#[test]
fn the_dynamic_joystick_is_hidden_at_rest() {
    let t = styled(DpadStyle::DynamicJoystick);
    assert!(!t.shows_dpad());
    assert!(!t.layout().dpad_visible);
    assert!(t.shows_controls(), "the buttons stay");
    let d = t.layout().dpad;
    assert_eq!(t.layout().classify(d.x, d.y), TouchControl::GameArea);
}

#[test]
fn a_finger_in_the_directional_half_anchors_the_joystick_under_it() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    let (w, h) = (f64::from(t.screen.0), f64::from(t.screen.1));
    let (x, y) = (w * 0.25, h * 0.5);
    t.press(1, x, y);
    let d = t.layout().dpad;
    assert!(t.layout().dpad_visible);
    assert!(
        (d.x - x).abs() < 1e-9 && (d.y - y).abs() < 1e-9,
        "anchored at the landing"
    );
    assert!(
        !t.is_held(TouchControl::Dpad),
        "no arrow before the finger leaves the dead zone"
    );
    // Landing is the center: nothing is pressed until the finger leaves the dead zone.
    let s = t.snapshot();
    assert!(!(s.up || s.down || s.left || s.right));
    t.release(1);
    assert!(!t.layout().dpad_visible, "hidden again on release");
    assert_eq!(t.knob_offset(), None);
}

#[test]
fn the_dynamic_joystick_reads_eight_ways_and_shows_the_knob() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    let (w, h) = (f64::from(t.screen.0), f64::from(t.screen.1));
    let (x, y) = (w * 0.25, h * 0.5);
    t.press(1, x, y);
    let r = t.layout().dpad.radius;
    t.moved(1, x + r * 0.6, y);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (false, false, false, true));
    t.moved(1, x + r * 0.5, y - r * 0.5);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (true, false, false, true));
    t.moved(1, x - r * 0.6, y);
    let s = t.snapshot();
    assert_eq!((s.up, s.down, s.left, s.right), (false, false, true, false));
    let (dx, dy) = t.knob_offset().unwrap();
    assert!((dx + r * 0.6).abs() < 1e-9 && dy.abs() < 1e-9);
}

#[test]
fn the_buttons_win_over_the_joystick_and_the_other_half_is_the_game() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    let confirm = t.layout().confirm;
    t.press(1, confirm.x, confirm.y);
    assert!(t.snapshot().action);
    assert!(!t.layout().dpad_visible, "a button is not a joystick");
    // The right half of a right-handed screen is the game's, not the joystick's.
    let (w, h) = (f64::from(t.screen.0), f64::from(t.screen.1));
    t.press(2, w * 0.6, h * 0.3);
    assert!(!t.layout().dpad_visible);
    // A second finger in the directional half still takes the joystick.
    t.press(3, w * 0.2, h * 0.3);
    assert!(t.layout().dpad_visible);
    assert!(t.snapshot().action, "the button finger is untouched");
}

#[test]
fn a_left_handed_screen_floats_the_joystick_on_the_right() {
    let mut t = TouchTracker::new(W, H);
    t.set_options(PadOptions {
        style: DpadStyle::DynamicJoystick,
        left_handed: true,
        ..PadOptions::default()
    });
    let (w, h) = (f64::from(t.screen.0), f64::from(t.screen.1));
    t.press(1, w * 0.2, h * 0.3);
    assert!(!t.layout().dpad_visible, "the left half is the game's");
    t.press(2, w * 0.8, h * 0.3);
    assert!(t.layout().dpad_visible);
    assert!((t.layout().dpad.x - w * 0.8).abs() < 1e-9);
}

#[test]
fn the_joystick_stays_on_the_screen_near_an_edge() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    t.press(1, 1.0, 1.0);
    let d = t.layout().dpad;
    assert!(d.x >= d.radius && d.y >= d.radius);
}

#[test]
fn three_fingers_still_make_a_hud_tap_with_the_dynamic_joystick() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    let (w, h) = (f64::from(t.screen.0), f64::from(t.screen.1));
    t.press(1, w * 0.2, h * 0.3);
    t.press(2, w * 0.6, h * 0.3);
    t.press(3, w * 0.7, h * 0.4);
    assert!(t.gesture.is_hud());
}

#[test]
fn a_dpad_style_that_shows_the_dpad_says_so() {
    for style in [
        DpadStyle::Cross4Way,
        DpadStyle::Octagon8Way,
        DpadStyle::Joystick,
    ] {
        let t = styled(style);
        assert!(t.shows_dpad(), "{style:?}");
        assert!(t.options().shows_dpad());
        let d = t.layout().dpad;
        assert_eq!(t.layout().classify(d.x, d.y), TouchControl::Dpad);
    }
    let mut off = styled(DpadStyle::Joystick);
    off.set_options(PadOptions {
        layout: PadLayout::Off,
        style: DpadStyle::Joystick,
        ..PadOptions::default()
    });
    assert!(!off.shows_dpad());
    let mut disabled = styled(DpadStyle::Joystick);
    disabled.set_enabled(false);
    assert!(!disabled.shows_dpad());
}

#[test]
fn choosing_dynamic_joystick_lets_go_of_the_dpad_but_not_of_the_buttons() {
    let mut t = styled(DpadStyle::Octagon8Way);
    let (d, confirm) = (t.layout().dpad, t.layout().confirm);
    t.press(1, d.x + d.radius * 0.6, d.y);
    t.press(2, confirm.x, confirm.y);
    assert!(t.snapshot().right && t.snapshot().action);
    t.set_options(PadOptions {
        style: DpadStyle::DynamicJoystick,
        ..PadOptions::default()
    });
    let s = t.snapshot();
    assert!(!s.right, "the D-pad finger is let go of");
    assert!(s.action, "the button finger keeps its button");
}

#[test]
fn the_knob_follows_the_finger_up_to_the_pads_edge() {
    let mut t = styled(DpadStyle::Joystick);
    let d = t.layout().dpad;
    assert_eq!(t.knob_offset(), None, "nobody touches the pad");
    t.press(1, d.x + 30.0, d.y - 40.0);
    let (dx, dy) = t.knob_offset().unwrap();
    assert!((dx - 30.0).abs() < 1e-9 && (dy + 40.0).abs() < 1e-9);
    // A finger far past the rim pulls the knob to the rim, along the same line.
    t.moved(1, d.x + d.radius * 6.0, d.y + d.radius * 8.0);
    let (dx, dy) = t.knob_offset().unwrap();
    assert!((dx.hypot(dy) - d.radius).abs() < 1e-6);
    assert!((dx / dy - 0.75).abs() < 1e-9);
    t.release(1);
    assert_eq!(t.knob_offset(), None);
}

/// A finger down and up again on the Dash button.
fn tap_dash(t: &mut TouchTracker) {
    let dash = t.layout().dash;
    t.press(1, dash.x, dash.y);
    t.release(1);
}

#[test]
fn the_simple_preset_keeps_the_pad_confirm_and_cancel() {
    let mut t = tracker();
    t.set_preset(TouchPreset::Simple);
    assert!(t.shows_dpad());
    let layout = t.layout();
    assert!(layout.button(TouchControl::Confirm).is_some());
    assert!(layout.button(TouchControl::Cancel).is_some());
    assert!(layout.button(TouchControl::Sub).is_none());
    assert!(layout.button(TouchControl::Dash).is_none());
    assert!(!t.walks_by_tapping());
    t.set_preset(TouchPreset::Automatic);
    assert!(t.layout().button(TouchControl::Dash).is_some());
}

#[test]
fn tap_to_walk_has_no_pad_and_a_finger_on_its_place_is_on_the_game() {
    for style in [DpadStyle::Automatic, DpadStyle::DynamicJoystick] {
        let mut t = tracker();
        t.set_options(PadOptions {
            style,
            ..PadOptions::default()
        });
        t.set_preset(TouchPreset::TapToWalk);
        assert!(!t.shows_dpad());
        assert!(t.walks_by_tapping());
        let dpad = HudLayout::new(W, H).dpad;
        t.press(1, dpad.x, dpad.y);
        assert_eq!(t.control_of(1), Some(TouchControl::GameArea), "{style:?}");
    }
}

#[test]
fn a_dash_that_stays_on_is_held_by_one_tap_and_let_go_by_the_next() {
    let mut t = tracker();
    tap_dash(&mut t);
    assert!(
        !t.is_held(TouchControl::Dash),
        "momentary without the preset"
    );
    t.set_preset(TouchPreset::DashStaysOn);
    tap_dash(&mut t);
    assert!(t.is_held(TouchControl::Dash));
    assert!(t.snapshot().sub, "Dash is what the game reads");
    tap_dash(&mut t);
    assert!(!t.is_held(TouchControl::Dash));
    tap_dash(&mut t);
    t.release_all();
    assert!(!t.is_held(TouchControl::Dash), "nothing stays latched");
    tap_dash(&mut t);
    t.set_mode(PadMode::Three);
    assert!(
        t.is_held(TouchControl::Dash),
        "kept until the player lets go"
    );
    tap_dash(&mut t);
    assert!(!t.is_held(TouchControl::Dash));
    assert_eq!(t.layout().mode, PadMode::Three, "the game has no Dash");
}
