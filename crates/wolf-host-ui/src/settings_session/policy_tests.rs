//! The session under a pack's [`SettingsPolicy`]: what opens, the pill, the HUD, the footer and
//! About chrome, the locks and "Reset".

use super::*;
use pretty_assertions::assert_eq;
use wolf_core::{InputSnapshot, QuickKey};
use wolf_host::pack_config::{PackConfig, PackPreset};
use wolf_host::settings::HudMode;

use crate::quick_bar::QuickButton;
use crate::settings_overlay::SettingsTab;

const WINDOW: (u32, u32) = (1280, 720);

fn policy(manifest: &str, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::parse(manifest).resolve(platform)
}

fn preset(preset: PackPreset, platform: TargetPlatform) -> SettingsPolicy {
    PackConfig::from_preset(preset).resolve(platform)
}

fn session_with(policy: SettingsPolicy) -> SettingsSession {
    let mut session = SettingsSession::with_policy(PlayerSettings::default(), policy);
    session.set_quick_bar_visible(true);
    session
}

fn compose_once(session: &mut SettingsSession) {
    session.compose(WINDOW.0, WINDOW.1, &HudStats::default());
}

fn host() -> EngineHost {
    EngineHost::new(wolf_host::AssetLoader::load_from(None))
}

fn center(bounds: HudBounds) -> (i32, i32) {
    (
        bounds.x + i32::try_from(bounds.width / 2).unwrap(),
        bounds.y + i32::try_from(bounds.height / 2).unwrap(),
    )
}

/// Opens the island's strip and returns its buttons.
fn expand(session: &mut SettingsSession) -> Vec<QuickButton> {
    let (x, y) = center(session.quick_bar_layout(WINDOW.0, WINDOW.1).handle);
    assert!(session.quick_bar_press(1, x, y, WINDOW.0, WINDOW.1));
    session.quick_bar_release(1);
    let layout = session.quick_bar_layout(WINDOW.0, WINDOW.1);
    layout.buttons.iter().map(|&(button, _)| button).collect()
}

/// A tap on `button` of the open strip.
fn press_button(session: &mut SettingsSession, button: QuickButton) {
    let layout = session.quick_bar_layout(WINDOW.0, WINDOW.1);
    let &(_, bounds) = layout
        .buttons
        .iter()
        .find(|&&(candidate, _)| candidate == button)
        .expect("the strip has the button");
    let (x, y) = center(bounds);
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    session.quick_bar_release(2);
}

#[test]
fn an_unpackaged_session_allows_everything() {
    let mut session = session_with(SettingsPolicy::unpackaged(TargetPlatform::Android));
    assert_eq!(session.policy().preset(), PackPreset::Full);
    assert_eq!(
        SettingsSession::new(PlayerSettings::default())
            .policy()
            .preset(),
        PackPreset::Full
    );
    assert!(session.hud_allowed());
    assert!(session.quick_bar_shown());
    let buttons = expand(&mut session);
    assert!(buttons.contains(&QuickButton::Settings));
    assert!(buttons.contains(&QuickButton::FastForward));
    press_button(&mut session, QuickButton::Settings);
    assert!(session.is_open());
}

#[test]
fn a_kiosk_session_opens_nothing_and_has_no_pill() {
    let mut session = session_with(preset(PackPreset::Kiosk, TargetPlatform::Android));
    session.toggle();
    assert!(!session.is_open());
    session.open();
    assert!(!session.is_open());
    session.open_tab(SettingsTab::Audio);
    assert!(!session.is_open());
    assert!(!session.nav(SettingsNav::Confirm));

    assert!(!session.quick_bar_shown());
    let (x, y) = center(QuickBar::new().layout(WINDOW.0, WINDOW.1, 1.0, 1.0).handle);
    assert!(!session.quick_bar_press(1, x, y, WINDOW.0, WINDOW.1));
    assert_eq!(
        session.quick_bar_input(),
        wolf_core::InputSnapshot::default()
    );
    assert!(
        !session.settings().quick_bar,
        "the lock turns the setting off"
    );
    assert!(!session.hud_allowed());
}

#[test]
fn a_menu_less_pack_keeps_the_pill_without_its_settings_button() {
    let manifest = "preset = \"minimal\"\n[ui]\nsettings_menu = false\n";
    let mut session = session_with(policy(manifest, TargetPlatform::Android));
    assert!(session.quick_bar_shown());
    let buttons = expand(&mut session);
    assert!(!buttons.contains(&QuickButton::Settings));
    assert!(buttons.contains(&QuickButton::FastForward));
    press_button(&mut session, QuickButton::FastForward);
    assert!(session.settings().fast_forward_latch);
    session.open();
    assert!(!session.is_open());
}

#[test]
fn a_commercial_desktop_pack_has_no_pill() {
    let session = session_with(preset(PackPreset::Commercial, TargetPlatform::Desktop));
    assert!(!session.quick_bar_shown());
    assert!(!session.quick_bar().is_enabled());
}

#[test]
fn the_locks_hold_over_every_way_in() {
    let mut forced = PlayerSettings {
        developer_options: true,
        no_clip: true,
        hud_mode: HudMode::Detailed,
        master_volume: 30,
        ..PlayerSettings::default()
    };
    let policy = preset(PackPreset::Commercial, TargetPlatform::Android);
    let mut session = SettingsSession::with_policy(forced.clone(), policy);
    let check = |session: &SettingsSession| {
        let settings = session.settings();
        assert!(!settings.developer_options && !settings.no_clip);
        assert_eq!(settings.hud_mode, HudMode::Off);
        assert_eq!(settings.master_volume, 30, "an unlocked setting stands");
    };
    check(&session);
    session.adopt(forced.clone());
    check(&session);
    session.replace_settings(forced.clone());
    check(&session);
    session.apply_defaults(forced.clone());
    check(&session);
    // The HUD's quick tools cannot turn a locked setting on.
    session.toggle_tool(HudTool::NoClip);
    check(&session);

    // A new policy writes its locks over the settings it finds.
    forced.master_volume = 60;
    let mut session = session_with(SettingsPolicy::unpackaged(TargetPlatform::Android));
    session.adopt(forced);
    assert!(session.settings().developer_options);
    session.set_policy(preset(PackPreset::Minimal, TargetPlatform::Android));
    assert!(!session.settings().developer_options);
    assert_eq!(session.settings().hud_mode, HudMode::Off);
    assert_eq!(session.settings().master_volume, 60);
}

#[test]
fn reset_puts_the_packs_defaults_back_on_the_flat_sheet_and_keeps_the_locks() {
    let manifest =
        "preset = \"minimal\"\n[defaults]\nmaster_volume = 40\nscale_mode = \"stretch\"\n";
    let policy = policy(manifest, TargetPlatform::Desktop);
    let mut session = session_with(policy.clone());
    let mut settings = policy.defaults();
    settings.master_volume = 90;
    settings.scale_mode = wolf_host::settings::ScaleMode::IntegerScale;
    // A setting the sheet hides is not its to reset.
    settings.tap_to_walk = !settings.tap_to_walk;
    let hidden = settings.tap_to_walk;
    session.adopt(settings);
    session.open_tab(SettingsTab::Audio);
    assert!(session.overlay().is_single_page());
    assert!(session.nav(SettingsNav::ResetDefaults));
    let settings = session.settings();
    assert_eq!(settings.master_volume, 40);
    assert_eq!(settings.scale_mode, wolf_host::settings::ScaleMode::Stretch);
    assert_eq!(settings.tap_to_walk, hidden);
    assert_eq!(settings.hud_mode, HudMode::Off);
    assert!(!settings.developer_options);
}

#[test]
fn the_slint_modal_reset_follows_the_policy_too() {
    let manifest = "preset = \"minimal\"\n[defaults]\nmaster_volume = 40\n";
    let policy = policy(manifest, TargetPlatform::Desktop);
    let mut settings = policy.defaults();
    settings.master_volume = 90;
    let mut session = SettingsSession::with_policy(settings, policy);
    session.open_tab(SettingsTab::Audio);
    compose_once(&mut session);
    let (x, y) = session
        .modal_spot(WINDOW.0, WINDOW.1, ModalSpot::Reset)
        .unwrap();
    assert!(session.press(x, y, WINDOW.0, WINDOW.1));
    assert!(session.release(x, y, WINDOW.0, WINDOW.1));
    assert_eq!(session.settings().master_volume, 40);
    assert_eq!(session.settings().hud_mode, HudMode::Off);
}

#[test]
fn a_commercial_pack_hides_return_to_library_and_the_update_check() {
    let policy = preset(PackPreset::Commercial, TargetPlatform::Android);
    let mut session = session_with(policy);
    session.set_context(SettingsContext::System, true);
    session.set_about(Some(About {
        version: "0.1.0".to_owned(),
        links: true,
        updates: true,
    }));
    session.toggle();
    assert!(session.is_open());
    compose_once(&mut session);
    let slint = session.slint.as_ref().expect("the modal is open");
    assert!(!slint.is_return_shown());
    assert!(!slint.offers_update_check());
    // The button is not there to press.
    let (x, y) = session
        .modal_spot(WINDOW.0, WINDOW.1, ModalSpot::Return)
        .unwrap();
    session.press(x, y, WINDOW.0, WINDOW.1);
    session.release(x, y, WINDOW.0, WINDOW.1);
    assert!(!session.take_return_to_launcher());

    // "Quit Game" is no library: it stays.
    session.set_has_launcher(false);
    assert!(session.slint.as_ref().unwrap().is_return_shown());

    // An unpackaged game offers both.
    let mut session = session_with(SettingsPolicy::unpackaged(TargetPlatform::Android));
    session.set_context(SettingsContext::System, true);
    session.set_about(Some(About {
        version: "0.1.0".to_owned(),
        links: true,
        updates: true,
    }));
    session.toggle();
    compose_once(&mut session);
    let slint = session.slint.as_ref().unwrap();
    assert!(slint.is_return_shown());
    assert!(slint.offers_update_check());
}

#[test]
fn the_diagnostic_panel_stays_shut_without_the_developer_hud() {
    let mut host = host();
    let mut session = session_with(preset(PackPreset::Commercial, TargetPlatform::Android));
    // The modal's button, had it one, asks for nothing.
    session.overlay.request_diagnostic();
    session.hand_over_to_diagnostic();
    assert!(!session.diagnostic_pending);
    // A panel a key of the front end opened closes on the next sync.
    host.hud.toggle(HudTab::Engine);
    assert!(host.hud.is_open());
    session.sync_host(&mut host, false);
    assert!(!host.hud.is_open());

    // A full pack that locks the HUD's mode keeps the panel shut too.
    let manifest = "preset = \"full\"\n[locked]\nhud_mode = \"minimal\"\n";
    let mut session = session_with(policy(manifest, TargetPlatform::Android));
    assert!(!session.hud_allowed());
    assert_eq!(session.settings().hud_mode, HudMode::Minimal);
    session.diagnostic_pending = true;
    session.sync_host(&mut host, false);
    assert!(!host.hud.is_open());

    // An unpackaged game opens it.
    let mut session = session_with(SettingsPolicy::unpackaged(TargetPlatform::Android));
    session.overlay.request_diagnostic();
    session.hand_over_to_diagnostic();
    session.sync_host(&mut host, false);
    assert!(host.hud.is_open());
}

#[test]
fn a_policy_without_settings_closes_the_open_modal() {
    let mut session = session_with(SettingsPolicy::unpackaged(TargetPlatform::Android));
    session.open_tab(SettingsTab::System);
    compose_once(&mut session);
    session.set_policy(preset(PackPreset::Minimal, TargetPlatform::Android));
    assert!(session.is_open(), "a policy with Settings keeps it open");
    assert_eq!(session.overlay().active_tab(), Some(SettingsTab::Controls));
    session.set_policy(preset(PackPreset::Kiosk, TargetPlatform::Android));
    assert!(!session.is_open());
    assert!(!session.quick_bar_shown());
}

#[test]
fn the_manifests_quick_bar_keys_and_fast_forward_reach_the_pill() {
    let key = |dik| QuickKey::Keyboard(dik);
    let mut session = session_with(policy("", TargetPlatform::Android));
    session.set_quick_keys(vec![key(0x1E)]);
    assert_eq!(
        session.quick_bar().buttons(),
        [
            QuickButton::Settings,
            QuickButton::Messages,
            QuickButton::FastForward,
            QuickButton::Key(QuickKey::Ctrl),
            QuickButton::Key(QuickKey::Sub),
            QuickButton::Key(key(0x1E)),
        ]
    );
    session.set_policy(policy(
        "[controls]\nquick_bar_keys = [\"M\", \"P6\"]\nquick_bar_fast_forward = false\n",
        TargetPlatform::Android,
    ));
    let listed = [
        QuickButton::Settings,
        QuickButton::Messages,
        QuickButton::Key(key(0x32)),
        QuickButton::Key(QuickKey::PadButton(6)),
    ];
    assert_eq!(session.quick_bar().buttons(), listed);
    // A later scan result does not bring its own keys back.
    session.set_quick_keys(vec![key(0x2C)]);
    assert_eq!(session.quick_bar().buttons(), listed);
    // The listed key is pressed and held for the game.
    let handle = session.quick_bar_layout(WINDOW.0, WINDOW.1).handle;
    let (x, y) = center(handle);
    assert!(session.quick_bar_press(1, x, y, WINDOW.0, WINDOW.1));
    assert!(session.quick_bar_release(1));
    assert!(session.quick_bar().is_expanded());
    let layout = session.quick_bar_layout(WINDOW.0, WINDOW.1);
    let &(_, m_button) = layout
        .buttons
        .iter()
        .find(|&&(button, _)| button == QuickButton::Key(key(0x32)))
        .unwrap();
    let (x, y) = center(m_button);
    assert!(session.quick_bar_press(2, x, y, WINDOW.0, WINDOW.1));
    assert!(session.quick_bar_input().keys.is_held(0x32));
    assert!(session.quick_bar_release(2));
    assert_eq!(session.quick_bar_input(), InputSnapshot::default());
    // The same policy back as a manifest with no list: Ctrl, Sub and the scan's keys return.
    session.set_policy(policy("", TargetPlatform::Android));
    assert!(
        session
            .quick_bar()
            .buttons()
            .contains(&QuickButton::Key(QuickKey::Ctrl))
    );
}

#[test]
fn the_manifests_action_labels_name_the_key_rows_of_both_modals() {
    let mut session = session_with(policy(
        "preset = \"full\"\n[controls.labels]\nconfirm = \"Interact\"\n",
        TargetPlatform::Desktop,
    ));
    assert_eq!(
        crate::settings_overlay::Setting::KeyConfirm
            .label_in(session.policy())
            .as_ref(),
        "Interact Key"
    );
    session.set_policy(preset(PackPreset::Full, TargetPlatform::Desktop));
    assert_eq!(
        crate::settings_overlay::Setting::KeyConfirm
            .label_in(session.policy())
            .as_ref(),
        "Confirm Key"
    );
}

#[test]
fn a_creator_link_asks_the_front_end_to_open_its_address_once() {
    let manifest =
        "[[branding.links]]\nlabel = \"Official Website\"\nurl = \"https://example.com\"\n";
    let mut session = session_with(policy(manifest, TargetPlatform::Desktop));
    session.overlay.open(SettingsTab::System);
    session.set_presentation(SettingsPresentation::SideDrawer);
    let (w, h) = (1280, 4800);
    session.compose(w, h, &HudStats::default());
    assert_eq!(session.take_open_url(), None);
    let (x, y) = session
        .modal_spot(w, h, ModalSpot::Link(0))
        .expect("the modal is open");
    assert!(session.press(x, y, w, h));
    assert!(session.release(x, y, w, h));
    assert!(session.is_open(), "a link does not close the settings");
    assert_eq!(
        session.take_open_url().as_deref(),
        Some("https://example.com")
    );
    assert_eq!(session.take_open_url(), None, "asked once");
}
