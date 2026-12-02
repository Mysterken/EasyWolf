// crates/wolf-android/src/input/touch_layout_tests.rs
//! A pack's `[controls.touch_layout]` on the layout: offsets inward and upward, mirrored for the
//! left-handed, kept on screen, and the three shapes of the buttons.

use super::*;
use wolf_host::pack_config::ButtonArrangement;

/// A 2400 x 1080 landscape phone: the unit is 1080.
const W: u32 = 2400;
const H: u32 = 1080;
const UNIT: f64 = 1080.0;

fn layout_of(config: TouchLayoutConfig, left_handed: bool) -> HudLayout {
    let options = PadOptions {
        left_handed,
        ..PadOptions::default()
    }
    .with_touch_layout(config);
    HudLayout::with_options(W, H, &options)
}

fn offsets(dpad: [f32; 2], buttons: [f32; 2]) -> TouchLayoutConfig {
    TouchLayoutConfig {
        dpad_offset: dpad,
        buttons_offset: buttons,
        button_arrangement: ButtonArrangement::Diamond,
    }
}

fn arranged(arrangement: ButtonArrangement) -> TouchLayoutConfig {
    TouchLayoutConfig {
        button_arrangement: arrangement,
        ..TouchLayoutConfig::default()
    }
}

fn buttons(l: &HudLayout) -> [Circle; 4] {
    [l.confirm, l.cancel, l.sub, l.dash]
}

fn near(a: f64, b: f64) {
    // The offsets are `f32`, so a fraction of the unit is exact only to about 1e-6 of a pixel.
    assert!((a - b).abs() < 1e-4, "{a} is not {b}");
}

fn on_screen(c: Circle) -> bool {
    c.x - c.radius >= -1e-9
        && c.x + c.radius <= f64::from(W) + 1e-9
        && c.y - c.radius >= -1e-9
        && c.y + c.radius <= f64::from(H) + 1e-9
}

#[test]
fn no_offset_and_a_diamond_is_the_layout_the_gamepad_always_had() {
    for left_handed in [false, true] {
        let plain = HudLayout::with_options(
            W,
            H,
            &PadOptions {
                left_handed,
                ..PadOptions::default()
            },
        );
        assert_eq!(layout_of(TouchLayoutConfig::default(), left_handed), plain);
    }
    // The diamond, as before: Confirm below the middle, Sub above it, Cancel left, Dash right.
    let l = HudLayout::new(W, H);
    assert!(l.confirm.y > l.cancel.y && l.cancel.y > l.sub.y);
    assert!(l.cancel.x < l.confirm.x && l.confirm.x < l.dash.x);
    near(l.cancel.y, l.dash.y);
}

#[test]
fn a_positive_x_moves_the_dpad_toward_the_centre_and_the_buttons_too() {
    let home = HudLayout::new(W, H);
    let moved = layout_of(offsets([0.05, 0.0], [0.05, 0.0]), false);
    // The D-pad is on the left: inward is right. The buttons are on the right: inward is left.
    near(moved.dpad.x - home.dpad.x, 0.05 * UNIT);
    near(moved.confirm.x - home.confirm.x, -0.05 * UNIT);
    near(moved.dpad.y, home.dpad.y);
    near(moved.confirm.y, home.confirm.y);
}

#[test]
fn a_positive_y_moves_the_controls_up_from_the_bottom_edge() {
    let home = HudLayout::new(W, H);
    let moved = layout_of(offsets([0.0, 0.1], [0.0, 0.08]), false);
    near(home.dpad.y - moved.dpad.y, 0.1 * UNIT);
    near(home.confirm.y - moved.confirm.y, 0.08 * UNIT);
    near(moved.dpad.x, home.dpad.x);
    // A negative one moves it down, but only as far as the screen allows.
    let down = layout_of(offsets([0.0, -0.2], [0.0, -0.2]), false);
    assert!(on_screen(down.dpad) && on_screen(down.confirm));
    assert!(down.dpad.y >= home.dpad.y);
}

#[test]
fn the_left_handed_mirror_the_x_offsets_and_keep_the_y() {
    let config = offsets([0.06, 0.03], [0.04, 0.05]);
    let right = layout_of(config, false);
    let left = layout_of(config, true);
    let width = f64::from(W);
    near(left.dpad.x, width - right.dpad.x);
    near(left.confirm.x, width - right.confirm.x);
    near(left.dpad.y, right.dpad.y);
    near(left.confirm.y, right.confirm.y);
    // Inward is still inward: the D-pad (now on the right) moved left of its home.
    let home = layout_of(TouchLayoutConfig::default(), true);
    assert!(left.dpad.x < home.dpad.x);
    assert!(left.confirm.x > home.confirm.x);
}

#[test]
fn the_controls_stay_inside_the_screen() {
    // The largest offsets a manifest can ask for, outward and inward, in every corner.
    for left_handed in [false, true] {
        for sign in [-1.0_f32, 1.0] {
            for arrangement in ButtonArrangement::ALL {
                let config = TouchLayoutConfig {
                    dpad_offset: [0.2 * sign, 0.2 * sign],
                    buttons_offset: [0.2 * sign, 0.2 * sign],
                    button_arrangement: arrangement,
                };
                let l = layout_of(config, left_handed);
                assert!(on_screen(l.dpad), "{arrangement:?} {sign} {left_handed}");
                for b in buttons(&l) {
                    assert!(on_screen(b), "{arrangement:?} {sign} {left_handed}: {b:?}");
                }
            }
        }
    }
}

#[test]
fn an_offset_that_would_leave_the_screen_stops_at_its_edge() {
    let l = layout_of(offsets([-0.2, 0.0], [0.2, 0.0]), false);
    // The D-pad pushed outward ends flush with the left edge, the buttons with the right one.
    near(l.dpad.x, l.dpad.radius.min(l.dpad.x));
    assert!(l.dpad.x - l.dpad.radius >= -1e-9);
    let home = HudLayout::new(W, H);
    assert!(l.dpad.x <= home.dpad.x);
    let right_edge = buttons(&l)
        .iter()
        .map(|b| b.x + b.radius)
        .fold(f64::MIN, f64::max);
    assert!(right_edge <= f64::from(W) + 1e-9);
}

/// How far a circle centred at `c` with radius `r` reaches past `0..=size`.
fn overflow(c: f64, r: f64, size: f64) -> f64 {
    (r - c).max(c + r - size).max(0.0)
}

#[test]
fn a_layout_already_past_the_screen_is_not_made_worse_by_an_offset() {
    // The largest scale on a narrow window overflows with no offset; no offset makes it reach
    // farther past an edge, and nothing panics.
    let (w, h) = (300, 600);
    let big = PadOptions {
        scale: 3.0,
        ..PadOptions::default()
    };
    let home = HudLayout::with_options(w, h, &big);
    for sign in [-1.0_f32, 1.0] {
        for left_handed in [false, true] {
            let config = offsets([0.2 * sign, 0.2 * sign], [0.2 * sign, 0.2 * sign]);
            let options = PadOptions { left_handed, ..big }.with_touch_layout(config);
            let moved = HudLayout::with_options(w, h, &options);
            let home = HudLayout::with_options(w, h, &PadOptions { left_handed, ..big });
            for (m, o) in [
                (moved.dpad, home.dpad),
                (moved.confirm, home.confirm),
                (moved.dash, home.dash),
            ] {
                let (w, h) = (f64::from(w), f64::from(h));
                assert!(overflow(m.x, m.radius, w) <= overflow(o.x, o.radius, w) + 1e-9);
                assert!(overflow(m.y, m.radius, h) <= overflow(o.y, o.radius, h) + 1e-9);
            }
        }
    }
    assert!(home.dpad.radius > 0.0);
}

#[test]
fn the_three_arrangements_put_the_buttons_in_distinct_places() {
    let diamond = layout_of(arranged(ButtonArrangement::Diamond), false);
    let arc = layout_of(arranged(ButtonArrangement::Arc), false);
    let row = layout_of(arranged(ButtonArrangement::Row), false);
    assert_ne!(buttons(&diamond), buttons(&arc));
    assert_ne!(buttons(&diamond), buttons(&row));
    assert_ne!(buttons(&arc), buttons(&row));
}

#[test]
fn no_arrangement_overlaps_its_own_buttons() {
    for left_handed in [false, true] {
        for arrangement in ButtonArrangement::ALL {
            let l = layout_of(arranged(arrangement), left_handed);
            let all = buttons(&l);
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    let distance = (a.x - b.x).hypot(a.y - b.y);
                    assert!(
                        distance >= 2.0 * a.radius - 1e-9,
                        "{arrangement:?}: {distance} apart"
                    );
                }
            }
        }
    }
}

#[test]
fn a_row_runs_inward_along_the_bottom_edge_from_the_corner() {
    let l = layout_of(arranged(ButtonArrangement::Row), false);
    near(l.confirm.y, l.cancel.y);
    near(l.cancel.y, l.sub.y);
    near(l.sub.y, l.dash.y);
    // Confirm is nearest the corner, then Cancel, Sub and Dash going left.
    assert!(l.confirm.x > l.cancel.x && l.cancel.x > l.sub.x && l.sub.x > l.dash.x);
    // On the bottom edge: a margin from it.
    near(
        f64::from(H) - (l.confirm.y + l.confirm.radius),
        UNIT * MARGIN,
    );
    near(
        f64::from(W) - (l.confirm.x + l.confirm.radius),
        UNIT * MARGIN,
    );
}

#[test]
fn an_arc_curves_up_and_inward_from_the_bottom_right_corner() {
    let l = layout_of(arranged(ButtonArrangement::Arc), false);
    // Cancel is lowest and farthest inward, Dash highest and nearest the right edge.
    assert!(l.cancel.y > l.confirm.y && l.confirm.y > l.sub.y && l.sub.y > l.dash.y);
    assert!(l.cancel.x < l.confirm.x && l.confirm.x < l.sub.x && l.sub.x < l.dash.x);
    // All four at the same distance from the pivot the arc hangs from.
    let inset = UNIT * MARGIN + l.confirm.radius;
    let pivot = (f64::from(W) - inset, f64::from(H) - inset);
    let arm = |c: Circle| (c.x - pivot.0).hypot(c.y - pivot.1);
    for b in buttons(&l) {
        near(arm(b), arm(l.confirm));
    }
}

#[test]
fn the_row_and_the_arc_mirror_for_the_left_handed() {
    for arrangement in [ButtonArrangement::Arc, ButtonArrangement::Row] {
        let right = layout_of(arranged(arrangement), false);
        let left = layout_of(arranged(arrangement), true);
        for (r, l) in buttons(&right).iter().zip(buttons(&left)) {
            near(l.x, f64::from(W) - r.x);
            near(l.y, r.y);
        }
    }
}

#[test]
fn the_buttons_offset_moves_an_arc_and_a_row_as_a_whole() {
    for arrangement in [ButtonArrangement::Arc, ButtonArrangement::Row] {
        let home = layout_of(arranged(arrangement), false);
        let moved = layout_of(
            TouchLayoutConfig {
                buttons_offset: [0.05, 0.04],
                button_arrangement: arrangement,
                ..TouchLayoutConfig::default()
            },
            false,
        );
        for (h, m) in buttons(&home).iter().zip(buttons(&moved)) {
            near(m.x - h.x, -0.05 * UNIT);
            near(h.y - m.y, 0.04 * UNIT);
        }
    }
}

#[test]
fn a_touch_lands_on_the_button_where_the_layout_put_it() {
    for arrangement in ButtonArrangement::ALL {
        let l = layout_of(arranged(arrangement), false);
        assert_eq!(l.classify(l.confirm.x, l.confirm.y), TouchControl::Confirm);
        assert_eq!(l.classify(l.cancel.x, l.cancel.y), TouchControl::Cancel);
        assert_eq!(l.classify(l.sub.x, l.sub.y), TouchControl::Sub);
        assert_eq!(l.classify(l.dash.x, l.dash.y), TouchControl::Dash);
        assert_eq!(l.classify(l.dpad.x, l.dpad.y), TouchControl::Dpad);
    }
}

#[test]
fn the_tracker_lays_out_again_when_the_pack_layout_arrives() {
    let mut t = TouchTracker::new(W, H);
    let before = *t.layout();
    t.set_options(PadOptions::default().with_touch_layout(arranged(ButtonArrangement::Row)));
    assert_ne!(t.layout().cancel, before.cancel);
    t.resize(1080, 2400);
    assert!(on_screen_for(t.layout(), 1080, 2400));
}

fn on_screen_for(l: &HudLayout, w: u32, h: u32) -> bool {
    [l.dpad, l.confirm, l.cancel, l.sub, l.dash]
        .iter()
        .all(|c| {
            c.x - c.radius >= -1e-9
                && c.x + c.radius <= f64::from(w) + 1e-9
                && c.y - c.radius >= -1e-9
                && c.y + c.radius <= f64::from(h) + 1e-9
        })
}

#[test]
fn an_offset_out_of_range_is_held_to_the_manifest_limit() {
    let wild = offsets([5.0, 0.0], [0.0, 0.0]);
    let l = layout_of(wild, false);
    let limit = layout_of(offsets([0.2, 0.0], [0.0, 0.0]), false);
    assert_eq!(l, limit);
}
