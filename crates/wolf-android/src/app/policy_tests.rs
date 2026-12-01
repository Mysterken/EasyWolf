//! The app under a packaged game's [`SettingsPolicy`] (`assets/easywolf.toml`): the Back button,
//! the developer keys, the Quick Actions pill and the settings file.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::AssetLoader;
use wolf_host::pack_config::{PackConfig, PackPreset};

const W: u32 = 2400;
const H: u32 = 1080;

fn packaged(manifest: &str) -> MobileApp {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    app.on_resize(PhysicalSize::new(W, H));
    app.set_policy(PackConfig::parse(manifest).resolve(TargetPlatform::Android));
    app.host.render();
    app
}

fn tick(app: &mut MobileApp) {
    let due = app.timestep.next_tick();
    app.tick(due);
}

fn press(app: &mut MobileApp, key: &Key) {
    app.on_key(key, None, ElementState::Pressed, false);
}

fn release(app: &mut MobileApp, key: &Key) {
    app.on_key(key, None, ElementState::Released, false);
}

fn back() -> Key {
    Key::Named(NamedKey::BrowserBack)
}

#[test]
fn back_is_the_games_cancel_key_when_the_pack_has_no_settings() {
    let mut app = packaged("preset = \"kiosk\"\n");
    assert!(!app.session.policy().settings_menu_enabled());
    press(&mut app, &back());
    tick(&mut app);
    assert!(!app.session.is_open(), "no settings modal to open");
    assert!(app.host().input.cancel, "the game sees Cancel");
    release(&mut app, &back());
    tick(&mut app);
    assert!(!app.host().input.cancel, "and lets go of it");
}

#[test]
fn back_still_opens_the_settings_of_a_pack_that_keeps_them() {
    let mut app = packaged("preset = \"commercial\"\n");
    press(&mut app, &back());
    tick(&mut app);
    assert!(app.session.is_open());
    assert!(!app.host().input.cancel);
}

#[test]
fn back_with_settings_off_on_android_only_follows_the_platform_table() {
    let mut app = packaged("preset = \"full\"\n[platform.android.ui]\nsettings_menu = false\n");
    press(&mut app, &back());
    tick(&mut app);
    assert!(!app.session.is_open());
    assert!(app.host().input.cancel);
}

#[test]
fn back_cancels_the_input_box_of_a_pack_without_settings() {
    let mut app = packaged("preset = \"kiosk\"\n");
    app.host.text_entry = Some(wolf_host::TextEntry::new(&wolf_core::TextInputRequest {
        max_chars: 8,
        initial: None,
        cancellable: false,
    }));
    press(&mut app, &back());
    // An input box that cannot be cancelled is submitted, as for any game: Back is never a trap.
    assert!(app.host.text_entry.is_none());
    assert!(!app.host().input.cancel);
}

#[test]
fn the_start_button_and_f2_open_nothing_without_settings() {
    let mut app = packaged("preset = \"kiosk\"\n");
    for key in [
        Key::Named(NamedKey::F2),
        Key::Unidentified(NativeKey::Android(pad::START)),
    ] {
        press(&mut app, &key);
        release(&mut app, &key);
        assert!(!app.session.is_open(), "{key:?}");
    }
}

#[test]
fn the_developer_keys_open_no_panel_without_a_developer_hud() {
    let mut app = packaged("preset = \"commercial\"\n");
    assert!(!app.session.hud_allowed());
    for key in [NamedKey::F1, NamedKey::F3, NamedKey::F4, NamedKey::F9] {
        press(&mut app, &Key::Named(key));
        release(&mut app, &Key::Named(key));
        assert!(!app.host().hud.is_open(), "{key:?}");
    }
    // An unpackaged game keeps them.
    let mut app = packaged("preset = \"full\"\n");
    press(&mut app, &Key::Named(NamedKey::F1));
    assert!(app.host().hud.is_open());
}

#[test]
fn a_kiosk_pack_has_no_quick_actions_pill() {
    // The pill shows in a running game ([`MobileApp::sync_quick_bar`]) when the pack allows it.
    let app = packaged("preset = \"kiosk\"\n");
    assert!(!app.session.quick_bar_shown());
    assert!(!app.player_settings().quick_bar);
    let open = packaged("preset = \"full\"\n");
    assert!(open.session.quick_bar_shown());
}

#[test]
fn the_settings_file_is_read_under_the_packs_defaults_and_locks() {
    let dir = std::env::temp_dir().join(format!("wolf-android-pack-policy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.ini");
    std::fs::write(&file, "developer_options=1\nse_volume=55\n").unwrap();
    let mut app = packaged("preset = \"commercial\"\n[defaults]\nmaster_volume = 40\n");
    app.set_settings(file, dir.join("Soundfonts"));
    let settings = app.player_settings().clone();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(settings.master_volume, 40, "the pack's default");
    assert_eq!(settings.se_volume, 55, "the player's choice");
    assert!(!settings.developer_options, "the preset's lock");
    assert_eq!(app.session.policy().preset(), PackPreset::Commercial);
}
