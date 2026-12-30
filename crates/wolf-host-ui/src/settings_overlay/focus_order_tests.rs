//! The order of the rows. A pad or a keyboard walks `SettingsTab::rows`, and the Slint page rings
//! the row whose `focused-row` is the walker's position, so the two must number the rows the same
//! way the page draws them: top to bottom. The pages' sources are read here and held to the list.

use super::*;
use pretty_assertions::assert_eq;

/// One `FocusFrame` of a page: the row number it answers to, and the label its row shows (a
/// `Shown.*-label` name for the rows a pack renames).
#[derive(Debug, PartialEq, Eq)]
struct Framed {
    row: usize,
    label: String,
}

const PAGES: [(SettingsTab, &str); 5] = [
    (
        SettingsTab::Controls,
        include_str!("../../../wolf-ui/ui/settings/controls_tab.slint"),
    ),
    (
        SettingsTab::Touch,
        include_str!("../../../wolf-ui/ui/settings/touch_tab.slint"),
    ),
    (
        SettingsTab::Display,
        include_str!("../../../wolf-ui/ui/settings/display_tab.slint"),
    ),
    (
        SettingsTab::Audio,
        include_str!("../../../wolf-ui/ui/settings/audio_tab.slint"),
    ),
    (
        SettingsTab::System,
        concat!(
            include_str!("../../../wolf-ui/ui/settings/language_section.slint"),
            include_str!("../../../wolf-ui/ui/settings/system_tab.slint"),
        ),
    ),
];

/// The row number a `focused: root.focused-row == N;` line names.
fn row_of(line: &str) -> Option<usize> {
    line.trim()
        .strip_prefix("focused: root.focused-row == ")?
        .strip_suffix(';')?
        .parse()
        .ok()
}

/// `source` with each property of `Tr` written as the English text it holds.
fn spelled(source: &str) -> String {
    let english = wolf_text::Table::parse(wolf_text::ENGLISH).expect("the English table");
    let mut parts = source.split("Tr.");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(part.len());
        let (key, rest) = part.split_at(end);
        match english.get(key) {
            Some(text) if !rest.starts_with('(') => out.extend(["\"", text, "\""]),
            _ => out.extend(["Tr.", key]),
        }
        out.push_str(rest);
    }
    out
}

/// The frames of a page in the order the source draws them, which is top to bottom.
fn frames(source: &str) -> Vec<Framed> {
    let mut found = Vec::new();
    let source = spelled(source);
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.trim_end().ends_with("FocusFrame {") {
            continue;
        }
        let row = lines
            .next()
            .and_then(row_of)
            .expect("a frame starts with its focused row");
        let label = lines
            .by_ref()
            .find_map(|inner| {
                inner
                    .trim()
                    .strip_prefix("label: ")
                    .map(|text| text.trim_end_matches(';').trim_matches('"').to_owned())
            })
            .expect("a frame holds a labelled row");
        found.push(Framed { row, label });
    }
    found
}

/// What each tab draws, top to bottom: the setting and the label its Slint row carries.
fn drawn(tab: SettingsTab) -> Vec<(Setting, &'static str)> {
    use Setting::*;
    match tab {
        SettingsTab::Controls => vec![
            (PadLayout, "Layout"),
            (DpadStyle, "Control Type"),
            (ButtonLayout, "Button layout"),
            (LeftHanded, "Left-Handed"),
            (PadOpacity, "Pad Opacity"),
            (PadScale, "Pad Size"),
            (Haptics, "Haptics"),
            (GamepadConfirm, "Confirm Button"),
            (KeyConfirm, "Shown.key-confirm-label"),
            (KeyCancel, "Shown.key-cancel-label"),
            (KeySub, "Shown.key-sub-label"),
        ],
        SettingsTab::Touch => vec![
            (TapAssist, "Tap Assist"),
            (TapToWalk, "Tap to Walk"),
            (TapDash, "Tap-to-Walk Dash"),
            (TapToInteract, "Tap to Interact"),
            (ProbeTaps, "Menu Tap Probing"),
            (MarginTaps, "Margin Tap to Advance"),
            (LongPress, "Long Press"),
            (SwipeStep, "Swipe Sensitivity"),
            (TwoFingerCancel, "Two-Finger Cancel"),
            (QuickBar, "Quick Actions"),
        ],
        SettingsTab::Display => vec![
            (ExtendMap, "Extend Map (Widescreen)"),
            (ScaleMode, "Scale Mode"),
            (TextureFilter, "Texture Filter"),
            (ThemeMode, "Theme Mode"),
            (UiSize, "UI Size"),
            (DiagnosticHud, "Diagnostic HUD"),
            (HudCorner, "HUD Corner"),
        ],
        SettingsTab::Audio => vec![
            (MasterVolume, "Master Volume"),
            (BgmVolume, "BGM Volume"),
            (SeVolume, "SE Volume"),
            (UiSounds, "UI Sounds"),
            (SoundFont, "SoundFont"),
        ],
        SettingsTab::System => vec![
            (MenuLanguage, "Language"),
            (DeveloperOptions, "Developer Mode"),
            (DiagnosticPanel, "Diagnostic Panel"),
            (NoClip, "No-Clip Mode"),
            (FastForward, "Fast-Forward (Hotkey Multiplier)"),
            (ShowCollision, "Show Collision"),
            (ShowEventIds, "Show Event IDs"),
        ],
    }
}

#[test]
fn every_page_numbers_its_rows_top_to_bottom_as_the_list_walks_them() {
    for (tab, source) in PAGES {
        let expected = drawn(tab);
        let framed = frames(source);
        assert_eq!(
            framed.iter().map(|f| f.row).collect::<Vec<_>>(),
            (0..expected.len()).collect::<Vec<_>>(),
            "{tab:?}: the frames count their rows 0, 1, 2 ... in the order they are drawn"
        );
        assert_eq!(
            framed.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(),
            expected.iter().map(|(_, label)| *label).collect::<Vec<_>>(),
            "{tab:?}: the rows are drawn in the order of the list"
        );
        assert_eq!(
            tab.rows(true),
            expected
                .iter()
                .map(|&(setting, _)| setting)
                .collect::<Vec<_>>(),
            "{tab:?}: the list walks the rows in the order they are drawn"
        );
    }
}

#[test]
fn a_walk_down_a_page_visits_the_rows_in_the_order_they_are_drawn() {
    // A phone, which shows every row.
    let policy = SettingsPolicy::unpackaged(TargetPlatform::Android);
    let pages = Pages::of(&policy);
    for (tab, source) in PAGES {
        let drawn = frames(source);
        let walked: Vec<Option<(SettingsTab, usize)>> = (0..drawn.len())
            .map(|row| pages.locate(&policy, tab, true, row))
            .collect();
        let expected: Vec<Option<(SettingsTab, usize)>> =
            (0..drawn.len()).map(|row| Some((tab, row))).collect();
        assert_eq!(
            walked, expected,
            "{tab:?}: the nth row of the walk rings the nth frame"
        );
    }
}

#[test]
fn the_ring_is_drawn_by_the_control_of_each_row_not_by_the_row() {
    for (tab, source) in PAGES {
        for frame in frames(source) {
            let rings = source
                .lines()
                .filter(|line| row_of(line) == Some(frame.row))
                .count();
            assert!(
                rings >= 2,
                "{tab:?}: row {} ({}) tells its frame and its control that it is focused",
                frame.row,
                frame.label
            );
        }
    }
}

#[test]
fn the_controls_page_draws_touch_then_controller_then_keyboard() {
    let source = spelled(include_str!(
        "../../../wolf-ui/ui/settings/controls_tab.slint"
    ));
    let at = |needle: &str| {
        source
            .find(needle)
            .unwrap_or_else(|| panic!("the Controls page has {needle}"))
    };
    let order = [
        "title: \"TOUCH CONTROLS\"",
        "label: \"Customize Touch Layout\"",
        "label: \"Layout\"",
        "label: \"Control Type\"",
        "label: \"Left-Handed\"",
        "label: \"Pad Opacity\"",
        "label: \"Pad Size\"",
        "label: \"Haptics\"",
        "title: \"CONTROLLER\"",
        "label: \"Confirm Button\"",
        "title: \"GAMEPAD REMAPPING\"",
        "text: root.gamepad-picker-open ? \"Close\" : \"+ Add Key\"",
        "text: \"Reset\"",
        "title: \"KEYBOARD\"",
        "label: Shown.key-confirm-label",
        "label: Shown.key-cancel-label",
        "label: Shown.key-sub-label",
    ];
    let places: Vec<usize> = order.iter().map(|needle| at(needle)).collect();
    let mut sorted = places.clone();
    sorted.sort_unstable();
    assert_eq!(places, sorted, "the page draws {order:?} top to bottom");
}

/// A player with only a controller can change the theme and the menus' language.
#[test]
fn a_controller_reaches_the_theme_and_the_language_and_changes_them() {
    let mut overlay = SettingsOverlay::new();
    let mut settings = PlayerSettings {
        theme_mode: ThemeMode::Dark,
        ..PlayerSettings::default()
    };
    for (tab, downs) in [(SettingsTab::Display, 3), (SettingsTab::System, 0)] {
        overlay.open(tab);
        for _ in 0..downs {
            overlay.handle_nav(SettingsNav::Down, &mut settings, &[]);
        }
        overlay.handle_nav(SettingsNav::Right, &mut settings, &[]);
    }
    assert_eq!(settings.theme_mode, ThemeMode::Light);
    assert_eq!(settings.menu_language, MenuLanguage::English);
}
