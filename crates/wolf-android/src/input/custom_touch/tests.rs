// crates/wolf-android/src/input/custom_touch/tests.rs
use super::*;
use wolf_host::custom_controls::{OrientationLayout, TouchControlKind};

fn button(id: u32, anchor: AnchorCorner, nx: f32, ny: f32) -> TouchControlSpec {
    TouchControlSpec::new(
        id,
        TouchControlKind::button(ControlTarget::Confirm),
        anchor,
        nx,
        ny,
    )
}

#[test]
fn a_bottom_right_offset_runs_inward_from_the_corner() {
    let spec = button(1, AnchorCorner::BottomRight, 0.25, 0.25);
    let item = place(&spec, (2000, 1000), &PadOptions::default());
    assert!((item.circle.x - 1500.0).abs() < 0.5, "{}", item.circle.x);
    assert!((item.circle.y - 750.0).abs() < 0.5, "{}", item.circle.y);
}

#[test]
fn a_centre_offset_runs_from_the_middle_of_the_screen() {
    let spec = button(1, AnchorCorner::Center, -0.1, 0.2);
    let item = place(&spec, (2000, 1000), &PadOptions::default());
    assert!((item.circle.x - 800.0).abs() < 0.5);
    assert!((item.circle.y - 700.0).abs() < 0.5);
}

#[test]
fn a_control_is_held_inside_the_screen_by_its_own_extent() {
    let options = PadOptions::default();
    let corner = place(
        &button(1, AnchorCorner::TopLeft, 0.0, 0.0),
        (2000, 1000),
        &options,
    );
    assert!(corner.circle.x >= corner.half_width, "{}", corner.circle.x);
    assert!(corner.circle.y >= corner.circle.radius);
    let far = place(
        &button(1, AnchorCorner::BottomRight, 0.0, 0.0),
        (2000, 1000),
        &options,
    );
    assert!(far.circle.x + far.half_width <= 2000.0);
    assert!(far.circle.y + far.circle.radius <= 1000.0);
}

#[test]
fn the_scale_of_a_control_scales_its_size() {
    let options = PadOptions::default();
    let small = place(
        &button(1, AnchorCorner::Center, 0.0, 0.0),
        (2000, 1000),
        &options,
    );
    let mut big_spec = button(1, AnchorCorner::Center, 0.0, 0.0);
    big_spec.scale = 2.0;
    let big = place(&big_spec, (2000, 1000), &options);
    assert!((big.circle.radius / small.circle.radius - 2.0).abs() < 1e-9);
}

#[test]
fn a_pill_is_wider_than_it_is_tall() {
    let mut spec = button(1, AnchorCorner::Center, 0.0, 0.0);
    if let TouchControlKind::Button { shape, .. } = &mut spec.kind {
        *shape = ButtonShape::Pill;
    }
    let item = place(&spec, (2000, 1000), &PadOptions::default());
    assert!(item.half_width > item.circle.radius * 2.0);
    // The ends of the capsule are part of it; its corners are not.
    assert!(item.contains(item.circle.x + item.half_width - 2.0, item.circle.y));
    assert!(!item.contains(
        item.circle.x + item.half_width - 1.0,
        item.circle.y + item.circle.radius - 1.0
    ));
}

#[test]
fn offsets_for_inverts_place_before_the_hold() {
    let screen = (2000, 1000);
    for anchor in [
        AnchorCorner::TopLeft,
        AnchorCorner::TopRight,
        AnchorCorner::BottomLeft,
        AnchorCorner::BottomRight,
        AnchorCorner::Center,
    ] {
        let (nx, ny) = offsets_for(anchor, screen, (1234.0, 456.0));
        let item = place(&button(1, anchor, nx, ny), screen, &PadOptions::default());
        assert!((item.circle.x - 1234.0).abs() < 0.5, "{anchor:?}");
        assert!((item.circle.y - 456.0).abs() < 0.5, "{anchor:?}");
    }
}

#[test]
fn the_nearest_corner_is_that_of_the_quadrant() {
    assert_eq!(
        nearest_corner(10.0, 10.0, 100.0, 100.0),
        AnchorCorner::TopLeft
    );
    assert_eq!(
        nearest_corner(90.0, 10.0, 100.0, 100.0),
        AnchorCorner::TopRight
    );
    assert_eq!(
        nearest_corner(10.0, 90.0, 100.0, 100.0),
        AnchorCorner::BottomLeft
    );
    assert_eq!(
        nearest_corner(90.0, 90.0, 100.0, 100.0),
        AnchorCorner::BottomRight
    );
}

#[test]
fn the_pad_follows_the_shape_of_the_window() {
    let layout = OrientationLayout {
        portrait: vec![button(1, AnchorCorner::Center, 0.0, 0.0)],
        landscape: vec![
            button(1, AnchorCorner::Center, 0.0, 0.0),
            button(2, AnchorCorner::Center, 0.1, 0.0),
        ],
    };
    let options = PadOptions::default();
    assert_eq!(
        CustomPad::for_screen(&layout, (1000, 2000), &options)
            .items()
            .len(),
        1
    );
    assert_eq!(
        CustomPad::for_screen(&layout, (2000, 1000), &options)
            .items()
            .len(),
        2
    );
    // A square window is not taller than wide.
    assert_eq!(
        CustomPad::for_screen(&layout, (1000, 1000), &options)
            .items()
            .len(),
        2
    );
}

#[test]
fn the_nearer_button_wins_where_two_hit_zones_meet() {
    let layout = OrientationLayout {
        portrait: Vec::new(),
        landscape: vec![
            button(1, AnchorCorner::Center, -0.04, 0.0),
            button(2, AnchorCorner::Center, 0.04, 0.0),
        ],
    };
    let pad = CustomPad::for_screen(&layout, (2000, 1000), &PadOptions::default());
    let (a, b) = (&pad.items()[0], &pad.items()[1]);
    let near_a = (a.circle.x + 1.0, a.circle.y);
    let near_b = (b.circle.x - 1.0, b.circle.y);
    assert_eq!(pad.button_at(near_a.0, near_a.1).map(|i| i.id), Some(1));
    assert_eq!(pad.button_at(near_b.0, near_b.1).map(|i| i.id), Some(2));
    assert!(pad.button_at(1000.0, 5.0).is_none());
}
