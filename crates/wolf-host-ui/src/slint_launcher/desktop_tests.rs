//! The library of a computer, pressed as a mouse presses it, and the proof that a phone's is not
//! changed by it.

use super::*;
use pretty_assertions::assert_eq;

const SIZE: (u32, u32) = (1280, 720);

fn descriptor(title: &str, favorite: bool, played: Option<u64>) -> GameDescriptor {
    GameDescriptor {
        title: title.to_owned(),
        slug: title.to_lowercase(),
        icon: None,
        source_path: std::path::PathBuf::from(format!("/games/{title}")),
        is_archive: false,
        engine_version: "WOLF RPG v3.31".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: favorite,
        is_new: false,
        last_played: played,
    }
}

fn library() -> Vec<GameDescriptor> {
    vec![
        descriptor("Alpha", false, Some(100)),
        descriptor("Bravo", true, None),
        descriptor("Charlie", false, Some(900)),
        descriptor("Delta", true, None),
    ]
}

fn desktop() -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    launcher.set_desktop("Ctrl+F");
    launcher.set_pixel_scale(1.0);
    launcher.set_games(&library(), Vec::new());
    launcher.set_counts(&[3, 0, 1, 2], &[]);
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(SIZE.0, SIZE.1);
    launcher.refresh();
    launcher.take_events();
    launcher
}

#[allow(clippy::cast_precision_loss)]
fn click_at(launcher: &mut SlintLauncher, (x, y): (i32, i32)) {
    launcher.refresh();
    let (x, y) = (x as f32, y as f32);
    launcher.dispatch_pointer(x, y, PointerPhase::Press);
    launcher.dispatch_pointer(x, y, PointerPhase::Release);
    launcher.refresh();
}

fn click(launcher: &mut SlintLauncher, which: LauncherSpot) {
    launcher.refresh();
    let spot = launcher.spot(which);
    click_at(launcher, spot);
}

#[allow(clippy::cast_precision_loss)]
fn right_click(launcher: &mut SlintLauncher, which: LauncherSpot) {
    launcher.refresh();
    let (x, y) = launcher.spot(which);
    launcher.dispatch_secondary(x as f32, y as f32);
    launcher.refresh();
}

/// Waits out the double-click time, so that the next click is a first one again.
fn pause() {
    std::thread::sleep(Duration::from_millis(600));
}

#[test]
fn a_click_selects_and_only_a_double_click_plays() {
    let mut launcher = desktop();
    assert_eq!(launcher.selected_game(), Some(0), "one game is selected");
    click(&mut launcher, LauncherSpot::Card(2));
    assert_eq!(launcher.take_events(), []);
    assert_eq!(launcher.selected_game(), Some(2));
    pause();
    click(&mut launcher, LauncherSpot::Card(1));
    click(&mut launcher, LauncherSpot::Card(1));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(1)]);
}

#[test]
fn enter_and_the_bars_play_button_play_the_selected_game() {
    let mut launcher = desktop();
    click(&mut launcher, LauncherSpot::Card(3));
    launcher.press_primary();
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(3)]);
    click(&mut launcher, LauncherSpot::SelectionPlay);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(3)]);
}

#[test]
fn the_sidebar_lists_all_the_recent_or_the_favorite_games() {
    let mut launcher = desktop();
    assert_eq!(
        launcher.shown_titles(),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
    click(&mut launcher, LauncherSpot::SectionRecent);
    assert_eq!(launcher.shown_titles(), ["Charlie", "Alpha"]);
    click(&mut launcher, LauncherSpot::SectionFavorites);
    assert_eq!(launcher.shown_titles(), ["Bravo", "Delta"]);
    assert_eq!(
        launcher.selected_game(),
        Some(1),
        "the selection is one shown"
    );
    click(&mut launcher, LauncherSpot::SectionAll);
    assert_eq!(launcher.shown_games().len(), 4);
}

#[test]
fn a_header_of_the_list_orders_by_its_column_and_again_the_other_way() {
    let mut launcher = desktop();
    click(&mut launcher, LauncherSpot::LayoutToggle);
    assert_eq!(launcher.layout_mode(), LayoutMode::List);
    let header = launcher.header_spot(SortColumn::Saves);
    click_at(&mut launcher, header);
    assert_eq!(
        launcher.sort_order(),
        (SortColumn::Saves, true),
        "most first"
    );
    assert_eq!(
        launcher.shown_titles(),
        ["Alpha", "Delta", "Charlie", "Bravo"]
    );
    pause();
    click_at(&mut launcher, header);
    assert_eq!(launcher.sort_order(), (SortColumn::Saves, false));
    assert_eq!(
        launcher.shown_titles(),
        ["Bravo", "Charlie", "Delta", "Alpha"]
    );
    let header = launcher.header_spot(SortColumn::Name);
    click_at(&mut launcher, header);
    assert_eq!(
        launcher.shown_titles(),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
}

#[test]
fn a_row_of_the_list_selects_on_a_click_and_plays_on_a_double_click() {
    let mut launcher = desktop();
    click(&mut launcher, LauncherSpot::LayoutToggle);
    click(&mut launcher, LauncherSpot::Card(2));
    assert_eq!(launcher.take_events(), []);
    assert_eq!(launcher.selected_game(), Some(2));
    pause();
    click(&mut launcher, LauncherSpot::Card(2));
    click(&mut launcher, LauncherSpot::Card(2));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
}

#[test]
fn the_slider_sizes_the_cards() {
    let mut launcher = desktop();
    let columns = launcher.columns();
    click(&mut launcher, LauncherSpot::SizeEnd);
    assert!((launcher.card_size() - CARD_SIZES.1).abs() < 1.0);
    assert!(launcher.columns() < columns);
    pause();
    click(&mut launcher, LauncherSpot::SizeStart);
    assert!((launcher.card_size() - CARD_SIZES.0).abs() < 1.0);
    assert!(launcher.columns() > columns);
}

#[test]
fn the_menu_opens_the_games_folders_and_managers() {
    let mut launcher = desktop();
    for (spot, event) in [
        (
            LauncherSpot::MenuGameFolder,
            LauncherUiEvent::OpenGameFolder(1),
        ),
        (
            LauncherSpot::MenuSavesFolder,
            LauncherUiEvent::OpenSavesFolder(1),
        ),
        (
            LauncherSpot::MenuSavesManager,
            LauncherUiEvent::OpenSaves(1),
        ),
        (
            LauncherSpot::MenuPatchManager,
            LauncherUiEvent::OpenPatches(1),
        ),
    ] {
        right_click(&mut launcher, LauncherSpot::Card(1));
        assert_eq!(launcher.selected_game(), Some(1), "a right click selects");
        click(&mut launcher, spot);
        assert_eq!(launcher.take_events(), [event]);
    }
}

#[test]
fn a_phones_library_still_plays_on_a_single_tap_and_has_no_desktop_parts() {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&library(), Vec::new());
    launcher.resize(1060, 2376);
    launcher.refresh();
    launcher.take_events();
    click(&mut launcher, LauncherSpot::Card(1));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(1)]);
    // The order, and every card's place, are the phone's own: nothing is set aside for a
    // sidebar.
    assert_eq!(
        launcher.shown_titles(),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
    let (first, _) = launcher.spot(LauncherSpot::Card(0));
    let (second, _) = launcher.spot(LauncherSpot::Card(1));
    let columns = launcher.columns();
    let scale = launcher.scale();
    #[allow(clippy::cast_precision_loss)]
    let width = 1060.0 / scale;
    let card = (width - 32.0 - (columns as f32 - 1.0) * 14.0) / columns as f32;
    #[allow(clippy::cast_possible_truncation)]
    let expected = |at: f32| ((16.0 + at * (card + 14.0) + card / 2.0) * scale).round() as i32;
    if width < 520.0 {
        assert_eq!((first, second), (expected(0.0), expected(1.0)));
    }
}
