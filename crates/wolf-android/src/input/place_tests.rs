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

/// Those, and the shapes without a density here: a 2340 x 1080 phone, a 16:9 one, a small 4:3
/// handheld and a tablet, each held both ways.
fn all_screens() -> impl Iterator<Item = (u32, u32)> {
    [
        (2340, 1080),
        (1920, 1080),
        (1280, 720),
        (640, 480),
        (2560, 1600),
    ]
    .into_iter()
    .chain(SCREENS.map(|(width, height, _)| (width, height)))
    .flat_map(|(width, height)| [(width, height), (height, width)])
}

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
fn sideways_z_and_x_rest_about_25_millimetres_from_the_bottom_corner() {
    // The folded foldable, held sideways.
    let (width, height, per_mm) = SCREENS[2];
    let layout = layout(width, height, ButtonArrangement::Diamond, false);
    for button in [layout.confirm, layout.cancel] {
        let away = (f64::from(width) - button.x).hypot(f64::from(height) - button.y);
        assert!(
            (24.5..=26.5).contains(&(away / per_mm)),
            "{button:?}: {:.1} mm",
            away / per_mm
        );
    }
    let side = f64::from(width) - layout.cancel.x - layout.cancel.radius;
    let bottom = f64::from(height) - layout.confirm.y - layout.confirm.radius;
    assert!((7.5..=8.5).contains(&(side / per_mm)), "{side}");
    assert!((10.4..=11.4).contains(&(bottom / per_mm)), "{bottom}");
    assert!((layout.dpad.x - layout.dpad.radius - side).abs() < 1e-6);
    assert!((f64::from(height) - layout.dpad.y - layout.dpad.radius - bottom).abs() < 1e-6);
}

#[test]
fn no_size_takes_a_control_off_the_screen_or_the_diamond_onto_the_pad() {
    for (width, height) in all_screens() {
        for arrangement in [
            ButtonArrangement::Diamond,
            ButtonArrangement::Arc,
            ButtonArrangement::Row,
        ] {
            for (scale, left_handed) in [0.6, 1.0, 1.5]
                .into_iter()
                .flat_map(|scale| [(scale, false), (scale, true)])
            {
                let mut options = PadOptions {
                    scale,
                    left_handed,
                    ..PadOptions::default()
                };
                options.touch_layout.button_arrangement = arrangement;
                let layout = HudLayout::with_options(width, height, &options);
                let [pad, buttons @ ..] = circles(&layout);
                // The settings handle hangs from the middle of the top edge: 64 x 32 logical
                // pixels, up to 1.2 times that with the interface size.
                let short = f64::from(width.min(height).min(1080));
                let (half, deep) = (short * 64.0 * 1.2 / 390.0 / 2.0, short * 32.0 * 1.2 / 390.0);
                for c in circles(&layout) {
                    let across = (c.x - f64::from(width) / 2.0).abs() - half;
                    assert!(
                        across.max(0.0).hypot((c.y - deep).max(0.0)) >= c.radius - 1e-6,
                        "{width}x{height} {arrangement:?} at {scale}: {c:?} under the handle"
                    );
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
