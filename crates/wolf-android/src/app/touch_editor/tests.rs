use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use pretty_assertions::assert_eq;
use wolf_host::DpadStyle;
use wolf_host::custom_controls::{ButtonBehavior, ButtonShape};

use super::*;
use crate::input::PadItemKind;
use wolf_host_ui::PresetCard;

const LANDSCAPE: (u32, u32) = (2400, 1080);
const PORTRAIT: (u32, u32) = (1080, 2400);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-touch-editor-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup(stored: Option<OrientationLayout>) -> EditorSetup {
    EditorSetup {
        stored,
        options: PadOptions::default(),
        mode: PadMode::Classic,
        screen: LANDSCAPE,
        game_keys: Vec::new(),
        preset_dir: None,
        preset: TouchPreset::Automatic,
        walk_by_tap_locked_off: false,
    }
}

fn editor() -> TouchEditor {
    TouchEditor::new(setup(None))
}

/// An editor whose layout has no D-pad.
fn editor_without_dpad() -> TouchEditor {
    let mut editor = editor();
    let dpad = editor.pad().dpad().unwrap().id;
    tap_control(&mut editor, dpad);
    editor.event(EditorEvent::Delete);
    editor
}

fn button_id(editor: &TouchEditor, target: ControlTarget) -> u32 {
    editor
        .pad()
        .items()
        .iter()
        .find(|item| item.button().is_some_and(|(t, _)| t == target))
        .map(|item| item.id)
        .unwrap_or_else(|| panic!("no button for {target:?}"))
}

fn centre(editor: &TouchEditor, id: u32) -> (f64, f64) {
    let item = editor.pad().item(id).cloned().expect("the control");
    (item.circle.x, item.circle.y)
}

fn tap(editor: &mut TouchEditor, at: (f64, f64)) {
    editor.touch_down(1, at.0, at.1);
    editor.touch_up(1);
}

fn tap_control(editor: &mut TouchEditor, id: u32) {
    let at = centre(editor, id);
    tap(editor, at);
}

fn drag(editor: &mut TouchEditor, from: (f64, f64), to: (f64, f64)) {
    editor.touch_down(1, from.0, from.1);
    editor.touch_move(1, to.0, to.1);
    editor.touch_up(1);
}

/// Opens "+ Add", narrows the picker to `text` and picks the chip named `text`.
fn add(editor: &mut TouchEditor, text: &str) {
    editor.event(EditorEvent::Add);
    pick_by_query(editor, text);
}

/// Types `text` into the picker that is up and picks the chip named `text`.
fn pick_by_query(editor: &mut TouchEditor, text: &str) {
    editor.type_query(text);
    let at = editor
        .chrome()
        .popup
        .expect("the picker")
        .items
        .iter()
        .position(|item| item == text)
        .unwrap_or_else(|| panic!("no chip {text}"));
    editor.event(EditorEvent::Pick(at));
}

/// The popup that is up.
fn popup(editor: &TouchEditor) -> EditorPopup {
    editor.chrome().popup.expect("the picker")
}

#[test]
fn it_starts_from_the_standard_pad_of_the_game() {
    let editor = editor();
    let standard = HudLayout::with_options(LANDSCAPE.0, LANDSCAPE.1, &PadOptions::default());
    let pad = editor.pad();
    assert_eq!(pad.items().len(), 5, "the D-pad and the four buttons");
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1.5 && (a.1 - b.1).abs() < 1.5;
    let dpad = pad.dpad().expect("a D-pad");
    assert!(near(
        (dpad.circle.x, dpad.circle.y),
        (standard.dpad.x, standard.dpad.y)
    ));
    assert!((dpad.circle.radius - standard.dpad.radius).abs() < 0.5);
    for (control, target) in [
        (TouchControl::Confirm, ControlTarget::Confirm),
        (TouchControl::Cancel, ControlTarget::Cancel),
        (TouchControl::Sub, ControlTarget::Sub),
        (TouchControl::Dash, ControlTarget::Dash),
    ] {
        let want = standard.button(control).expect("shown");
        let got = pad.item(button_id(&editor, target)).expect("placed");
        assert!(
            near((got.circle.x, got.circle.y), (want.x, want.y)),
            "{target:?}"
        );
        assert!((got.circle.radius - want.radius).abs() < 0.5, "{target:?}");
    }
    assert_eq!(editor.result(), None, "nothing customized yet");
}

#[test]
fn it_follows_the_left_hand_and_the_buttons_the_game_wants() {
    let options = PadOptions {
        left_handed: true,
        ..PadOptions::default()
    };
    let editor = TouchEditor::new(EditorSetup {
        options,
        mode: PadMode::Two,
        ..setup(None)
    });
    let pad = editor.pad();
    assert_eq!(pad.items().len(), 3, "the D-pad, Confirm and Cancel");
    assert!(
        pad.dpad().unwrap().circle.x > f64::from(LANDSCAPE.0) / 2.0,
        "D-pad on the right"
    );
    let confirm = pad
        .item(button_id(&editor, ControlTarget::Confirm))
        .unwrap();
    assert!(
        confirm.circle.x < f64::from(LANDSCAPE.0) / 2.0,
        "buttons on the left"
    );
}

#[test]
fn it_keeps_a_dpad_for_the_dynamic_joystick() {
    let options = PadOptions {
        style: DpadStyle::DynamicJoystick,
        ..PadOptions::default()
    };
    let editor = TouchEditor::new(EditorSetup {
        options,
        ..setup(None)
    });
    assert!(editor.pad().dpad().is_some());
}

#[test]
fn it_prepares_both_orientations() {
    let editor = editor();
    assert_eq!(editor.layout().landscape.len(), 5);
    assert_eq!(editor.layout().portrait.len(), 5);
}

#[test]
fn a_drag_moves_a_control_onto_the_grid() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let from = centre(&editor, confirm);
    drag(&mut editor, from, (from.0 - 400.0, from.1 - 300.5));
    let (x, y) = centre(&editor, confirm);
    // The offsets are kept as f32 fractions of the screen: a hundredth of a pixel is exact enough.
    let off_grid = |v: f64| (v - (v / 16.0).round() * 16.0).abs();
    assert!(
        off_grid(x) < 0.01 && off_grid(y) < 0.01,
        "on the 16 px grid: {x} {y}"
    );
    assert!((x - (from.0 - 400.0)).abs() <= 8.0 && (y - (from.1 - 300.5)).abs() <= 8.0);
    assert!(editor.result().is_some(), "the layout is now the player's");
}

#[test]
fn a_drag_without_snap_goes_where_the_finger_goes() {
    let mut editor = editor();
    editor.event(EditorEvent::Snap);
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let from = centre(&editor, confirm);
    // The finger takes the button off its middle: it keeps that distance.
    let grab = (from.0 + 10.0, from.1 + 7.0);
    drag(&mut editor, grab, (grab.0 - 333.0, grab.1 - 211.0));
    let (x, y) = centre(&editor, confirm);
    assert!((x - (from.0 - 333.0)).abs() < 0.5, "{x}");
    assert!((y - (from.1 - 211.0)).abs() < 0.5, "{y}");
}

#[test]
fn a_drag_is_held_inside_the_screen() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let from = centre(&editor, confirm);
    drag(&mut editor, from, (9000.0, -500.0));
    let item = editor.pad().item(confirm).cloned().unwrap();
    let (left, top, right, bottom) = item.bounds(1.0);
    assert!(left >= 0.0 && top >= 0.0, "{left} {top}");
    assert!(
        right <= f64::from(LANDSCAPE.0) && bottom <= f64::from(LANDSCAPE.1),
        "{right} {bottom}"
    );
    assert!(
        item.circle.x > f64::from(LANDSCAPE.0) * 0.9,
        "pushed to the right edge"
    );
    assert!(
        item.circle.y < f64::from(LANDSCAPE.1) * 0.2,
        "and to the top"
    );
}

#[test]
fn a_dragged_control_keeps_its_place_on_another_screen() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let from = centre(&editor, confirm);
    drag(&mut editor, from, (400.0, 200.0));
    let spec = editor
        .layout()
        .landscape
        .iter()
        .find(|s| s.id == confirm)
        .unwrap();
    assert_eq!(
        spec.anchor,
        AnchorCorner::TopLeft,
        "the corner of its quadrant"
    );
}

#[test]
fn a_tap_selects_a_control_and_a_tap_on_nothing_deselects() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let at = centre(&editor, confirm);
    tap(&mut editor, at);
    assert!(editor.chrome().selection.is_some());
    assert!(editor.chrome().inspector.is_some());
    assert_eq!(centre(&editor, confirm), at, "a tap does not move it");
    tap(&mut editor, (1200.0, 300.0));
    assert!(editor.chrome().selection.is_none());
    assert!(editor.chrome().inspector.is_none());
}

#[test]
fn a_drag_on_nothing_keeps_the_selection() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let at = centre(&editor, confirm);
    tap(&mut editor, at);
    drag(&mut editor, (1200.0, 300.0), (1400.0, 500.0));
    assert!(editor.chrome().selection.is_some());
}

#[test]
fn a_control_low_on_the_screen_has_the_inspector_above_it() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let low = centre(&editor, confirm);
    tap(&mut editor, low);
    assert!(
        editor.chrome().inspector_top,
        "a bottom control: the bar goes up"
    );
    drag(&mut editor, low, (low.0, 200.0));
    assert!(
        !editor.chrome().inspector_top,
        "a high one: the bar stays at the bottom"
    );
}

#[test]
fn adding_places_a_control_near_the_middle_and_selects_it() {
    let mut editor = editor();
    add(&mut editor, "P5");
    let id = button_id(&editor, ControlTarget::Pad(5));
    let (x, y) = centre(&editor, id);
    assert!(
        (x - 1200.0).abs() < 300.0 && (y - 540.0).abs() < 150.0,
        "{x} {y}"
    );
    assert_eq!(
        editor.chrome().inspector.map(|i| i.bind),
        Some("Pad Button 5".to_owned())
    );
    assert!(editor.result().is_some());
}

#[test]
fn the_picker_groups_the_catalog_into_tabs_with_the_games_keys_first() {
    let mut editor = TouchEditor::new(EditorSetup {
        game_keys: vec![ControlTarget::Dik(0x10), ControlTarget::Pad(7)],
        ..setup(None)
    });
    editor.event(EditorEvent::Add);
    let shown = popup(&editor);
    assert_eq!(
        shown.tabs,
        ["Game", "Core", "Common", "A–Z", "0–9", "F1–F12", "Pad"]
    );
    assert_eq!(shown.tab, 0);
    assert_eq!(shown.items, ["Q", "P7"], "the pad has a D-pad already");
    editor.event(EditorEvent::Tab(1));
    assert_eq!(
        popup(&editor).items,
        ["OK", "Back", "Sub", "Dash", "FF", "Menu"]
    );
    editor.event(EditorEvent::Tab(6));
    let pad = popup(&editor).items;
    assert_eq!(pad.len(), 14, "P7 is in the game's tab only");
    assert_eq!((pad[0].as_str(), pad[13].as_str()), ("P1", "P15"));
    assert!(!pad.contains(&"P7".to_owned()));
}

#[test]
fn the_dpad_comes_right_after_the_games_keys_when_it_is_missing() {
    let mut editor = TouchEditor::new(EditorSetup {
        game_keys: vec![ControlTarget::Dik(0x10), ControlTarget::Pad(7)],
        ..setup(None)
    });
    let dpad = editor.pad().dpad().unwrap().id;
    tap_control(&mut editor, dpad);
    editor.event(EditorEvent::Delete);
    editor.event(EditorEvent::Add);
    assert_eq!(popup(&editor).items, ["Q", "P7", "D-Pad"]);
    // Without game keys the D-pad is the whole of the first tab.
    let mut editor = editor_without_dpad();
    editor.event(EditorEvent::Add);
    let shown = popup(&editor);
    assert_eq!(shown.tabs[..2], ["Game", "Core"]);
    assert_eq!(shown.items, ["D-Pad"]);
}

#[test]
fn the_first_tab_is_the_core_actions_without_game_keys_or_a_missing_dpad() {
    let mut editor = editor();
    editor.event(EditorEvent::Add);
    let shown = popup(&editor);
    assert_eq!(shown.tabs[0], "Core");
    assert_eq!(shown.items, ["OK", "Back", "Sub", "Dash", "FF", "Menu"]);
    assert_eq!(shown.query, Some(String::new()));
}

#[test]
fn a_chip_of_another_tab_adds_its_control() {
    let mut editor = editor();
    editor.event(EditorEvent::Add);
    let tab = popup(&editor).tabs.iter().position(|t| t == "Pad").unwrap();
    editor.event(EditorEvent::Tab(tab));
    editor.event(EditorEvent::Pick(4));
    assert!(editor.chrome().popup.is_none());
    assert_eq!(
        editor.chrome().inspector.map(|i| i.bind),
        Some("Pad Button 5".to_owned())
    );
}

#[test]
fn a_query_narrows_the_chips_across_every_tab() {
    let mut editor = editor();
    editor.event(EditorEvent::Add);
    editor.type_query("ctrl");
    let shown = popup(&editor);
    assert_eq!(shown.items, ["LCtrl"]);
    assert!(shown.tabs.is_empty(), "the tabs give way to the matches");
    assert_eq!(shown.query.as_deref(), Some("ctrl"));
    editor.query_backspace();
    assert_eq!(popup(&editor).query.as_deref(), Some("ctr"));
    editor.type_query("l\n");
    assert_eq!(popup(&editor).query.as_deref(), Some("ctrl"), "no newline");
    for _ in 0..4 {
        editor.query_backspace();
    }
    assert_eq!(popup(&editor).tabs[0], "Core", "an empty query is the tabs");
}

#[test]
fn a_query_that_matches_the_dpad_offers_it() {
    let mut editor = editor_without_dpad();
    editor.event(EditorEvent::Add);
    editor.type_query("dpad");
    assert_eq!(popup(&editor).items, ["D-Pad"]);
}

#[test]
fn enter_picks_the_first_match_of_the_query() {
    let mut editor = editor();
    editor.event(EditorEvent::Add);
    editor.type_query("space");
    assert!(editor.submit_query());
    assert!(editor.chrome().popup.is_none());
    assert_eq!(
        editor.chrome().inspector.map(|i| i.bind),
        Some("Key SPACE".to_owned())
    );
    // Nothing matches: the picker stays up.
    editor.event(EditorEvent::Add);
    editor.type_query("zzzz");
    assert!(!editor.submit_query());
    assert!(editor.has_popup());
}

#[test]
fn a_physical_key_is_captured_while_the_add_picker_is_up() {
    let mut editor = editor();
    assert!(!editor.capture_key(0x32), "no picker, nothing captured");
    editor.event(EditorEvent::Add);
    assert!(editor.captures_keys());
    assert!(editor.capture_key(0x32));
    assert!(!editor.has_popup());
    let id = button_id(&editor, ControlTarget::Dik(0x32));
    assert_eq!(editor.selected, Some(id));
    assert_eq!(
        editor.chrome().inspector.map(|i| i.label),
        Some("M".to_owned())
    );
}

#[test]
fn a_physical_key_is_captured_while_the_bind_picker_is_up() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Bind);
    assert!(editor.capture_key(0x3F));
    let shown = editor.chrome().inspector.unwrap();
    assert_eq!(shown.bind, "Key F5");
    assert_eq!(shown.label, "F5", "the label followed the target");
}

#[test]
fn the_presets_picker_takes_no_keys_and_no_query() {
    let mut editor = editor();
    editor.event(EditorEvent::Presets);
    assert!(!editor.captures_keys());
    assert!(!editor.capture_key(0x32));
    editor.type_query("abc");
    assert_eq!(popup(&editor).query, None);
    assert!(popup(&editor).tabs.is_empty());
}

#[test]
fn the_picker_asks_for_the_soft_keyboard_only_when_its_box_is_tapped() {
    let mut editor = editor();
    assert!(!editor.wants_text());
    editor.event(EditorEvent::Add);
    assert!(
        !editor.wants_text(),
        "opening the picker raises no keyboard"
    );
}

#[test]
fn a_second_dpad_selects_the_first_instead() {
    let mut editor = editor();
    let dpad = editor.pad().dpad().unwrap().id;
    editor.add(NewControl::Dpad);
    assert_eq!(editor.layout().landscape.len(), 5, "no second D-pad");
    assert_eq!(editor.selected, Some(dpad));
    assert_eq!(editor.chrome().status, "The D-pad is already on the screen");
}

#[test]
fn the_layout_is_full_at_thirty_two_controls() {
    let mut editor = editor();
    for _ in 0..40 {
        add(&mut editor, "P1");
    }
    assert_eq!(editor.layout().landscape.len(), MAX_CONTROLS_PER_LAYOUT);
}

#[test]
fn the_inspector_edits_the_selected_button() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Mode);
    editor.event(EditorEvent::Shape);
    editor.event(EditorEvent::Size(3));
    editor.event(EditorEvent::Opacity(4));
    let spec = editor
        .layout()
        .landscape
        .iter()
        .find(|s| s.id == id)
        .unwrap()
        .clone();
    assert!((spec.scale - 1.3).abs() < 1e-6);
    assert_eq!(spec.opacity, Some(0.4));
    match spec.kind {
        TouchControlKind::Button {
            behavior, shape, ..
        } => {
            assert_eq!(behavior, ButtonBehavior::Toggle);
            assert_eq!(shape, ButtonShape::Pill);
        }
        TouchControlKind::Dpad => panic!("a button"),
    }
    let shown = editor.chrome().inspector.unwrap();
    assert!(shown.toggle && shown.pill);
    assert_eq!(shown.size, "1.3x");
    assert_eq!(shown.opacity, "40%");
}

#[test]
fn size_and_opacity_stay_in_their_ranges() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Size(100));
    assert_eq!(editor.chrome().inspector.unwrap().size, "2.0x");
    editor.event(EditorEvent::Size(-100));
    assert_eq!(editor.chrome().inspector.unwrap().size, "0.5x");
    editor.event(EditorEvent::Opacity(100));
    assert_eq!(editor.chrome().inspector.unwrap().opacity, "100%");
    editor.event(EditorEvent::Opacity(-1));
    assert_eq!(editor.chrome().inspector.unwrap().opacity, "90%");
    editor.event(EditorEvent::Opacity(-100));
    assert_eq!(editor.chrome().inspector.unwrap().opacity, "Auto");
}

#[test]
fn the_dpad_has_a_size_and_an_opacity_and_no_more() {
    let mut editor = editor();
    let dpad = editor.pad().dpad().unwrap().id;
    tap_control(&mut editor, dpad);
    let shown = editor.chrome().inspector.unwrap();
    assert!(shown.dpad);
    editor.event(EditorEvent::Size(2));
    editor.event(EditorEvent::Mode);
    editor.event(EditorEvent::Shape);
    assert_eq!(editor.chrome().inspector.unwrap().size, "1.2x");
    assert!(matches!(
        editor.pad().dpad().unwrap().kind,
        PadItemKind::Dpad
    ));
}

#[test]
fn binding_changes_the_target_and_the_label_that_followed_it() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Bind);
    pick_by_query(&mut editor, "FF");
    let shown = editor.chrome().inspector.unwrap();
    assert_eq!(shown.bind, "Fast-Forward");
    assert_eq!(shown.label, "FF", "the label followed the target");
}

#[test]
fn a_label_the_player_wrote_stays_when_the_target_changes() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Label);
    for _ in 0..5 {
        editor.label_backspace();
    }
    editor.type_label("Jump");
    editor.end_label_edit();
    editor.event(EditorEvent::Bind);
    editor.event(EditorEvent::Pick(0));
    assert_eq!(editor.chrome().inspector.unwrap().label, "Jump");
}

#[test]
fn a_label_is_six_characters_and_never_empty() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.type_label("x");
    assert_eq!(
        editor.chrome().inspector.unwrap().label,
        "Sub",
        "not editing: no text"
    );
    editor.event(EditorEvent::Label);
    assert!(editor.is_editing_label());
    for _ in 0..5 {
        editor.label_backspace();
    }
    editor.type_label("ABCDEFGHI\n");
    assert_eq!(editor.chrome().inspector.unwrap().label, "ABCDEF");
    for _ in 0..8 {
        editor.label_backspace();
    }
    editor.end_label_edit();
    assert_eq!(
        editor.chrome().inspector.unwrap().label,
        "Sub",
        "back to the target's name"
    );
    assert!(!editor.is_editing_label());
}

#[test]
fn deleting_removes_the_selected_control() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Dash);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Delete);
    assert_eq!(editor.pad().items().len(), 4);
    assert!(editor.chrome().selection.is_none());
    assert_eq!(
        editor.layout().portrait.len(),
        5,
        "the other orientation is untouched"
    );
}

/// The preset cards of the chooser.
fn cards(editor: &mut TouchEditor) -> Vec<PresetCard> {
    editor.event(EditorEvent::Presets);
    let cards = popup(editor).cards;
    editor.event(EditorEvent::Dismiss);
    cards
}

fn choose(editor: &mut TouchEditor, preset: TouchPreset) {
    editor.event(EditorEvent::Presets);
    editor.event(EditorEvent::Pick(
        TouchPreset::ALL.iter().position(|p| *p == preset).unwrap(),
    ));
}

#[test]
fn a_preset_changes_the_controls_and_is_marked_until_one_is_moved() {
    let mut editor = editor();
    let marked = |editor: &mut TouchEditor| -> Vec<bool> {
        cards(editor).iter().map(|card| card.chosen).collect()
    };
    assert_eq!(marked(&mut editor), [true, false, false, false]);

    choose(&mut editor, TouchPreset::Simple);
    assert_eq!(editor.pad().items().len(), 3, "the pad, Z and X");
    assert_eq!(editor.preset(), TouchPreset::Simple);
    assert_eq!(editor.result(), None, "its places are the standard ones");
    assert_eq!(marked(&mut editor), [false, true, false, false]);

    choose(&mut editor, TouchPreset::TapToWalk);
    assert!(editor.pad().dpad().is_none());
    assert_eq!(editor.pad().items().len(), 2);

    let confirm = button_id(&editor, ControlTarget::Confirm);
    let from = centre(&editor, confirm);
    drag(&mut editor, from, (from.0 - 200.0, from.1 - 200.0));
    assert!(editor.result().is_some(), "the layout is the player's now");
    assert_eq!(
        editor.preset(),
        TouchPreset::TapToWalk,
        "still walked by tapping"
    );
    assert_eq!(marked(&mut editor), [false; 4]);

    choose(&mut editor, TouchPreset::Automatic);
    assert_eq!(editor.pad().items().len(), 5);
    assert_eq!(editor.result(), None);
}

#[test]
fn a_dash_that_stays_on_is_a_toggle_once_the_layout_is_the_players() {
    let mut editor = editor();
    choose(&mut editor, TouchPreset::DashStaysOn);
    let dash = editor
        .pad()
        .item(button_id(&editor, ControlTarget::Dash))
        .unwrap()
        .button();
    assert_eq!(dash, Some((ControlTarget::Dash, ButtonBehavior::Toggle)));
}

#[test]
fn the_presets_that_cannot_be_what_they_say_are_not_offered() {
    let mut editor = TouchEditor::new(EditorSetup {
        mode: PadMode::Three,
        walk_by_tap_locked_off: true,
        ..setup(None)
    });
    let shown = cards(&mut editor);
    assert_eq!(
        shown.iter().map(|card| card.enabled).collect::<Vec<_>>(),
        [true, true, false, false]
    );
    assert_eq!(shown[2].note, "This game has no dash");
    choose(&mut editor, TouchPreset::DashStaysOn);
    assert_eq!(editor.preset(), TouchPreset::Automatic);
}

#[test]
fn each_picture_shows_where_that_preset_puts_the_controls_for_the_hand() {
    let mut editor = TouchEditor::new(EditorSetup {
        options: PadOptions {
            left_handed: true,
            confirm_right: true,
            ..PadOptions::default()
        },
        ..setup(None)
    });
    let shown = cards(&mut editor);
    let at = |card: &PresetCard, text: &str| {
        let found = card.dots.iter().find(|dot| dot.text == text).unwrap();
        (found.x, found.y)
    };
    for card in &shown[..3] {
        let (z, x) = (at(card, "Z"), at(card, "X"));
        assert!(
            z.0 < 0.5 && x.0 < 0.5,
            "left-handed: the buttons are on the left"
        );
        assert!(z.0 > x.0 && z.1 < x.1, "Confirm on the right of Cancel");
    }
    assert!(
        !shown[3].dots.iter().any(|dot| dot.pad),
        "Tap to walk has no pad"
    );
    assert!(
        shown[2]
            .dots
            .iter()
            .any(|dot| dot.text == "\u{2191}" && dot.filled)
    );
}

#[test]
fn a_user_preset_is_saved_listed_and_applied() {
    let temp = TempDir::new();
    let mut editor = TouchEditor::new(EditorSetup {
        preset_dir: Some(temp.0.clone()),
        ..setup(None)
    });
    let id = button_id(&editor, ControlTarget::Dash);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Delete);
    editor.event(EditorEvent::Presets);
    let last = editor.chrome().popup.unwrap().items.len() - 1;
    editor.event(EditorEvent::Pick(last));
    assert_eq!(editor.chrome().status, "Saved preset Custom 1");
    // A second save does not replace the first.
    editor.event(EditorEvent::Presets);
    let last = editor.chrome().popup.unwrap().items.len() - 1;
    editor.event(EditorEvent::Pick(last));
    assert_eq!(editor.chrome().status, "Saved preset Custom 2");
    // A later session finds them and applies one.
    let mut later = TouchEditor::new(EditorSetup {
        preset_dir: Some(temp.0.clone()),
        ..setup(None)
    });
    later.event(EditorEvent::Presets);
    let items = later.chrome().popup.unwrap().items;
    assert_eq!(items[4], "Custom 1");
    assert_eq!(items[5], "Custom 2");
    later.event(EditorEvent::Pick(4));
    assert_eq!(
        later.pad().items().len(),
        4,
        "the saved layout, without Dash"
    );
    assert!(later.result().is_some());
}

#[test]
fn a_preset_without_a_folder_says_so() {
    let mut editor = editor();
    editor.event(EditorEvent::Presets);
    let last = editor.chrome().popup.unwrap().items.len() - 1;
    editor.event(EditorEvent::Pick(last));
    assert_eq!(editor.chrome().status, "Presets cannot be saved here");
}

#[test]
fn reset_puts_back_the_list_being_edited_only() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Dash);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Delete);
    editor.set_screen(PORTRAIT);
    let id = button_id(&editor, ControlTarget::Dash);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Delete);
    editor.event(EditorEvent::Reset);
    assert_eq!(
        editor.pad().items().len(),
        5,
        "portrait is the default again"
    );
    editor.set_screen(LANDSCAPE);
    assert_eq!(editor.pad().items().len(), 4, "landscape keeps its edit");
    assert!(editor.result().is_some());
    editor.event(EditorEvent::Reset);
    assert_eq!(
        editor.result(),
        None,
        "both are the default: nothing to keep"
    );
}

#[test]
fn rotating_keeps_the_edits_of_both_orientations() {
    let mut editor = editor();
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let landscape_from = centre(&editor, confirm);
    drag(&mut editor, landscape_from, (500.0, 300.0));
    let landscape_at = centre(&editor, confirm);
    editor.set_screen(PORTRAIT);
    assert!(editor.chrome().status.starts_with("Portrait"));
    let confirm = button_id(&editor, ControlTarget::Confirm);
    let portrait_from = centre(&editor, confirm);
    drag(&mut editor, portrait_from, (300.0, 500.0));
    let portrait_at = centre(&editor, confirm);
    editor.set_screen(LANDSCAPE);
    assert!(editor.chrome().status.starts_with("Landscape"));
    assert_eq!(centre(&editor, confirm), landscape_at);
    editor.set_screen(PORTRAIT);
    assert_eq!(centre(&editor, confirm), portrait_at);
    let kept = editor.result().expect("a layout");
    assert_eq!(kept.landscape.len(), 5);
    assert_eq!(kept.portrait.len(), 5);
}

#[test]
fn rotating_lets_go_of_a_selection_the_other_list_does_not_have() {
    let mut editor = editor();
    add(&mut editor, "P9");
    let id = button_id(&editor, ControlTarget::Pad(9));
    assert!(editor.chrome().selection.is_some());
    editor.set_screen(PORTRAIT);
    assert!(editor.pad().item(id).is_none());
    assert!(editor.chrome().selection.is_none());
}

#[test]
fn a_stored_layout_is_what_the_editor_opens_on() {
    let stored = baseline_layout(
        &PadOptions::default(),
        PadMode::Two,
        LANDSCAPE,
        TouchPreset::Automatic,
    );
    let editor = TouchEditor::new(setup(Some(stored.clone())));
    assert_eq!(editor.layout(), &stored);
    assert_eq!(editor.result(), Some(stored.sanitized()));
}

#[test]
fn back_closes_the_picker_then_the_label_then_the_editor() {
    let mut editor = editor();
    let id = button_id(&editor, ControlTarget::Sub);
    tap_control(&mut editor, id);
    editor.event(EditorEvent::Bind);
    assert_eq!(editor.back(), Outcome::Stay);
    assert!(!editor.has_popup());
    editor.event(EditorEvent::Label);
    assert_eq!(editor.back(), Outcome::Stay);
    assert!(!editor.is_editing_label());
    assert_eq!(editor.back(), Outcome::Cancel);
}

#[test]
fn save_and_cancel_end_the_session() {
    let mut editor = editor();
    assert_eq!(editor.event(EditorEvent::Save), Outcome::Save);
    assert_eq!(editor.event(EditorEvent::Cancel), Outcome::Cancel);
    assert_eq!(editor.event(EditorEvent::Snap), Outcome::Stay);
}

#[test]
fn the_snap_toggle_shows_in_the_chrome() {
    let mut editor = editor();
    assert!(editor.chrome().snap && editor.chrome().grid_px.is_some());
    editor.event(EditorEvent::Snap);
    assert!(!editor.chrome().snap && editor.chrome().grid_px.is_none());
}

/// What the pad draws for `options` and `mode`, the standard one or with `layout`.
fn pad_picture(screen: (u32, u32), mode: PadMode, layout: Option<OrientationLayout>) -> Vec<u32> {
    let mut tracker = crate::input::TouchTracker::new(screen.0, screen.1);
    tracker.set_mode(mode);
    tracker.set_custom_layout(layout);
    let mut pixels = vec![0x0020_4060; (screen.0 * screen.1) as usize];
    crate::hud::draw_hud(&mut pixels, screen.0, screen.1, &tracker);
    pixels
}

/// How far the farthest channel of any pixel of `a` is from `b`'s.
fn farthest(a: &[u32], b: &[u32]) -> u8 {
    a.iter()
        .zip(b)
        .flat_map(|(a, b)| std::iter::zip(a.to_le_bytes(), b.to_le_bytes()))
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap_or(0)
}

#[test]
fn the_starting_layout_looks_like_the_standard_pad() {
    for mode in [
        PadMode::Classic,
        PadMode::Two,
        PadMode::Three,
        PadMode::Four,
    ] {
        for screen in [LANDSCAPE, PORTRAIT] {
            let layout =
                baseline_layout(&PadOptions::default(), mode, screen, TouchPreset::Automatic);
            let standard = pad_picture(screen, mode, None);
            let custom = pad_picture(screen, mode, Some(layout));
            // The layout keeps its offsets as `f32`, which rounds an edge pixel by one level.
            assert!(farthest(&standard, &custom) <= 1, "{mode:?} {screen:?}");
        }
    }
}

#[test]
fn the_fourth_button_of_the_starting_layout_is_pad_button_four() {
    let editor = TouchEditor::new(EditorSetup {
        mode: PadMode::Four,
        ..setup(None)
    });
    let button = editor.pad();
    let targets: Vec<_> = button
        .items()
        .iter()
        .filter_map(|item| item.button().map(|(target, _)| target))
        .collect();
    assert_eq!(
        targets,
        [
            ControlTarget::Confirm,
            ControlTarget::Cancel,
            ControlTarget::Sub,
            ControlTarget::Pad(4)
        ]
    );
}
