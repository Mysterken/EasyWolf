// crates/wolf-host-ui/src/slint_overlay/branding_tests.rs
//! The Slint modal under a pack's branding (Phase 3): the accent colour in the palette, the engine
//! credit that can be hidden, and the creator's links.

use super::*;
use crate::slint_ui::{Shown, Spot};
use pretty_assertions::assert_eq;
use slint::Model;
use wolf_host::pack_config::{PackConfig, PackPreset};
use wolf_host::update_check::UpdateStatus;

fn policy(manifest: &str, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(platform)
}

/// The System tab as a drawer in a window tall enough to show all of it.
fn system_tab(policy: SettingsPolicy, settings: &PlayerSettings) -> SlintOverlay {
    let mut overlay = SlintOverlay::with_policy(settings, &[], SettingsTab::System, policy);
    overlay.set_presentation(SettingsPresentation::SideDrawer);
    overlay.resize(960, 4800);
    overlay
}

fn about() -> About {
    About {
        version: "0.1.0".to_owned(),
        links: true,
        updates: true,
    }
}

fn tap(overlay: &mut SlintOverlay, which: ModalSpot) {
    overlay.refresh();
    let (x, y) = overlay.spot(which);
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    overlay.dispatch_pointer(x, y, PointerPhase::Press);
    overlay.dispatch_pointer(x, y, PointerPhase::Release);
}

/// Whether a button reported a place: its spot is not the unset one at the corner.
fn placed(spot: &Spot) -> bool {
    spot.x > 0.0 || spot.y > 0.0
}

/// The unpackaged game's settings: the app's own cards are there.
const FULL: &str = "preset = \"full\"\n";
const ROSE: &str = "[branding]\naccent_color = \"#e11d48\"\n";
const NEAR_BLACK: &str = "[branding]\naccent_color = \"#101010\"\n";
const TWO_LINKS: &str = "[[branding.links]]\nlabel = \"Official Website\"\nurl = \"https://example.com\"\n\n[[branding.links]]\nlabel = \"Privacy Policy\"\nurl = \"https://example.com/privacy\"\n";

#[test]
fn a_pack_without_an_accent_keeps_the_palettes_own_primary() {
    let overlay = system_tab(
        policy("", TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    assert!(!overlay.ui.global::<Pal>().get_has_accent());
}

#[test]
fn the_accent_goes_to_the_palette_with_the_foreground_that_reads_on_it() {
    let overlay = system_tab(
        policy(ROSE, TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    let pal = overlay.ui.global::<Pal>();
    assert!(pal.get_has_accent());
    assert_eq!(
        pal.get_accent(),
        slint::Color::from_rgb_u8(0xe1, 0x1d, 0x48)
    );
    // The foreground is the one WCAG picks for the accent: light on this rose.
    assert_eq!(
        pal.get_on_accent(),
        slint::Color::from_rgb_u8(0xf8, 0xfa, 0xfc)
    );
    // The tokens the widgets read follow it.
    assert_eq!(pal.get_primary(), pal.get_accent());
    assert_eq!(pal.get_on_primary(), pal.get_on_accent());
    assert_eq!(pal.get_focus_ring(), pal.get_accent());
}

#[test]
fn a_light_accent_gets_the_dark_foreground() {
    let overlay = system_tab(
        policy(
            "[branding]\naccent_color = \"#facc15\"\n",
            TargetPlatform::Desktop,
        ),
        &PlayerSettings::default(),
    );
    let pal = overlay.ui.global::<Pal>();
    assert!(pal.get_has_accent());
    assert_eq!(
        pal.get_on_accent(),
        slint::Color::from_rgb_u8(0x08, 0x09, 0x0c)
    );
}

#[test]
fn an_accent_that_cannot_be_seen_on_the_shown_theme_is_left_out() {
    let dark = PlayerSettings {
        theme_mode: ThemeMode::Dark,
        ..PlayerSettings::default()
    };
    let light = PlayerSettings {
        theme_mode: ThemeMode::Light,
        ..PlayerSettings::default()
    };
    let near_black = policy(NEAR_BLACK, TargetPlatform::Desktop);
    // On the obsidian theme a near-black accent would draw the switches and labels invisible.
    let overlay = system_tab(near_black.clone(), &dark);
    assert!(!overlay.ui.global::<Pal>().get_has_accent());
    // On the daylight theme it reads.
    let overlay = system_tab(near_black, &light);
    assert!(overlay.ui.global::<Pal>().get_has_accent());
}

#[test]
fn the_accent_follows_the_theme_when_it_changes() {
    let system = PlayerSettings {
        theme_mode: ThemeMode::System,
        ..PlayerSettings::default()
    };
    let mut overlay = system_tab(policy(NEAR_BLACK, TargetPlatform::Desktop), &system);
    overlay.set_system_light(Some(false));
    assert!(!overlay.ui.global::<Pal>().get_has_accent());
    overlay.set_system_light(Some(true));
    assert!(overlay.ui.global::<Pal>().get_has_accent());
    overlay.set_system_light(Some(false));
    assert!(!overlay.ui.global::<Pal>().get_has_accent());
}

#[test]
fn a_new_policy_changes_the_accent() {
    let mut overlay = system_tab(
        policy("", TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    overlay.set_policy(policy(ROSE, TargetPlatform::Desktop));
    assert!(overlay.ui.global::<Pal>().get_has_accent());
    overlay.set_policy(policy("", TargetPlatform::Desktop));
    assert!(!overlay.ui.global::<Pal>().get_has_accent());
}

#[test]
fn the_engine_credit_shows_by_default_and_goes_with_the_pack_switch() {
    let settings = PlayerSettings::default();
    let mut shown = system_tab(policy(FULL, TargetPlatform::Desktop), &settings);
    shown.set_about(Some(&about()));
    shown.refresh();
    assert!(shown.ui.global::<Shown>().get_show_engine_credit());
    assert!(
        placed(&shown.ui.get_repository_spot()),
        "the repository button is on the page"
    );

    let hidden_policy = policy(
        &format!("{FULL}[branding]\nshow_engine_credit = false\n"),
        TargetPlatform::Desktop,
    );
    assert_eq!(hidden_policy.preset(), PackPreset::Full);
    let mut hidden = system_tab(hidden_policy, &settings);
    hidden.set_about(Some(&about()));
    hidden.refresh();
    assert!(!hidden.ui.global::<Shown>().get_show_engine_credit());
    // The card's rows are not there, so nothing ever reported a place for the button.
    assert!(!placed(&hidden.ui.get_repository_spot()));
    // The page keeps the rest of the About chrome.
    assert!(placed(&hidden.ui.get_check_spot()));
}

#[test]
fn the_credit_switch_does_not_hide_the_update_notice() {
    let mut overlay = system_tab(
        policy(
            &format!("{FULL}[branding]\nshow_engine_credit = false\n"),
            TargetPlatform::Desktop,
        ),
        &PlayerSettings::default(),
    );
    overlay.set_about(Some(&about()));
    overlay.set_update_status(&UpdateStatus::Available(wolf_host::update_check::Release {
        tag: "v9.9.9".to_owned(),
    }));
    overlay.refresh();
    assert!(placed(&overlay.ui.get_view_release_spot()));
}

#[test]
fn a_pack_without_links_has_no_link_buttons() {
    let mut overlay = system_tab(
        policy("", TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    overlay.refresh();
    assert_eq!(overlay.ui.get_creator_links().row_count(), 0);
    assert!(overlay.link_spots.borrow().is_empty());
}

#[test]
fn each_creator_link_is_a_row_whose_button_opens_its_address() {
    let mut overlay = system_tab(
        policy(TWO_LINKS, TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    overlay.refresh();
    let labels = overlay.ui.get_creator_links();
    let labels: Vec<String> = labels.iter().map(|label| label.to_string()).collect();
    assert_eq!(labels, ["Official Website", "Privacy Policy"]);
    let (first, second) = (
        overlay.spot(ModalSpot::Link(0)),
        overlay.spot(ModalSpot::Link(1)),
    );
    assert!(first != (0, 0) && second != (0, 0));
    assert!(second.1 > first.1, "the rows run down the page in order");

    tap(&mut overlay, ModalSpot::Link(1));
    assert_eq!(
        overlay.take_events(),
        [SlintEvent::OpenUrl(
            "https://example.com/privacy".to_owned()
        )]
    );
    tap(&mut overlay, ModalSpot::Link(0));
    assert_eq!(
        overlay.take_events(),
        [SlintEvent::OpenUrl("https://example.com".to_owned())]
    );
}

#[test]
fn links_show_without_the_apps_own_chrome() {
    // A commercial pack hides the About cards; its creator's links are what the page is for.
    let mut overlay = system_tab(
        policy(
            &format!("preset = \"commercial\"\n{TWO_LINKS}"),
            TargetPlatform::Desktop,
        ),
        &PlayerSettings::default(),
    );
    assert!(overlay.visible_tabs().contains(&SettingsTab::System));
    assert_eq!(overlay.ui.get_creator_links().row_count(), 2);
    tap(&mut overlay, ModalSpot::Link(0));
    assert_eq!(
        overlay.take_events(),
        [SlintEvent::OpenUrl("https://example.com".to_owned())]
    );
}

#[test]
fn a_commercial_pack_without_links_has_no_system_tab() {
    let overlay = system_tab(
        policy("preset = \"commercial\"\n", TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    assert!(!overlay.visible_tabs().contains(&SettingsTab::System));
}

#[test]
fn a_new_policy_replaces_the_links() {
    let mut overlay = system_tab(
        policy(TWO_LINKS, TargetPlatform::Desktop),
        &PlayerSettings::default(),
    );
    overlay.set_policy(policy("", TargetPlatform::Desktop));
    overlay.refresh();
    assert_eq!(overlay.ui.get_creator_links().row_count(), 0);
    assert!(overlay.link_spots.borrow().is_empty());
    assert_eq!(overlay.take_events(), []);
}
