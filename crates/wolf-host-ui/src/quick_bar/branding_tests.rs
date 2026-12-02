// crates/wolf-host-ui/src/quick_bar/branding_tests.rs
//! The Quick Actions pill under a pack's accent colour (Phase 3): a lit button is filled with it.

use super::*;
use wolf_host::pack_config::{PackConfig, TargetPlatform};

const W: u32 = 1280;
const H: u32 = 720;

fn policy(manifest: &str) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(TargetPlatform::Android)
}

/// The pill's picture over a clear layer, with Fast-Forward lit or not, and the place of a
/// pixel in the corner of the Fast-Forward button, clear of its label.
fn picture(bar: &mut QuickBar, fast_forward: bool) -> Color {
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, false);
    let stamp = QuickBarStamp {
        window: (W, H),
        scale: 1.0f32.to_bits(),
        left_handed: false,
        fast_forward,
        revision: bar.revision(),
        font: 0,
    };
    let mut pixels = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut pixels, W, &layout, stamp, None);
    let &(_, bounds) = layout
        .buttons
        .iter()
        .find(|(button, _)| *button == QuickButton::FastForward)
        .expect("the strip has Fast-Forward");
    let (x, y) = (bounds.x + 4, bounds.y + 4);
    pixels[usize::try_from(y).unwrap() * W as usize + usize::try_from(x).unwrap()]
}

#[test]
fn a_pack_without_an_accent_lights_a_button_blue() {
    let mut bar = QuickBar::with_policy(&policy(""));
    assert_eq!(bar.accent(), None);
    let lit = picture(&mut bar, true);
    assert!(lit.b > lit.r, "the default fill is blue: {lit:?}");
}

#[test]
fn the_accent_fills_a_lit_button_and_leaves_an_unlit_one_alone() {
    let manifest = "[branding]\naccent_color = \"#e11d48\"\n";
    let mut plain = QuickBar::with_policy(&policy(""));
    let mut branded = QuickBar::with_policy(&policy(manifest));
    assert_eq!(branded.accent(), RgbColor::parse_hex("#e11d48"));

    let lit = picture(&mut branded, true);
    assert!(lit.r > lit.b, "a lit button takes the rose accent: {lit:?}");
    // A button that is not lit looks as it does without an accent.
    assert_eq!(picture(&mut branded, false), picture(&mut plain, false));
}

#[test]
fn a_new_accent_draws_the_picture_again() {
    let mut bar = QuickBar::with_policy(&policy(""));
    let revision = bar.revision();
    bar.set_policy(&policy("[branding]\naccent_color = \"#22c55e\"\n"));
    assert!(
        bar.revision() != revision,
        "the stamp tells the picture is stale"
    );
    assert_eq!(bar.accent(), RgbColor::parse_hex("#22c55e"));
    // The same policy again changes nothing.
    let revision = bar.revision();
    bar.set_policy(&policy("[branding]\naccent_color = \"#22c55e\"\n"));
    assert_eq!(bar.revision(), revision);
}
