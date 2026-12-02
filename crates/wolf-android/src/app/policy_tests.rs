//! The app under a packaged game's [`SettingsPolicy`] (`assets/easywolf.toml`): the Back button,
//! the developer keys, the Quick Actions pill and the settings file.

use super::*;
use pretty_assertions::assert_eq;
use wolf_host::AssetLoader;
use wolf_host::pack_config::{PackConfig, PackPreset};
use wolf_host::{PadLayout, PlayerSettings};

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

/// A pack's `[controls]` table as a manifest.
fn controls(table: &str) -> MobileApp {
    packaged(&format!("[controls]\n{table}\n"))
}

#[test]
fn a_pack_that_names_its_buttons_overrides_the_scan() {
    // A game that reads only Confirm and Cancel would get the two-button pad from the scan.
    let found = wolf_core::KeyRequirements::NONE;
    assert_eq!(PadMode::of(&found), PadMode::Two);
    for (name, mode) in [
        ("two", PadMode::Two),
        ("three", PadMode::Three),
        ("four", PadMode::Four),
        ("classic", PadMode::Classic),
    ] {
        let mut app = controls(&format!("pad_buttons = \"{name}\""));
        assert_eq!(app.tracker().mode(), mode, "{name}: at once, bundled");
        // A game started from the library, or scanned later, keeps the pack's buttons.
        app.begin_controls("game", Some(found), None);
        assert_eq!(app.tracker().mode(), mode, "{name}: known game");
        app.begin_controls("other", None, None);
        assert_eq!(app.tracker().mode(), mode, "{name}: unscanned game");
    }
}

#[test]
fn auto_buttons_leave_the_pad_to_the_scan() {
    for manifest in ["", "[controls]\npad_buttons = \"auto\"\n"] {
        let mut app = packaged(manifest);
        assert_eq!(app.tracker().mode(), PadMode::Classic, "before any scan");
        app.begin_controls("game", Some(wolf_core::KeyRequirements::NONE), None);
        assert_eq!(app.tracker().mode(), PadMode::Two, "{manifest:?}");
        app.begin_controls("other", None, None);
        assert_eq!(app.tracker().mode(), PadMode::Classic, "{manifest:?}");
    }
}

#[test]
fn the_android_table_wins_over_the_base_buttons() {
    let app = packaged(
        "[controls]\npad_buttons = \"four\"\n[platform.android.controls]\npad_buttons = \"two\"\n",
    );
    assert_eq!(app.tracker().mode(), PadMode::Two);
    // The other platforms' tables do not reach the phone.
    let app = packaged("[platform.desktop.controls]\npad_buttons = \"two\"\n");
    assert_eq!(app.tracker().mode(), PadMode::Classic);
}

#[test]
fn a_named_pad_draws_only_its_buttons() {
    let app = controls("pad_buttons = \"two\"");
    let layout = app.tracker().layout();
    assert!(layout.button(TouchControl::Confirm).is_some());
    assert!(layout.button(TouchControl::Cancel).is_some());
    assert!(layout.button(TouchControl::Sub).is_none());
    assert!(layout.button(TouchControl::Dash).is_none());
}

#[test]
fn touch_only_hides_the_pad_and_keeps_tap_navigation() {
    let mut app = controls("mode = \"touch_only\"");
    tick(&mut app);
    let settings = app.player_settings();
    assert_eq!(settings.pad_layout, PadLayout::Off);
    assert!(settings.tap_to_walk && settings.tap_to_interact && settings.tap_assist);
    assert!(!app.tracker().shows_controls(), "no virtual buttons");
    let host = app.host();
    assert!(host.tap_to_walk && host.tap_interact && host.tap_assist);
}

#[test]
fn the_player_cannot_bring_the_pad_back_under_touch_only() {
    let app = controls("mode = \"touch_only\"");
    assert!(app.session.policy().is_locked("pad_layout"));
    assert_eq!(app.session.policy().locked_value("pad_layout"), Some("off"));
}

#[test]
fn mouse_direct_turns_every_tap_heuristic_off_and_the_pad_with_them() {
    let mut app = controls("mode = \"mouse_direct\"");
    tick(&mut app);
    let settings = app.player_settings();
    assert_eq!(settings.pad_layout, PadLayout::Off);
    assert!(
        !settings.tap_assist
            && !settings.tap_to_walk
            && !settings.tap_to_interact
            && !settings.probe_taps
    );
    assert!(!app.tracker().shows_controls());
    let host = app.host();
    assert!(!host.tap_assist && !host.tap_to_walk && !host.tap_interact && !host.probe_taps);
}

#[test]
fn a_touch_is_a_raw_click_under_mouse_direct() {
    let mut app = controls("mode = \"mouse_direct\"");
    // The top row of the screen is the game's (no pad control covers it).
    app.on_touch(1, TouchPhase::Started, 1200.0, 0.0);
    // A finger resting on the game takes the left button once past `TOUCH_HOLD_DELAY` (8 ticks
    // at 60 Hz), as in Game.exe.
    for _ in 0..8 {
        tick(&mut app);
    }
    let mouse = app.host().input.mouse;
    assert!(mouse.left && !mouse.right, "a plain left click");
    assert_eq!(mouse.y, 0, "at the pixel under the finger");
    assert!(!app.host().input.action, "no Confirm press made for it");
    app.on_touch(1, TouchPhase::Ended, 1200.0, 0.0);
    // The lift may owe the click up to `TAP_CLICK_FRAMES` frames before the button is let go.
    for _ in 0..usize::from(wolf_host::TAP_CLICK_FRAMES) + 1 {
        tick(&mut app);
    }
    assert!(!app.host().input.mouse.left);
}

/// `manifest`'s app with a first-run settings file (none yet) read under its policy.
fn first_run(manifest: &str, name: &str) -> PlayerSettings {
    let dir = std::env::temp_dir().join(format!(
        "wolf-android-controls-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = packaged(manifest);
    app.set_settings(dir.join("settings.ini"), dir.join("Soundfonts"));
    let settings = app.player_settings().clone();
    let _ = std::fs::remove_dir_all(&dir);
    settings
}

#[test]
fn hybrid_and_gamepad_start_with_the_classic_pad_but_a_manifest_default_wins() {
    let hybrid = first_run("[controls]\nmode = \"hybrid\"\n", "hybrid");
    assert_eq!(hybrid.pad_layout, PadLayout::Classic);
    assert!(hybrid.tap_to_walk && hybrid.tap_to_interact);
    let gamepad = first_run("[controls]\nmode = \"gamepad\"\n", "gamepad");
    assert_eq!(gamepad.pad_layout, PadLayout::Classic);
    assert!(!gamepad.tap_to_walk && !gamepad.tap_to_interact);
    // Explicit [defaults] still win over the paradigm's.
    let explicit = first_run(
        "[controls]\nmode = \"gamepad\"\n[defaults]\ntap_to_walk = true\n",
        "explicit",
    );
    assert!(explicit.tap_to_walk);
}

#[test]
fn a_pack_without_controls_keeps_the_pad_and_taps_as_they_were() {
    let mut app = packaged("preset = \"commercial\"\n");
    tick(&mut app);
    assert_eq!(app.tracker().mode(), PadMode::Classic);
    assert!(app.host().tap_assist, "the touch screen's own default");
}

// `[platform.android.features] keep_screen_on`.

fn keep_screen_on_log(app: &mut MobileApp) -> std::rc::Rc<std::cell::RefCell<Vec<bool>>> {
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = log.clone();
    app.set_keep_screen_on(move |on| sink.borrow_mut().push(on));
    log
}

#[test]
fn a_game_keeps_the_screen_on_by_default() {
    let mut app = packaged("preset = \"commercial\"\n");
    let log = keep_screen_on_log(&mut app);
    assert_eq!(*log.borrow(), vec![true]);
    // Ticking again changes nothing, so the window is not asked again.
    tick(&mut app);
    tick(&mut app);
    assert_eq!(*log.borrow(), vec![true]);
}

#[test]
fn a_pack_can_let_the_screen_sleep() {
    let mut app = packaged("[platform.android.features]\nkeep_screen_on = false\n");
    let log = keep_screen_on_log(&mut app);
    assert_eq!(*log.borrow(), vec![false]);
    tick(&mut app);
    assert_eq!(*log.borrow(), vec![false]);
}

#[test]
fn a_new_policy_changes_the_flag_once() {
    let mut app = packaged("preset = \"commercial\"\n");
    let log = keep_screen_on_log(&mut app);
    app.set_policy(
        PackConfig::parse("[platform.android.features]\nkeep_screen_on = false\n")
            .resolve(TargetPlatform::Android),
    );
    assert_eq!(*log.borrow(), vec![true, false]);
}

#[test]
fn the_pack_touch_layout_reaches_the_pad() {
    let manifest =
        "[controls.touch_layout]\nbutton_arrangement = \"row\"\nbuttons_offset = [0.0, 0.05]\n";
    let packaged = packaged(manifest);
    let default = self::packaged("preset = \"commercial\"\n");
    let row = packaged.tracker().layout();
    let diamond = default.tracker().layout();
    assert_ne!(row.cancel, diamond.cancel);
    assert_eq!(row.confirm.y, row.dash.y, "a row has one height");
    assert!(row.confirm.y < diamond.confirm.y, "raised by the offset");
}
