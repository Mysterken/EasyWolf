//! The island, the pad and the four buttons never share a pixel, and the pad and the buttons
//! leave a 4:3 game on a phone held sideways clear.

use super::*;
use wolf_core::QuickKey;
use wolf_host::custom_controls::TouchPreset;
use wolf_host_ui::QuickBar;
use wolf_host_ui::slint_overlay::island_scale;
use wolf_render::overlay::HudBounds;

/// Phones and tablets, upright and sideways, a small one among them.
const SCREENS: [(u32, u32); 6] = [
    (1080, 2340),
    (2340, 1080),
    (720, 1280),
    (1280, 720),
    (1600, 2560),
    (2560, 1600),
];
/// The largest interface size.
const LARGE: f32 = 1.2;

fn meets(circle: Circle, rect: HudBounds) -> bool {
    let near =
        |v: f64, from: i32, len: u32| v.clamp(f64::from(from), f64::from(from) + f64::from(len));
    circle.distance_to(
        near(circle.x, rect.x, rect.width),
        near(circle.y, rect.y, rect.height),
    ) < circle.radius
}

#[test]
fn the_island_the_pad_and_the_buttons_never_share_a_pixel() {
    for screen in SCREENS {
        let pad = HudLayout::new(screen.0, screen.1);
        let controls = [pad.dpad, pad.confirm, pad.cancel, pad.sub, pad.dash];
        for (index, a) in controls.iter().enumerate() {
            for b in &controls[index + 1..] {
                assert!(
                    a.distance_to(b.x, b.y) >= a.radius + b.radius,
                    "{screen:?}: {a:?} {b:?}"
                );
            }
        }
        for keys in 0..=4u8 {
            let mut bar = QuickBar::new();
            bar.set_game_keys((0..keys).map(|k| QuickKey::Keyboard(0x10 + k)).collect());
            for open in [false, true] {
                bar.set_expanded(open);
                let scale = island_scale(screen.0, screen.1, LARGE);
                let touch = island_scale(screen.0, screen.1, 1.0);
                let layout = bar.layout(screen.0, screen.1, scale, touch);
                for circle in controls {
                    for rect in [layout.bounds, layout.handle] {
                        assert!(
                            !meets(circle, rect),
                            "{screen:?} {keys} keys, open {open}: {circle:?} {rect:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_pad_and_the_buttons_stay_beside_a_four_by_three_game() {
    // Screens as long as the design's; a shorter one has narrower bars than the controls.
    for screen in [(2340, 1080), (2400, 1080), (1688, 780)] {
        let game_width = f64::from(screen.1) * 4.0 / 3.0;
        let left = (f64::from(screen.0) - game_width) / 2.0;
        let pad = HudLayout::new(screen.0, screen.1);
        // Resting away from the edges, they may reach about 3 mm into the picture.
        let reach = f64::from(screen.1) * 18.0 / 390.0;
        assert!(
            pad.dpad.x + pad.dpad.radius <= left + reach,
            "{screen:?}: {:?}",
            pad.dpad
        );
        for button in [pad.confirm, pad.cancel, pad.sub, pad.dash] {
            assert!(
                button.x - button.radius >= left + game_width - reach,
                "{screen:?}: {button:?}"
            );
        }
    }
}

#[test]
fn no_preset_layout_or_hand_makes_two_controls_share_a_pixel() {
    for screen in SCREENS {
        for (left_handed, confirm_right) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            for mode in [
                PadMode::Classic,
                PadMode::Two,
                PadMode::Three,
                PadMode::Four,
            ] {
                for (preset, size) in TouchPreset::ALL
                    .into_iter()
                    .flat_map(|p| [(p, 1.0), (p, 1.5)])
                {
                    let mut t = TouchTracker::new(screen.0, screen.1);
                    t.set_options(PadOptions {
                        left_handed,
                        confirm_right,
                        scale: size,
                        ..PadOptions::default()
                    });
                    t.set_mode(mode);
                    t.set_preset(preset);
                    let layout = t.layout();
                    let mut controls: Vec<Circle> = [
                        TouchControl::Confirm,
                        TouchControl::Cancel,
                        TouchControl::Sub,
                        TouchControl::Dash,
                    ]
                    .into_iter()
                    .filter_map(|control| layout.button(control))
                    .collect();
                    if t.shows_dpad() {
                        controls.push(layout.dpad);
                    }
                    let case = format!(
                        "{screen:?} left {left_handed} right {confirm_right} {mode:?} {preset:?}"
                    );
                    let mut bar = QuickBar::new();
                    bar.set_expanded(true);
                    let scale = island_scale(screen.0, screen.1, LARGE);
                    let touch = island_scale(screen.0, screen.1, 1.0);
                    let island = bar.layout(screen.0, screen.1, scale, touch);
                    for (index, a) in controls.iter().enumerate() {
                        for b in &controls[index + 1..] {
                            assert!(
                                a.distance_to(b.x, b.y) >= a.radius + b.radius - 1e-6,
                                "{case}: {a:?} {b:?}"
                            );
                        }
                        for rect in [island.bounds, island.handle] {
                            assert!(!meets(*a, rect), "{case}: {a:?} {rect:?}");
                        }
                    }
                }
            }
        }
    }
}
