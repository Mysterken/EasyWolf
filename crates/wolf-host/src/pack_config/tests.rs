use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use wolf_core::KeyRequirements;

use super::*;
use crate::settings::{FilterMode, HudMode, PadLayout, PlayerSettings};

const DESKTOP: TargetPlatform = TargetPlatform::Desktop;
const ANDROID: TargetPlatform = TargetPlatform::Android;
const WEB: TargetPlatform = TargetPlatform::Web;

/// The example of the specification, with every kind of table.
const EXAMPLE: &str = r#"
schema = 1
preset = "commercial" # "full" | "commercial" | "minimal" | "kiosk"

[ui]
settings_menu = true           # a comment
quick_bar = true
dev_hud = false
visible_settings = [
  "master_volume", # a comment inside the array
  "bgm_volume",
  "se_volume",
]

[defaults]
master_volume = 80
filter_mode = "nearest"

[locked]
developer_options = false
hud_mode = "off"

[platform.desktop.window]
fullscreen = false
window_scale = "auto"
resizable = true
allow_fullscreen_toggle = true

[platform.desktop.ui]
[platform.desktop.locked]
pad_layout = "off"
quick_bar = false

[platform.android.ui]
visible_settings = ["pad_layout", "pad_opacity", "master_volume"]
[platform.android.defaults]
pad_layout = "classic"
dpad_style = "dynamic_joystick"

[platform.web.defaults]
"#;

fn visible_keys(policy: &SettingsPolicy) -> BTreeSet<&'static str> {
    setting_keys()
        .filter(|key| policy.is_setting_visible(key))
        .collect()
}

fn set_of<const N: usize>(keys: [&'static str; N]) -> BTreeSet<&'static str> {
    keys.into_iter().collect()
}

#[test]
fn the_example_of_the_specification_is_read() {
    let config = PackConfig::parse(EXAMPLE);
    assert_eq!(config.preset, PackPreset::Commercial);
    assert_eq!(config.base.ui.settings_menu, Some(true));
    assert_eq!(config.base.ui.dev_hud, Some(false));
    assert_eq!(config.base.ui.show_update_check, None);
    assert_eq!(
        config.base.ui.visible_settings.as_deref(),
        Some(&["master_volume", "bgm_volume", "se_volume"].map(String::from)[..])
    );
    assert_eq!(config.base.defaults.get("master_volume"), Some("80"));
    assert_eq!(config.base.locked.get("developer_options"), Some("0"));
    assert_eq!(config.desktop.locked.get("pad_layout"), Some("off"));
    assert_eq!(
        config.android.defaults.get("dpad_style"),
        Some("dynamic_joystick")
    );
    assert!(config.web.defaults.is_empty());
    assert_eq!(config.window, DesktopWindowConfig::default());
}

#[test]
fn writing_and_reading_back_keeps_the_manifest() {
    let mut config = PackConfig::parse(EXAMPLE);
    config.window = DesktopWindowConfig {
        fullscreen: true,
        window_scale: WindowScale::Fixed(3),
        resizable: false,
        allow_fullscreen_toggle: false,
    };
    config.web.ui.hidden_settings = Some(vec!["odd \"name\"\\\n\u{1}ほげ".to_owned()]);
    // An empty list says something: nothing shows.
    config.android.ui.hidden_settings = Some(Vec::new());
    let text = config.to_toml();
    assert_eq!(PackConfig::parse(&text), config, "{text}");
    assert_eq!(PackConfig::parse(&text).to_toml(), text, "deterministic");
    for preset in PackPreset::ALL {
        let plain = PackConfig::from_preset(preset);
        assert_eq!(
            plain.to_toml(),
            format!("schema = 1\npreset = \"{}\"\n", preset.name())
        );
        assert_eq!(PackConfig::parse(&plain.to_toml()), plain);
    }
}

/// A value of every setting that is not its default.
const OTHER_VALUES: [(&str, &str); 45] = [
    ("pad_layout", "off"),
    ("dpad_style", "joystick"),
    ("pad_opacity", "0.75"),
    ("pad_scale", "1.25"),
    ("left_handed", "1"),
    ("button_layout", "confirm_right"),
    ("haptics", "0"),
    ("pad_confirm_cancel_swap", "1"),
    ("key_confirm", "157"),
    ("key_cancel", "158"),
    ("key_sub", "159"),
    ("tap_assist", "0"),
    ("tap_to_walk", "0"),
    ("tap_to_interact", "0"),
    ("long_press_ms", "900"),
    ("two_finger_cancel", "0"),
    ("tap_dash_mode", "auto_far"),
    ("quick_bar", "0"),
    ("probe_taps", "0"),
    ("swipe_step_mm", "12.5"),
    ("margin_taps", "0"),
    ("scale_mode", "stretch"),
    ("filter_mode", "crt"),
    ("hud_mode", "detailed"),
    ("hud_corner", "bottom_left"),
    ("extend_map", "1"),
    ("frame_interpolation", "0"),
    ("subpixel_scrolling", "0"),
    ("camera_smoothing", "smooth"),
    ("ui_scale", "1.20"),
    ("theme_mode", "light"),
    ("menu_language", "ja"),
    ("portrait_position", "center"),
    ("vsync_mode", "mailbox"),
    ("master_volume", "10"),
    ("bgm_volume", "20"),
    ("se_volume", "30"),
    ("ui_sounds", "0"),
    ("soundfont", "file:my.sf2"),
    ("developer_options", "1"),
    ("no_clip", "1"),
    ("fast_forward_speed", "7"),
    ("show_collision", "1"),
    ("show_event_ids", "1"),
    ("auto_check_updates", "0"),
];

#[test]
fn every_setting_round_trips_and_reaches_the_settings() {
    let mut config = PackConfig::from_preset(PackPreset::Full);
    for (key, value) in OTHER_VALUES {
        assert!(config.base.locked.set(key, value), "{key}={value}");
        assert_eq!(config.base.locked.get(key), Some(value), "{key}");
    }
    assert_eq!(setting_keys().count(), OTHER_VALUES.len());
    assert_eq!(PackConfig::parse(&config.to_toml()), config);
    let settings = config.resolve(DESKTOP).resolve_settings(None);
    let text = settings.to_text();
    for (key, value) in OTHER_VALUES {
        assert!(
            text.lines().any(|line| line == format!("{key}={value}")),
            "{key}={value} is not in\n{text}"
        );
    }
}

#[test]
fn every_key_of_the_settings_file_is_known_to_the_manifest() {
    let known: BTreeSet<&str> = setting_keys().collect();
    // Off, so that the file writes it.
    let settings = PlayerSettings {
        auto_check_updates: false,
        ..PlayerSettings::default()
    };
    for line in settings.to_text().lines().filter(|l| !l.starts_with('#')) {
        let (key, _) = line.split_once('=').unwrap();
        assert!(known.contains(key), "{key} is missing from the manifest");
    }
}

#[test]
fn values_are_read_in_toml_and_in_settings_file_spellings() {
    let config = PackConfig::parse(
        "[defaults]\n\
         haptics = \"0\"\n\
         left_handed = 1\n\
         master_volume = 79.6\n\
         bgm_volume = 1_000\n\
         se_volume = -5\n\
         pad_opacity = 1\n\
         filter_mode = 'linear'\n\
         pad_layout = off\n\
         dpad_style = \"8way\"\n",
    );
    let values: Vec<_> = config.base.defaults.iter().collect();
    assert_eq!(
        values,
        [
            ("bgm_volume", "100"),
            ("dpad_style", "octagon_8way"),
            ("filter_mode", "linear"),
            ("haptics", "0"),
            ("left_handed", "1"),
            ("master_volume", "80"),
            ("pad_layout", "off"),
            ("pad_opacity", "1.00"),
            ("se_volume", "0"),
        ]
    );
}

#[test]
fn unknown_and_senseless_input_is_ignored() {
    let text = "\u{feff}schema = 9\r\n\
        preset = \"deluxe\"\r\n\
        new_key = { a = [1, [2]], b = 1979-05-27 }\r\n\
        about = \"\"\"\r\n[locked]\r\nno_clip = true\r\n\"\"\"\r\n\
        [future.table]\r\n\
        master_volume = 1\r\n\
        [platform.switch.locked]\r\n\
        master_volume = 2\r\n\
        [[ui]]\r\n\
        settings_menu = false\r\n\
        [locked]\r\n\
        warp_speed = true\r\n\
        hud_mode = \"huge\"\r\n\
        key_confirm = 7\r\n\
        master_volume = \"loud\"\r\n\
        pad_scale = nan\r\n\
        soundfont = \"file:../escape\"\r\n\
        no_clip = true garbage\r\n\
        show_collision = \"maybe\"\r\n\
        = 3\r\n\
        bgm_volume = 5\r\n";
    let config = PackConfig::parse(text);
    let mut expected = PackConfig::from_preset(PackPreset::Commercial);
    assert!(expected.base.locked.set("bgm_volume", "5"));
    assert_eq!(config, expected);
}

#[test]
fn the_keys_under_a_broken_header_do_not_land_in_the_table_before_it() {
    let config = PackConfig::parse(
        "[defaults]\nmaster_volume = 1\n[platform.android.locked\nbgm_volume = 2\n\
         [locked]\nse_volume = 3\n",
    );
    assert_eq!(config.base.defaults.iter().count(), 1);
    assert_eq!(config.base.locked.get("se_volume"), Some("3"));
    assert!(config.android.locked.is_empty());
}

#[test]
fn an_unclosed_array_does_not_swallow_the_tables_after_it() {
    let config =
        PackConfig::parse("[ui]\nvisible_settings = [\n  \"se_volume\",\n[locked]\nno_clip = 1\n");
    assert_eq!(config.base.ui.visible_settings, None);
    assert_eq!(config.base.locked.get("no_clip"), Some("1"));
    // Nesting without end is cut off.
    let deep = format!("a = {}\npreset = \"kiosk\"\n", "[".repeat(100_000));
    assert_eq!(PackConfig::parse(&deep).preset, PackPreset::Kiosk);
}

#[test]
fn dotted_keys_and_inline_tables_say_the_same_as_tables() {
    let dotted = PackConfig::parse(
        "ui.dev_hud = true\n\
         locked = { se_volume = 3 }\n\
         [platform]\n\
         desktop.window.fullscreen = true\n\
         \"android\".defaults = { \"bgm_volume\" = 4 }\n",
    );
    let tables = PackConfig::parse(
        "[ui]\ndev_hud = true\n[locked]\nse_volume = 3\n\
         [platform.desktop.window]\nfullscreen = true\n\
         [platform.android.defaults]\nbgm_volume = 4\n",
    );
    assert_eq!(dotted, tables);
    assert!(dotted.window.fullscreen);
}

#[test]
fn a_manifest_without_a_preset_is_commercial_and_no_manifest_is_full() {
    assert_eq!(PackConfig::parse("").preset, PackPreset::Commercial);
    assert_eq!(PackConfig::default().preset, PackPreset::Full);
    assert_eq!(PackPreset::from_name(" KIOSK "), Some(PackPreset::Kiosk));
    assert_eq!(PackPreset::from_name("none"), None);
}

#[test]
fn the_window_scale_is_clamped() {
    let scale = |text: &str| {
        PackConfig::parse(&format!(
            "[platform.desktop.window]\nwindow_scale = {text}\n"
        ))
        .window
        .window_scale
    };
    assert_eq!(scale("2"), WindowScale::Fixed(2));
    assert_eq!(scale("\"3\""), WindowScale::Fixed(3));
    assert_eq!(scale("0"), WindowScale::Fixed(1));
    assert_eq!(scale("-2"), WindowScale::Fixed(1));
    assert_eq!(scale("99"), WindowScale::Fixed(4));
    assert_eq!(scale("\"AUTO\""), WindowScale::Auto);
    assert_eq!(scale("\"big\""), WindowScale::Auto);
    assert_eq!(WindowScale::fixed(9), WindowScale::Fixed(4));
    assert_eq!(WindowScale::Fixed(9).factor(), Some(4));
    assert_eq!(WindowScale::Auto.factor(), None);
}

#[test]
fn an_unpackaged_game_is_as_before() {
    let ini = "master_volume=40\nhud_mode=detailed\nno_clip=1\nfuture=1\nfavorite=a\n";
    for platform in TargetPlatform::ALL {
        let policy = SettingsPolicy::unpackaged(platform);
        assert_eq!(policy.preset(), PackPreset::Full);
        assert_eq!(policy.platform(), platform);
        assert!(policy.settings_menu_enabled() && policy.quick_bar_enabled());
        assert!(policy.dev_hud_enabled() && policy.show_return_to_library());
        assert!(policy.show_update_check() && policy.show_soundfont_picker());
        assert_eq!(policy.window(), DesktopWindowConfig::default());
        assert_eq!(policy.defaults(), PlayerSettings::default());
        assert_eq!(policy.resolve_settings(None), PlayerSettings::default());
        assert_eq!(
            policy.resolve_settings(Some(ini)),
            PlayerSettings::parse(ini)
        );
        // The computers draw no buttons on the screen, so they have no layout of them to choose.
        assert!(setting_keys().all(|key| policy.is_setting_visible(key)
            != (key == "button_layout" && platform == TargetPlatform::Desktop)));
        // A row that is no saved setting shows too.
        assert!(policy.is_setting_visible("fast_forward_latch"));
    }
}

/// The developer settings a player may have saved in an earlier build.
const DEVELOPER_INI: &str = "developer_options=1\nno_clip=1\nshow_collision=1\n\
    show_event_ids=1\nhud_mode=detailed\nauto_check_updates=0\nquick_bar=1\n";

#[test]
fn the_closed_presets_lock_the_developer_settings_whatever_was_saved() {
    for preset in [
        PackPreset::Commercial,
        PackPreset::Minimal,
        PackPreset::Kiosk,
    ] {
        for platform in TargetPlatform::ALL {
            let policy = PackConfig::from_preset(preset).resolve(platform);
            let settings = policy.resolve_settings(Some(DEVELOPER_INI));
            let case = format!("{preset:?} {platform:?}");
            assert!(!settings.developer_options && !settings.no_clip, "{case}");
            assert!(
                !settings.show_collision && !settings.show_event_ids,
                "{case}"
            );
            assert_eq!(settings.hud_mode, HudMode::Off, "{case}");
            assert!(!settings.auto_check_updates, "{case}");
            assert!(!policy.dev_hud_enabled(), "{case}");
            assert!(!policy.show_return_to_library(), "{case}");
            assert!(!policy.show_update_check(), "{case}");
            assert!(!policy.show_soundfont_picker(), "{case}");
            let bar = platform != DESKTOP && preset != PackPreset::Kiosk;
            assert_eq!(policy.quick_bar_enabled(), bar, "{case}");
            assert_eq!(settings.quick_bar, bar, "{case}");
        }
    }
}

#[test]
fn the_button_layout_row_is_only_where_buttons_are_drawn_on_the_screen() {
    let manifest = "preset = \"full\"\n[ui]\nvisible_settings = [\"button_layout\"]\n";
    for (platform, shown) in [(DESKTOP, false), (ANDROID, true), (WEB, true)] {
        let full = PackConfig::from_preset(PackPreset::Full).resolve(platform);
        assert_eq!(
            full.is_setting_visible("button_layout"),
            shown,
            "{platform:?}"
        );
        let listed = PackConfig::parse(manifest).resolve(platform);
        assert_eq!(
            listed.is_setting_visible("button_layout"),
            shown,
            "{platform:?}"
        );
    }
}

#[test]
fn each_preset_shows_its_own_settings() {
    let shown = |preset, platform| visible_keys(&PackConfig::from_preset(preset).resolve(platform));
    assert_eq!(
        shown(PackPreset::Commercial, DESKTOP),
        set_of([
            "key_confirm",
            "key_cancel",
            "key_sub",
            "pad_confirm_cancel_swap",
            "scale_mode",
            "filter_mode",
            "frame_interpolation",
            "subpixel_scrolling",
            "camera_smoothing",
            "vsync_mode",
            "master_volume",
            "bgm_volume",
            "se_volume",
        ])
    );
    let touch = set_of([
        "pad_layout",
        "dpad_style",
        "pad_opacity",
        "pad_scale",
        "left_handed",
        "button_layout",
        "haptics",
        "tap_to_walk",
        "tap_to_interact",
        "scale_mode",
        "filter_mode",
        "frame_interpolation",
        "subpixel_scrolling",
        "camera_smoothing",
        "master_volume",
        "bgm_volume",
        "se_volume",
    ]);
    assert_eq!(shown(PackPreset::Commercial, ANDROID), touch);
    assert_eq!(shown(PackPreset::Commercial, WEB), touch);
    assert_eq!(
        shown(PackPreset::Minimal, DESKTOP),
        set_of([
            "master_volume",
            "bgm_volume",
            "se_volume",
            "scale_mode",
            "filter_mode",
        ])
    );
    let minimal_touch = set_of(["pad_layout", "master_volume", "bgm_volume", "se_volume"]);
    assert_eq!(shown(PackPreset::Minimal, ANDROID), minimal_touch);
    assert_eq!(shown(PackPreset::Minimal, WEB), minimal_touch);
    for platform in TargetPlatform::ALL {
        assert!(shown(PackPreset::Kiosk, platform).is_empty());
        assert!(
            !PackConfig::from_preset(PackPreset::Kiosk)
                .resolve(platform)
                .settings_menu_enabled()
        );
    }
}

#[test]
fn platform_tables_override_the_base() {
    let config = PackConfig::parse(EXAMPLE);
    let desktop = config.resolve(DESKTOP);
    let android = config.resolve(ANDROID);
    let web = config.resolve(WEB);
    // The base's list stands where a platform has none of its own.
    let sound = set_of(["master_volume", "bgm_volume", "se_volume"]);
    assert_eq!(visible_keys(&desktop), sound);
    assert_eq!(visible_keys(&web), sound);
    assert_eq!(
        visible_keys(&android),
        set_of(["pad_layout", "pad_opacity", "master_volume"])
    );
    assert_eq!(desktop.resolve_settings(None).pad_layout, PadLayout::Off);
    assert_eq!(
        android.resolve_settings(None).pad_layout,
        PadLayout::Classic
    );
    // `[ui] quick_bar = true` turns it on; the desktop lock turns it off again.
    assert!(!desktop.quick_bar_enabled());
    assert!(android.quick_bar_enabled() && web.quick_bar_enabled());
}

#[test]
fn platform_switches_defaults_and_locks_override_the_base_ones() {
    let config = PackConfig::parse(
        "preset = \"full\"\n\
         [ui]\nsettings_menu = false\ndev_hud = false\n\
         [defaults]\nmaster_volume = 10\nbgm_volume = 20\n\
         [locked]\nse_volume = 30\n\
         [platform.web.ui]\nsettings_menu = true\n\
         [platform.web.defaults]\nmaster_volume = 11\n\
         [platform.web.locked]\nse_volume = 31\n",
    );
    let web = config.resolve(WEB);
    let settings = web.resolve_settings(None);
    assert_eq!(
        (
            settings.master_volume,
            settings.bgm_volume,
            settings.se_volume
        ),
        (11, 20, 31)
    );
    assert!(web.settings_menu_enabled() && !web.dev_hud_enabled());
    let desktop = config.resolve(DESKTOP);
    assert_eq!(desktop.resolve_settings(None).se_volume, 30);
    assert!(!desktop.settings_menu_enabled());
    assert!(visible_keys(&desktop).is_empty());
}

#[test]
fn the_four_layers_apply_in_order() {
    let config = PackConfig::parse(
        "[defaults]\nmaster_volume = 80\nbgm_volume = 70\nfilter_mode = \"linear\"\n\
         [locked]\nse_volume = 60\n",
    );
    let policy = config.resolve(DESKTOP);
    let new_player = policy.resolve_settings(None);
    assert_eq!(new_player.master_volume, 80, "the pack's over the engine's");
    assert_eq!(new_player.filter_mode, FilterMode::Linear);
    assert_eq!(new_player.long_press_ms, 500, "the engine's");
    // The player's file over the pack's; a senseless value keeps the pack's; the lock over all.
    let saved = policy.resolve_settings(Some(
        "master_volume=5\nbgm_volume=loud\nse_volume=1\nlong_press_ms=700\nfavorite=a\n",
    ));
    assert_eq!(
        (saved.master_volume, saved.bgm_volume, saved.se_volume),
        (5, 70, 60)
    );
    assert_eq!(saved.long_press_ms, 700);
    assert_eq!(saved.favorites, ["a"]);
    // The defaults hold no lock, and applying locks keeps what is not locked.
    assert_eq!(policy.defaults().se_volume, 100);
    let mut edited = saved.clone();
    edited.se_volume = 2;
    edited.master_volume = 3;
    policy.apply_locks(&mut edited);
    assert_eq!((edited.master_volume, edited.se_volume), (3, 60));
    assert_eq!(edited.favorites, ["a"]);
}

#[test]
fn a_default_or_a_switch_opts_out_of_a_preset_lock() {
    let policy = PackConfig::parse(
        "[ui]\ndev_hud = true\nshow_update_check = true\n[platform.desktop.defaults]\nno_clip = true\n",
    )
    .resolve(DESKTOP);
    let settings = policy.resolve_settings(Some("hud_mode=minimal\n"));
    assert!(settings.no_clip, "the default is the player's start");
    assert!(!policy.resolve_settings(Some("no_clip=0\n")).no_clip);
    assert_eq!(settings.hud_mode, HudMode::Minimal);
    assert!(settings.auto_check_updates && !policy.is_locked("auto_check_updates"));
    assert!(policy.is_locked("developer_options"));
    // Shown only when the list has it: the preset's does not hold the developer settings.
    assert!(!policy.is_setting_visible("no_clip"));
    assert!(!policy.is_setting_visible("auto_check_updates"));

    // A lock of the manifest's own beats its own default.
    let locked = PackConfig::parse("[defaults]\nno_clip = true\n[locked]\nno_clip = false\n")
        .resolve(DESKTOP);
    assert!(!locked.resolve_settings(Some("no_clip=1\n")).no_clip);
}

#[test]
fn visibility_follows_the_lists_and_never_shows_what_is_locked_or_gone() {
    let allow = PackConfig::parse(
        "[ui]\nvisible_settings = [\"no_clip\", \"hud_mode\", \"hud_corner\", \"soundfont\", \
         \"auto_check_updates\", \"quick_bar\", \"se_volume\", \"bgm_volume\", \"nonsense\"]\n\
         hidden_settings = [\"se_volume\"]\n\
         [locked]\nbgm_volume = 1\n",
    )
    .resolve(DESKTOP);
    // `hidden_settings` is ignored beside an allowlist; the rest is locked or has no chrome.
    assert_eq!(visible_keys(&allow), set_of(["se_volume"]));
    assert!(!allow.is_setting_visible("nonsense_too"));

    let deny = PackConfig::parse(
        "preset = \"minimal\"\n[ui]\nhidden_settings = [\"se_volume\", \"scale_mode\"]\n\
         [platform.web.ui]\nhidden_settings = [\"master_volume\"]\n",
    );
    assert_eq!(
        visible_keys(&deny.resolve(DESKTOP)),
        set_of(["master_volume", "bgm_volume", "filter_mode"])
    );
    assert_eq!(
        visible_keys(&deny.resolve(WEB)),
        set_of(["pad_layout", "bgm_volume", "se_volume"])
    );

    let full = PackConfig::parse("preset = \"full\"\n[ui]\nhidden_settings = [\"extend_map\"]\n")
        .resolve(DESKTOP);
    assert!(!full.is_setting_visible("extend_map"));
    assert!(full.is_setting_visible("ui_scale"));

    let empty = PackConfig::parse("preset = \"full\"\n[ui]\nvisible_settings = []\n");
    assert!(visible_keys(&empty.resolve(DESKTOP)).is_empty());
}

#[test]
fn chrome_that_is_off_forces_and_hides_its_settings() {
    let policy = PackConfig::parse(
        "preset = \"full\"\n[ui]\ndev_hud = false\nquick_bar = false\n\
         show_soundfont_picker = false\nshow_update_check = false\n\
         [locked]\nhud_mode = \"detailed\"\nquick_bar = true\n",
    )
    .resolve(DESKTOP);
    let settings = policy.resolve_settings(Some("hud_mode=minimal\nquick_bar=1\n"));
    assert_eq!(settings.hud_mode, HudMode::Off);
    assert!(!settings.quick_bar && !policy.quick_bar_enabled());
    assert_eq!(policy.locked_value("hud_mode"), Some("off"));
    assert_eq!(policy.locked_value("quick_bar"), Some("0"));
    for key in [
        "hud_mode",
        "hud_corner",
        "quick_bar",
        "soundfont",
        "auto_check_updates",
    ] {
        assert!(!policy.is_setting_visible(key), "{key}");
    }
}

#[test]
fn the_window_is_the_desktops_alone() {
    let config = PackConfig::parse("[platform.desktop.window]\nfullscreen = true\n");
    assert!(config.resolve(DESKTOP).window().fullscreen);
    assert!(!config.resolve(ANDROID).window().fullscreen);
    assert!(!config.resolve(WEB).window().fullscreen);
}

#[test]
fn a_sound_manifest_has_no_warning() {
    for preset in PackPreset::ALL {
        assert_eq!(PackConfig::from_preset(preset).validate(None), []);
    }
    assert_eq!(PackConfig::parse(EXAMPLE).validate(None), []);
}

#[test]
fn a_touch_softlock_is_warned_about_unless_the_game_is_mouse_only() {
    let config =
        PackConfig::parse("[platform.android.locked]\npad_layout = \"off\"\ntap_to_walk = false\n");
    let reads = |confirm, mouse, keyboard| KeyRequirements {
        confirm,
        mouse,
        keyboard,
        ..KeyRequirements::NONE
    };
    for found in [
        None,
        Some(KeyRequirements::NONE),
        Some(reads(true, false, false)),
        Some(reads(false, true, true)),
    ] {
        assert_eq!(
            config.validate(found),
            [PackWarning::TouchSoftlock],
            "{found:?}"
        );
    }
    assert_eq!(config.validate(Some(reads(false, true, false))), []);
    // Tap-to-walk that starts off by default counts too; either way out clears the warning.
    let by_default = PackConfig::parse(
        "[defaults]\ntap_to_walk = false\n[platform.android.locked]\npad_layout = \"off\"\n",
    );
    assert_eq!(by_default.validate(None), [PackWarning::TouchSoftlock]);
    for sound in [
        "[platform.android.locked]\npad_layout = \"off\"\n",
        "[platform.android.defaults]\npad_layout = \"off\"\ntap_to_walk = false\n",
        "[platform.desktop.locked]\npad_layout = \"off\"\ntap_to_walk = false\n",
    ] {
        assert_eq!(PackConfig::parse(sound).validate(None), [], "{sound}");
    }
}

#[test]
fn a_list_without_a_menu_and_a_hud_without_dev_hud_are_warned_about() {
    let config = PackConfig::parse(
        "preset = \"kiosk\"\n[platform.web.ui]\nvisible_settings = [\"se_volume\"]\n\
         [platform.desktop.locked]\nhud_mode = \"minimal\"\n",
    );
    let warnings = config.validate(None);
    assert_eq!(
        warnings,
        [
            PackWarning::HudModeForcedOff {
                platform: DESKTOP,
                hud_mode: "minimal".to_owned()
            },
            PackWarning::VisibleSettingsIgnored { platform: WEB },
        ]
    );
    assert_eq!(warnings[0].platform(), DESKTOP);
    let said: Vec<String> = warnings.iter().map(ToString::to_string).collect();
    assert!(
        said[0].starts_with("desktop: dev_hud is off"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("minimal"), "{}", said[0]);
    assert!(
        said[1].starts_with("web: settings_menu is off"),
        "{}",
        said[1]
    );
    let with_hud = PackConfig::parse("[ui]\ndev_hud = true\n[locked]\nhud_mode = \"minimal\"\n");
    assert_eq!(with_hud.validate(None), []);
}
