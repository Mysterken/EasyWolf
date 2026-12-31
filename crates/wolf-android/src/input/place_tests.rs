//! Where the pad and the buttons rest before the player or a pack moves them.

use super::*;
use wolf_host::pack_config::ButtonArrangement;

/// Window sizes and their pixels per millimetre: two phones held each way and an unfolded
/// foldable.
const SCREENS: [(u32, u32, f64); 5] = [
    (2400, 1080, 395.0 / 25.4),
    (1080, 2400, 395.0 / 25.4),
    (2376, 1060, 408.0 / 25.4),
    (1060, 2376, 408.0 / 25.4),
    (2344, 2156, 373.0 / 25.4),
];

fn layout(width: u32, height: u32, arrangement: ButtonArrangement, left_handed: bool) -> HudLayout {
    let mut options = PadOptions {
        left_handed,
        ..PadOptions::default()
    };
    options.touch_layout.button_arrangement = arrangement;
    HudLayout::with_options(width, height, &options)
}

fn circles(layout: &HudLayout) -> [Circle; 5] {
    [
        layout.dpad,
        layout.confirm,
        layout.cancel,
        layout.sub,
        layout.dash,
    ]
}

#[test]
fn the_pad_and_the_buttons_rest_about_five_millimetres_from_the_edges() {
    for (width, height, per_mm) in SCREENS {
        for arrangement in [
            ButtonArrangement::Diamond,
            ButtonArrangement::Arc,
            ButtonArrangement::Row,
        ] {
            for left_handed in [false, true] {
                let layout = layout(width, height, arrangement, left_handed);
                // Upright, an arc or a row has no room to leave the side edge.
                let diamond = arrangement == ButtonArrangement::Diamond;
                let near_side = height > width && !diamond;
                for circle in circles(&layout) {
                    let side = circle.x.min(f64::from(width) - circle.x) - circle.radius;
                    let bottom = f64::from(height) - circle.y - circle.radius;
                    assert!(
                        (near_side || side >= 4.5 * per_mm) && bottom >= 4.5 * per_mm,
                        "{width}x{height} {arrangement:?} left {left_handed}: {:.1} mm from the \
                         side, {:.1} mm from the bottom",
                        side / per_mm,
                        bottom / per_mm,
                    );
                }
            }
        }
    }
}

#[test]
fn sideways_dash_covers_under_four_millimetres_of_a_4_to_3_picture() {
    for (width, height, per_mm) in [SCREENS[0], SCREENS[2]] {
        let dash = layout(width, height, ButtonArrangement::Diamond, false).dash;
        let picture_right = f64::from(width) / 2.0 + f64::from(height) * 2.0 / 3.0;
        let covered = (picture_right - (dash.x - dash.radius)) / per_mm;
        assert!(covered <= 4.0, "{width}x{height}: {covered:.1} mm");
    }
}

#[test]
fn no_size_takes_a_control_off_the_screen_or_the_diamond_onto_the_pad() {
    for (width, height, _) in SCREENS {
        for arrangement in [
            ButtonArrangement::Diamond,
            ButtonArrangement::Arc,
            ButtonArrangement::Row,
        ] {
            for scale in [0.6, 1.0, 1.5] {
                let mut options = PadOptions {
                    scale,
                    ..PadOptions::default()
                };
                options.touch_layout.button_arrangement = arrangement;
                let layout = HudLayout::with_options(width, height, &options);
                let [pad, buttons @ ..] = circles(&layout);
                for c in circles(&layout) {
                    assert!(
                        c.x >= c.radius - 1e-6
                            && c.x + c.radius <= f64::from(width) + 1e-6
                            && c.y >= c.radius - 1e-6
                            && c.y + c.radius <= f64::from(height) + 1e-6,
                        "{width}x{height} {arrangement:?} at {scale}: {c:?}"
                    );
                }
                if arrangement != ButtonArrangement::Diamond {
                    continue;
                }
                for b in buttons {
                    let apart = (b.x - pad.x).hypot(b.y - pad.y);
                    assert!(
                        apart >= b.radius + pad.radius - 1e-6,
                        "{width}x{height} at {scale}: {b:?}"
                    );
                }
            }
        }
    }
}
