// crates/wolf-android/src/input/custom_tests.rs
//! The tracker under the player's own touch layout: several fingers on the D-pad and the
//! custom buttons at once, toggles, the two orientations and the targets a button may press.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::custom_controls::{
    AnchorCorner, ButtonBehavior, ButtonShape, TouchControlKind, TouchControlSpec,
};

const LANDSCAPE: (u32, u32) = (2000, 1000);
const PORTRAIT: (u32, u32) = (1000, 2000);

fn button(id: u32, target: ControlTarget, behavior: ButtonBehavior, nx: f32) -> TouchControlSpec {
    TouchControlSpec::new(
        id,
        TouchControlKind::Button {
            target,
            behavior,
            label: target.short_label(),
            shape: ButtonShape::Circle,
        },
        AnchorCorner::Center,
        nx,
        0.0,
    )
}

fn dpad_at(nx: f32) -> TouchControlSpec {
    TouchControlSpec::new(1, TouchControlKind::Dpad, AnchorCorner::Center, nx, 0.0)
}

/// A landscape tracker with the D-pad at the left, then Confirm, Cancel and a toggling Dash.
fn tracker() -> TouchTracker {
    let landscape = vec![
        dpad_at(-0.3),
        button(2, ControlTarget::Confirm, ButtonBehavior::Momentary, 0.1),
        button(3, ControlTarget::Cancel, ButtonBehavior::Momentary, 0.2),
        button(4, ControlTarget::Dash, ButtonBehavior::Toggle, 0.3),
    ];
    let mut tracker = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    tracker.set_custom_layout(Some(OrientationLayout {
        portrait: vec![button(
            9,
            ControlTarget::Sub,
            ButtonBehavior::Momentary,
            0.0,
        )],
        landscape,
    }));
    tracker
}

fn centre_of(tracker: &TouchTracker, id: u32) -> (f64, f64) {
    let item = tracker.custom_pad().unwrap().item(id).unwrap();
    (item.circle.x, item.circle.y)
}

fn tap(tracker: &mut TouchTracker, finger: u64, id: u32) {
    let (x, y) = centre_of(tracker, id);
    tracker.press(finger, x, y);
    tracker.release(finger);
}

#[test]
fn the_dpad_and_several_custom_buttons_are_held_by_separate_fingers() {
    let mut t = tracker();
    let (dx, dy) = centre_of(&t, 1);
    let radius = t.custom_pad().unwrap().dpad().unwrap().circle.radius;
    t.press(1, dx + radius * 0.6, dy);
    let (cx, cy) = centre_of(&t, 2);
    t.press(2, cx, cy);
    let (bx, by) = centre_of(&t, 3);
    t.press(3, bx, by);
    let snapshot = t.snapshot();
    assert!(snapshot.right && snapshot.action && snapshot.cancel);
    assert!(!snapshot.sub);
    assert_eq!(snapshot.pad_buttons & 0b11, 0b11);
    t.release(2);
    let snapshot = t.snapshot();
    assert!(snapshot.right && snapshot.cancel && !snapshot.action);
}

#[test]
fn a_finger_outside_every_control_is_on_the_game() {
    let mut t = tracker();
    t.press(1, 1000.0, 40.0);
    assert_eq!(t.control_of(1), Some(TouchControl::GameArea));
    assert!(!t.snapshot().action);
    // The standard buttons are gone: their old place is the game's.
    let standard = HudLayout::new(LANDSCAPE.0, LANDSCAPE.1).confirm;
    t.press(2, standard.x, standard.y);
    assert_eq!(t.control_of(2), Some(TouchControl::GameArea));
}

#[test]
fn a_finger_keeps_its_button_after_it_drifts_off() {
    let mut t = tracker();
    let (x, y) = centre_of(&t, 2);
    t.press(1, x, y);
    t.moved(1, 1000.0, 40.0);
    assert!(t.snapshot().action);
}

#[test]
fn a_toggle_latches_on_one_tap_and_lets_go_on_the_next() {
    let mut t = tracker();
    tap(&mut t, 1, 4);
    assert!(t.is_held(TouchControl::Custom(4)));
    let snapshot = t.snapshot();
    let shift = wolf_core::dik_code("ShiftLeft").unwrap();
    assert!(snapshot.keys.is_held(shift), "Dash holds Left Shift");
    assert!(snapshot.sub);
    tap(&mut t, 2, 4);
    assert!(!t.is_held(TouchControl::Custom(4)));
    assert!(!t.snapshot().keys.is_held(shift));
}

#[test]
fn a_toggle_flips_once_for_a_finger_however_long_it_stays() {
    let mut t = tracker();
    let (x, y) = centre_of(&t, 4);
    t.press(1, x, y);
    t.moved(1, x + 1.0, y);
    t.advance(60);
    assert!(t.is_held(TouchControl::Custom(4)));
    t.release(1);
    assert!(t.is_held(TouchControl::Custom(4)));
}

#[test]
fn every_latch_clears_on_release_all() {
    let mut t = tracker();
    tap(&mut t, 1, 4);
    assert!(t.is_held(TouchControl::Custom(4)));
    t.release_all();
    assert!(!t.is_held(TouchControl::Custom(4)));
    assert!(!t.snapshot().sub);
}

#[test]
fn a_new_layout_clears_the_latches_and_drops_the_old_fingers() {
    let mut t = tracker();
    let (x, y) = centre_of(&t, 2);
    t.press(7, x, y);
    tap(&mut t, 1, 4);
    let layout = t.custom_layout().cloned().map(|mut layout| {
        layout.landscape.truncate(2);
        layout
    });
    t.set_custom_layout(layout);
    assert!(!t.is_held(TouchControl::Custom(4)));
    assert!(t.control_of(7).is_none() || t.control_of(7) == Some(TouchControl::Custom(2)));
    assert!(t.custom_pad().unwrap().item(4).is_none());
}

#[test]
fn the_layout_follows_the_window_between_portrait_and_landscape() {
    let mut t = tracker();
    assert_eq!(t.custom_pad().unwrap().items().len(), 4);
    t.resize(PORTRAIT.0, PORTRAIT.1);
    let ids: Vec<u32> = t
        .custom_pad()
        .unwrap()
        .items()
        .iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, vec![9]);
    t.resize(LANDSCAPE.0, LANDSCAPE.1);
    assert_eq!(t.custom_pad().unwrap().items().len(), 4);
}

#[test]
fn rotating_lets_go_of_latches_and_of_buttons_the_other_list_lacks() {
    let mut t = tracker();
    tap(&mut t, 1, 4);
    let (x, y) = centre_of(&t, 2);
    t.press(5, x, y);
    t.resize(PORTRAIT.0, PORTRAIT.1);
    assert!(!t.is_held(TouchControl::Custom(4)));
    assert!(t.control_of(5).is_none());
    assert!(!t.snapshot().action);
}

#[test]
fn a_button_bound_to_the_fast_forward_or_the_settings_is_no_game_key() {
    let layout = OrientationLayout {
        portrait: Vec::new(),
        landscape: vec![
            button(1, ControlTarget::FastForward, ButtonBehavior::Toggle, -0.1),
            button(2, ControlTarget::Settings, ButtonBehavior::Momentary, 0.1),
        ],
    };
    let mut t = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    t.set_custom_layout(Some(layout));
    assert!(!t.fast_forward_held());
    tap(&mut t, 1, 1);
    assert!(t.fast_forward_held(), "a toggled fast-forward stays on");
    assert!(!t.take_settings_request());
    tap(&mut t, 2, 2);
    assert!(t.take_settings_request());
    assert!(!t.take_settings_request(), "one request per press");
    assert_eq!(t.snapshot().pad_buttons, 0);
    assert!(!t.snapshot().action);
}

#[test]
fn a_pad_button_and_a_key_reach_the_game_as_a_bound_controller_button_does() {
    let q = wolf_core::dik_code("KeyQ").unwrap();
    let layout = OrientationLayout {
        portrait: Vec::new(),
        landscape: vec![
            button(1, ControlTarget::Pad(5), ButtonBehavior::Momentary, -0.1),
            button(2, ControlTarget::Dik(q), ButtonBehavior::Momentary, 0.1),
        ],
    };
    let mut t = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    t.set_custom_layout(Some(layout));
    let (x, y) = centre_of(&t, 1);
    t.press(1, x, y);
    assert_eq!(t.snapshot().pad_buttons, 1 << 4);
    let (x, y) = centre_of(&t, 2);
    t.press(2, x, y);
    assert!(t.snapshot().keys.is_held(q));
}

#[test]
fn an_empty_layout_leaves_every_finger_on_the_game() {
    let mut t = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    t.set_custom_layout(Some(OrientationLayout::default()));
    let standard = HudLayout::new(LANDSCAPE.0, LANDSCAPE.1).confirm;
    t.press(1, standard.x, standard.y);
    assert_eq!(t.control_of(1), Some(TouchControl::GameArea));
    assert!(t.custom_items().unwrap().is_empty());
}

#[test]
fn a_hidden_pad_ignores_the_custom_layout() {
    let mut t = tracker();
    let mut options = *t.options();
    options.layout = PadLayout::Off;
    t.set_options(options);
    let (x, y) = centre_of(&t, 2);
    t.press(1, x, y);
    assert_eq!(t.control_of(1), Some(TouchControl::GameArea));
    assert!(t.custom_items().is_none());
}

#[test]
fn removing_the_layout_restores_the_standard_pad() {
    let mut t = tracker();
    t.set_custom_layout(None);
    assert!(t.custom_pad().is_none());
    let confirm = t.layout().confirm;
    t.press(1, confirm.x, confirm.y);
    assert_eq!(t.control_of(1), Some(TouchControl::Confirm));
}

#[test]
fn a_dynamic_joystick_floats_only_when_the_layout_has_a_dpad() {
    let options = PadOptions {
        style: DpadStyle::DynamicJoystick,
        ..Default::default()
    };
    let touch_first = OrientationLayout {
        portrait: Vec::new(),
        landscape: vec![button(
            1,
            ControlTarget::Confirm,
            ButtonBehavior::Momentary,
            0.3,
        )],
    };
    let mut t = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    t.set_options(options);
    t.set_custom_layout(Some(touch_first));
    t.press(1, 200.0, 500.0);
    assert_eq!(t.control_of(1), Some(TouchControl::GameArea));
    t.release(1);
    let with_dpad = OrientationLayout {
        portrait: Vec::new(),
        landscape: vec![dpad_at(-0.3)],
    };
    t.set_custom_layout(Some(with_dpad));
    t.press(2, 200.0, 500.0);
    assert_eq!(t.control_of(2), Some(TouchControl::Dpad));
}

#[test]
fn an_input_box_is_confirmed_and_cancelled_by_the_buttons_bound_to_those() {
    let t = tracker();
    let (x, y) = centre_of(&t, 2);
    assert_eq!(t.entry_button_at(x, y), Some(EntryButton::Confirm));
    let (x, y) = centre_of(&t, 3);
    assert_eq!(t.entry_button_at(x, y), Some(EntryButton::Cancel));
    let (x, y) = centre_of(&t, 4);
    assert_eq!(t.entry_button_at(x, y), None);
    assert_eq!(t.entry_button_at(1000.0, 40.0), None);
}

#[test]
fn a_controls_own_opacity_replaces_the_players_pad_opacity() {
    let mut layout = tracker().custom_layout().cloned().unwrap();
    layout.landscape[1].opacity = Some(1.0);
    let mut t = TouchTracker::new(LANDSCAPE.0, LANDSCAPE.1);
    t.set_custom_layout(Some(layout));
    let items = t.custom_items().unwrap();
    assert!((items[1].alpha - 2.0).abs() < 1e-6);
    assert!((items[2].alpha - t.options().alpha_factor()).abs() < 1e-6);
}
