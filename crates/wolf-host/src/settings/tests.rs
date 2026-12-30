use super::*;
use pretty_assertions::assert_eq;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh empty folder under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-settings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chosen(name: &str) -> Settings {
    Settings {
        soundfont: SoundFontChoice::File(name.to_owned()),
        ..Settings::default()
    }
}

/// The text of the default settings, line by line as the spec lists them.
fn default_text() -> String {
    String::from(
        "# EasyWolf Player Settings\n\
         pad_layout=classic\n\
         dpad_style=automatic\n\
         pad_opacity=0.50\n\
         pad_scale=1.00\n\
         left_handed=0\n\
         button_layout=standard\n\
         haptics=1\n\
         pad_confirm_cancel_swap=0\n\
         key_confirm=144\n\
         key_cancel=145\n\
         key_sub=146\n\
         tap_assist=1\n\
         tap_to_walk=1\n\
         tap_to_interact=1\n\
         long_press_ms=500\n\
         two_finger_cancel=1\n\
         tap_dash_mode=double_tap\n\
         quick_bar=1\n\
         probe_taps=1\n\
         swipe_step_mm=8.0\n\
         margin_taps=1\n\
         scale_mode=aspect_fit\n\
         filter_mode=nearest\n\
         hud_mode=off\n\
         hud_corner=top_right\n\
         extend_map=0\n\
         frame_interpolation=1\n\
         subpixel_scrolling=1\n\
         camera_smoothing=off\n\
         ui_scale=1.00\n\
         theme_mode=system\n\
         menu_language=auto\n\
         portrait_position=top\n\
         vsync_mode=auto\n\
         master_volume=100\n\
         bgm_volume=100\n\
         se_volume=100\n\
         ui_sounds=1\n\
         soundfont=builtin\n\
         developer_options=0\n\
         no_clip=0\n\
         fast_forward_speed=3\n\
         show_collision=0\n\
         show_event_ids=0\n",
    )
}

/// Every setting away from its default, so a round trip proves each one is written and read.
fn everything_changed() -> PlayerSettings {
    PlayerSettings {
        pad_layout: PadLayout::Off,
        dpad_style: DpadStyle::Joystick,
        pad_opacity: 0.80,
        pad_scale: 1.25,
        left_handed: true,
        button_layout: ButtonLayout::ConfirmRight,
        haptics: false,
        pad_confirm_cancel_swap: true,
        key_confirm: 130,
        key_cancel: 139,
        key_sub: 168,
        tap_assist: !PlayerSettings::default().tap_assist,
        tap_to_walk: false,
        tap_to_interact: false,
        long_press_ms: 750,
        two_finger_cancel: false,
        tap_dash_mode: TapDashMode::AutoFar,
        quick_bar: false,
        probe_taps: false,
        swipe_step_mm: 12.0,
        margin_taps: false,
        scale_mode: ScaleMode::IntegerScale,
        filter_mode: FilterMode::CrtScanlines,
        hud_mode: HudMode::Detailed,
        hud_corner: HudCorner::BottomLeft,
        extend_map: true,
        frame_interpolation: false,
        subpixel_scrolling: false,
        camera_smoothing: CameraSmoothing::Smooth,
        ui_scale: UiSize::Large.scale(),
        theme_mode: ThemeMode::Light,
        menu_language: MenuLanguage::Japanese,
        portrait_position: PortraitPosition::Center,
        vsync_mode: VsyncMode::FifoRelaxed,
        master_volume: 80,
        bgm_volume: 60,
        se_volume: 40,
        ui_sounds: false,
        soundfont: SoundFontChoice::File("Piano.sf2".into()),
        developer_options: true,
        no_clip: true,
        fast_forward_speed: 6,
        // Never saved, so the round trip leaves it off.
        fast_forward_latch: false,
        show_collision: true,
        show_event_ids: true,
        shared_folder_asked: true,
        auto_check_updates: false,
        last_update_check_epoch: 1_700_000_000,
        known_update_tag: "v0.2.0".into(),
        dismissed_update_tag: "v0.1.9".into(),
        favorites: vec!["Orchard".into(), "Dark Forest".into()],
        shared_games_dir: Some("/storage/emulated/0/Games".into()),
        unknown: vec![("futuristic_option".into(), "super_turbo".into())],
    }
}

#[test]
fn ui_sounds_default_on_and_persist_both_ways() {
    assert!(PlayerSettings::default().ui_sounds);
    // A file written before the switch existed reads as on.
    assert!(PlayerSettings::parse("master_volume=50\n").ui_sounds);
    for (text, expected) in [
        ("ui_sounds=0\n", false),
        ("ui_sounds=off\n", false),
        ("ui_sounds=1\n", true),
    ] {
        assert_eq!(PlayerSettings::parse(text).ui_sounds, expected, "{text:?}");
    }
    // A value that makes no sense keeps the default.
    assert!(PlayerSettings::parse("ui_sounds=maybe\n").ui_sounds);
    let muted = PlayerSettings {
        ui_sounds: false,
        ..PlayerSettings::default()
    };
    assert!(muted.to_text().contains("ui_sounds=0\n"));
    assert!(!PlayerSettings::parse(&muted.to_text()).ui_sounds);
    // A game's override file carries the switch only when it differs from the system's.
    let base = PlayerSettings::default();
    assert!(muted.to_override_text(&base).contains("ui_sounds=0"));
    assert!(!base.to_override_text(&base).contains("ui_sounds"));
    assert!(!PlayerSettings::parse_override(&base, &muted.to_override_text(&base)).ui_sounds);
}

#[test]
fn the_key_bindings_default_to_z_x_c() {
    let defaults = PlayerSettings::default();
    assert_eq!(
        (defaults.key_confirm, defaults.key_cancel, defaults.key_sub),
        (144, 145, 146)
    );
}

#[test]
fn a_key_binding_outside_100_to_355_falls_back_to_its_default() {
    let parsed = PlayerSettings::parse("key_confirm=99\nkey_cancel=356\nkey_sub=abc\n");
    assert_eq!(
        (parsed.key_confirm, parsed.key_cancel, parsed.key_sub),
        (144, 145, 146)
    );
    let edges = PlayerSettings::parse("key_confirm=100\nkey_cancel=355\n");
    assert_eq!((edges.key_confirm, edges.key_cancel), (100, 355));
    // A file written before the bindings existed reads as the defaults.
    assert_eq!(PlayerSettings::parse("bgm_volume=50\n").key_sub, 146);
    // The bindings are written inside their range whatever the fields hold.
    let wild = PlayerSettings {
        key_confirm: 7,
        key_cancel: 9000,
        ..PlayerSettings::default()
    };
    let text = wild.to_text();
    assert!(text.contains("key_confirm=144\n") && text.contains("key_cancel=145\n"));
}

#[test]
fn the_update_check_settings_default_to_on_and_never_and_are_written_only_when_changed() {
    let defaults = PlayerSettings::default();
    assert!(defaults.auto_check_updates);
    assert_eq!(defaults.last_update_check_epoch, 0);
    let text = defaults.to_text();
    assert!(!text.contains("auto_check_updates") && !text.contains("last_update_check"));
    assert_eq!(PlayerSettings::parse(""), defaults);

    let changed = PlayerSettings {
        auto_check_updates: false,
        last_update_check_epoch: 1_700_000_123,
        ..PlayerSettings::default()
    };
    let text = changed.to_text();
    assert!(text.contains("auto_check_updates=0\n"), "{text}");
    assert!(
        text.contains("last_update_check_epoch=1700000123\n"),
        "{text}"
    );
    assert_eq!(PlayerSettings::parse(&text), changed);
    // Nonsense keeps the defaults.
    let odd = PlayerSettings::parse("auto_check_updates=perhaps\nlast_update_check_epoch=-4\n");
    assert_eq!(odd, defaults);
}

#[test]
fn the_update_check_choice_survives_a_save_and_a_load() {
    let dir = std::env::temp_dir().join(format!("wolf-host-updates-{}", std::process::id()));
    let file = dir.join("settings.ini");
    let _ = std::fs::remove_dir_all(&dir);
    let saved = PlayerSettings {
        auto_check_updates: false,
        last_update_check_epoch: 42,
        ..PlayerSettings::default()
    };
    saved.save(&file).unwrap();
    let loaded = PlayerSettings::load(&file);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!loaded.auto_check_updates);
    assert_eq!(loaded.last_update_check_epoch, 42);
}

#[test]
fn the_update_check_is_due_once_a_day_and_never_when_off() {
    let day = UPDATE_CHECK_INTERVAL_SECS;
    assert_eq!(day, 86_400);
    let mut settings = PlayerSettings::default();
    // No check yet: due.
    assert!(settings.update_check_due(1_700_000_000));
    settings.last_update_check_epoch = 1_700_000_000;
    assert!(!settings.update_check_due(1_700_000_000));
    assert!(!settings.update_check_due(1_700_000_000 + day - 1));
    assert!(settings.update_check_due(1_700_000_000 + day));
    assert!(settings.update_check_due(1_700_000_000 + 10 * day));
    // A clock set back: due, not silent until it catches up.
    assert!(settings.update_check_due(1_600_000_000));
    // Off: never.
    settings.auto_check_updates = false;
    assert!(!settings.update_check_due(1_700_000_000 + 10 * day));
    settings.last_update_check_epoch = 0;
    assert!(!settings.update_check_due(u64::MAX));
}

#[test]
fn a_games_settings_never_hold_or_change_the_update_check() {
    let base = PlayerSettings {
        auto_check_updates: false,
        last_update_check_epoch: 99,
        ..PlayerSettings::default()
    };
    let layered = PlayerSettings::parse_override(
        &base,
        "auto_check_updates=1\nlast_update_check_epoch=5\nhaptics=0\n",
    );
    assert!(!layered.auto_check_updates);
    assert_eq!(layered.last_update_check_epoch, 99);
    assert!(!layered.haptics);
    let text = layered.to_override_text(&base);
    assert!(!text.contains("update"), "{text}");
    assert!(text.contains("haptics=0"));
}

#[test]
fn the_vsync_setting_reads_its_words_and_falls_back_on_an_unknown_one() {
    let read = PlayerSettings::parse("vsync_mode=adaptive\n");
    assert_eq!(read.vsync_mode, VsyncMode::FifoRelaxed);
    for (word, mode) in [
        ("auto", VsyncMode::AutoVsync),
        ("mailbox", VsyncMode::Mailbox),
        ("adaptive", VsyncMode::FifoRelaxed),
        ("off", VsyncMode::Immediate),
    ] {
        let read = PlayerSettings::parse(&format!("vsync_mode={word}\n"));
        assert_eq!(read.vsync_mode, mode, "{word}");
    }
    let unknown = PlayerSettings::parse("vsync_mode=turbo\n");
    assert_eq!(unknown.vsync_mode, VsyncMode::AutoVsync);
}

#[test]
fn the_retired_target_refresh_rate_key_is_ignored_and_not_written_back() {
    let old = PlayerSettings::parse("target_fps=120\nvsync_mode=mailbox\nui_scale=1.50\n");
    assert_eq!(old.vsync_mode, VsyncMode::Mailbox);
    assert!(
        (old.ui_scale - 1.2).abs() < 1e-6,
        "the old slider's 150% is the Large size"
    );
    assert!(!old.to_text().contains("target_fps"));
    assert_eq!(
        PlayerSettings::parse(&old.to_text()),
        old,
        "an old file reads as the same settings after a save"
    );
}

#[test]
fn the_defaults_emit_every_setting_as_key_value_text() {
    assert_eq!(PlayerSettings::default().to_text(), default_text());
}

#[test]
fn the_defaults_are_the_documented_ones() {
    let d = PlayerSettings::default();
    assert_eq!(d.pad_layout, PadLayout::Classic);
    assert_eq!((d.pad_opacity, d.pad_scale), (0.50, 1.00));
    assert!(!d.left_handed && d.haptics);
    assert!(d.tap_assist, "on every platform: the mouse is assisted too");
    assert!(d.tap_to_walk && d.tap_to_interact && d.two_finger_cancel);
    assert_eq!(d.long_press_ms, 500);
    assert!(d.probe_taps && d.margin_taps);
    assert_eq!(d.swipe_step_mm, 8.0);
    assert_eq!(d.scale_mode, ScaleMode::AspectFit);
    assert_eq!(d.filter_mode, FilterMode::Nearest);
    assert_eq!(d.hud_mode, HudMode::Off);
    assert_eq!(d.hud_corner, HudCorner::TopRight);
    assert_eq!(d.theme_mode, ThemeMode::System);
    assert!(d.favorites.is_empty());
    assert_eq!(
        (d.master_volume, d.bgm_volume, d.se_volume),
        (100, 100, 100)
    );
    assert_eq!(d.soundfont, SoundFontChoice::Builtin);
    assert!(!d.developer_options && !d.no_clip);
    assert_eq!(d.fast_forward_speed, 3);
    assert!(!d.show_collision && !d.show_event_ids);
    assert!(!d.shared_folder_asked);
    assert!(d.unknown.is_empty());
}

#[test]
fn a_new_install_follows_the_system_theme() {
    assert_eq!(ThemeMode::default(), ThemeMode::System);
    assert_eq!(PlayerSettings::default().theme_mode, ThemeMode::System);
    assert!(ThemeMode::default().is_light(Some(true)));
    assert!(!ThemeMode::default().is_light(Some(false)));
    assert!(!ThemeMode::default().is_light(None));
    // A file that says nothing, or says nonsense, follows the system too.
    assert_eq!(Settings::parse("").theme_mode, ThemeMode::System);
    assert_eq!(
        Settings::parse("theme_mode=neon\n").theme_mode,
        ThemeMode::System
    );
    assert_eq!(
        Settings::parse("theme_mode=dark\n").theme_mode,
        ThemeMode::Dark
    );
}

#[test]
fn favorites_are_written_one_per_line_only_when_there_are_some() {
    assert!(!Settings::default().to_text().contains("favorite"));
    let starred = Settings {
        favorites: vec!["Orchard".to_owned(), "Dark Forest".to_owned()],
        ..Settings::default()
    };
    assert_eq!(
        starred.to_text(),
        format!("{}favorite=Orchard\nfavorite=Dark Forest\n", default_text())
    );
    assert_eq!(Settings::parse(&starred.to_text()), starred);
    // The key is one this version owns, not one kept as unknown.
    assert!(Settings::parse(&starred.to_text()).unknown.is_empty());
}

#[test]
fn a_hand_edited_favorites_list_is_cleaned_on_read() {
    let read = Settings::parse("favorite=A\nfavorite=\nfavorite=  \nfavorite=B\nfavorite=A\n");
    assert_eq!(read.favorites, ["A", "B"], "blank and repeated slugs go");
}

#[test]
fn starring_and_unstarring_toggle_one_slug() {
    let mut settings = Settings::default();
    assert!(!settings.is_favorite("Orchard"));
    assert!(settings.set_favorite("Orchard", true));
    assert!(!settings.set_favorite("Orchard", true), "already starred");
    assert!(settings.is_favorite("Orchard"));
    assert!(settings.set_favorite("Other", true));
    assert_eq!(settings.favorites, ["Orchard", "Other"]);
    assert!(settings.set_favorite("Orchard", false));
    assert!(!settings.set_favorite("Orchard", false), "already clear");
    assert_eq!(settings.favorites, ["Other"]);
    assert!(!settings.set_favorite("", true), "an empty slug is no game");
}

#[test]
fn favorites_belong_to_the_app_and_never_to_a_game_override() {
    let base = Settings {
        favorites: vec!["Orchard".to_owned()],
        ..Settings::default()
    };
    let layered = Settings::parse_override(&base, "favorite=Sneaky\nhaptics=0\n");
    assert_eq!(layered.favorites, ["Orchard"]);
    assert!(!layered.haptics);
    assert!(!layered.to_override_text(&base).contains("favorite"));
}

#[test]
fn a_chosen_games_folder_is_written_only_when_set_and_read_back() {
    assert!(!Settings::default().to_text().contains("shared_games_dir"));
    let chosen = Settings {
        shared_games_dir: Some("/storage/emulated/0/Games".to_owned()),
        ..Settings::default()
    };
    assert_eq!(
        chosen.to_text(),
        format!(
            "{}shared_games_dir=/storage/emulated/0/Games\n",
            default_text()
        )
    );
    let read = Settings::parse(&chosen.to_text());
    assert_eq!(read, chosen);
    assert!(read.unknown.is_empty(), "a key this version owns");
    // A blank value is no folder.
    assert_eq!(
        Settings::parse("shared_games_dir=  \n").shared_games_dir,
        None
    );
}

#[test]
fn the_games_folder_belongs_to_the_app_and_never_to_a_game_override() {
    let base = Settings {
        shared_games_dir: Some("/storage/emulated/0/Games".to_owned()),
        ..Settings::default()
    };
    let layered = Settings::parse_override(&base, "shared_games_dir=/elsewhere\nhaptics=0\n");
    assert_eq!(
        layered.shared_games_dir.as_deref(),
        Some("/storage/emulated/0/Games")
    );
    assert!(!layered.to_override_text(&base).contains("shared_games_dir"));
}

#[test]
fn the_old_name_still_names_the_settings() {
    let old: Settings = PlayerSettings::default();
    assert_eq!(old, Settings::default());
}

#[test]
fn missing_empty_and_blank_text_give_the_defaults() {
    for text in ["", "\n", "   ", " \t \r\n  \n\t\n"] {
        assert_eq!(
            PlayerSettings::parse(text),
            PlayerSettings::default(),
            "{text:?}"
        );
    }
}

#[test]
fn the_dpad_style_is_written_and_read_in_its_own_words() {
    for (style, text) in [
        (DpadStyle::Automatic, "automatic"),
        (DpadStyle::Cross4Way, "cross_4way"),
        (DpadStyle::Octagon8Way, "octagon_8way"),
        (DpadStyle::Joystick, "joystick"),
        (DpadStyle::DynamicJoystick, "dynamic_joystick"),
    ] {
        let s = PlayerSettings {
            dpad_style: style,
            ..PlayerSettings::default()
        };
        assert!(s.to_text().contains(&format!("dpad_style={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).dpad_style, style);
    }
}

#[test]
fn the_dpad_style_reads_its_aliases_whatever_the_case() {
    for (text, style) in [
        ("4way", DpadStyle::Cross4Way),
        ("Cross", DpadStyle::Cross4Way),
        ("classic", DpadStyle::Cross4Way),
        ("8WAY", DpadStyle::Octagon8Way),
        (" octagon ", DpadStyle::Octagon8Way),
        ("stick", DpadStyle::Joystick),
        ("analog", DpadStyle::Joystick),
        ("dynamic", DpadStyle::DynamicJoystick),
        ("drag_to_walk", DpadStyle::DynamicJoystick),
        ("drag", DpadStyle::DynamicJoystick),
        ("touch", DpadStyle::DynamicJoystick),
        ("tap", DpadStyle::DynamicJoystick),
    ] {
        let s = PlayerSettings::parse(&format!("dpad_style={text}\n"));
        assert_eq!(s.dpad_style, style, "{text:?}");
    }
}

#[test]
fn an_unknown_dpad_style_keeps_the_default_or_the_base() {
    assert_eq!(
        PlayerSettings::parse("dpad_style=hexagon\n").dpad_style,
        DpadStyle::Automatic
    );
    let base = PlayerSettings {
        dpad_style: DpadStyle::Joystick,
        ..PlayerSettings::default()
    };
    assert_eq!(
        PlayerSettings::parse_over(&base, "dpad_style=hexagon\n").dpad_style,
        DpadStyle::Joystick
    );
}

#[test]
fn the_retired_minimal_pad_layout_reads_as_classic() {
    for text in ["minimal", "Minimal", "  MINIMAL "] {
        let s = PlayerSettings::parse(&format!("pad_layout={text}\n"));
        assert_eq!(s.pad_layout, PadLayout::Classic, "{text:?}");
    }
    let resaved = PlayerSettings::parse("pad_layout=minimal\n").to_text();
    assert!(resaved.contains("pad_layout=classic\n"));
}

#[test]
fn extend_map_is_off_by_default_and_reads_flags() {
    assert!(!PlayerSettings::default().extend_map);
    assert!(PlayerSettings::parse("extend_map=true\n").extend_map);
    assert!(PlayerSettings::parse("extend_map=1\n").extend_map);
    assert!(!PlayerSettings::parse("extend_map=maybe\n").extend_map);
}

#[test]
fn the_default_text_parses_back_to_the_defaults() {
    assert_eq!(
        PlayerSettings::parse(&default_text()),
        PlayerSettings::default()
    );
}

#[test]
fn motion_settings_default_to_interpolated_and_unsmoothed() {
    let d = PlayerSettings::default();
    assert!(d.frame_interpolation);
    assert!(d.subpixel_scrolling);
    assert_eq!(d.camera_smoothing, CameraSmoothing::Off);
    assert_eq!(d.filter_mode, FilterMode::Nearest);
    let off = PlayerSettings::parse("frame_interpolation=0\nsubpixel_scrolling=false\n");
    assert!(!off.frame_interpolation && !off.subpixel_scrolling);
    let garbage = PlayerSettings::parse(
        "frame_interpolation=maybe\nsubpixel_scrolling=\ncamera_smoothing=floaty\n",
    );
    assert!(garbage.frame_interpolation && garbage.subpixel_scrolling);
    assert_eq!(garbage.camera_smoothing, CameraSmoothing::Off);
    assert_eq!(
        PlayerSettings::parse("camera_smoothing= Subtle \n").camera_smoothing,
        CameraSmoothing::Subtle
    );
}

#[test]
fn every_setting_survives_a_round_trip_through_the_text() {
    let changed = everything_changed();
    assert_eq!(PlayerSettings::parse(&changed.to_text()), changed);
}

#[test]
fn every_enum_value_survives_a_round_trip_and_is_written_lowercase_with_underscores() {
    for (layout, text) in [(PadLayout::Classic, "classic"), (PadLayout::Off, "off")] {
        let s = PlayerSettings {
            pad_layout: layout,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("pad_layout={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).pad_layout, layout);
    }
    for (mode, text) in [
        (ScaleMode::AspectFit, "aspect_fit"),
        (ScaleMode::IntegerScale, "integer_scale"),
        (ScaleMode::Stretch, "stretch"),
    ] {
        let s = PlayerSettings {
            scale_mode: mode,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("scale_mode={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).scale_mode, mode);
    }
    for (mode, text) in [
        (FilterMode::Nearest, "nearest"),
        (FilterMode::Linear, "linear"),
    ] {
        let s = PlayerSettings {
            filter_mode: mode,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("filter_mode={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).filter_mode, mode);
    }
    for (mode, text) in [
        (CameraSmoothing::Off, "off"),
        (CameraSmoothing::Subtle, "subtle"),
        (CameraSmoothing::Smooth, "smooth"),
    ] {
        let s = PlayerSettings {
            camera_smoothing: mode,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("camera_smoothing={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).camera_smoothing, mode);
    }
    for (mode, text) in [
        (HudMode::Off, "off"),
        (HudMode::Minimal, "minimal"),
        (HudMode::Standard, "standard"),
        (HudMode::Detailed, "detailed"),
    ] {
        let s = PlayerSettings {
            hud_mode: mode,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("hud_mode={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).hud_mode, mode);
    }
    for (corner, text) in [
        (HudCorner::TopLeft, "top_left"),
        (HudCorner::TopRight, "top_right"),
        (HudCorner::BottomLeft, "bottom_left"),
        (HudCorner::BottomRight, "bottom_right"),
    ] {
        let s = PlayerSettings {
            hud_corner: corner,
            ..Default::default()
        };
        assert!(s.to_text().contains(&format!("hud_corner={text}\n")));
        assert_eq!(PlayerSettings::parse(&s.to_text()).hud_corner, corner);
    }
}

#[test]
fn numbers_out_of_bounds_are_clamped() {
    let s = PlayerSettings::parse(
        "pad_opacity=2.50\npad_scale=9\nmaster_volume=150\nbgm_volume=-5\n\
         se_volume=101\nlong_press_ms=50\nfast_forward_speed=99\n",
    );
    assert_eq!(s.pad_opacity, 1.0);
    assert_eq!(s.pad_scale, 1.5);
    assert_eq!(s.master_volume, 100);
    assert_eq!(s.bgm_volume, 0);
    assert_eq!(s.se_volume, 100);
    assert_eq!(s.long_press_ms, 200);
    assert_eq!(s.fast_forward_speed, 10);
    let low = PlayerSettings::parse(
        "pad_opacity=0\npad_scale=-3.0\nlong_press_ms=99999\nfast_forward_speed=1\n",
    );
    assert_eq!(low.pad_opacity, 0.10);
    assert_eq!(low.pad_scale, 0.60);
    assert_eq!(low.long_press_ms, 2000);
    assert_eq!(low.fast_forward_speed, 2);
}

#[test]
fn the_touch_probing_swipe_and_margin_settings_read_clamp_and_write_back() {
    let s = PlayerSettings::parse("probe_taps=off\nswipe_step_mm=11.5\nmargin_taps=no\n");
    assert!(!s.probe_taps && !s.margin_taps);
    assert_eq!(s.swipe_step_mm, 11.5);
    let text = s.to_text();
    assert!(
        text.contains("probe_taps=0\nswipe_step_mm=11.5\nmargin_taps=0\n"),
        "{text}"
    );
    assert_eq!(PlayerSettings::parse(&text), s);
    let high = PlayerSettings::parse("swipe_step_mm=99\n");
    assert_eq!(high.swipe_step_mm, SWIPE_STEP_MAX_MM);
    let low = PlayerSettings::parse("swipe_step_mm=-1\n");
    assert_eq!(low.swipe_step_mm, SWIPE_STEP_MIN_MM);
    let bad = PlayerSettings::parse("swipe_step_mm=NaN\nprobe_taps=maybe\nmargin_taps=\n");
    assert_eq!(bad, PlayerSettings::default());
    let wild = PlayerSettings {
        swipe_step_mm: f32::INFINITY,
        ..PlayerSettings::default()
    };
    assert!(wild.to_text().contains("swipe_step_mm=8.0\n"));
}

#[test]
fn the_bounds_themselves_are_kept() {
    let s = PlayerSettings::parse(
        "pad_opacity=0.10\npad_scale=1.50\nmaster_volume=0\nlong_press_ms=2000\n\
         fast_forward_speed=2\n",
    );
    assert_eq!((s.pad_opacity, s.pad_scale), (0.10, 1.50));
    assert_eq!(
        (s.master_volume, s.long_press_ms, s.fast_forward_speed),
        (0, 2000, 2)
    );
}

#[test]
fn a_clamped_value_is_written_back_in_range() {
    let text = PlayerSettings::parse("pad_opacity=2.50\nmaster_volume=150\n").to_text();
    assert!(text.contains("pad_opacity=1.00\n"), "{text}");
    assert!(text.contains("master_volume=100\n"), "{text}");
}

#[test]
fn values_that_make_no_sense_give_that_settings_default() {
    let s = PlayerSettings::parse(
        "pad_layout=sideways\npad_opacity=abc\npad_scale=NaN\nleft_handed=maybe\n\
         haptics=\ntap_assist=perhaps\nlong_press_ms=1.5\nscale_mode=\n\
         filter_mode=smooth\nhud_mode=7\nhud_corner=middle\nmaster_volume=loud\n\
         bgm_volume=99999999999999999999999\nse_volume=\nfast_forward_speed=fast\n\
         no_clip=2\npad_opacity=inf\n",
    );
    assert_eq!(s, PlayerSettings::default());
}

#[test]
fn one_bad_line_does_not_spoil_the_good_ones() {
    let s = PlayerSettings::parse("pad_opacity=abc\nhaptics=0\nhud_mode=standard\n");
    assert_eq!(s.pad_opacity, 0.50);
    assert!(!s.haptics);
    assert_eq!(s.hud_mode, HudMode::Standard);
}

#[test]
fn values_are_trimmed_and_enum_names_ignore_case() {
    let s = PlayerSettings::parse(
        "  hud_mode = Detailed \nscale_mode=STRETCH\nmaster_volume= 42 \nhaptics=0\r\n",
    );
    assert_eq!(s.hud_mode, HudMode::Detailed);
    assert_eq!(s.scale_mode, ScaleMode::Stretch);
    assert_eq!(s.master_volume, 42);
    assert!(!s.haptics);
}

#[test]
fn a_future_key_survives_parse_and_to_text() {
    let text = "futuristic_option=super_turbo\nhud_mode=minimal\n";
    let s = PlayerSettings::parse(text);
    assert_eq!(s.hud_mode, HudMode::Minimal);
    assert_eq!(
        s.unknown,
        [("futuristic_option".to_owned(), "super_turbo".to_owned())]
    );
    let written = s.to_text();
    assert!(
        written.contains("futuristic_option=super_turbo\n"),
        "{written}"
    );
    assert_eq!(PlayerSettings::parse(&written), s);
}

#[test]
fn the_whole_set_survives_the_disk() {
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    let changed = everything_changed();
    changed.save(&path).unwrap();
    assert_eq!(PlayerSettings::load(&path), changed);
    assert_eq!(temp.names(), ["settings.ini"]);
}

#[test]
fn the_answered_question_is_written_only_once_asked_and_survives_the_round_trip() {
    let asked = Settings {
        shared_folder_asked: true,
        ..chosen("Piano.sf2")
    };
    assert_eq!(
        asked.to_text(),
        format!("{}shared_folder_asked=1\n", chosen("Piano.sf2").to_text())
    );
    assert!(
        !chosen("Piano.sf2")
            .to_text()
            .contains("shared_folder_asked")
    );
    assert_eq!(Settings::parse(&asked.to_text()), asked);
    assert!(!Settings::parse("soundfont=builtin\n").shared_folder_asked);
    assert!(!Settings::parse("shared_folder_asked=maybe\n").shared_folder_asked);
    // It is a key this version owns, not one kept as unknown.
    assert_eq!(
        Settings::parse("shared_folder_asked=1\n").to_text(),
        format!("{}shared_folder_asked=1\n", default_text())
    );
}

#[test]
fn a_choice_survives_a_round_trip_through_the_text() {
    for settings in [
        Settings::default(),
        chosen("Piano.sf2"),
        chosen("My Piano (2).sf2"),
        chosen("日本語.sf2"),
    ] {
        assert_eq!(Settings::parse(&settings.to_text()), settings);
    }
    assert!(
        chosen("a b.sf2")
            .to_text()
            .contains("soundfont=file:a b.sf2\n")
    );
}

#[test]
fn a_choice_survives_a_round_trip_through_the_disk() {
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    chosen("Piano.sf2").save(&path).unwrap();
    assert_eq!(Settings::load(&path), chosen("Piano.sf2"));
}

#[test]
fn line_endings_and_blank_lines_do_not_matter() {
    let text = "\r\n\r\nsoundfont=file:Piano.sf2\r\n\r\n";
    assert_eq!(Settings::parse(text), chosen("Piano.sf2"));
}

#[test]
fn keys_this_version_does_not_know_are_kept_and_written_back() {
    let text = "tap_walk=on\nsoundfont=file:Piano.sf2\nfuture_key=a=b c\n";
    let settings = Settings::parse(text);
    assert_eq!(
        settings.soundfont,
        SoundFontChoice::File("Piano.sf2".into())
    );
    assert_eq!(
        settings.to_text(),
        chosen("Piano.sf2").to_text() + "tap_walk=on\nfuture_key=a=b c\n"
    );
    // They are kept across a change of what this version owns, and across the disk.
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    let changed = Settings {
        soundfont: SoundFontChoice::Builtin,
        ..settings
    };
    changed.save(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{}tap_walk=on\nfuture_key=a=b c\n", default_text())
    );
}

#[test]
fn a_missing_or_empty_file_gives_the_defaults() {
    let temp = TempDir::new();
    assert_eq!(
        Settings::load(&temp.0.join("settings.ini")),
        Settings::default()
    );
    std::fs::write(temp.0.join("settings.ini"), b"").unwrap();
    assert_eq!(
        Settings::load(&temp.0.join("settings.ini")),
        Settings::default()
    );
    assert_eq!(Settings::parse(""), Settings::default());
}

#[test]
fn a_corrupt_file_gives_the_defaults_and_never_panics() {
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    // Not text at all.
    std::fs::write(&path, [0xff, 0xfe, 0x00, 0x9f, b'=', 0x80]).unwrap();
    assert_eq!(Settings::load(&path), Settings::default());
    // Text that is no settings.
    for junk in [
        "no equals sign here\n",
        "=\n",
        "===\n",
        "soundfont\n",
        "soundfont=\n",
        "soundfont=file:\n",
        "soundfont=sideways\n",
        "\0\0\0\n",
        "# a comment\n",
        &"x".repeat(100_000),
    ] {
        assert_eq!(
            Settings::parse(junk).soundfont,
            SoundFontChoice::Builtin,
            "{junk:.40?}"
        );
    }
    // A folder where the file should be.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(Settings::load(&path), Settings::default());
}

#[test]
fn a_file_name_with_a_path_in_it_is_rejected() {
    for hostile in [
        "../evil.sf2",
        "..",
        "...",
        "a/../b.sf2",
        "sub/piano.sf2",
        "/etc/passwd",
        r"..\evil.sf2",
        r"sub\piano.sf2",
        "C:\\piano.sf2",
        ".hidden.sf2",
        ".",
        "tab\there.sf2",
        "nul\0.sf2",
        "line\nbreak.sf2",
        "",
    ] {
        assert!(!is_plain_file_name(hostile), "{hostile:?}");
        // A line break would end the line: what follows it is another line.
        if !hostile.contains('\n') {
            let settings = Settings::parse(&format!("soundfont=file:{hostile}\n"));
            assert_eq!(settings.soundfont, SoundFontChoice::Builtin, "{hostile:?}");
        }
    }
    assert!(!is_plain_file_name(&"a".repeat(256)));
    assert!(is_plain_file_name(&"a".repeat(255)));
    for fine in [
        "Piano.sf2",
        "a b.sf2",
        "日本語.sf2",
        "x-1.sf2",
        "GM (2).sf2",
    ] {
        assert!(is_plain_file_name(fine), "{fine:?}");
    }
}

#[test]
fn a_hostile_name_is_dropped_when_the_file_is_saved_again() {
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    std::fs::write(&path, "soundfont=file:../evil.sf2\nkeep=me\n").unwrap();
    let settings = Settings::load(&path);
    assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
    settings.save(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{}keep=me\n", default_text())
    );
}

#[test]
fn saving_replaces_the_file_and_leaves_no_temporary_file() {
    let temp = TempDir::new();
    let path = temp.0.join("settings.ini");
    chosen("One.sf2").save(&path).unwrap();
    chosen("Two.sf2").save(&path).unwrap();
    assert_eq!(Settings::load(&path), chosen("Two.sf2"));
    assert_eq!(temp.names(), ["settings.ini"]);
}

#[test]
fn a_save_that_fails_leaves_the_old_file_and_no_temporary_file() {
    let temp = TempDir::new();
    // Renaming a file over a folder fails.
    let path = temp.0.join("settings.ini");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("inside"), b"x").unwrap();
    assert!(chosen("One.sf2").save(&path).is_err());
    assert_eq!(temp.names(), ["settings.ini"]);
    assert!(path.join("inside").is_file());
}

#[test]
fn saving_makes_the_folder_it_is_missing() {
    let temp = TempDir::new();
    let path = temp.0.join("files/settings.ini");
    chosen("One.sf2").save(&path).unwrap();
    assert_eq!(Settings::load(&path), chosen("One.sf2"));
}

fn system() -> Settings {
    Settings {
        scale_mode: ScaleMode::Stretch,
        master_volume: 70,
        shared_folder_asked: true,
        unknown: vec![("future".to_owned(), "1".to_owned())],
        ..Settings::default()
    }
}

#[test]
fn an_override_holds_only_what_differs_from_the_system() {
    let base = system();
    let game = Settings {
        filter_mode: FilterMode::Linear,
        bgm_volume: 40,
        ..base.clone()
    };
    let text = game.to_override_text(&base);
    let keys: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split_once('=').unwrap().0)
        .collect();
    assert_eq!(keys, ["filter_mode", "bgm_volume"]);
}

#[test]
fn an_override_laid_over_the_system_gives_the_game_its_settings() {
    let base = system();
    let game = Settings {
        filter_mode: FilterMode::Linear,
        bgm_volume: 40,
        ..base.clone()
    };
    let text = game.to_override_text(&base);
    assert_eq!(Settings::parse_override(&base, &text), game);
}

#[test]
fn a_setting_the_override_leaves_out_follows_the_system() {
    let game = Settings {
        filter_mode: FilterMode::Linear,
        ..system()
    };
    let text = game.to_override_text(&system());
    let moved = Settings {
        scale_mode: ScaleMode::IntegerScale,
        master_volume: 10,
        ..system()
    };
    let layered = Settings::parse_override(&moved, &text);
    assert_eq!(layered.scale_mode, ScaleMode::IntegerScale);
    assert_eq!(layered.master_volume, 10);
    assert_eq!(layered.filter_mode, FilterMode::Linear);
}

#[test]
fn a_nonsense_value_in_an_override_keeps_the_system_value() {
    let base = system();
    let layered = Settings::parse_over(
        &base,
        "master_volume=loud\nscale_mode=sideways\npad_opacity=?\n",
    );
    assert_eq!(layered.master_volume, 70);
    assert_eq!(layered.scale_mode, ScaleMode::Stretch);
    assert_eq!(layered.pad_opacity, base.pad_opacity);
}

#[test]
fn an_override_never_carries_what_belongs_to_the_whole_app() {
    let base = system();
    let layered = Settings::parse_override(&base, "shared_folder_asked=0\nmystery=2\n");
    assert_eq!(layered, base);
    let game = Settings {
        unknown: Vec::new(),
        shared_folder_asked: false,
        ..base.clone()
    };
    let text = game.to_override_text(&base);
    assert!(!text.contains("shared_folder_asked"));
    assert!(!text.contains("future"));
}

#[test]
fn parsing_over_the_defaults_is_parsing() {
    let text = "scale_mode=stretch\nmaster_volume=33\nodd=1\n";
    assert_eq!(
        Settings::parse_over(&Settings::default(), text),
        Settings::parse(text)
    );
}

#[test]
fn saving_an_override_writes_the_differences_and_deleting_it_restores_the_system() {
    let temp = TempDir::new();
    let path = temp.0.join("games/one.ini");
    let base = system();
    let game = Settings {
        filter_mode: FilterMode::Linear,
        ..base.clone()
    };
    game.save_override(&base, &path).unwrap();
    assert_eq!(Settings::load_override(&base, &path), game);
    delete_override(&path).unwrap();
    assert_eq!(Settings::load_override(&base, &path), base);
    // Deleting what is not there is not an error.
    delete_override(&path).unwrap();
}

#[test]
fn an_override_that_differs_in_nothing_leaves_no_file() {
    let temp = TempDir::new();
    let path = temp.0.join("one.ini");
    let base = system();
    Settings {
        filter_mode: FilterMode::Linear,
        ..base.clone()
    }
    .save_override(&base, &path)
    .unwrap();
    assert!(path.is_file());
    base.save_override(&base, &path).unwrap();
    assert!(!path.exists());
}

#[test]
fn each_tap_dash_mode_is_written_by_name_and_read_back() {
    assert_eq!(
        PlayerSettings::default().tap_dash_mode,
        TapDashMode::DoubleTap
    );
    for (mode, text) in [
        (TapDashMode::Off, "off"),
        (TapDashMode::DoubleTap, "double_tap"),
        (TapDashMode::AutoFar, "auto_far"),
    ] {
        let settings = PlayerSettings {
            tap_dash_mode: mode,
            ..PlayerSettings::default()
        };
        let written = settings.to_text();
        assert!(
            written.contains(&format!("\ntap_dash_mode={text}\n")),
            "{written}"
        );
        assert_eq!(PlayerSettings::parse(&written).tap_dash_mode, mode);
        let parsed = PlayerSettings::parse(&format!("tap_dash_mode= {} \n", text.to_uppercase()));
        assert_eq!(parsed.tap_dash_mode, mode, "case and blanks");
    }
}

#[test]
fn a_tap_dash_mode_that_makes_no_sense_keeps_the_one_below_it() {
    let parsed = PlayerSettings::parse("tap_dash_mode=sprint\n");
    assert_eq!(parsed.tap_dash_mode, TapDashMode::DoubleTap);
    assert!(parsed.unknown.is_empty(), "a known key");
    let base = PlayerSettings {
        tap_dash_mode: TapDashMode::Off,
        ..PlayerSettings::default()
    };
    let game = PlayerSettings::parse_override(&base, "tap_dash_mode=sprint\n");
    assert_eq!(game.tap_dash_mode, TapDashMode::Off);
}

#[test]
fn the_quick_bar_is_on_by_default_and_round_trips() {
    assert!(PlayerSettings::default().quick_bar);
    for (on, text) in [(true, "1"), (false, "0")] {
        let settings = PlayerSettings {
            quick_bar: on,
            ..PlayerSettings::default()
        };
        let written = settings.to_text();
        assert!(
            written.contains(&format!("\nquick_bar={text}\n")),
            "{written}"
        );
        assert_eq!(PlayerSettings::parse(&written).quick_bar, on);
    }
    let parsed = PlayerSettings::parse("quick_bar=0\n");
    assert!(!parsed.quick_bar);
    assert!(parsed.unknown.is_empty(), "a known key");
    // A value that makes no sense keeps the one below it.
    assert!(PlayerSettings::parse("quick_bar=maybe\n").quick_bar);
}

#[test]
fn the_ui_size_reads_its_names_and_snaps_an_old_factor_to_the_nearest_preset() {
    let read = |value: &str| PlayerSettings::parse(&format!("ui_scale={value}\n")).ui_scale;
    for (value, size) in [
        ("small", UiSize::Small),
        ("Compact", UiSize::Small),
        ("MEDIUM", UiSize::Medium),
        ("normal", UiSize::Medium),
        (" large ", UiSize::Large),
        ("0.75", UiSize::Small),
        ("0.85", UiSize::Small),
        ("0.92", UiSize::Small),
        ("0.925", UiSize::Medium),
        ("1.00", UiSize::Medium),
        ("1.10", UiSize::Medium),
        ("1.15", UiSize::Large),
        ("1.20", UiSize::Large),
        ("1.50", UiSize::Large),
        ("9", UiSize::Large),
    ] {
        assert_eq!(UiSize::from_text(value), Some(size), "{value}");
        assert!((read(value) - size.scale()).abs() < 1e-6, "{value}");
    }
    // Nonsense keeps the default.
    for value in ["huge", "", "NaN", "inf"] {
        assert_eq!(UiSize::from_text(value), None, "{value}");
        assert!((read(value) - 1.0).abs() < 1e-6, "{value}");
    }
    assert_eq!(
        UiSize::ALL.map(UiSize::scale),
        [0.85, 1.0, 1.20],
        "Small, Medium, Large"
    );
    assert_eq!(UiSize::default(), UiSize::Medium);
    assert_eq!(UiSize::from_scale(f32::NAN), UiSize::Medium);
}

#[test]
fn a_ui_scale_off_the_presets_is_written_as_its_nearest_preset() {
    for (held, written) in [
        (0.75, "0.85"),
        (1.25, "1.20"),
        (1.0, "1.00"),
        (f32::NAN, "1.00"),
    ] {
        let settings = PlayerSettings {
            ui_scale: held,
            ..PlayerSettings::default()
        };
        assert!(
            settings
                .to_text()
                .contains(&format!("ui_scale={written}\n")),
            "{held}"
        );
    }
}

#[test]
fn the_automatic_style_follows_the_directions_of_the_hero() {
    let auto = DpadStyle::Automatic;
    assert_eq!(PlayerSettings::default().dpad_style, auto);
    assert_eq!(auto.for_hero_directions(8), DpadStyle::Octagon8Way);
    for other in [0, 4, 6] {
        assert_eq!(auto.for_hero_directions(other), DpadStyle::Automatic);
    }
    assert_eq!(
        DpadStyle::Joystick.for_hero_directions(8),
        DpadStyle::Joystick
    );
    // Under a finger the automatic control stays what it was; a chosen style is the chosen one.
    let held = Some(DpadStyle::Cross4Way);
    assert_eq!(auto.on_screen(8, held), DpadStyle::Cross4Way);
    assert_eq!(auto.on_screen(8, None), DpadStyle::Octagon8Way);
    assert_eq!(DpadStyle::Joystick.on_screen(8, held), DpadStyle::Joystick);
}

#[test]
fn a_saved_cross_is_kept_under_the_automatic_default() {
    for text in ["dpad_style=cross_4way\n", "dpad_style=4way\n"] {
        assert_eq!(PlayerSettings::parse(text).dpad_style, DpadStyle::Cross4Way);
    }
    assert_eq!(PlayerSettings::parse("").dpad_style, DpadStyle::Automatic);
    let written = PlayerSettings::default().to_text();
    assert!(written.contains("dpad_style=automatic\n"));
    assert_eq!(
        PlayerSettings::parse("dpad_style=auto\n").dpad_style,
        DpadStyle::Automatic
    );
}

#[test]
fn the_update_versions_are_the_apps_and_survive_a_save_and_a_load() {
    let settings = PlayerSettings {
        known_update_tag: "v0.2.0".to_owned(),
        dismissed_update_tag: "v0.1.5".to_owned(),
        ..PlayerSettings::default()
    };
    assert_eq!(PlayerSettings::parse(&settings.to_text()), settings);
    assert!(!PlayerSettings::default().to_text().contains("update_tag"));
    let odd = PlayerSettings::parse("known_update=<b>\ndismissed_update=a b\n");
    assert_eq!(
        (
            odd.known_update_tag.as_str(),
            odd.dismissed_update_tag.as_str()
        ),
        ("", "")
    );

    let layered =
        PlayerSettings::parse_override(&settings, "known_update=v9.0.0\ndismissed_update=v9.0.0\n");
    assert_eq!(layered.known_update_tag, "v0.2.0");
    assert_eq!(layered.dismissed_update_tag, "v0.1.5");

    let mut stale = PlayerSettings::default();
    stale.keep_update_state_from(&settings);
    assert_eq!(stale, settings);
}
