use super::*;
use pretty_assertions::assert_eq;
use wolf_host::pack_config::{AndroidOrientation, ControlMode, WindowScale};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "easywolf-export-profile-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every combination of the groups.
fn every_shown() -> impl Iterator<Item = ShownSettings> {
    (0..16u8).map(|bits| ShownSettings {
        volumes: bits & 1 != 0,
        controls: bits & 2 != 0,
        display: bits & 4 != 0,
        keys: bits & 8 != 0,
    })
}

/// A spread of profiles: every preset, switch, window and group combination worth telling apart.
fn profiles() -> Vec<ExportProfile> {
    let windows = [
        (false, WindowScale::Auto, true),
        (true, WindowScale::fixed(2), false),
        (false, WindowScale::fixed(4), true),
    ];
    // The controls cycle beside the rest, so every value is met with every preset.
    let modes = [None]
        .into_iter()
        .chain(ControlMode::ALL.map(Some))
        .collect::<Vec<_>>();
    let accents = ["", "#e11d48", "#08090c"];
    let ids = ["", "com.studio.game", "org.a.b_c1"];
    let mut out = Vec::new();
    for preset in PackPreset::ALL {
        for switches in 0..8u8 {
            for (at, shown) in every_shown().enumerate() {
                let (fullscreen, window_scale, resizable) = windows[at % windows.len()];
                out.push(ExportProfile {
                    preset,
                    settings_menu: switches & 1 != 0,
                    quick_bar: switches & 2 != 0,
                    dev_hud: switches & 4 != 0,
                    fullscreen,
                    window_scale,
                    resizable,
                    shown,
                    control_mode: modes[(at + usize::from(switches)) % modes.len()],
                    wasd_movement: (at + usize::from(switches)) % 3 == 0,
                    pad_buttons: PadButtonLayout::ALL
                        [(at + usize::from(switches)) % PadButtonLayout::ALL.len()],
                    accent_color: accents[at % accents.len()].to_owned(),
                    embed_config: false,
                    include_saves: false,
                    package_id: ids[(at + usize::from(switches)) % ids.len()].to_owned(),
                    orientation: AndroidOrientation::ALL
                        [(at + usize::from(switches)) % AndroidOrientation::ALL.len()],
                    internet: (at + usize::from(switches)) % 2 == 0,
                    vibrate: (at / 2 + usize::from(switches)) % 3 != 0,
                    mute_on_unfocus: (at + usize::from(switches)) % 5 < 2,
                });
            }
        }
    }
    out
}

/// A manifest with every part of `[controls]`, the base's and a platform's.
const CONTROLS_MANIFEST: &str = "preset = \"commercial\"\n[controls]\nmode = \"hybrid\"\n\
     wasd_movement = true\npad_buttons = \"three\"\nquick_bar_keys = [\"ctrl\", \"Q\"]\n\
     quick_bar_fast_forward = false\n[controls.labels]\nconfirm = \"Interact\"\n\
     [controls.keys]\nE = \"confirm\"\nTab = \"M\"\n[platform.android.controls]\n\
     mode = \"touch_only\"\npad_buttons = \"two\"\n";

/// A manifest with every part of Phase 3: the sheet's fields and the ones it leaves alone.
const PHASE_THREE_MANIFEST: &str = "preset = \"commercial\"\n[branding]\n\
     accent_color = \"#E11D48\"\nwindow_title = \"Dark Pixel RPG\"\nsave_folder = \"DarkPixel\"\n\
     package_id = \"com.studio.game\"\nversion = \"1.2.0\"\nversion_code = 7\n\
     show_engine_credit = false\n[[branding.links]]\nlabel = \"Site\"\n\
     url = \"https://example.com\"\n[platform.android.features]\ninternet = true\n\
     vibrate = false\nkeep_screen_on = false\norientation = \"portrait\"\n\
     [runtime]\nmute_on_unfocus = false\npause_on_unfocus = true\nconfirm_on_exit = true\n";

/// Manifests a creator may have written, the sheet's bases.
fn bases() -> Vec<PackConfig> {
    [
        "",
        "preset = \"full\"\n",
        "preset = \"kiosk\"\n[ui]\nsettings_menu = true\n",
        "preset = \"commercial\"\n[ui]\nquick_bar = true\nshow_update_check = true\n\
         visible_settings = [\"master_volume\", \"ui_scale\"]\n[defaults]\nmaster_volume = 80\n\
         [platform.desktop.window]\nwindow_scale = 4\nallow_fullscreen_toggle = false\n\
         [platform.android.defaults]\npad_layout = \"classic\"\n",
        "preset = \"full\"\n[ui]\nhidden_settings = [\"extend_map\", \"key_sub\"]\n",
        "preset = \"minimal\"\n[locked]\nno_clip = false\n",
        CONTROLS_MANIFEST,
        "[controls]\nwasd_movement = false\npad_buttons = \"auto\"\n",
        PHASE_THREE_MANIFEST,
    ]
    .iter()
    .map(|text| PackConfig::parse(text))
    .collect()
}

#[test]
fn the_profile_of_a_preset_is_what_that_preset_has() {
    let full = profile_of(&PackConfig::default());
    assert_eq!(full, ExportProfile::default());
    let commercial = profile_of(&PackConfig::from_preset(PackPreset::Commercial));
    assert_eq!(
        (
            commercial.settings_menu,
            commercial.quick_bar,
            commercial.dev_hud
        ),
        (true, true, false)
    );
    assert_eq!(commercial.shown, ShownSettings::ALL);
    let minimal = profile_of(&PackConfig::from_preset(PackPreset::Minimal));
    assert_eq!(
        minimal.shown,
        ShownSettings {
            volumes: true,
            controls: true,
            display: true,
            keys: false,
        }
    );
    let kiosk = profile_of(&PackConfig::from_preset(PackPreset::Kiosk));
    assert_eq!(
        (kiosk.settings_menu, kiosk.quick_bar, kiosk.dev_hud),
        (false, false, false)
    );
    assert_eq!(kiosk.shown, ShownSettings::NONE);
}

#[test]
fn an_untouched_preset_is_the_manifest_of_the_command_lines_preset() {
    for preset in PackPreset::ALL {
        // Picked in the sheet of a game with no manifest...
        let (sheet, _, _) = ProfileSheet::open(None, None, &PackCommand::default());
        let picked = with_preset(sheet.profile(), preset);
        let gui = sheet.manifest(&picked);
        // ... or given as `--preset` and left alone.
        let command = PackCommand {
            preset: Some(preset),
            ..PackCommand::default()
        };
        let (cli_sheet, _, failed) = ProfileSheet::open(None, None, &command);
        assert!(!failed);
        let cli = PackConfig::from_preset(preset);
        assert_eq!(cli_sheet.manifest(&cli_sheet.profile()), Some(cli.clone()));
        if preset == PackPreset::Full {
            assert_eq!(gui, None, "a full profile of a game with none adds none");
        } else {
            assert_eq!(gui.map(|config| config.to_toml()), Some(cli.to_toml()));
        }
    }
}

#[test]
fn every_profile_comes_back_from_its_manifest() {
    for base in bases() {
        for profile in profiles() {
            let config = config_of(&base, &profile);
            assert_eq!(profile_of(&config), profile, "over {base:?}");
            // And from the text written.
            let reread = PackConfig::parse(&config.to_toml());
            assert_eq!(profile_of(&reread), profile);
        }
    }
}

#[test]
fn an_untouched_profile_keeps_its_manifest_as_it_was() {
    for base in bases() {
        assert_eq!(config_of(&base, &profile_of(&base)), base);
    }
}

#[test]
fn the_sheet_writes_only_what_differs_from_the_preset() {
    let base = PackConfig::from_preset(PackPreset::Commercial);
    let profile = ExportProfile {
        dev_hud: true,
        fullscreen: true,
        window_scale: WindowScale::fixed(3),
        resizable: false,
        shown: ShownSettings {
            volumes: true,
            controls: false,
            display: false,
            keys: true,
        },
        ..profile_of(&base)
    };
    assert_eq!(
        config_of(&base, &profile).to_toml(),
        "schema = 1\npreset = \"commercial\"\n\n[ui]\ndev_hud = true\n\
         visible_settings = [\"master_volume\", \"bgm_volume\", \"se_volume\", \"key_confirm\", \
         \"key_cancel\", \"key_sub\", \"pad_confirm_cancel_swap\"]\n\n\
         [platform.desktop.window]\nfullscreen = true\nwindow_scale = 3\nresizable = false\n\
         allow_fullscreen_toggle = true\n"
    );
    // Under `full` a group switched off is hidden, and every other setting still shows.
    let full = ExportProfile {
        shown: ShownSettings {
            keys: false,
            ..ShownSettings::ALL
        },
        ..ExportProfile::default()
    };
    let config = config_of(&PackConfig::default(), &full);
    assert_eq!(config.base.ui.visible_settings, None);
    assert_eq!(
        config.base.ui.hidden_settings,
        Some(KEYBINDINGS.iter().map(|&key| key.to_owned()).collect())
    );
    let policy = config.resolve(TargetPlatform::Desktop);
    assert!(policy.is_setting_visible("theme_mode") && !policy.is_setting_visible("key_cancel"));
}

#[test]
fn a_setting_of_no_group_stays_listed_when_the_groups_change() {
    let base = PackConfig::parse(
        "preset = \"minimal\"\n[ui]\nvisible_settings = [\"ui_scale\", \"master_volume\"]\n",
    );
    let profile = ExportProfile {
        shown: ShownSettings {
            display: true,
            ..ShownSettings::NONE
        },
        ..profile_of(&base)
    };
    assert_eq!(
        config_of(&base, &profile).base.ui.visible_settings,
        Some(
            [
                "ui_scale",
                "scale_mode",
                "filter_mode",
                "vsync_mode",
                "frame_interpolation",
                "subpixel_scrolling",
                "camera_smoothing",
            ]
            .map(str::to_owned)
            .to_vec()
        )
    );
}

#[test]
fn picking_a_preset_resets_its_switches_and_keeps_the_window() {
    let profile = ExportProfile {
        preset: PackPreset::Kiosk,
        settings_menu: true,
        fullscreen: true,
        window_scale: WindowScale::fixed(2),
        resizable: false,
        shown: ShownSettings::NONE,
        ..ExportProfile::default()
    };
    let picked = with_preset(profile, PackPreset::Commercial);
    assert_eq!(
        picked,
        ExportProfile {
            preset: PackPreset::Commercial,
            dev_hud: false,
            fullscreen: true,
            window_scale: WindowScale::fixed(2),
            resizable: false,
            // The commercial preset has no Internet permission and mutes out of focus.
            internet: false,
            mute_on_unfocus: true,
            ..ExportProfile::default()
        }
    );
    // Back to `full` over a manifest that hid settings: the lists go, the preset's own stays.
    let base = PackConfig::parse("preset = \"full\"\n[ui]\nhidden_settings = [\"key_sub\"]\n");
    let to_minimal = config_of(&base, &with_preset(profile_of(&base), PackPreset::Minimal));
    assert_eq!(to_minimal, PackConfig::from_preset(PackPreset::Minimal));
}

#[test]
fn saving_writes_the_games_manifest_and_reopening_reads_it_back() {
    let dir = scratch("save");
    let (mut sheet, status, failed) =
        ProfileSheet::open(None, Some(dir.clone()), &PackCommand::default());
    assert_eq!((status.as_str(), failed), ("No easywolf.toml yet.", false));
    let profile = ExportProfile {
        preset: PackPreset::Minimal,
        quick_bar: false,
        fullscreen: true,
        window_scale: WindowScale::fixed(1),
        shown: ShownSettings {
            volumes: true,
            ..ShownSettings::NONE
        },
        ..ExportProfile::default()
    };
    let path = sheet.save(&profile).unwrap();
    assert_eq!(path, dir.join(PACK_CONFIG_FILE));
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        PackConfig::parse(&text),
        config_of(&PackConfig::default(), &profile)
    );
    // The builds get what was saved, and so does a sheet opened on the file.
    assert_eq!(sheet.manifest(&profile), Some(PackConfig::parse(&text)));
    let (reopened, status, failed) =
        ProfileSheet::open(Some(&text), Some(dir.clone()), &PackCommand::default());
    assert_eq!(
        (status.as_str(), failed),
        ("From the game's easywolf.toml.", false)
    );
    assert_eq!(reopened.profile(), profile);
    // Saved again untouched, the file does not change.
    let mut again = reopened;
    again.save(&profile).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_archive_or_an_unwritable_folder_says_why_it_cannot_save() {
    let (mut archive, _, _) = ProfileSheet::open(None, None, &PackCommand::default());
    let error = archive.save(&ExportProfile::default()).unwrap_err();
    assert!(error.contains("archive"), "{error}");
    let dir = scratch("unwritable").join("missing");
    let (mut gone, _, _) = ProfileSheet::open(None, Some(dir), &PackCommand::default());
    let error = gone.save(&ExportProfile::default()).unwrap_err();
    assert!(error.starts_with("Cannot save"), "{error}");
}

#[test]
fn the_config_flag_is_the_sheets_base_and_a_missing_one_is_a_failure() {
    let dir = scratch("config-flag");
    let other = dir.join("other.toml");
    std::fs::write(&other, "preset = \"kiosk\"\n").unwrap();
    let command = PackCommand {
        config: Some(other.clone()),
        preset: Some(PackPreset::Minimal),
        ..PackCommand::default()
    };
    // The game's own file is not read when `--config` names another.
    let (sheet, status, failed) = ProfileSheet::open(Some("preset = \"full\"\n"), None, &command);
    assert!(!failed, "{status}");
    assert_eq!(sheet.profile().preset, PackPreset::Minimal);
    let missing = PackCommand {
        config: Some(dir.join("absent.toml")),
        ..PackCommand::default()
    };
    let (sheet, status, failed) = ProfileSheet::open(None, None, &missing);
    assert!(failed && status.contains("absent.toml"), "{status}");
    assert_eq!(sheet.manifest(&sheet.profile()), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_controls_of_a_manifest_show_in_the_sheet() {
    let profile = profile_of(&PackConfig::parse(CONTROLS_MANIFEST));
    assert_eq!(profile.control_mode, Some(ControlMode::Hybrid));
    assert!(profile.wasd_movement);
    assert_eq!(profile.pad_buttons, PadButtonLayout::Three);
    // A manifest that says nothing is Auto, off, Auto.
    let plain = profile_of(&PackConfig::default());
    assert_eq!(
        (plain.control_mode, plain.wasd_movement, plain.pad_buttons),
        (None, false, PadButtonLayout::Auto)
    );
}

#[test]
fn the_sheet_writes_the_controls_it_was_given_and_nothing_for_auto() {
    let profile = ExportProfile {
        control_mode: Some(ControlMode::MouseDirect),
        wasd_movement: true,
        pad_buttons: PadButtonLayout::Four,
        ..ExportProfile::default()
    };
    let config = config_of(&PackConfig::default(), &profile);
    assert_eq!(
        config.to_toml(),
        "schema = 1\npreset = \"full\"\n\n[controls]\nmode = \"mouse_direct\"\nwasd_movement = true\n\
         pad_buttons = \"four\"\n"
    );
    // The builds read them on their platforms.
    let android = config.resolve(TargetPlatform::Android);
    assert_eq!(android.controls().mode(), Some(ControlMode::MouseDirect));
    assert_eq!(android.controls().pad_buttons(), PadButtonLayout::Four);
    assert!(
        config
            .resolve(TargetPlatform::Desktop)
            .controls()
            .wasd_movement()
    );
    assert!(
        config
            .resolve(TargetPlatform::Web)
            .controls()
            .wasd_movement()
    );
    // The default profile adds no `[controls]` at all.
    assert_eq!(
        config_of(&PackConfig::default(), &ExportProfile::default()),
        PackConfig::default()
    );
}

#[test]
fn switching_the_controls_back_to_auto_removes_them_and_keeps_the_rest() {
    let base = PackConfig::parse(CONTROLS_MANIFEST);
    let profile = ExportProfile {
        control_mode: None,
        wasd_movement: false,
        pad_buttons: PadButtonLayout::Auto,
        ..profile_of(&base)
    };
    let config = config_of(&base, &profile);
    let controls = &config.base.controls;
    assert_eq!(controls.mode, None);
    assert_eq!(controls.wasd_movement, None);
    assert_eq!(controls.pad_buttons, None);
    // What the sheet has no switch for stays, in the base and in the platform's table.
    assert_eq!(controls.labels, base.base.controls.labels);
    assert_eq!(controls.keys, base.base.controls.keys);
    assert_eq!(controls.quick_bar_keys, base.base.controls.quick_bar_keys);
    assert_eq!(
        controls.quick_bar_fast_forward,
        base.base.controls.quick_bar_fast_forward
    );
    assert_eq!(
        config.layer(TargetPlatform::Android).controls,
        base.layer(TargetPlatform::Android).controls
    );
}

#[test]
fn an_explicit_off_or_auto_stays_as_written() {
    let base = PackConfig::parse("[controls]\nwasd_movement = false\npad_buttons = \"auto\"\n");
    let config = config_of(&base, &profile_of(&base));
    assert_eq!(config.base.controls.wasd_movement, Some(false));
    assert_eq!(
        config.base.controls.pad_buttons,
        Some(PadButtonLayout::Auto)
    );
}

#[test]
fn picking_a_preset_keeps_the_controls() {
    let profile = ExportProfile {
        control_mode: Some(ControlMode::Gamepad),
        wasd_movement: true,
        pad_buttons: PadButtonLayout::Classic,
        ..ExportProfile::default()
    };
    for preset in PackPreset::ALL {
        let picked = with_preset(profile.clone(), preset);
        assert_eq!(
            picked.control_mode,
            Some(ControlMode::Gamepad),
            "{preset:?}"
        );
        assert!(picked.wasd_movement, "{preset:?}");
        assert_eq!(picked.pad_buttons, PadButtonLayout::Classic, "{preset:?}");
    }
}

#[test]
fn saving_the_controls_and_reopening_reads_them_back() {
    let dir = scratch("controls");
    let (mut sheet, _, _) = ProfileSheet::open(None, Some(dir.clone()), &PackCommand::default());
    let profile = ExportProfile {
        preset: PackPreset::Commercial,
        dev_hud: false,
        control_mode: Some(ControlMode::TouchOnly),
        wasd_movement: true,
        pad_buttons: PadButtonLayout::Two,
        ..ExportProfile::default()
    };
    let path = sheet.save(&profile).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("mode = \"touch_only\""), "{text}");
    assert!(text.contains("wasd_movement = true"), "{text}");
    assert!(text.contains("pad_buttons = \"two\""), "{text}");
    let (reopened, _, _) =
        ProfileSheet::open(Some(&text), Some(dir.clone()), &PackCommand::default());
    assert_eq!(reopened.profile(), profile);
    // The builds get the same manifest the file holds.
    assert_eq!(reopened.manifest(&profile), Some(PackConfig::parse(&text)));
    // Saved again untouched, the file does not change.
    let mut again = reopened;
    again.save(&profile).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_phase_three_fields_are_written_to_their_manifest_keys() {
    let base = PackConfig::from_preset(PackPreset::Commercial);
    let profile = ExportProfile {
        accent_color: " #E11D48 ".to_owned(),
        package_id: "com.studio.game".to_owned(),
        orientation: AndroidOrientation::Portrait,
        internet: true,
        vibrate: false,
        mute_on_unfocus: false,
        ..profile_of(&base)
    };
    let config = config_of(&base, &profile);
    assert_eq!(
        config.to_toml(),
        "schema = 1\npreset = \"commercial\"\n\n[branding]\naccent_color = \"#e11d48\"\n\
         package_id = \"com.studio.game\"\n\n[runtime]\nmute_on_unfocus = false\n\n\
         [platform.android.features]\ninternet = true\nvibrate = false\n\
         orientation = \"portrait\"\n"
    );
    // The preset's own values write nothing: commercial has no Internet and mutes out of focus.
    let plain = profile_of(&base);
    assert!(!plain.internet && plain.vibrate && plain.mute_on_unfocus);
    assert_eq!(config_of(&base, &plain), base);
    // Emptied text fields clear their keys.
    let cleared = config_of(
        &config,
        &ExportProfile {
            accent_color: String::new(),
            package_id: " ".to_owned(),
            ..profile
        },
    );
    assert_eq!(cleared.branding.accent_color, None);
    assert_eq!(cleared.branding.package_id, None);
}

#[test]
fn what_the_sheet_does_not_show_of_phase_three_stays_as_written() {
    let base = PackConfig::parse(PHASE_THREE_MANIFEST);
    let mut profile = profile_of(&base);
    assert_eq!(profile.accent_color, "#e11d48");
    assert_eq!(profile.orientation, AndroidOrientation::Portrait);
    assert!(profile.internet && !profile.vibrate && !profile.mute_on_unfocus);
    profile.orientation = AndroidOrientation::Auto;
    let config = config_of(&base, &profile);
    assert_eq!(
        config.android_features.orientation,
        Some(AndroidOrientation::Auto)
    );
    assert_eq!(
        config.branding.window_title.as_deref(),
        Some("Dark Pixel RPG")
    );
    assert_eq!(config.branding.save_folder.as_deref(), Some("DarkPixel"));
    assert_eq!(config.branding.version.as_deref(), Some("1.2.0"));
    assert_eq!(config.branding.version_code, Some(7));
    assert_eq!(config.branding.links, base.branding.links);
    assert_eq!(config.android_features.keep_screen_on, Some(false));
    assert_eq!(config.runtime.pause_on_unfocus, Some(true));
    assert_eq!(config.runtime.confirm_on_exit, Some(true));
}

#[test]
fn a_mistyped_accent_or_package_id_is_told_not_dropped() {
    assert_eq!(check_profile(&ExportProfile::default()), Ok(()));
    let good = ExportProfile {
        accent_color: "#AbCdEf".to_owned(),
        package_id: "com.studio.game".to_owned(),
        ..ExportProfile::default()
    };
    assert_eq!(check_profile(&good), Ok(()));
    for accent in ["red", "#fff", "e11d48", "#e11d4g", "#e11d4800"] {
        let bad = ExportProfile {
            accent_color: accent.to_owned(),
            ..ExportProfile::default()
        };
        let error = check_profile(&bad).unwrap_err();
        assert!(
            error.contains("Accent Color") && error.contains(accent),
            "{error}"
        );
    }
    for id in ["game", "com..game", "1com.game", "com.my-game", "com.game "] {
        let bad = ExportProfile {
            package_id: id.to_owned(),
            ..ExportProfile::default()
        };
        // Surrounding blanks are trimmed away, not an error.
        assert_eq!(check_profile(&bad).is_ok(), id == "com.game ", "{id:?}");
    }
    // Saving refuses it and writes nothing.
    let dir = scratch("phase3-invalid");
    let (mut sheet, _, _) = ProfileSheet::open(None, Some(dir.clone()), &PackCommand::default());
    let bad = ExportProfile {
        accent_color: "red".to_owned(),
        ..ExportProfile::default()
    };
    assert!(sheet.save(&bad).unwrap_err().contains("Accent Color"));
    assert!(!dir.join(PACK_CONFIG_FILE).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn embedding_the_manifest_is_a_packaging_choice_the_manifest_never_holds() {
    let command = PackCommand {
        embed_config: true,
        ..PackCommand::default()
    };
    let (sheet, _, _) = ProfileSheet::open(None, None, &command);
    assert!(
        sheet.profile().embed_config,
        "--embed-config opens the sheet with it on"
    );
    let (off, _, _) = ProfileSheet::open(None, None, &PackCommand::default());
    assert!(!off.profile().embed_config);
    // It is in no key of the file: the profile with it on and off writes the same manifest.
    let base = PackConfig::from_preset(PackPreset::Kiosk);
    let on = ExportProfile {
        embed_config: true,
        ..profile_of(&base)
    };
    assert_eq!(config_of(&base, &on), config_of(&base, &profile_of(&base)));
    // Picking a preset keeps the choice.
    assert!(with_preset(on, PackPreset::Full).embed_config);
}

#[test]
fn picking_a_preset_keeps_the_branding_and_android_choices_but_follows_its_own_switches() {
    let profile = ExportProfile {
        accent_color: "#e11d48".to_owned(),
        package_id: "com.studio.game".to_owned(),
        orientation: AndroidOrientation::Landscape,
        vibrate: false,
        ..ExportProfile::default()
    };
    let commercial = with_preset(profile.clone(), PackPreset::Commercial);
    assert_eq!(commercial.accent_color, "#e11d48");
    assert_eq!(commercial.package_id, "com.studio.game");
    assert_eq!(commercial.orientation, AndroidOrientation::Landscape);
    assert!(!commercial.vibrate);
    assert!(
        !commercial.internet,
        "commercial has no Internet permission"
    );
    assert!(commercial.mute_on_unfocus, "commercial mutes out of focus");
    let full = with_preset(commercial, PackPreset::Full);
    assert!(full.internet && !full.mute_on_unfocus);
}

#[test]
fn the_phase_three_fields_are_saved_and_read_back() {
    let dir = scratch("phase3");
    let (mut sheet, _, _) = ProfileSheet::open(None, Some(dir.clone()), &PackCommand::default());
    let profile = ExportProfile {
        preset: PackPreset::Commercial,
        accent_color: "#e11d48".to_owned(),
        package_id: "com.studio.game".to_owned(),
        orientation: AndroidOrientation::Auto,
        internet: true,
        vibrate: false,
        mute_on_unfocus: false,
        ..profile_of(&PackConfig::from_preset(PackPreset::Commercial))
    };
    let path = sheet.save(&profile).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let (reopened, _, _) =
        ProfileSheet::open(Some(&text), Some(dir.clone()), &PackCommand::default());
    assert_eq!(reopened.profile(), profile);
    assert_eq!(reopened.manifest(&profile), Some(PackConfig::parse(&text)));
    let _ = std::fs::remove_dir_all(dir);
}
