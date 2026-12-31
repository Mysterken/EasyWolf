//! The standard places of the pad and the four buttons, as the design draws them on a phone of
//! 390 logical pixels across.

use super::*;

/// A phone of 844 x 390 logical pixels held sideways, at two pixels each.
const SIDEWAYS: (u32, u32) = (1688, 780);
/// The same phone held upright.
const UPRIGHT: (u32, u32) = (780, 1688);

fn at(circle: Circle, x: f64, y: f64, radius: f64) {
    let (cx, cy, r) = (circle.x / 2.0, circle.y / 2.0, circle.radius / 2.0);
    assert!(
        (cx - x).abs() <= 1.5 && (cy - y).abs() <= 1.5 && (r - radius).abs() <= 0.5,
        "({cx:.1}, {cy:.1}, {r:.1}) is not ({x}, {y}, {radius})"
    );
}

#[test]
fn sideways_the_pad_and_the_buttons_stand_where_the_design_draws_them() {
    let l = HudLayout::new(SIDEWAYS.0, SIDEWAYS.1);
    at(l.dpad, 105.0, 291.0, 70.0);
    at(l.confirm, 737.0, 335.0, 26.0);
    at(l.cancel, 783.0, 289.0, 26.0);
    at(l.sub, 737.0, 243.0, 26.0);
    at(l.dash, 691.0, 289.0, 26.0);
}

#[test]
fn upright_the_pad_and_the_buttons_are_a_size_up_and_sit_higher() {
    let l = HudLayout::new(UPRIGHT.0, UPRIGHT.1);
    at(l.dpad, 103.0, 724.0, 75.0);
    at(l.confirm, 279.0, 777.0, 30.0);
    at(l.cancel, 332.0, 724.0, 30.0);
    at(l.sub, 279.0, 671.0, 30.0);
    at(l.dash, 226.0, 724.0, 30.0);
}

#[test]
fn a_cluster_that_does_not_fit_beside_the_pad_shrinks_instead_of_covering_it() {
    for screen in [(720, 1600), (1080, 2400), (640, 1400)] {
        let options = PadOptions {
            scale: 1.5,
            ..PadOptions::default()
        };
        let l = HudLayout::with_options(screen.0, screen.1, &options);
        for button in [l.confirm, l.cancel, l.sub, l.dash] {
            let apart = l.dpad.distance_to(button.x, button.y);
            assert!(
                apart >= l.dpad.radius + button.radius - 1e-6,
                "{screen:?}: {button:?}"
            );
        }
    }
}
