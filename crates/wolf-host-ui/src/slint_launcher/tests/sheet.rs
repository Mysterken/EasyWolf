//! The game sheet: its layouts, tabs, keys, menus and empty states, and that each of its
//! functions still tells the host.

use super::*;
use crate::slint_ui::{SheetControl, SheetKeys};
use pretty_assertions::assert_eq;

/// A phone upright, the same phone sideways and a computer's window.
const PHONE: (u32, u32) = (1060, 2376);
const SIDEWAYS: (u32, u32) = (2376, 1060);
const COMPUTER: (u32, u32) = (1280, 720);

fn sheet_launcher(size: (u32, u32)) -> SlintLauncher {
    let mut launcher = launcher(2, size);
    launcher.set_extract_available(true);
    launcher.set_package_available(true);
    launcher.set_home_shortcuts_available(true);
    launcher
}

fn patches() -> Vec<PatchData> {
    ["Translation", "Fixes"]
        .map(|name| PatchData {
            name: name.to_owned(),
            enabled: name == "Translation",
        })
        .to_vec()
}

fn two_saves() -> SavesShown {
    let row = |name: &str, newest, copies: &[usize]| SaveRowData {
        name: name.to_owned(),
        when: "Today 03:18".to_owned(),
        newest,
        copies: copies
            .iter()
            .map(|&at| SaveCopyData {
                when: "Today 02:51".to_owned(),
                at,
            })
            .collect(),
    };
    SavesShown {
        rows: vec![row("Save 1", true, &[0, 1]), row("Save 2", false, &[2])],
        can_export: true,
    }
}

/// The sheet of game 0 with its saves and patches loaded, as a host answers an opening.
fn open(size: (u32, u32)) -> SlintLauncher {
    let mut launcher = sheet_launcher(size);
    launcher.open_focused_or_first();
    for event in launcher.take_events() {
        match event {
            LauncherUiEvent::OpenSaves(game) => {
                launcher.show_saves(game, true);
                launcher.set_saves(&two_saves());
            }
            LauncherUiEvent::OpenPatches(game) => launcher.show_patches(game, &patches()),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(launcher.take_events().is_empty(), "asked once");
    launcher.refresh();
    launcher
}

impl SlintLauncher {
    fn open_focused_or_first(&mut self) {
        self.set_focused_index(0);
        assert!(self.open_focused_actions());
        self.refresh();
    }
}

fn keys_on(launcher: &SlintLauncher) -> (SheetControl, i32) {
    let keys = launcher.ui.global::<SheetKeys<'_>>();
    (keys.get_focus(), keys.get_focus_at())
}

/// Every control the keys reach from the top, in order.
fn walk(launcher: &mut SlintLauncher) -> Vec<(SheetControl, i32)> {
    let mut seen = vec![launcher.sheet_focus()];
    loop {
        launcher.focus_down(1);
        launcher.refresh();
        let now = launcher.sheet_focus();
        if seen.last() == Some(&now) {
            return seen;
        }
        seen.push(now);
    }
}

#[test]
fn the_layout_follows_the_room_there_is_and_not_the_system() {
    // The last is the smallest window a computer allows.
    for (size, layout) in [(COMPUTER, 0), (PHONE, 2), (SIDEWAYS, 1), ((360, 480), 2)] {
        for desktop in [false, true] {
            let mut launcher = sheet_launcher(size);
            if desktop {
                launcher.set_desktop("Ctrl+F");
            }
            launcher.open_focused_or_first();
            assert_eq!(launcher.ui.get_sheet_layout(), layout, "{size:?} {desktop}");
        }
    }
}

#[test]
fn a_sheet_asks_for_its_saves_and_patches_once_and_again_for_another_game() {
    let mut launcher = sheet_launcher(PHONE);
    launcher.open_focused_or_first();
    assert_eq!(
        launcher.take_events(),
        [
            LauncherUiEvent::OpenSaves(0),
            LauncherUiEvent::OpenPatches(0)
        ]
    );
    assert!(launcher.take_events().is_empty());
    assert!(launcher.back());
    launcher.set_focused_index(1);
    assert!(launcher.open_focused_actions());
    assert_eq!(
        launcher.take_events(),
        [
            LauncherUiEvent::OpenSaves(1),
            LauncherUiEvent::OpenPatches(1)
        ]
    );
}

#[test]
fn the_tabs_change_by_a_tap_and_by_left_and_right() {
    let mut launcher = open(PHONE);
    assert_eq!(launcher.ui.get_sheet_tab_shown(), 0);
    tap(&mut launcher, LauncherSpot::Tab(1));
    assert_eq!(launcher.ui.get_sheet_tab_shown(), 1);
    tap(&mut launcher, LauncherSpot::Tab(2));
    assert_eq!(launcher.ui.get_sheet_tab_shown(), 2);
    tap(&mut launcher, LauncherSpot::Tab(0));
    launcher.set_input_hint_mode(InputHintMode::Keyboard);
    while keys_on(&launcher).0 != SheetControl::Tab {
        launcher.focus_down(1);
    }
    for tab in [1, 2, 2] {
        launcher.focus_next();
        assert_eq!(launcher.ui.get_sheet_tab_shown(), tab);
        assert_eq!(keys_on(&launcher), (SheetControl::Tab, tab));
    }
    launcher.focus_prev();
    assert_eq!(launcher.ui.get_sheet_tab_shown(), 1);
    // The Tab key walks on from a tab instead of changing it.
    launcher.focus_tab();
    assert_eq!(keys_on(&launcher), (SheetControl::PatchSwitch, 0));
}

#[test]
fn the_keys_walk_the_sheet_from_play_to_remove_in_reading_order() {
    use SheetControl as C;
    let mut launcher = open(COMPUTER);
    launcher.set_input_hint_mode(InputHintMode::Controller);
    let buttons = [
        (C::Play, 0),
        (C::Close, 0),
        (C::Favorite, 0),
        (C::Settings, 0),
        (C::Edit, 0),
        (C::Package, 0),
        (C::Home, 0),
    ];
    let mut expected = buttons.to_vec();
    if launcher.ui.get_sheet_layout() == 0 {
        expected.extend([
            (C::Save, 0),
            (C::Restore, 0),
            (C::Restore, 1),
            (C::Save, 1),
            (C::ImportSaves, 0),
            (C::ExportSaves, 0),
            (C::UndoImport, 0),
            (C::PatchSwitch, 0),
            (C::PatchMenu, 0),
            (C::PatchSwitch, 1),
            (C::PatchMenu, 1),
            (C::AddPatch, 0),
            (C::ResetPatches, 0),
            (C::Remove, 0),
        ]);
    }
    assert_eq!(walk(&mut launcher), expected);
    // The ring follows, and a finger has none.
    assert!(launcher.ui.global::<SheetKeys<'_>>().get_ring());
    launcher.set_input_hint_mode(InputHintMode::Touch);
    launcher.focus_up(1);
    assert!(!launcher.ui.global::<SheetKeys<'_>>().get_ring());
}

#[test]
fn a_tab_holds_its_own_controls_and_no_other() {
    use SheetControl as C;
    let mut launcher = open(PHONE);
    let saves = walk(&mut launcher);
    assert!(saves.contains(&(C::Save, 0)) && !saves.contains(&(C::PatchSwitch, 0)));
    assert!(!saves.contains(&(C::Remove, 0)));
    tap(&mut launcher, LauncherSpot::Tab(2));
    launcher.sheet_on_top();
    let details = walk(&mut launcher);
    assert_eq!(details.last(), Some(&(C::Remove, 0)));
    assert!(!details.contains(&(C::Save, 0)));
}

impl SlintLauncher {
    /// Puts the keys back on the first control.
    fn sheet_on_top(&mut self) {
        for _ in 0..40 {
            self.focus_up(1);
        }
    }
}

#[test]
fn every_function_of_the_sheet_still_tells_the_host() {
    use LauncherUiEvent as E;
    for size in [PHONE, SIDEWAYS, COMPUTER] {
        let one = |spot: LauncherSpot, event: E| {
            let mut launcher = open(size);
            tap(&mut launcher, spot);
            assert_eq!(
                launcher.take_events().first(),
                Some(&event),
                "{size:?} {spot:?}"
            );
        };
        one(LauncherSpot::Play, E::Launch(0));
        one(LauncherSpot::FavoriteRow, E::ToggleFavorite(0));
        one(LauncherSpot::GameSettings, E::OpenGameSettings(0));
        one(LauncherSpot::EditRow, E::OpenDetails(0));
        one(LauncherSpot::PackageRow, E::OpenPackage(0));
        one(LauncherSpot::HomeShortcutRow, E::AddHomeShortcut(0));
        one(LauncherSpot::ExportSaves, E::ExportSaves);
        one(LauncherSpot::UndoSaves, E::UndoSaves);

        let mut launcher = open(size);
        tap(&mut launcher, LauncherSpot::ImportSaves);
        tap(&mut launcher, LauncherSpot::ImportFolder);
        assert_eq!(launcher.take_events(), [E::ImportSavesFolder]);
        tap(&mut launcher, LauncherSpot::RestoreCopy(1));
        assert!(launcher.take_events().is_empty(), "asked first");
        tap(&mut launcher, LauncherSpot::ConfirmRestoreCopy);
        assert_eq!(launcher.take_events(), [E::RestoreSaveCopy(1)], "{size:?}");
        // The other save's copies open on its row, and close again.
        tap(&mut launcher, LauncherSpot::SaveRow(1));
        assert_eq!(launcher.ui.get_sheet_open_row(), 1);
        tap(&mut launcher, LauncherSpot::SaveRow(1));
        assert_eq!(launcher.ui.get_sheet_open_row(), -1);

        if launcher.ui.get_sheet_layout() != 0 {
            tap(&mut launcher, LauncherSpot::Tab(1));
        }
        tap(&mut launcher, LauncherSpot::PatchSwitch(1));
        assert_eq!(launcher.take_events(), [E::TogglePatch(1)]);
        tap(&mut launcher, LauncherSpot::PatchMenu(0));
        tap(&mut launcher, LauncherSpot::MoveDown(0));
        assert_eq!(launcher.take_events(), [E::MovePatchDown(0)]);
        tap(&mut launcher, LauncherSpot::PatchMenu(1));
        tap(&mut launcher, LauncherSpot::MoveUp(1));
        assert_eq!(launcher.take_events(), [E::MovePatchUp(1)]);
        tap(&mut launcher, LauncherSpot::PatchMenu(1));
        tap(&mut launcher, LauncherSpot::RemovePatch(1));
        tap(&mut launcher, LauncherSpot::ConfirmRemovePatch);
        assert_eq!(launcher.take_events(), [E::RemovePatch(1)]);
        tap(&mut launcher, LauncherSpot::AddPatch);
        tap(&mut launcher, LauncherSpot::AddPatchFile);
        assert_eq!(launcher.take_events(), [E::AddPatchFile]);
        tap(&mut launcher, LauncherSpot::ResetPatches);
        assert_eq!(launcher.take_events(), [E::ResetPatches]);

        if launcher.ui.get_sheet_layout() != 0 {
            tap(&mut launcher, LauncherSpot::Tab(2));
        }
        tap(&mut launcher, LauncherSpot::RemoveRow);
        tap(&mut launcher, LauncherSpot::ConfirmRemove);
        assert_eq!(launcher.take_events(), [E::Remove(0)], "{size:?}");

        let mut launcher = open(size);
        tap(&mut launcher, LauncherSpot::Close);
        assert!(!launcher.has_dialog(), "{size:?}");
    }
}

#[test]
fn back_closes_the_menu_and_the_question_before_the_sheet() {
    let mut launcher = open(COMPUTER);
    tap(&mut launcher, LauncherSpot::RestoreCopy(0));
    assert_eq!(launcher.ui.get_sheet_asked(), 0);
    assert!(launcher.back());
    assert_eq!(launcher.ui.get_sheet_asked(), -1);
    assert!(launcher.has_dialog());
    tap(&mut launcher, LauncherSpot::Tab(1));
    tap(&mut launcher, LauncherSpot::PatchMenu(0));
    assert_eq!(launcher.ui.global::<SheetKeys<'_>>().get_menu_patch(), 0);
    assert!(launcher.back());
    assert_eq!(launcher.ui.global::<SheetKeys<'_>>().get_menu_patch(), -1);
    assert!(launcher.has_dialog());
    assert!(launcher.back());
    assert!(!launcher.has_dialog());
}

#[test]
fn a_controller_works_the_patch_menu_and_the_restore_question() {
    use SheetControl as C;
    let mut launcher = open(COMPUTER);
    launcher.set_input_hint_mode(InputHintMode::Controller);
    while keys_on(&launcher) != (C::PatchMenu, 1) {
        launcher.focus_down(1);
    }
    assert!(launcher.press_primary());
    // The bottom patch cannot go down.
    assert_eq!(walk(&mut launcher), [(C::MoveUp, 1), (C::RemovePatch, 1)]);
    launcher.focus_up(1);
    launcher.press_primary();
    assert_eq!(launcher.take_events(), [LauncherUiEvent::MovePatchUp(1)]);
    assert_eq!(
        keys_on(&launcher).0,
        C::PatchMenu,
        "the menu gave the keys back"
    );

    launcher.sheet_on_top();
    while keys_on(&launcher) != (C::Restore, 0) {
        launcher.focus_down(1);
    }
    launcher.press_primary();
    assert_eq!(keys_on(&launcher), (C::RestoreCancel, 0));
    launcher.focus_down(1);
    launcher.press_primary();
    assert_eq!(
        launcher.take_events(),
        [LauncherUiEvent::RestoreSaveCopy(0)]
    );
}

#[test]
fn enter_plays_from_a_sheet_that_has_just_come_up() {
    for size in [PHONE, COMPUTER] {
        let mut launcher = open(size);
        assert!(launcher.press_primary());
        assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);
    }
}

#[test]
fn a_game_with_no_saves_and_no_patches_offers_only_what_can_be_done() {
    use SheetControl as C;
    let mut launcher = sheet_launcher(COMPUTER);
    launcher.show_saves(0, false);
    launcher.set_saves(&SavesShown::default());
    launcher.show_patches(0, &[]);
    launcher.refresh();
    let reached = walk(&mut launcher);
    for control in [C::ImportSaves, C::AddPatch] {
        assert!(reached.contains(&(control, 0)), "{control:?}");
    }
    for control in [C::ExportSaves, C::UndoImport, C::ResetPatches, C::Save] {
        assert!(!reached.contains(&(control, 0)), "{control:?}");
    }
}

#[test]
fn a_zip_game_can_be_extracted_from_its_sheet() {
    let mut launcher = sheet_launcher(PHONE);
    let mut list = games(2);
    list[0].is_archive = true;
    launcher.set_games(&list, vec![String::new(); 2]);
    launcher.refresh();
    launcher.show_patches(0, &[]);
    launcher.refresh();
    assert!(launcher.ui.get_sheet_extract_shown());
    tap(&mut launcher, LauncherSpot::Extract);
    assert!(
        launcher
            .take_events()
            .contains(&LauncherUiEvent::ExtractGame(0))
    );
    assert!(!launcher.has_dialog());
}

#[test]
fn an_archive_to_install_has_install_and_delete_alone() {
    use SheetControl as C;
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&[installable("Packed")], vec![String::new()]);
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(PHONE.0, PHONE.1);
    launcher.refresh();
    launcher.open_focused_or_first();
    assert!(launcher.take_events().is_empty(), "it has nothing to load");
    assert_eq!(
        walk(&mut launcher),
        [(C::Play, 0), (C::Close, 0), (C::Remove, 0)]
    );
    tap(&mut launcher, LauncherSpot::RemoveRow);
    tap(&mut launcher, LauncherSpot::ConfirmRemove);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Remove(0)]);
}

#[test]
fn a_notice_shows_over_the_sheet_and_can_be_dismissed_there() {
    let mut launcher = open(PHONE);
    let mut before = vec![0; PHONE.0 as usize * PHONE.1 as usize];
    launcher.render(&mut before, PHONE.0, PHONE.1);
    launcher.set_message(Some("Save 1 is back"), true);
    let mut after = before.clone();
    launcher.render(&mut after, PHONE.0, PHONE.1);
    let bottom = before.len() - 10 * PHONE.0 as usize;
    assert_ne!(
        before[bottom..],
        after[bottom..],
        "the line shows over the sheet"
    );
    tap(&mut launcher, LauncherSpot::Message);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::DismissMessage]);
    assert!(launcher.has_dialog(), "and the sheet stays");
}

#[test]
fn a_sheet_held_sideways_keeps_its_actions_in_columns() {
    let mut launcher = sheet_launcher(SIDEWAYS);
    launcher.open_focused_or_first();
    let at = |control| {
        let keys = launcher.ui.global::<SheetKeys<'_>>();
        keys.set_probe(SheetControl::None);
        slint::platform::update_timers_and_animations();
        keys.set_probe_at(0);
        keys.set_probe(control);
        slint::platform::update_timers_and_animations();
        keys.get_found().x
    };
    let (favorite, settings) = (at(SheetControl::Favorite), at(SheetControl::Settings));
    let (package, home) = (at(SheetControl::Package), at(SheetControl::Home));
    assert!(
        (package - favorite).abs() < 1.0,
        "{package} under {favorite}"
    );
    assert!((home - settings).abs() < 1.0, "{home} under {settings}");
}
