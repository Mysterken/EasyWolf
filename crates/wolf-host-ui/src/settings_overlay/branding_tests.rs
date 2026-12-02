// crates/wolf-host-ui/src/settings_overlay/branding_tests.rs
//! The built-in overlay under a pack's accent colour (Phase 3): the active tab, the fills of a
//! switch and a slider, the chevrons and the "Open" labels.

use super::draw::Ink;
use super::*;
use wolf_host::pack_config::PackConfig;

fn policy(manifest: &str) -> SettingsPolicy {
    PackConfig::parse(&format!("preset = \"full\"\n{manifest}")).resolve(TargetPlatform::Desktop)
}

const ROSE: &str = "[branding]\naccent_color = \"#e11d48\"\n";

#[test]
fn without_an_accent_the_overlay_keeps_its_own_colours() {
    let ink = Ink::of(&policy(""));
    assert_eq!(ink.tab_top, ACCENT_TOP);
    assert_eq!(ink.tab_bottom, ACCENT_BOTTOM);
    assert_eq!(ink.on_tab, ON_ACCENT);
    assert_eq!(ink.toggle_on, TOGGLE_ON_TRACK);
    assert_eq!(ink.slider_fill, SLIDER_FILL);
    assert_eq!(ink.text, ACCENT);
}

#[test]
fn an_accent_takes_the_place_of_the_blue() {
    let ink = Ink::of(&policy(ROSE));
    assert_eq!(ink.tab_top, Color::rgb(0xe1, 0x1d, 0x48));
    // The pill is a little deeper at the bottom, and its label reads on it.
    assert!(ink.tab_bottom.r < ink.tab_top.r);
    assert_eq!(ink.on_tab, Color::rgb(0xf8, 0xfa, 0xfc));
    assert_eq!(ink.toggle_on, ink.tab_top);
    assert_eq!(ink.slider_fill, ink.tab_top);
    assert_eq!(ink.text, ink.tab_top);
}

#[test]
fn a_dark_accent_fills_the_tab_but_keeps_the_thin_marks_visible() {
    let ink = Ink::of(&policy("[branding]\naccent_color = \"#101820\"\n"));
    assert_eq!(ink.tab_top, Color::rgb(0x10, 0x18, 0x20));
    assert_eq!(ink.on_tab, Color::rgb(0xf8, 0xfa, 0xfc));
    // On the card it would vanish: a switch, a slider and a label stay as they were.
    assert_eq!(ink.toggle_on, TOGGLE_ON_TRACK);
    assert_eq!(ink.slider_fill, SLIDER_FILL);
    assert_eq!(ink.text, ACCENT);
}

#[test]
fn a_light_accent_gets_the_dark_label_on_the_tab() {
    let ink = Ink::of(&policy("[branding]\naccent_color = \"#facc15\"\n"));
    assert_eq!(ink.on_tab, Color::rgb(0x08, 0x09, 0x0c));
}

/// The pixel of the active tab's pill, in its top row where no label is.
fn active_tab_pixel(policy: SettingsPolicy) -> Color {
    let (w, h) = (1280, 720);
    let mut overlay = SettingsOverlay::with_policy(policy);
    overlay.open(SettingsTab::Controls);
    let mut pixels = vec![Color::rgb(40, 60, 80); w as usize * h as usize];
    overlay.render(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        &PlayerSettings::default(),
        &[],
    );
    let layout = Layout::new(w, h);
    let (_, bounds) = layout
        .tab_rects(overlay.visible_tabs())
        .into_iter()
        .flatten()
        .find(|(tab, _)| *tab == SettingsTab::Controls)
        .expect("the Controls tab is on the bar");
    let (x, y) = (
        usize::try_from(bounds.x).unwrap() + usize::try_from(bounds.width / 2).unwrap(),
        usize::try_from(bounds.y).unwrap() + 1,
    );
    pixels[y * w as usize + x]
}

#[test]
fn the_active_tab_is_drawn_in_the_accent() {
    let plain = active_tab_pixel(policy(""));
    let branded = active_tab_pixel(policy(ROSE));
    assert!(plain.b > plain.r, "sky blue: {plain:?}");
    assert!(branded.r > branded.b, "rose: {branded:?}");
}
