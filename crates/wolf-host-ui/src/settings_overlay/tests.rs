use super::*;
use pretty_assertions::assert_eq;
use wolf_text::tr;

const SIZES: [(u32, u32); 6] = [
    (640, 480),
    (1280, 720),
    (1920, 1080),
    (2344, 2156),
    (3840, 2160),
    (320, 240),
];

fn buffer(width: u32, height: u32, fill: Color) -> Vec<Color> {
    vec![fill; width as usize * height as usize]
}

fn open_on(tab: SettingsTab) -> SettingsOverlay {
    let mut overlay = SettingsOverlay::new();
    overlay.open(tab);
    overlay
}

fn nav(overlay: &mut SettingsOverlay, settings: &mut PlayerSettings, input: SettingsNav) -> bool {
    overlay.handle_nav(input, settings, &[])
}

fn center(bounds: HudBounds) -> (i32, i32) {
    (
        bounds.x + i32::try_from(bounds.width / 2).unwrap(),
        bounds.y + i32::try_from(bounds.height / 2).unwrap(),
    )
}

fn click(overlay: &mut SettingsOverlay, settings: &mut PlayerSettings, (x, y): (i32, i32)) -> bool {
    overlay.handle_click(x, y, settings, 1280, 720, &[])
}

#[test]
fn state_machine_opens_closes_and_toggles() {
    let mut overlay = SettingsOverlay::new();
    assert!(!overlay.is_open());
    assert_eq!(overlay.active_tab(), None);
    assert_eq!(overlay.selected_row(), None);

    overlay.open(SettingsTab::Audio);
    assert!(overlay.is_open());
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
    assert_eq!(overlay.selected_row(), Some(0));

    overlay.close();
    assert!(!overlay.is_open());

    // It opens again on the tab it showed last.
    overlay.toggle();
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
    assert_eq!(overlay.last_tab(), SettingsTab::Audio);
    overlay.toggle();
    assert!(!overlay.is_open());
    let mut fresh = SettingsOverlay::new();
    assert_eq!(fresh.last_tab(), SettingsTab::Controls);
    fresh.toggle();
    assert_eq!(fresh.active_tab(), Some(SettingsTab::Controls));
}

#[test]
fn tab_names_rows_and_cycling() {
    let names: Vec<_> = SettingsTab::ORDER.iter().map(SettingsTab::name).collect();
    assert_eq!(names, ["Controls", "Touch", "Display", "Audio", "System"]);

    // The developer rows (no-clip, fast-forward, the two overlays and the panel) follow the
    // Developer Mode switch on the System tab once it is on, and no other tab changes.
    let counts: Vec<_> = SettingsTab::ORDER
        .iter()
        .map(|tab| (tab.row_count(false), tab.row_count(true)))
        .collect();
    assert_eq!(counts, [(11, 11), (10, 10), (7, 7), (5, 5), (2, 7)]);

    // The cycle wraps over the five tabs, locked or not.
    assert_eq!(SettingsTab::System.next(), SettingsTab::Controls);
    assert_eq!(SettingsTab::Controls.prev(), SettingsTab::System);
    assert_eq!(SettingsTab::Audio.next(), SettingsTab::System);
    assert_eq!(SettingsTab::Display.next(), SettingsTab::Audio);
    assert_eq!(SettingsTab::Display.prev(), SettingsTab::Touch);
}

#[test]
fn nav_is_ignored_while_closed() {
    let mut overlay = SettingsOverlay::new();
    let mut settings = PlayerSettings::default();
    for input in [SettingsNav::Down, SettingsNav::Confirm, SettingsNav::Back] {
        assert!(!nav(&mut overlay, &mut settings, input));
    }
    assert!(!overlay.is_open());
    assert_eq!(settings, PlayerSettings::default());
}

#[test]
fn up_and_down_wrap_within_the_tab() {
    let mut overlay = open_on(SettingsTab::Display);
    let mut settings = PlayerSettings::default();
    assert!(nav(&mut overlay, &mut settings, SettingsNav::Up));
    assert_eq!(overlay.selected_row(), Some(6));
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    assert_eq!(overlay.selected_row(), Some(0));
    for _ in 0..6 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert_eq!(overlay.selected_row(), Some(6));
}

#[test]
fn tab_switching_resets_the_row_and_skips_the_locked_tab() {
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings::default();
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    assert_eq!(overlay.selected_row(), Some(1));

    nav(&mut overlay, &mut settings, SettingsNav::NextTab);
    assert_eq!(overlay.active_tab(), Some(SettingsTab::System));
    assert_eq!(overlay.selected_row(), Some(0));
    nav(&mut overlay, &mut settings, SettingsNav::PrevTab);
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));

    // Unlocking the developer rows adds no tab.
    settings.developer_options = true;
    nav(&mut overlay, &mut settings, SettingsNav::NextTab);
    nav(&mut overlay, &mut settings, SettingsNav::NextTab);
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Controls));
}

#[test]
fn back_closes() {
    let mut overlay = open_on(SettingsTab::Touch);
    let mut settings = PlayerSettings::default();
    assert!(nav(&mut overlay, &mut settings, SettingsNav::Back));
    assert!(!overlay.is_open());
}

#[test]
fn volume_steps_by_five_and_clamps() {
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings::default();
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.master_volume, 95);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.master_volume, 100);

    settings.master_volume = 3;
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.master_volume, 0);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.master_volume, 0);

    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.bgm_volume, 95);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.se_volume, 95);
}

#[test]
fn opacity_and_scale_clamp_without_float_drift() {
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    for _ in 0..controls_row(Setting::PadOpacity) {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    for _ in 0..30 {
        nav(&mut overlay, &mut settings, SettingsNav::Left);
    }
    assert_eq!(settings.pad_opacity, 0.10);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.pad_opacity, 0.15);
    for _ in 0..30 {
        nav(&mut overlay, &mut settings, SettingsNav::Right);
    }
    assert_eq!(settings.pad_opacity, 1.00);

    nav(&mut overlay, &mut settings, SettingsNav::Down);
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Left);
    }
    assert_eq!(settings.pad_scale, 0.60);
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Right);
    }
    assert_eq!(settings.pad_scale, 1.50);
}

#[test]
fn long_press_and_fast_forward_clamp() {
    let mut overlay = open_on(SettingsTab::Touch);
    let mut settings = PlayerSettings::default();
    for _ in 0..6 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.long_press_ms, 550);
    for _ in 0..60 {
        nav(&mut overlay, &mut settings, SettingsNav::Left);
    }
    assert_eq!(settings.long_press_ms, 200);
    for _ in 0..60 {
        nav(&mut overlay, &mut settings, SettingsNav::Right);
    }
    assert_eq!(settings.long_press_ms, 2000);

    settings.developer_options = true;
    overlay.open(SettingsTab::System);
    // Past the language, the Developer Mode switch, the diagnostic panel and the no-clip row: fast-forward.
    for _ in 0..4 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Right);
    }
    assert_eq!(settings.fast_forward_speed, 10);
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Left);
    }
    assert_eq!(settings.fast_forward_speed, 2);
}

#[test]
fn off_grid_values_snap_to_the_nearest_step() {
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings {
        master_volume: 47,
        ..PlayerSettings::default()
    };
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.master_volume, 50);
}

#[test]
fn toggles_flip_on_left_right_and_confirm() {
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    for _ in 0..controls_row(Setting::LeftHanded) {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert!(!settings.left_handed);
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(settings.left_handed);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert!(!settings.left_handed);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert!(settings.left_handed);
}

#[test]
fn choices_cycle_with_wrap_around() {
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    // The layout is the Controls tab's first row, above the control type.
    assert_eq!(controls_row(Setting::PadLayout), 0);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.pad_layout, PadLayout::Off);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert_eq!(settings.pad_layout, PadLayout::Off);

    // The control type is the row under it, five choices that wrap both ways.
    for _ in 0..controls_row(Setting::DpadStyle) - controls_row(Setting::PadLayout) {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert_eq!(settings.dpad_style, DpadStyle::Automatic);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.dpad_style, DpadStyle::DynamicJoystick);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.dpad_style, DpadStyle::Automatic);
    for expected in [
        DpadStyle::Cross4Way,
        DpadStyle::Octagon8Way,
        DpadStyle::Joystick,
        DpadStyle::DynamicJoystick,
        DpadStyle::Automatic,
    ] {
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert_eq!(settings.dpad_style, expected);
    }

    // Extend Map heads the Display tab, then the scale mode and the filter.
    overlay.open(SettingsTab::Display);
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(settings.extend_map);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert!(!settings.extend_map);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.scale_mode, ScaleMode::Stretch);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    for expected in [
        FilterMode::SharpBilinear,
        FilterMode::Linear,
        FilterMode::CrtScanlines,
        FilterMode::LcdGrid,
        FilterMode::Nearest,
    ] {
        if expected != FilterMode::SharpBilinear {
            nav(&mut overlay, &mut settings, SettingsNav::Right);
        }
        assert_eq!(settings.filter_mode, expected);
    }
    // Past the theme and UI Size rows to the HUD.
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(settings.hud_mode, HudMode::Detailed);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.hud_corner, HudCorner::BottomLeft);
}

#[test]
fn the_tap_dash_row_cycles_its_three_modes_both_ways_and_resets() {
    let mut overlay = open_on(SettingsTab::Touch);
    let mut settings = PlayerSettings::default();
    // Under Tap to Walk.
    for _ in 0..2 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert_eq!(settings.tap_dash_mode, TapDashMode::DoubleTap);
    assert_eq!(Setting::TapDash.choice_text(&settings), "Double-Tap");
    for (input, mode, text) in [
        (SettingsNav::Right, TapDashMode::AutoFar, "Auto Far"),
        (SettingsNav::Right, TapDashMode::Off, "Off"),
        (SettingsNav::Left, TapDashMode::AutoFar, "Auto Far"),
        (SettingsNav::Confirm, TapDashMode::Off, "Off"),
    ] {
        nav(&mut overlay, &mut settings, input);
        assert_eq!(settings.tap_dash_mode, mode, "{input:?}");
        assert_eq!(Setting::TapDash.choice_text(&settings), text);
    }
    nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);
    assert_eq!(settings.tap_dash_mode, TapDashMode::DoubleTap);
}

#[test]
fn soundfont_cycles_through_builtin_and_listed_files() {
    let fonts = vec!["a.sf2".to_owned(), "b.sf2".to_owned()];
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings::default();
    // Past the three volumes and the UI Sounds switch.
    for _ in 0..4 {
        overlay.handle_nav(SettingsNav::Down, &mut settings, &fonts);
    }
    let mut seen = Vec::new();
    for _ in 0..3 {
        overlay.handle_nav(SettingsNav::Right, &mut settings, &fonts);
        seen.push(settings.soundfont.clone());
    }
    assert_eq!(
        seen,
        [
            SoundFontChoice::File("a.sf2".to_owned()),
            SoundFontChoice::File("b.sf2".to_owned()),
            SoundFontChoice::Builtin,
        ]
    );
    overlay.handle_nav(SettingsNav::Left, &mut settings, &fonts);
    assert_eq!(
        settings.soundfont,
        SoundFontChoice::File("b.sf2".to_owned())
    );

    // A file that was removed: forward restarts at the built-in one, back ends at the last.
    settings.soundfont = SoundFontChoice::File("gone.sf2".to_owned());
    overlay.handle_nav(SettingsNav::Right, &mut settings, &fonts);
    assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
    settings.soundfont = SoundFontChoice::File("gone.sf2".to_owned());
    overlay.handle_nav(SettingsNav::Left, &mut settings, &fonts);
    assert_eq!(
        settings.soundfont,
        SoundFontChoice::File("b.sf2".to_owned())
    );

    // With no files there is only the built-in one.
    settings.soundfont = SoundFontChoice::Builtin;
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
}

#[test]
fn soundfont_names_that_escape_the_folder_are_never_offered() {
    let fonts = vec!["../evil.sf2".to_owned(), "ok.sf2".to_owned()];
    assert_eq!(
        cycle_soundfont(&SoundFontChoice::Builtin, &fonts, true),
        SoundFontChoice::File("ok.sf2".to_owned())
    );
}

#[test]
fn the_developer_rows_follow_the_gate_and_keep_the_row_in_range() {
    let mut overlay = open_on(SettingsTab::System);
    let mut settings = PlayerSettings::default();
    // Locked: the language and the Developer Mode switch, and Up wraps to the switch.
    nav(&mut overlay, &mut settings, SettingsNav::Up);
    assert_eq!(overlay.selected_row(), Some(1));
    // Turning the gate on brings five more rows in.
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(settings.developer_options);
    for _ in 0..5 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert_eq!(overlay.selected_row(), Some(6));
    assert_eq!(SettingsTab::System.rows(true)[1], Setting::DeveloperOptions);
    // Switching the gate off pulls the row back in.
    overlay.select_row(1);
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(!settings.developer_options);
    overlay.select_row(6);
    overlay.clamp_row(&settings);
    assert_eq!(overlay.selected_row(), Some(1));
}

#[test]
fn up_from_the_first_system_row_wraps_to_the_diagnostic_panel_when_unlocked() {
    let mut overlay = open_on(SettingsTab::System);
    let mut settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    nav(&mut overlay, &mut settings, SettingsNav::Up);
    assert_eq!(overlay.selected_row(), Some(6));
}

#[test]
fn resetting_the_system_tab_resets_the_developer_rows_but_not_their_gate() {
    let mut overlay = open_on(SettingsTab::System);
    let mut settings = PlayerSettings {
        developer_options: true,
        no_clip: true,
        show_collision: true,
        show_event_ids: true,
        fast_forward_speed: 8,
        scale_mode: ScaleMode::Stretch,
        ..PlayerSettings::default()
    };
    nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);
    let defaults = PlayerSettings::default();
    assert_eq!(
        settings.scale_mode,
        ScaleMode::Stretch,
        "the Display tab is not this tab's"
    );
    assert!(!settings.no_clip);
    assert!(!settings.show_collision && !settings.show_event_ids);
    assert_eq!(settings.fast_forward_speed, defaults.fast_forward_speed);
    assert!(
        settings.developer_options,
        "the rows stay where the player found them"
    );

    // Locked, the rows are not there to reset.
    let mut locked = PlayerSettings {
        no_clip: true,
        ..PlayerSettings::default()
    };
    nav(&mut overlay, &mut locked, SettingsNav::ResetDefaults);
    assert!(locked.no_clip);
}

#[test]
fn the_diagnostic_panel_row_follows_the_developer_mode_switch_on_the_unlocked_system_tab() {
    let rows = SettingsTab::System.rows(true);
    assert_eq!(rows.get(2).copied(), Some(Setting::DiagnosticPanel));
    assert_eq!(Setting::DiagnosticPanel.label(), "Diagnostic Panel");
    assert_eq!(Setting::DeveloperOptions.label(), "Developer Mode");
    assert!(
        !SettingsTab::System
            .rows(false)
            .contains(&Setting::DiagnosticPanel),
        "locked: no developer rows"
    );
    for tab in [
        SettingsTab::Controls,
        SettingsTab::Touch,
        SettingsTab::Display,
        SettingsTab::Audio,
    ] {
        assert!(
            !tab.rows(true).contains(&Setting::DiagnosticPanel),
            "{tab:?} holds no developer row"
        );
    }
}

#[test]
fn confirming_the_diagnostic_panel_row_asks_for_the_panel_once() {
    let mut overlay = open_on(SettingsTab::System);
    let mut settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    assert!(!overlay.take_open_diagnostic());
    // The panel row is the one under the Developer Mode switch.
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    nav(&mut overlay, &mut settings, SettingsNav::Down);
    let before = settings.clone();
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert!(!overlay.take_open_diagnostic(), "arrows only select");
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(overlay.take_open_diagnostic());
    assert!(!overlay.take_open_diagnostic(), "taken once");
    assert_eq!(settings, before, "the button edits no setting");
}

#[test]
fn other_developer_rows_never_ask_for_the_panel() {
    let mut overlay = open_on(SettingsTab::System);
    let mut settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    // From the row under the panel to the last one.
    overlay.select_row(3);
    for _ in 0..4 {
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert!(!overlay.take_open_diagnostic());
}

#[test]
fn clicking_the_diagnostic_panel_row_asks_for_the_panel() {
    let (w, h) = (1280, 720);
    let mut settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    let mut overlay = open_on(SettingsTab::System);
    // The gate is the second row of the page.
    let gate = center(SettingsOverlay::row_bounds(w, h, 1));
    assert!(click(&mut overlay, &mut settings, gate));
    assert!(!overlay.take_open_diagnostic(), "row 1 is the gate");
    assert!(!settings.developer_options, "which the press flipped off");
    settings.developer_options = true;

    // The panel row is the third of the page.
    let button = center(SettingsOverlay::row_bounds(w, h, 2));
    assert!(click(&mut overlay, &mut settings, button));
    assert!(overlay.take_open_diagnostic());
}

#[test]
fn the_open_label_is_drawn_on_the_diagnostic_panel_row() {
    let (w, h) = (1280, 720);
    let settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    let mut overlay = open_on(SettingsTab::System);
    overlay.select_row(2);
    let mut other = buffer(w, h, Color::BLACK);
    overlay.render(
        &mut OverlayCanvas::from_slice(w, h, &mut other),
        &settings,
        &[],
    );
    let row = SettingsOverlay::row_bounds(w, h, 2);
    let accent_in_row = |pixels: &[Color]| {
        let mut n = 0;
        for y in row.y..row.y + i32::try_from(row.height).unwrap() {
            for x in row.x..row.x + i32::try_from(row.width).unwrap() {
                let at = usize::try_from(y).unwrap() * w as usize + usize::try_from(x).unwrap();
                n += usize::from(pixels[at] == ACCENT);
            }
        }
        n
    };
    assert!(accent_in_row(&other) > 0, "the Open text is accent blue");
}

#[test]
fn reset_touches_only_the_active_tab() {
    let mut settings = PlayerSettings {
        // Audio, to be reset.
        master_volume: 10,
        bgm_volume: 20,
        se_volume: 30,
        soundfont: SoundFontChoice::File("x.sf2".to_owned()),
        // Controls and Display, to be left alone.
        pad_layout: PadLayout::Off,
        pad_opacity: 0.8,
        left_handed: true,
        scale_mode: ScaleMode::Stretch,
        hud_mode: HudMode::Detailed,
        // Not on any tab.
        shared_folder_asked: true,
        unknown: vec![("k".to_owned(), "v".to_owned())],
        ..PlayerSettings::default()
    };
    let before = settings.clone();

    let mut overlay = open_on(SettingsTab::Audio);
    nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);

    let defaults = PlayerSettings::default();
    assert_eq!(settings.master_volume, defaults.master_volume);
    assert_eq!(settings.bgm_volume, defaults.bgm_volume);
    assert_eq!(settings.se_volume, defaults.se_volume);
    assert_eq!(settings.soundfont, defaults.soundfont);
    let expected = PlayerSettings {
        master_volume: defaults.master_volume,
        bgm_volume: defaults.bgm_volume,
        se_volume: defaults.se_volume,
        soundfont: defaults.soundfont.clone(),
        ..before
    };
    assert_eq!(settings, expected);
}

#[test]
fn reset_covers_every_row_of_every_tab_and_does_nothing_while_closed() {
    for tab in SettingsTab::ORDER {
        let mut settings = PlayerSettings {
            pad_layout: PadLayout::Off,
            pad_opacity: 0.9,
            pad_scale: 1.4,
            left_handed: true,
            haptics: false,
            tap_assist: !PlayerSettings::default().tap_assist,
            tap_to_walk: false,
            tap_dash_mode: TapDashMode::AutoFar,
            tap_to_interact: false,
            probe_taps: false,
            margin_taps: false,
            long_press_ms: 900,
            swipe_step_mm: 13.0,
            two_finger_cancel: false,
            quick_bar: false,
            scale_mode: ScaleMode::Stretch,
            filter_mode: FilterMode::Linear,
            hud_mode: HudMode::Standard,
            hud_corner: HudCorner::BottomRight,
            master_volume: 1,
            bgm_volume: 2,
            se_volume: 3,
            soundfont: SoundFontChoice::File("f.sf2".to_owned()),
            developer_options: true,
            no_clip: true,
            fast_forward_speed: 9,
            show_collision: true,
            show_event_ids: true,
            ..PlayerSettings::default()
        };
        let changed = settings.clone();
        SettingsOverlay::new().reset_current_tab(&mut settings);
        assert_eq!(settings, changed);

        open_on(tab).reset_current_tab(&mut settings);
        // Every row of the tab is back at its default: another reset changes nothing, and a
        // field on another tab keeps its edit.
        let defaults = PlayerSettings::default();
        for setting in tab.rows(true) {
            // The gate of the developer rows keeps the player's choice through a reset of
            // the tab that shows them.
            if *setting == Setting::DeveloperOptions {
                assert!(settings.developer_options, "{tab:?}: the gate stays on");
                continue;
            }
            let mut probe = defaults.clone();
            setting.reset(&mut probe, &settings);
            assert_eq!(probe, defaults, "{tab:?} / {setting:?}");
        }
        assert_ne!(settings, defaults, "{tab:?} must not reset the others");
    }
}

#[test]
fn clicking_a_tab_header_switches_to_it() {
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    overlay.select_row(3);
    let layout = Layout::new(1280, 720);
    let (_, audio) = layout.tab_rects(&SettingsTab::ORDER)[3].unwrap();
    assert!(click(&mut overlay, &mut settings, center(audio)));
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
    assert_eq!(overlay.selected_row(), Some(0));

    // The fifth header is the System tab, where the developer rows live.
    assert_eq!(
        layout
            .tab_rects(&SettingsTab::ORDER)
            .iter()
            .flatten()
            .count(),
        5
    );
    let (tab, system) = layout.tab_rects(&SettingsTab::ORDER)[4].unwrap();
    assert_eq!(tab, SettingsTab::System);
    click(&mut overlay, &mut settings, center(system));
    assert_eq!(overlay.active_tab(), Some(SettingsTab::System));
    let (tab, display) = layout.tab_rects(&SettingsTab::ORDER)[2].unwrap();
    assert_eq!(tab, SettingsTab::Display);
    click(&mut overlay, &mut settings, center(display));
    assert_eq!(overlay.active_tab(), Some(SettingsTab::Display));
}

#[test]
fn clicking_close_buttons_and_the_backdrop_closes() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    for target in [
        center(layout.close_x),
        center(layout.close),
        (2, 2),
        (1277, 717),
    ] {
        let mut overlay = open_on(SettingsTab::Touch);
        assert!(click(&mut overlay, &mut settings, target), "{target:?}");
        assert!(!overlay.is_open(), "{target:?}");
    }

    // A press on the card's own padding is consumed and keeps it open.
    let mut overlay = open_on(SettingsTab::Touch);
    let blank = (layout.card.x + 1, layout.card.y + 1);
    assert!(click(&mut overlay, &mut settings, blank));
    assert!(overlay.is_open());

    // Outside the canvas is not ours.
    assert!(!overlay.handle_click(-1, 5, &mut settings, 1280, 720, &[]));
    assert!(!overlay.handle_click(5, 720, &mut settings, 1280, 720, &[]));
    assert!(overlay.is_open());

    // Closed: nothing is consumed.
    overlay.close();
    assert!(!click(&mut overlay, &mut settings, (640, 360)));
}

#[test]
fn clicking_the_reset_button_resets_the_tab() {
    let layout = Layout::new(1280, 720);
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings {
        master_volume: 20,
        pad_opacity: 0.9,
        ..PlayerSettings::default()
    };
    assert!(click(&mut overlay, &mut settings, center(layout.reset)));
    assert_eq!(settings.master_volume, 100);
    assert_eq!(settings.pad_opacity, 0.9);
    assert!(overlay.is_open());
}

#[test]
fn clicking_a_slider_track_sets_the_value_from_the_fraction() {
    let layout = Layout::new(1280, 720);
    let mut overlay = open_on(SettingsTab::Audio);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(0);
    let track = layout.track(layout.control(row));
    let y = row.y + 3;

    let track_w = i32::try_from(track.width).unwrap();

    click(&mut overlay, &mut settings, (track.x, y));
    assert_eq!(settings.master_volume, 0);
    click(&mut overlay, &mut settings, (track.x + track_w / 2, y));
    assert_eq!(settings.master_volume, 50);
    click(&mut overlay, &mut settings, (track.x + track_w - 1, y));
    assert_eq!(settings.master_volume, 100);

    // The row under the press is selected; the label side of the row does not edit.
    let second = layout.row_rect(1);
    click(
        &mut overlay,
        &mut settings,
        (track.x + track_w / 4, second.y + 3),
    );
    assert_eq!(overlay.selected_row(), Some(1));
    assert_eq!(settings.bgm_volume, 25);
    click(&mut overlay, &mut settings, (second.x + 4, second.y + 3));
    assert_eq!(settings.bgm_volume, 25);
}

#[test]
fn clicking_toggles_and_choice_arrows() {
    let layout = Layout::new(1280, 720);
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();

    // Anywhere on a toggle row flips it.
    let left_handed = layout.row_rect(controls_row(Setting::LeftHanded));
    click(&mut overlay, &mut settings, center(left_handed));
    assert!(settings.left_handed);
    click(
        &mut overlay,
        &mut settings,
        (left_handed.x + 2, left_handed.y + 2),
    );
    assert!(!settings.left_handed);

    // The arrows of a choice row.
    let layout_row = layout.row_rect(controls_row(Setting::PadLayout));
    let control = layout.control(layout_row);
    let y = layout_row.y + 3;
    click(&mut overlay, &mut settings, (control.x + 2, y));
    assert_eq!(settings.pad_layout, PadLayout::Off);
    click(
        &mut overlay,
        &mut settings,
        (control.x + i32::try_from(control.width).unwrap() - 2, y),
    );
    assert_eq!(settings.pad_layout, PadLayout::Classic);
    click(&mut overlay, &mut settings, (control.x + 70, y));
    assert_eq!(settings.pad_layout, PadLayout::Off);
    // The label is not a control.
    click(&mut overlay, &mut settings, (layout_row.x + 4, y));
    assert_eq!(settings.pad_layout, PadLayout::Off);
}

/// Opens `tab` and presses `at`, as a finger going down.
fn press_on(tab: SettingsTab, settings: &mut PlayerSettings, at: (i32, i32)) -> SettingsOverlay {
    let mut overlay = open_on(tab);
    assert!(click(&mut overlay, settings, at));
    overlay
}

fn drag(overlay: &mut SettingsOverlay, settings: &mut PlayerSettings, (x, y): (i32, i32)) -> bool {
    overlay.handle_drag(x, y, settings, 1280, 720)
}

#[test]
fn dragging_over_a_toggle_row_never_flips_it() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(controls_row(Setting::LeftHanded));
    // The press flips it once; every move of the finger after it leaves it be.
    let mut overlay = press_on(SettingsTab::Controls, &mut settings, center(row));
    assert!(settings.left_handed);
    let right = row.x + i32::try_from(row.width).unwrap() - 2;
    for at in [center(row), (row.x + 2, row.y + 2), (right, row.y + 2)] {
        assert!(!drag(&mut overlay, &mut settings, at));
    }
    assert!(settings.left_handed, "a drag must not flip a toggle");

    // And with no press before it at all.
    let mut settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Controls);
    for _ in 0..5 {
        drag(&mut overlay, &mut settings, center(row));
    }
    assert_eq!(settings, PlayerSettings::default());
}

#[test]
fn dragging_over_a_choice_row_never_cycles_it() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(controls_row(Setting::PadLayout));
    let control = layout.control(row);
    let y = row.y + 3;
    let mut overlay = open_on(SettingsTab::Controls);
    let ends = [
        (control.x + 2, y),
        (control.x + i32::try_from(control.width).unwrap() - 2, y),
        center(control),
    ];
    for at in ends {
        assert!(!drag(&mut overlay, &mut settings, at));
    }
    assert_eq!(settings.pad_layout, PlayerSettings::default().pad_layout);

    // A press on the arrow cycles once; the finger sliding over the arrows after it does not.
    assert!(click(&mut overlay, &mut settings, ends[0]));
    let cycled = settings.pad_layout;
    assert_ne!(cycled, PlayerSettings::default().pad_layout);
    for at in ends {
        drag(&mut overlay, &mut settings, at);
    }
    assert_eq!(settings.pad_layout, cycled);
}

#[test]
fn dragging_over_a_slider_follows_the_pointer() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(0);
    let track = layout.track(layout.control(row));
    let track_w = i32::try_from(track.width).unwrap();
    let y = row.y + 3;
    let mut overlay = open_on(SettingsTab::Audio);

    // No press needed: the slider under the pointer is the one.
    assert!(drag(
        &mut overlay,
        &mut settings,
        (track.x + track_w / 2, y)
    ));
    assert_eq!(settings.master_volume, 50);
    assert!(drag(
        &mut overlay,
        &mut settings,
        (track.x + track_w / 4, y)
    ));
    assert_eq!(settings.master_volume, 25);
    // The selection does not move with a drag, only a press selects.
    assert_eq!(overlay.selected_row(), Some(0));
}

#[test]
fn a_drag_that_began_on_a_slider_stays_on_it_and_holds_at_the_ends() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(1);
    let track = layout.track(layout.control(row));
    let track_w = i32::try_from(track.width).unwrap();
    let mut overlay = press_on(
        SettingsTab::Audio,
        &mut settings,
        (track.x + track_w / 2, row.y + 3),
    );
    assert_eq!(settings.bgm_volume, 50);

    // The finger leaves the row up and down and runs past both ends of the track.
    assert!(drag(
        &mut overlay,
        &mut settings,
        (track.x + track_w + 400, row.y - 200)
    ));
    assert_eq!(settings.bgm_volume, 100);
    assert!(drag(
        &mut overlay,
        &mut settings,
        (track.x - 400, row.y + 200)
    ));
    assert_eq!(settings.bgm_volume, 0);
    assert_eq!(settings.master_volume, 100, "the other sliders are left be");

    // Over a toggle row a slider drag still edits the slider alone.
    let mut settings = PlayerSettings::default();
    let slider = layout.row_rect(controls_row(Setting::PadOpacity));
    let track = layout.track(layout.control(slider));
    let mut overlay = press_on(
        SettingsTab::Controls,
        &mut settings,
        (track.x + 1, slider.y + 3),
    );
    let toggle = layout.row_rect(controls_row(Setting::LeftHanded));
    drag(&mut overlay, &mut settings, center(toggle));
    assert!(!settings.left_handed);
    assert_ne!(settings.pad_opacity, PlayerSettings::default().pad_opacity);
}

#[test]
fn a_press_elsewhere_ends_the_slider_drag() {
    let layout = Layout::new(1280, 720);
    let mut settings = PlayerSettings::default();
    let row = layout.row_rect(0);
    let track = layout.track(layout.control(row));
    let mut overlay = press_on(SettingsTab::Audio, &mut settings, (track.x, row.y + 3));
    // A press on a tab header latches nothing: row 0 of the new tab is not dragged.
    let (_, audio) = layout.tab_rects(&SettingsTab::ORDER)[3].unwrap();
    assert!(click(&mut overlay, &mut settings, center(audio)));
    let before = settings.clone();
    assert!(!drag(&mut overlay, &mut settings, (track.x + 30, 5)));
    assert_eq!(settings, before);
}

#[test]
fn dragging_over_tabs_buttons_and_blanks_does_nothing() {
    let layout = Layout::new(1280, 720);
    for tab in [SettingsTab::Controls, SettingsTab::Audio] {
        let mut settings = PlayerSettings::default();
        let mut overlay = open_on(tab);
        let (_, header) = layout.tab_rects(&SettingsTab::ORDER)[2].unwrap();
        let targets = [
            center(layout.close_x),
            center(layout.close),
            center(layout.reset),
            center(header),
            (layout.card.x + 1, layout.card.y + 1),
            (2, 2),
            (-5, 9000),
        ];
        for at in targets {
            assert!(!drag(&mut overlay, &mut settings, at), "{tab:?} {at:?}");
        }
        assert_eq!(settings, PlayerSettings::default(), "{tab:?}");
        assert_eq!(
            overlay.active_tab(),
            Some(tab),
            "a drag never switches tabs"
        );
        assert!(overlay.is_open(), "a drag never closes the modal");
    }

    // A closed modal takes no drag.
    let mut settings = PlayerSettings::default();
    let mut overlay = SettingsOverlay::new();
    assert!(!drag(&mut overlay, &mut settings, (640, 360)));
}

#[test]
fn the_modal_scales_from_a_240_pixel_baseline() {
    // A high-density phone gets 4 where the HUD's 480 baseline gave 2.
    assert_eq!(ui_scale(1060, 2376), 2);
    assert_eq!(modal_scale(1060, 2376), 4);
    assert!(Layout::new(1060, 2376).scale >= 4);
    assert_eq!(Layout::new(2376, 1060).scale, 4);
    assert_eq!(modal_scale(1080, 1920), 4);
    assert_eq!(modal_scale(1280, 720), 3);
    assert_eq!(modal_scale(3840, 2160), 9);
    // Never so large that the card outgrows the window, and never below 1.
    assert_eq!(modal_scale(4000, 400), 1);
    assert_eq!(modal_scale(4000, 500), 2);
    assert_eq!(modal_scale(4000, 1000), 4);
    assert_eq!(modal_scale(0, 0), 1);
    assert_eq!(modal_scale(100, 100), 1);
    // A window too narrow for the larger scale takes the largest that holds the rows.
    assert_eq!(Layout::new(640, 480).scale, 1);
}

#[test]
fn rows_are_comfortable_touch_targets() {
    const { assert!(ROW_H >= 18) };
    let layout = Layout::new(1060, 2376);
    for index in 0..5 {
        assert!(layout.row_rect(index).height >= layout.m(16));
    }
}

const PHONES: [(u32, u32); 6] = [
    (1060, 2376),
    (2376, 1060),
    (720, 1280),
    (1080, 1920),
    (1600, 2560),
    (2400, 1080),
];

fn inside(outer: HudBounds, inner: HudBounds) -> bool {
    let (right, bottom) = (
        i64::from(inner.x) + i64::from(inner.width),
        i64::from(inner.y) + i64::from(inner.height),
    );
    inner.x >= outer.x
        && inner.y >= outer.y
        && right <= i64::from(outer.x) + i64::from(outer.width)
        && bottom <= i64::from(outer.y) + i64::from(outer.height)
}

#[test]
fn the_card_and_everything_on_it_fit_the_window_at_every_size() {
    let sizes = SIZES.into_iter().chain(PHONES).chain([(1920, 1080)]);
    for (w, h) in sizes {
        let layout = Layout::new(w, h);
        let window = HudBounds {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        assert!(
            inside(window, layout.card),
            "{w}x{h} card {:?}",
            layout.card
        );
        let mut parts = vec![layout.close_x, layout.reset, layout.close];
        parts.extend(
            layout
                .tab_rects(&SettingsTab::ORDER)
                .into_iter()
                .flatten()
                .map(|(_, b)| b),
        );
        parts.extend((0..5).map(|i| layout.row_rect(i)));
        for part in parts {
            assert!(
                inside(layout.card, part),
                "{w}x{h} {part:?} leaves the card"
            );
        }
    }
}

#[test]
fn labels_never_run_into_their_controls() {
    for (w, h) in SIZES.into_iter().chain(PHONES) {
        let layout = Layout::new(w, h);
        // The 320 x 240 window is smaller than any card that holds a one-line row.
        if !layout.stacked && layout.card.width < layout.m(WIDE_MIN) {
            continue;
        }
        for tab in SettingsTab::ORDER {
            for (index, setting) in tab.rows(true).iter().copied().enumerate() {
                let row = layout.row_rect(index);
                let label = layout.label(row);
                let control = layout.control(row);
                let ink =
                    i64::from(text_width(setting.label(), layout.scale)) + i64::from(layout.m(4));
                if layout.stacked {
                    assert!(
                        inside(
                            label,
                            HudBounds {
                                width: u32::try_from(ink).unwrap(),
                                height: 1,
                                ..label
                            }
                        ),
                        "{w}x{h} {tab:?} {index}"
                    );
                    assert!(i64::from(control.y) >= i64::from(label.y) + i64::from(label.height));
                } else {
                    assert!(
                        i64::from(row.x) + ink <= i64::from(control.x),
                        "{w}x{h} {tab:?} row {index} label runs into its control"
                    );
                }
            }
        }
    }
}

#[test]
fn narrow_phones_get_stacked_rows_and_wrapped_tabs() {
    let portrait = Layout::new(1060, 2376);
    assert!(portrait.stacked);
    assert_eq!(portrait.scale, 4);
    let tabs: Vec<_> = portrait
        .tab_rects(&SettingsTab::ORDER)
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(tabs.len(), 5);
    let lines = tabs
        .iter()
        .map(|(_, b)| b.y)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(lines.len(), 2, "the pills wrap onto a second line");

    // A wide window keeps one line per row and one for the tabs.
    let landscape = Layout::new(2376, 1060);
    assert!(!landscape.stacked);
    let tabs = landscape
        .tab_rects(&SettingsTab::ORDER)
        .into_iter()
        .flatten();
    let lines = tabs
        .map(|(_, b)| b.y)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(lines.len(), 1);
}

#[test]
fn stacked_rows_press_on_the_lower_line_and_select_on_the_upper() {
    let (w, h) = (1060, 2376);
    let layout = Layout::new(w, h);
    assert!(layout.stacked);
    let press = |overlay: &mut SettingsOverlay, settings: &mut PlayerSettings, at: (i32, i32)| {
        overlay.handle_click(at.0, at.1, settings, w, h, &[])
    };

    // Choice: the lower line holds the arrows; the label line only selects.
    let mut settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Controls);
    let row = layout.row_rect(controls_row(Setting::PadLayout));
    let control = layout.control(row);
    press(&mut overlay, &mut settings, (control.x + 2, row.y + 2));
    assert_eq!(settings.pad_layout, PlayerSettings::default().pad_layout);
    press(&mut overlay, &mut settings, (control.x + 2, control.y + 2));
    assert_eq!(settings.pad_layout, PadLayout::Off);
    let right = control.x + i32::try_from(control.width).unwrap() - 2;
    press(&mut overlay, &mut settings, (right, control.y + 2));
    assert_eq!(settings.pad_layout, PadLayout::Classic);

    // Toggle: anywhere on the row.
    press(
        &mut overlay,
        &mut settings,
        center(layout.row_rect(controls_row(Setting::LeftHanded))),
    );
    assert!(settings.left_handed);

    // Slider: the label line sets nothing, the track on the lower line does, and a drag
    // follows the finger across the whole card width.
    let slider = layout.row_rect(controls_row(Setting::PadOpacity));
    let track = layout.track(layout.control(slider));
    let track_w = i32::try_from(track.width).unwrap();
    let before = settings.pad_opacity;
    press(
        &mut overlay,
        &mut settings,
        (track.x + track_w - 1, slider.y + 2),
    );
    assert_eq!(settings.pad_opacity, before);
    press(
        &mut overlay,
        &mut settings,
        (track.x + track_w - 1, track.y + 2),
    );
    assert_eq!(settings.pad_opacity, 1.0);
    assert!(overlay.handle_drag(track.x, track.y + 2, &mut settings, w, h));
    assert_eq!(settings.pad_opacity, 0.1, "the lowest opacity");
    assert!(
        i64::from(track.width) > i64::from(layout.m(TRACK_W)),
        "the stacked track is longer"
    );
}

#[test]
fn the_wide_footer_holds_reset_launcher_and_close_apart_in_that_order() {
    for (w, h) in SIZES {
        let layout = Layout::new(w, h);
        if layout.stacked {
            continue;
        }
        let end = |b: HudBounds| i64::from(b.x) + i64::from(b.width);
        assert!(
            end(layout.reset) <= i64::from(layout.launcher.x),
            "{w}x{h} reset runs into the launcher button"
        );
        assert!(
            end(layout.launcher) <= i64::from(layout.close.x),
            "{w}x{h} launcher runs into the close button"
        );
        assert!(inside(layout.card, layout.launcher), "{w}x{h}");
        assert_eq!(layout.reset.y, layout.launcher.y);
        assert_eq!(layout.launcher.y, layout.close.y);
    }
}

#[test]
fn clicking_return_to_launcher_closes_the_modal_and_asks_once() {
    for (w, h) in SIZES.into_iter().chain(PHONES) {
        let layout = Layout::new(w, h);
        let mut settings = PlayerSettings::default();
        let mut overlay = open_on(SettingsTab::Display);
        assert!(!overlay.take_return_to_launcher());
        let (x, y) = center(layout.launcher);
        assert!(
            overlay.handle_click(x, y, &mut settings, w, h, &[]),
            "{w}x{h}"
        );
        assert!(!overlay.is_open(), "{w}x{h}");
        assert!(overlay.take_return_to_launcher(), "{w}x{h}");
        assert!(!overlay.take_return_to_launcher(), "{w}x{h}");
        assert_eq!(settings, PlayerSettings::default());
    }
}

#[test]
fn the_other_footer_buttons_never_ask_to_return() {
    let (w, h) = (1060, 2376);
    let layout = Layout::new(w, h);
    let mut settings = PlayerSettings::default();
    for button in [layout.reset, layout.close, layout.close_x] {
        let mut overlay = open_on(SettingsTab::Audio);
        let (x, y) = center(button);
        overlay.handle_click(x, y, &mut settings, w, h, &[]);
        assert!(!overlay.take_return_to_launcher());
    }
}

#[test]
fn the_keyboard_never_asks_to_return() {
    let mut overlay = open_on(SettingsTab::Controls);
    let mut settings = PlayerSettings::default();
    for input in [
        SettingsNav::Confirm,
        SettingsNav::Back,
        SettingsNav::ResetDefaults,
    ] {
        nav(&mut overlay, &mut settings, input);
    }
    assert!(!overlay.take_return_to_launcher());
}

#[test]
fn reset_tab_puts_back_the_rows_only_the_slint_modal_shows() {
    let mut settings = PlayerSettings {
        pad_confirm_cancel_swap: true,
        fast_forward_latch: true,
        ..PlayerSettings::default()
    };
    open_on(SettingsTab::Audio).reset_current_tab(&mut settings);
    assert!(settings.pad_confirm_cancel_swap && settings.fast_forward_latch);
    open_on(SettingsTab::Controls).reset_current_tab(&mut settings);
    assert!(!settings.pad_confirm_cancel_swap);
    assert!(settings.fast_forward_latch);
    open_on(SettingsTab::System).reset_current_tab(&mut settings);
    assert!(!settings.fast_forward_latch);
}

#[test]
fn reset_tab_on_the_display_tab_puts_the_ui_size_back_to_medium() {
    assert!(SettingsTab::Display.rows(false).contains(&Setting::UiSize));
    assert_eq!(Setting::UiSize.kind(), Kind::Choice);
    assert_eq!(Setting::UiSize.label(), "UI Size");
    let mut settings = PlayerSettings {
        ui_scale: 1.2,
        ..PlayerSettings::default()
    };
    assert_eq!(Setting::UiSize.choice_text(&settings), "Large");
    open_on(SettingsTab::Display).reset_current_tab(&mut settings);
    assert!((settings.ui_scale - 1.0).abs() < f32::EPSILON);
    assert_eq!(Setting::UiSize.choice_text(&settings), "Medium");
    // Another tab's reset leaves the size alone.
    settings.ui_scale = 0.85;
    open_on(SettingsTab::Audio).reset_current_tab(&mut settings);
    assert!((settings.ui_scale - 0.85).abs() < f32::EPSILON);
    assert_eq!(Setting::UiSize.choice_text(&settings), "Small");
}

#[test]
fn reset_tab_on_the_display_tab_puts_back_the_smoothness_settings() {
    let defaults = PlayerSettings::default();
    let edited = PlayerSettings {
        frame_interpolation: !defaults.frame_interpolation,
        subpixel_scrolling: !defaults.subpixel_scrolling,
        camera_smoothing: wolf_host::settings::CameraSmoothing::Smooth,
        ..PlayerSettings::default()
    };
    // A packaged game's "Reset Tab" covers these rows; an unpackaged game's leaves them alone.
    let open_commercial = |tab: SettingsTab| {
        let policy = wolf_host::pack_config::PackConfig::from_preset(
            wolf_host::pack_config::PackPreset::Commercial,
        )
        .resolve(wolf_host::pack_config::TargetPlatform::Desktop);
        let mut overlay = SettingsOverlay::with_policy(policy);
        overlay.open(tab);
        overlay
    };
    let mut settings = edited.clone();
    open_on(SettingsTab::Display).reset_current_tab(&mut settings);
    assert_eq!(settings, edited);
    open_commercial(SettingsTab::Audio).reset_current_tab(&mut settings);
    assert_eq!(settings.frame_interpolation, edited.frame_interpolation);
    assert_eq!(settings.subpixel_scrolling, edited.subpixel_scrolling);
    assert_eq!(settings.camera_smoothing, edited.camera_smoothing);

    open_commercial(SettingsTab::Display).reset_current_tab(&mut settings);
    assert_eq!(settings.frame_interpolation, defaults.frame_interpolation);
    assert_eq!(settings.subpixel_scrolling, defaults.subpixel_scrolling);
    assert_eq!(settings.camera_smoothing, defaults.camera_smoothing);
}

#[test]
fn the_extend_map_row_toggles_on_the_display_tab_and_resets() {
    let (w, h) = (1060, 2376);
    let layout = Layout::new(w, h);
    let row = layout.row_rect(0);
    assert_eq!(SettingsTab::Display.rows(false)[0], Setting::ExtendMap);
    let mut settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Display);
    let (x, y) = center(row);
    overlay.handle_click(x, y, &mut settings, w, h, &[]);
    assert!(settings.extend_map);
    overlay.reset_current_tab(&mut settings);
    assert!(!settings.extend_map);
}

#[test]
fn no_bracketed_labels_remain() {
    for label in [
        tr::settings_reset_tab(),
        tr::settings_return_to_launcher(),
        tr::settings_close(),
        tr::settings_open(),
        tr::settings_diagnostic_panel(),
    ] {
        assert!(!label.contains(['[', ']']), "{label}");
    }
}

#[test]
fn stacked_footer_buttons_are_full_width_and_apart() {
    let layout = Layout::new(1060, 2376);
    assert!(layout.stacked);
    assert_eq!(layout.reset.width, layout.close.width);
    assert_eq!(layout.reset.width, layout.launcher.width);
    let below = |upper: HudBounds, lower: HudBounds| {
        lower.y >= upper.y + i32::try_from(upper.height).unwrap()
    };
    assert!(below(layout.reset, layout.launcher));
    assert!(below(layout.launcher, layout.close));
    let mut settings = PlayerSettings {
        master_volume: 20,
        ..PlayerSettings::default()
    };
    let mut overlay = open_on(SettingsTab::Audio);
    assert!(overlay.handle_click(
        center(layout.reset).0,
        center(layout.reset).1,
        &mut settings,
        1060,
        2376,
        &[]
    ));
    assert_eq!(settings.master_volume, 100);
    assert!(overlay.is_open());
    overlay.handle_click(
        center(layout.close).0,
        center(layout.close).1,
        &mut settings,
        1060,
        2376,
        &[],
    );
    assert!(!overlay.is_open());
}

#[test]
fn the_stacked_modal_draws_on_a_phone() {
    let (w, h) = (1060, 2376);
    let settings = PlayerSettings {
        developer_options: true,
        ..PlayerSettings::default()
    };
    for tab in SettingsTab::ORDER {
        let mut pixels = buffer(w, h, Color::rgb(40, 60, 80));
        let before = pixels.clone();
        open_on(tab).render(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &settings,
            &[],
        );
        assert!(pixels != before, "{tab:?}");
    }
}

fn rendered(w: u32, h: u32, back: Color) -> (Vec<Color>, Layout) {
    let mut pixels = buffer(w, h, back);
    open_on(SettingsTab::Controls).render(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        &PlayerSettings::default(),
        &[],
    );
    (pixels, Layout::new(w, h))
}

fn at(pixels: &[Color], w: u32, x: i32, y: i32) -> Color {
    pixels[usize::try_from(y).unwrap() * w as usize + usize::try_from(x).unwrap()]
}

fn brightness(color: Color) -> u32 {
    u32::from(color.r) + u32::from(color.g) + u32::from(color.b)
}

#[test]
fn the_card_casts_a_shadow_that_fades_with_distance() {
    let (w, h) = (1280, 720);
    let (pixels, layout) = rendered(w, h, Color::WHITE);
    let card = layout.card;
    let mid = card.y + i32::try_from(card.height / 2).unwrap();
    let near = brightness(at(&pixels, w, card.x - 2, mid));
    let farther = brightness(at(
        &pixels,
        w,
        card.x - i32::try_from(layout.m(10)).unwrap(),
        mid,
    ));
    let outside = brightness(at(&pixels, w, 2, mid));
    assert!(near < farther, "{near} {farther}");
    assert!(farther < outside, "{farther} {outside}");
}

#[test]
fn the_card_deepens_from_top_to_bottom() {
    let (w, h) = (1280, 720);
    let (pixels, layout) = rendered(w, h, Color::BLACK);
    let card = layout.card;
    let x = card.x + i32::try_from(layout.m(2)).unwrap();
    let top = at(
        &pixels,
        w,
        x,
        card.y + i32::try_from(card.height / 5).unwrap(),
    );
    let bottom = at(
        &pixels,
        w,
        x,
        card.y + i32::try_from(card.height * 4 / 5).unwrap(),
    );
    assert!(brightness(top) > brightness(bottom), "{top:?} {bottom:?}");
}

#[test]
fn the_active_tab_is_a_sky_gradient() {
    let (w, h) = (1280, 720);
    let (pixels, layout) = rendered(w, h, Color::BLACK);
    let (_, tab) = layout.tab_rects(&SettingsTab::ORDER)[0].unwrap();
    let x = tab.x + i32::try_from(layout.m(2)).unwrap();
    let top = at(&pixels, w, x, tab.y + i32::try_from(layout.m(4)).unwrap());
    let bottom = at(&pixels, w, x, tab.y + i32::try_from(layout.m(12)).unwrap());
    assert!(top.r > bottom.r && top.g > bottom.g, "{top:?} {bottom:?}");
    assert!(top.b > 200 && bottom.b > 200, "still sky blue");
}

#[test]
fn the_footer_buttons_carry_their_icons() {
    let (w, h) = (1280, 720);
    let (with_icons, layout) = rendered(w, h, Color::BLACK);
    assert!(!layout.stacked);
    for button in [layout.reset, layout.launcher, layout.close] {
        // Left of the label sits the icon: bright pixels where a plain button has none.
        let left = button.x + i32::try_from(layout.m(4)).unwrap();
        let right = left + i32::try_from(layout.m(FOOTER_ICON)).unwrap();
        let lit = (button.y..button.y + i32::try_from(button.height).unwrap())
            .flat_map(|y| (left..right).map(move |x| (x, y)))
            .filter(|&(x, y)| brightness(at(&with_icons, w, x, y)) > 600)
            .count();
        assert!(lit > 10, "{button:?} has no icon");
    }
}

#[test]
fn a_cramped_footer_drops_the_icons_and_keeps_the_labels_apart() {
    let layout = Layout::new(320, 240);
    assert!(!layout.stacked);
    let widest = text_width(tr::settings_return_to_launcher(), layout.scale) + layout.m(8);
    assert_eq!(layout.launcher.width, widest, "no icon slot");
}

#[test]
fn the_choice_arrows_are_vector_chevrons() {
    let (w, h) = (1280, 720);
    let settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Display);
    overlay.select_row(0);
    let mut pixels = buffer(w, h, Color::BLACK);
    overlay.render(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        &settings,
        &[],
    );
    let layout = Layout::new(w, h);
    let rows = SettingsTab::Display.rows(false);
    let index = rows
        .iter()
        .position(|row| row.kind() == Kind::Choice)
        .expect("the Display tab has a choice row");
    let control = layout.control(layout.row_rect(index));
    let accent_near = |cx: i32| {
        let reach = i32::try_from(layout.m(5)).unwrap();
        let cy = control.y + i32::try_from(control.height / 2).unwrap();
        (cy - reach..=cy + reach)
            .flat_map(|y| (cx - reach..=cx + reach).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&pixels, w, x, y).b > 150)
            .count()
    };
    let arrow = i32::try_from(layout.m(ARROW_W)).unwrap();
    assert!(accent_near(control.x + arrow / 2) > 4);
    assert!(accent_near(control.x + i32::try_from(control.width).unwrap() - arrow / 2) > 4);
}

#[test]
fn row_bounds_are_the_rows_the_modal_hit_tests() {
    let (w, h) = (1280, 720);
    let layout = Layout::new(w, h);
    for index in 0..5 {
        let bounds = SettingsOverlay::row_bounds(w, h, index);
        assert!(inside(layout.card, bounds));
        assert_eq!(bounds, layout.row_rect(index));
    }
}

#[test]
fn closed_render_writes_nothing() {
    for (w, h) in SIZES {
        let grey = Color::rgb(90, 90, 90);
        let mut pixels = buffer(w, h, grey);
        let before = pixels.clone();
        SettingsOverlay::new().render(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &PlayerSettings::default(),
            &[],
        );
        assert!(pixels == before, "{w}x{h} was written while closed");
    }
}

#[test]
fn open_render_draws_and_survives_every_size_tab_and_gate() {
    let fonts = vec!["a-very-long-soundfont-file-name.sf2".to_owned()];
    for (w, h) in SIZES {
        for unlocked in [false, true] {
            for tab in SettingsTab::ORDER {
                let mut settings = PlayerSettings {
                    developer_options: unlocked,
                    soundfont: SoundFontChoice::File(fonts[0].clone()),
                    ..PlayerSettings::default()
                };
                let mut overlay = open_on(tab);
                overlay.select_row(99);
                let mut pixels = buffer(w, h, Color::rgb(40, 60, 80));
                let before = pixels.clone();
                overlay.render(
                    &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                    &settings,
                    &fonts,
                );
                assert!(pixels != before, "{w}x{h} {tab:?} drew nothing");
                // The backdrop dims the whole window, the card its middle.
                assert!(pixels.first().unwrap().r < 40, "{w}x{h}");
                // And every input stays in range at this size.
                settings.developer_options = unlocked;
                for nav_input in [SettingsNav::Down, SettingsNav::Right] {
                    overlay.handle_nav(nav_input, &mut settings, &fonts);
                }
                overlay.handle_click(w as i32 / 2, h as i32 / 2, &mut settings, w, h, &fonts);
            }
        }
    }
}

#[test]
fn render_tolerates_degenerate_canvases() {
    let overlay = open_on(SettingsTab::Controls);
    let settings = PlayerSettings::default();
    overlay.render(
        &mut OverlayCanvas::from_slice(0, 0, &mut []),
        &settings,
        &[],
    );
    overlay.render(
        &mut OverlayCanvas::from_slice(5, 5, &mut []),
        &settings,
        &[],
    );
    let mut short = buffer(640, 10, Color::BLACK);
    overlay.render(
        &mut OverlayCanvas::from_slice(640, 480, &mut short),
        &settings,
        &[],
    );
    let mut overlay = overlay;
    let mut settings = settings;
    assert!(overlay.handle_click(1, 1, &mut settings, 5, 5, &[]));
}

#[test]
fn the_card_stays_inside_the_window_from_vga_up() {
    for (w, h) in SIZES.into_iter().filter(|&(w, _)| w >= 640) {
        let card = Layout::new(w, h).card;
        let right = i64::from(card.x) + i64::from(card.width);
        let bottom = i64::from(card.y) + i64::from(card.height);
        assert!(card.x >= 0 && card.y >= 0, "{w}x{h}");
        assert!(right <= i64::from(w) && bottom <= i64::from(h), "{w}x{h}");
        // Centered.
        assert_eq!(card.x, i32::try_from((w - card.width) / 2).unwrap());
    }
}

#[test]
fn open_modal_shows_the_toggle_slider_and_choice_texts() {
    let settings = PlayerSettings {
        master_volume: 60,
        ..PlayerSettings::default()
    };
    assert_eq!(Setting::MasterVolume.slider_text(&settings), "60%");
    assert_eq!(Setting::PadOpacity.slider_text(&settings), "50%");
    assert_eq!(Setting::PadScale.slider_text(&settings), "1.00x");
    assert_eq!(Setting::LongPress.slider_text(&settings), "500ms");
    assert_eq!(Setting::FastForward.slider_text(&settings), "3x");
    assert_eq!(Setting::ScaleMode.choice_text(&settings), "Aspect Fit");
    assert_eq!(Setting::SoundFont.choice_text(&settings), "Built-in");
    let long = PlayerSettings {
        soundfont: SoundFontChoice::File("GeneralUser-GS-v1.471.sf2".to_owned()),
        ..PlayerSettings::default()
    };
    assert_eq!(Setting::SoundFont.choice_text(&long), "GeneralUser..");
    assert_eq!(
        Setting::SoundFont.choice_text(&long).chars().count(),
        CHOICE_CHARS
    );
}

#[test]
fn gear_sits_in_the_top_right_corner_and_is_hit_testable() {
    for (w, h) in SIZES {
        let gear = SettingsOverlay::gear_bounds(w, h);
        let scale = ui_scale(w, h);
        assert_eq!(gear.width, GEAR_W * scale);
        assert_eq!(gear.height, GEAR_H * scale);
        assert_eq!(gear.y, i32::try_from(GEAR_MARGIN * scale).unwrap());
        let right_gap = i64::from(w) - i64::from(gear.x) - i64::from(gear.width);
        assert_eq!(right_gap, i64::from(GEAR_MARGIN * scale), "{w}x{h}");

        let (cx, cy) = center(gear);
        assert!(SettingsOverlay::hit_test_gear(cx, cy, w, h));
        assert!(SettingsOverlay::hit_test_gear(gear.x, gear.y, w, h));
        assert!(!SettingsOverlay::hit_test_gear(gear.x - 1, cy, w, h));
        assert!(!SettingsOverlay::hit_test_gear(cx, gear.y - 1, w, h));
        let past = gear.x + i32::try_from(gear.width).unwrap();
        assert!(!SettingsOverlay::hit_test_gear(past, cy, w, h));
        assert!(!SettingsOverlay::hit_test_gear(5, 5, w, h));
    }
}

#[test]
fn gear_draws_only_while_the_modal_is_closed() {
    let (w, h) = (1280, 720);
    let back = Color::rgb(30, 30, 30);
    let mut pixels = buffer(w, h, back);
    SettingsOverlay::new().render_gear(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        HudCorner::TopRight,
        false,
    );
    let gear = SettingsOverlay::gear_bounds(w, h);
    let touched: Vec<usize> = pixels
        .iter()
        .enumerate()
        .filter(|(_, pixel)| **pixel != back)
        .map(|(index, _)| index)
        .collect();
    assert!(!touched.is_empty());
    for index in touched {
        let (x, y) = (index % w as usize, index / w as usize);
        assert!(
            contains(gear, i32::try_from(x).unwrap(), i32::try_from(y).unwrap()),
            "({x}, {y}) is outside the gear"
        );
    }

    let mut pixels = buffer(w, h, back);
    let before = pixels.clone();
    open_on(SettingsTab::Touch).render_gear(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        HudCorner::TopRight,
        false,
    );
    assert!(pixels == before);
}

#[test]
fn gear_moves_to_the_top_left_only_for_an_active_top_right_hud() {
    for (w, h) in SIZES {
        let scale = ui_scale(w, h);
        let default = SettingsOverlay::gear_bounds(w, h);
        for corner in [
            HudCorner::TopLeft,
            HudCorner::TopRight,
            HudCorner::BottomLeft,
            HudCorner::BottomRight,
        ] {
            for active in [false, true] {
                let gear = SettingsOverlay::gear_bounds_avoiding(w, h, corner, active);
                if active && corner == HudCorner::TopRight {
                    assert_eq!(gear.x, i32::try_from(GEAR_MARGIN * scale).unwrap());
                    assert_eq!(gear.y, default.y);
                    assert_eq!((gear.width, gear.height), (default.width, default.height));
                } else {
                    assert_eq!(gear, default, "{corner:?} active={active} {w}x{h}");
                }
            }
        }
    }
}

#[test]
fn avoiding_gear_never_overlaps_the_hud_badge() {
    use wolf_render::overlay::{HudStats, hud_bounds};
    let stats = HudStats::default();
    for (w, h) in SIZES {
        for mode in [HudMode::Minimal, HudMode::Standard, HudMode::Detailed] {
            let hud = hud_bounds(w, h, mode, HudCorner::TopRight, &stats).unwrap();
            let gear = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
            let hud_right = hud.x + i32::try_from(hud.width).unwrap();
            let gear_right = gear.x + i32::try_from(gear.width).unwrap();
            assert!(
                gear_right <= hud.x || hud_right <= gear.x,
                "{mode:?} {w}x{h}"
            );
        }
    }
}

#[test]
fn avoiding_gear_hit_test_follows_its_corner() {
    let (w, h) = (1280, 720);
    let left = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
    let (cx, cy) = center(left);
    assert!(SettingsOverlay::hit_test_gear_avoiding(
        cx,
        cy,
        w,
        h,
        HudCorner::TopRight,
        true
    ));
    assert!(!SettingsOverlay::hit_test_gear(cx, cy, w, h));
    let right = SettingsOverlay::gear_bounds(w, h);
    let (rx, ry) = center(right);
    assert!(!SettingsOverlay::hit_test_gear_avoiding(
        rx,
        ry,
        w,
        h,
        HudCorner::TopRight,
        true
    ));
    assert!(SettingsOverlay::hit_test_gear_avoiding(
        rx,
        ry,
        w,
        h,
        HudCorner::TopRight,
        false
    ));
}

#[test]
fn gear_draws_inside_the_avoiding_bounds() {
    let (w, h) = (1280, 720);
    let back = Color::rgb(30, 30, 30);
    let mut pixels = buffer(w, h, back);
    SettingsOverlay::new().render_gear(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        HudCorner::TopRight,
        true,
    );
    let gear = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
    let mut touched = 0;
    for (index, pixel) in pixels.iter().enumerate() {
        if *pixel != back {
            touched += 1;
            let (x, y) = (index % w as usize, index / w as usize);
            assert!(contains(
                gear,
                i32::try_from(x).unwrap(),
                i32::try_from(y).unwrap()
            ));
        }
    }
    assert!(touched > 0);
}

/// The index of `setting` in the Controls tab's rows.
fn controls_row(setting: Setting) -> usize {
    // The overlay of these tests is a computer's, which has no Button layout row.
    SettingsTab::Controls
        .rows(false)
        .iter()
        .filter(|row| **row != Setting::ButtonLayout)
        .position(|row| *row == setting)
        .expect("a Controls row")
}

#[test]
fn the_controls_tab_lists_the_three_key_bindings() {
    for setting in [Setting::KeyConfirm, Setting::KeyCancel, Setting::KeySub] {
        assert_eq!(setting.kind(), Kind::Choice, "{setting:?}");
        controls_row(setting);
    }
    assert_eq!(Setting::KeyConfirm.label(), "Confirm Key");
    assert_eq!(Setting::KeyCancel.label(), "Cancel Key");
    assert_eq!(Setting::KeySub.label(), "Sub Key");
    let settings = PlayerSettings::default();
    assert_eq!(Setting::KeyConfirm.choice_text(&settings), "Z");
    assert_eq!(Setting::KeyCancel.choice_text(&settings), "X");
    assert_eq!(Setting::KeySub.choice_text(&settings), "C");
}

#[test]
fn a_key_row_cycles_the_curated_keys_both_ways_and_wraps() {
    let mut settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Controls);
    for _ in 0..controls_row(Setting::KeyConfirm) {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    // Z is the first bindable key: back from it wraps to the last (Esc), forward is X.
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert_eq!(Setting::KeyConfirm.choice_text(&settings), "ESC");
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.key_confirm, 144);
    // Cancel holds X, so a step forward onto X swaps: Cancel takes Confirm's old Z.
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert_eq!(settings.key_confirm, 145);
    assert_eq!(settings.key_cancel, 144);
    assert_eq!(settings.key_sub, 146);
}

#[test]
fn every_curated_key_is_a_valid_binding_with_a_name() {
    let mut settings = PlayerSettings::default();
    let mut seen = Vec::new();
    for _ in 0..KEY_CHOICES.len() {
        Setting::KeySub.adjust(&mut settings, &[], true);
        assert!(
            (100..=355).contains(&settings.key_sub),
            "{}",
            settings.key_sub
        );
        let name = Setting::KeySub.choice_text(&settings);
        assert!(!name.is_empty());
        seen.push(name);
    }
    for expected in [
        "Z", "X", "C", "A", "S", "D", "Q", "W", "E", "R", "F", "V", "SPACE", "Enter", "LShift",
        "LCtrl", "ESC",
    ] {
        assert!(seen.iter().any(|name| name == expected), "{expected}");
    }
}

#[test]
fn resetting_the_controls_tab_restores_the_default_keys() {
    let mut settings = PlayerSettings {
        key_confirm: 130,
        key_cancel: 131,
        key_sub: 132,
        ..PlayerSettings::default()
    };
    open_on(SettingsTab::Controls).reset_current_tab(&mut settings);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (144, 145, 146)
    );
}

#[test]
fn the_touch_tab_ends_with_the_quick_actions_switch() {
    assert_eq!(
        SettingsTab::Touch.rows(false).last(),
        Some(&Setting::QuickBar)
    );
    assert_eq!(Setting::QuickBar.label(), "Quick Actions");

    // It is a switch over the setting, on by default, and a reset turns it back on.
    let mut settings = PlayerSettings::default();
    assert!(settings.quick_bar);
    assert!(Setting::QuickBar.flag_value(&settings));
    Setting::QuickBar.adjust(&mut settings, &[], true);
    assert!(!settings.quick_bar);
    assert!(!Setting::QuickBar.flag_value(&settings));
    Setting::QuickBar.reset(&mut settings, &PlayerSettings::default());
    assert!(settings.quick_bar);
}

#[test]
fn the_touch_tab_lists_probing_margin_taps_and_the_swipe_step_in_its_sections() {
    assert_eq!(
        SettingsTab::Touch.rows(false),
        [
            Setting::TapAssist,
            Setting::TapToWalk,
            Setting::TapDash,
            Setting::TapToInteract,
            Setting::ProbeTaps,
            Setting::MarginTaps,
            Setting::LongPress,
            Setting::SwipeStep,
            Setting::TwoFingerCancel,
            Setting::QuickBar,
        ]
    );
    assert_eq!(Setting::ProbeTaps.label(), "Menu Tap Probing");
    assert_eq!(Setting::MarginTaps.label(), "Margin Tap to Advance");
    assert_eq!(Setting::SwipeStep.label(), "Swipe Sensitivity");

    // Two switches, on by default, which a reset turns back on.
    let defaults = PlayerSettings::default();
    let mut settings = defaults.clone();
    for setting in [Setting::ProbeTaps, Setting::MarginTaps] {
        assert_eq!(setting.kind(), Kind::Toggle);
        assert!(setting.flag_value(&settings), "{setting:?}");
        setting.adjust(&mut settings, &[], true);
        assert!(!setting.flag_value(&settings), "{setting:?}");
    }
    assert!(!settings.probe_taps && !settings.margin_taps);
    Setting::ProbeTaps.reset(&mut settings, &defaults);
    Setting::MarginTaps.reset(&mut settings, &defaults);
    assert_eq!(settings, defaults);
}

#[test]
fn the_audio_tab_lists_ui_sounds_between_the_volumes_and_the_soundfont() {
    assert_eq!(
        SettingsTab::Audio.rows(false),
        [
            Setting::MasterVolume,
            Setting::BgmVolume,
            Setting::SeVolume,
            Setting::UiSounds,
            Setting::SoundFont,
        ]
    );
    assert_eq!(Setting::UiSounds.label(), "UI Sounds");
    assert_eq!(Setting::UiSounds.key(), Some("ui_sounds"));
    assert_eq!(Setting::UiSounds.kind(), Kind::Toggle);

    let defaults = PlayerSettings::default();
    let mut settings = defaults.clone();
    assert!(Setting::UiSounds.flag_value(&settings), "on by default");
    Setting::UiSounds.adjust(&mut settings, &[], true);
    assert!(!settings.ui_sounds && !Setting::UiSounds.flag_value(&settings));
    // The game's sound effects are the volumes' alone: the switch leaves them be.
    assert_eq!(settings.se_volume, defaults.se_volume);
    Setting::UiSounds.reset(&mut settings, &defaults);
    assert_eq!(settings, defaults);
}

#[test]
fn the_swipe_sensitivity_slider_steps_whole_millimetres_from_4_to_16() {
    let mut overlay = open_on(SettingsTab::Touch);
    let mut settings = PlayerSettings::default();
    assert_eq!(Setting::SwipeStep.slider_text(&settings), "8mm");
    for _ in 0..7 {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    nav(&mut overlay, &mut settings, SettingsNav::Right);
    assert_eq!(settings.swipe_step_mm, 9.0);
    assert_eq!(Setting::SwipeStep.slider_text(&settings), "9mm");
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Left);
    }
    assert_eq!(settings.swipe_step_mm, 4.0);
    for _ in 0..20 {
        nav(&mut overlay, &mut settings, SettingsNav::Right);
    }
    assert_eq!(settings.swipe_step_mm, 16.0);
    assert_eq!(Setting::SwipeStep.slider_text(&settings), "16mm");
    Setting::SwipeStep.reset(&mut settings, &PlayerSettings::default());
    assert_eq!(settings.swipe_step_mm, 8.0);
}

#[test]
fn the_controls_tab_has_the_gamepad_confirm_button_between_the_touch_and_keyboard_rows() {
    assert_eq!(
        controls_row(Setting::Haptics) + 1,
        controls_row(Setting::GamepadConfirm)
    );
    assert_eq!(
        controls_row(Setting::GamepadConfirm) + 1,
        controls_row(Setting::KeyConfirm)
    );
    assert_eq!(
        SettingsTab::Controls.rows(false).last(),
        Some(&Setting::KeySub)
    );
    assert_eq!(controls_row(Setting::GamepadConfirm), 6);
    assert_eq!(Setting::GamepadConfirm.kind(), Kind::Choice);
    assert_eq!(Setting::GamepadConfirm.label(), "Confirm Button");

    // The pad reaches it and flips which face button confirms, either way.
    let mut settings = PlayerSettings::default();
    let mut overlay = open_on(SettingsTab::Controls);
    for _ in 0..controls_row(Setting::GamepadConfirm) {
        nav(&mut overlay, &mut settings, SettingsNav::Down);
    }
    assert_eq!(overlay.selected_row(), Some(6));
    assert_eq!(Setting::GamepadConfirm.choice_text(&settings), "Bottom (A)");
    nav(&mut overlay, &mut settings, SettingsNav::Confirm);
    assert!(settings.pad_confirm_cancel_swap);
    assert_eq!(Setting::GamepadConfirm.choice_text(&settings), "Right (B)");
    nav(&mut overlay, &mut settings, SettingsNav::Left);
    assert!(!settings.pad_confirm_cancel_swap);

    // A reset of the row puts the bottom button back.
    settings.pad_confirm_cancel_swap = true;
    Setting::GamepadConfirm.reset(&mut settings, &PlayerSettings::default());
    assert!(!settings.pad_confirm_cancel_swap);
}

#[test]
fn setting_a_key_swaps_with_the_row_that_holds_it_and_ignores_other_rows() {
    let mut settings = PlayerSettings::default();
    Setting::KeySub.set_key(&mut settings, 144);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (146, 145, 144)
    );
    Setting::Haptics.set_key(&mut settings, 130);
    assert_eq!(
        (settings.key_confirm, settings.key_cancel, settings.key_sub),
        (146, 145, 144)
    );
}

#[test]
fn left_and_right_step_the_ui_size_through_small_medium_and_large() {
    // Row 4 of the Display tab is UI Size.
    assert_eq!(SettingsTab::Display.rows(false)[4], Setting::UiSize);
    let mut settings = PlayerSettings::default();
    let mut picks = Vec::new();
    for _ in 0..4 {
        Setting::UiSize.adjust(&mut settings, &[], true);
        picks.push((settings.ui_scale, Setting::UiSize.choice_text(&settings)));
    }
    assert_eq!(
        picks,
        [
            (1.2, "Large".to_owned()),
            (0.85, "Small".to_owned()),
            (1.0, "Medium".to_owned()),
            (1.2, "Large".to_owned())
        ],
        "on from Medium, round to Small"
    );
    Setting::UiSize.adjust(&mut settings, &[], false);
    assert_eq!(settings.ui_scale, 1.0, "back to Medium");
    // Confirm advances it as it does any choice; a factor off the presets steps from its nearest.
    settings.ui_scale = 0.75;
    assert_eq!(Setting::UiSize.choice_text(&settings), "Small");
    Setting::UiSize.adjust(&mut settings, &[], true);
    assert_eq!(settings.ui_scale, 1.0);
    assert!(Setting::UiSize.slider().is_none(), "no slider any more");
}
