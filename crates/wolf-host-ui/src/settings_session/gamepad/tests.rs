// crates/wolf-host-ui/src/settings_session/gamepad/tests.rs
//! Tier 1 tests of the Gamepad Remapping list's `+ Add Key` picker: no window, only the list's own
//! state and the rows and picker it hands the modal.

use pretty_assertions::assert_eq;

use super::*;

/// The A button of an Android controller.
const BUTTON_A: u32 = 96;
/// The `DirectInput` codes of the keys the tests press.
const DIK_Q: u8 = 0x10;
const DIK_M: u8 = 0x32;
const DIK_SPACE: u8 = 0x39;

fn remap() -> GamepadRemap {
    GamepadRemap::new(GamepadRemapSetup {
        game_keys: vec![QuickKey::Keyboard(DIK_Q)],
        bindings: Vec::new(),
    })
}

fn targets(remap: &GamepadRemap) -> Vec<String> {
    remap.rows().into_iter().map(|row| row.target).collect()
}

fn picker(remap: &GamepadRemap) -> GamepadPickerView {
    remap.picker_view().expect("the picker is open")
}

fn open(remap: &mut GamepadRemap) {
    assert!(remap.event(&SlintEvent::GamepadAddKey));
}

fn chip(remap: &GamepadRemap, text: &str) -> usize {
    picker(remap)
        .items
        .iter()
        .position(|item| item == text)
        .unwrap_or_else(|| panic!("no chip {text}"))
}

fn capturing(remap: &GamepadRemap) -> Vec<String> {
    remap
        .rows()
        .into_iter()
        .filter(|row| row.capturing)
        .map(|row| row.target)
        .collect()
}

#[test]
fn there_is_no_picker_until_add_key_is_pressed() {
    let mut remap = remap();
    assert_eq!(remap.picker_view(), None);
    open(&mut remap);
    let view = picker(&remap);
    assert_eq!(
        view.tabs,
        ["Game", "Core", "Common", "A–Z", "0–9", "F1–F12", "Pad"]
    );
    assert_eq!(view.tab, 0);
    assert_eq!(view.items, ["Q"], "the game's own keys come first");
    assert_eq!(view.query, "");
}

#[test]
fn add_key_pressed_again_closes_the_picker() {
    let mut remap = remap();
    open(&mut remap);
    open(&mut remap);
    assert_eq!(remap.picker_view(), None);
}

#[test]
fn a_tab_lists_its_group() {
    let mut remap = remap();
    open(&mut remap);
    assert!(remap.event(&SlintEvent::GamepadPickerTab(6)));
    let view = picker(&remap);
    assert_eq!((view.tab, view.items.len()), (6, 15));
    assert_eq!(
        (view.items[0].as_str(), view.items[14].as_str()),
        ("P1", "P15")
    );
    assert!(remap.event(&SlintEvent::GamepadPickerTab(1)));
    assert_eq!(
        picker(&remap).items,
        ["OK", "Back", "Sub", "Dash", "FF", "Menu"]
    );
}

#[test]
fn a_picked_key_joins_the_list_and_waits_for_a_controller_button() {
    let mut remap = remap();
    let before = targets(&remap);
    open(&mut remap);
    remap.event(&SlintEvent::GamepadPickerTab(3));
    let at = chip(&remap, "M");
    assert!(remap.event(&SlintEvent::GamepadPickerPick(at)));
    assert_eq!(remap.picker_view(), None, "the picker closed");
    let after = targets(&remap);
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(after.last().map(String::as_str), Some("Key M"));
    assert_eq!(capturing(&remap), ["Key M"]);
    // The next controller button binds it.
    assert!(remap.capture_button(BUTTON_A));
    assert_eq!(
        remap.profile.gamepad,
        vec![GamepadBinding::new(BUTTON_A, ControlTarget::Dik(DIK_M))]
    );
    assert!(remap.changed);
}

#[test]
fn a_target_already_listed_is_not_added_twice() {
    let mut remap = remap();
    let before = targets(&remap);
    open(&mut remap);
    remap.event(&SlintEvent::GamepadPickerTab(1));
    let at = chip(&remap, "Dash");
    remap.event(&SlintEvent::GamepadPickerPick(at));
    assert_eq!(targets(&remap), before);
    assert_eq!(capturing(&remap), ["Dash (Shift)"]);
}

#[test]
fn a_game_key_picked_waits_on_its_own_row() {
    let mut remap = remap();
    open(&mut remap);
    remap.event(&SlintEvent::GamepadPickerPick(0));
    assert_eq!(capturing(&remap), ["Key Q"]);
    assert_eq!(targets(&remap).iter().filter(|t| *t == "Key Q").count(), 1);
}

#[test]
fn a_physical_key_pressed_with_the_picker_open_is_picked_at_once() {
    let mut remap = remap();
    assert!(!remap.picker_key(DIK_SPACE), "no picker, nothing taken");
    open(&mut remap);
    assert!(remap.picker_key(DIK_SPACE));
    assert_eq!(remap.picker_view(), None);
    assert_eq!(capturing(&remap), ["Key SPACE"]);
    assert!(remap.capture_button(BUTTON_A));
    assert_eq!(
        remap.profile.gamepad[0].target,
        ControlTarget::Dik(DIK_SPACE)
    );
}

#[test]
fn a_typed_query_narrows_the_chips_and_enter_picks_the_first() {
    let mut remap = remap();
    open(&mut remap);
    remap.picker_type("p7");
    let view = picker(&remap);
    assert_eq!(view.query, "p7");
    assert!(view.tabs.is_empty(), "the matches of every tab are listed");
    assert_eq!(view.items, ["P7"]);
    assert!(remap.picker_submit());
    assert_eq!(capturing(&remap), ["Pad Button 7"]);
    assert_eq!(remap.picker_view(), None);
}

#[test]
fn enter_with_no_match_leaves_the_picker_up() {
    let mut remap = remap();
    open(&mut remap);
    remap.picker_type("zzzz");
    assert!(!remap.picker_submit());
    assert_eq!(picker(&remap).items, Vec::<String>::new());
    assert!(remap.picker_backspace());
    assert_eq!(picker(&remap).query, "zzz");
}

#[test]
fn a_chip_of_a_query_picks_that_match() {
    let mut remap = remap();
    open(&mut remap);
    remap.picker_type("ctrl");
    remap.event(&SlintEvent::GamepadPickerPick(0));
    assert_eq!(capturing(&remap), ["Key LCtrl"]);
}

#[test]
fn closing_gives_the_picker_up_and_binds_nothing() {
    let mut remap = remap();
    assert!(!remap.picker_close(), "nothing was open");
    open(&mut remap);
    assert!(remap.picker_close());
    assert_eq!(remap.picker_view(), None);
    assert!(remap.profile.gamepad.is_empty());
}

#[test]
fn opening_the_picker_gives_up_a_wait_for_a_button() {
    let mut remap = remap();
    remap.event(&SlintEvent::GamepadBind(0));
    assert!(remap.capture.is_some());
    open(&mut remap);
    assert!(remap.capture.is_none());
}

#[test]
fn reset_closes_the_picker() {
    let mut remap = remap();
    open(&mut remap);
    remap.event(&SlintEvent::GamepadReset);
    assert_eq!(remap.picker_view(), None);
}

#[test]
fn a_binding_the_player_made_stays_listed_after_a_new_setup() {
    let mut remap = remap();
    open(&mut remap);
    remap.picker_key(DIK_M);
    remap.capture_button(BUTTON_A);
    let setup = GamepadRemapSetup {
        game_keys: vec![QuickKey::Keyboard(DIK_Q)],
        bindings: remap.profile.gamepad.clone(),
    };
    let again = GamepadRemap::new(setup);
    assert_eq!(targets(&again).last().map(String::as_str), Some("Key M"));
}
