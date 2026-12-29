//! The quick bar island under a pack's accent colour (Phase 3): a lit button is filled with it.

use super::*;
use wolf_host::pack_config::{PackConfig, TargetPlatform};

const W: u32 = 1280;
const H: u32 = 720;

fn policy(manifest: &str) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(TargetPlatform::Android)
}

/// The open island's picture over a clear layer, with Fast-Forward lit or not: the pixels of the
/// Fast-Forward action's area.
fn picture(bar: &mut QuickBar, fast_forward: bool) -> Vec<Color> {
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    let stamp = QuickBarStamp {
        window: (W, H),
        scale: 1.0f32.to_bits(),
        fast_forward,
        revision: bar.revision(),
        font: 0,
    };
    let mut pixels = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut pixels, W, &layout, stamp, None);
    let &(_, at) = layout
        .buttons
        .iter()
        .find(|(button, _)| *button == QuickButton::FastForward)
        .expect("the island has Fast-Forward");
    let mut area = Vec::new();
    for y in at.y..at.y + i32::try_from(at.height).unwrap() {
        for x in at.x..at.x + i32::try_from(at.width).unwrap() {
            area.push(
                pixels[usize::try_from(y).unwrap() * W as usize + usize::try_from(x).unwrap()],
            );
        }
    }
    area
}

/// The most coloured pixel of `area`.
fn colour(area: &[Color]) -> Color {
    *area
        .iter()
        .max_by_key(|p| p.r.abs_diff(p.b))
        .expect("the area has pixels")
}

#[test]
fn a_pack_without_an_accent_lights_an_action_amber() {
    let mut bar = QuickBar::with_policy(&policy(""));
    assert_eq!(bar.accent(), None);
    let lit = colour(&picture(&mut bar, true));
    assert!(lit.r > 200 && lit.g > 140 && lit.b < 110, "amber: {lit:?}");
}

#[test]
fn the_accent_colours_a_lit_action_and_leaves_an_unlit_one_alone() {
    let manifest = "[branding]\naccent_color = \"#1d48e1\"\n";
    let mut plain = QuickBar::with_policy(&policy(""));
    let mut branded = QuickBar::with_policy(&policy(manifest));
    assert_eq!(branded.accent(), RgbColor::parse_hex("#1d48e1"));
    let lit = colour(&picture(&mut branded, true));
    assert!(lit.b > lit.r, "a lit action takes the blue accent: {lit:?}");
    // An action that is off looks as it does without an accent.
    assert_eq!(picture(&mut branded, false), picture(&mut plain, false));
}
