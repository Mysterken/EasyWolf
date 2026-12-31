use super::*;
use pretty_assertions::assert_eq;

mod faces;
mod loading;
mod sheet;
mod text_size;
mod tiles;
mod titles;

/// The folded and the unfolded screen of the Honor Magic V2, and a landscape window.
const SIZES: [(u32, u32); 3] = [(1060, 2376), (2156, 2344), (960, 540)];

fn descriptor(title: &str, archive: bool) -> GameDescriptor {
    GameDescriptor {
        title: title.to_owned(),
        slug: title.to_lowercase().replace(' ', "-"),
        icon: None,
        source_path: std::path::PathBuf::from(format!("/games/{title}")),
        is_archive: archive,
        engine_version: "WOLF RPG v3.31".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: false,
        is_new: false,
        last_played: None,
    }
}

fn games(count: usize) -> Vec<GameDescriptor> {
    (0..count)
        .map(|at| descriptor(&format!("Game {at}"), at % 2 == 1))
        .collect()
}

fn launcher(count: usize, size: (u32, u32)) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    let list = games(count);
    launcher.set_games(&list, vec![String::new(); count]);
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(size.0, size.1);
    launcher.refresh();
    launcher
}

/// One save with one earlier copy, as a host lists it.
fn one_save() -> SavesShown {
    SavesShown {
        rows: vec![SaveRowData {
            name: "Save 1".to_owned(),
            when: "Today 03:18".to_owned(),
            newest: true,
            copies: vec![SaveCopyData {
                when: "Today 02:51".to_owned(),
                at: 0,
            }],
        }],
        can_export: true,
    }
}

impl SlintLauncher {
    /// What the player asked for: the events without the sheet's own requests for the
    /// saves and patches of the game it shows.
    pub(super) fn take_acts(&mut self) -> Vec<LauncherUiEvent> {
        let mut events = self.take_events();
        events.retain(|event| {
            !matches!(
                event,
                LauncherUiEvent::OpenSaves(_) | LauncherUiEvent::OpenPatches(_)
            )
        });
        events
    }
}

/// Taps `which`. A shelf tile has no dots: its `CardMenu` spot is the tile itself, which is
/// held past the long press to open the actions, as a finger does.
fn tap(launcher: &mut SlintLauncher, which: LauncherSpot) {
    launcher.refresh();
    let (x, y) = launcher.spot(which);
    let held = match which {
        LauncherSpot::CardMenu(at) => launcher.spot(LauncherSpot::Card(at)).0 == x,
        _ => false,
    };
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    launcher.dispatch_pointer(x, y, PointerPhase::Press);
    if held {
        // Slint's long press runs on the wall clock, and the shelf's flick area hands the press
        // on after a moment: tick in steps, as frames do.
        for _ in 0..7 {
            std::thread::sleep(Duration::from_millis(100));
            launcher.advance(Duration::from_millis(100));
        }
    }
    launcher.dispatch_pointer(x, y, PointerPhase::Release);
    launcher.refresh();
}

#[test]
fn the_launcher_glides_from_its_first_frame_on_and_rests_when_nothing_moves() {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&games(3), vec![String::new(); 3]);
    launcher.resize(1280, 720);
    assert!(
        !launcher
            .ui
            .global::<crate::slint_ui::Motion>()
            .get_enabled()
    );
    assert!(launcher.refresh());
    launcher.advance(Duration::from_millis(1));
    assert!(
        launcher
            .ui
            .global::<crate::slint_ui::Motion>()
            .get_enabled()
    );
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(60));
        launcher.advance(Duration::from_millis(60));
        launcher.refresh();
    }
    assert!(!launcher.is_animating());
    assert!(!launcher.refresh(), "a launcher at rest draws nothing");
    launcher.set_layout_mode(LayoutMode::List);
    assert!(launcher.refresh());
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(60));
        launcher.advance(Duration::from_millis(60));
        launcher.refresh();
    }
    assert!(!launcher.is_animating(), "the pill came to rest");
    assert!(!launcher.refresh());
}

#[test]
fn a_controller_walks_the_cards_and_stops_at_the_ends() {
    let mut launcher = launcher(5, (960, 540));
    assert_eq!(launcher.focused_index(), 0, "the first card has the focus");
    launcher.focus_prev();
    assert_eq!(launcher.focused_index(), 0, "not before the first");
    launcher.focus_next();
    launcher.focus_next();
    assert_eq!(launcher.focused_index(), 2);
    launcher.focus_down(2);
    assert_eq!(launcher.focused_index(), 4);
    launcher.focus_down(2);
    assert_eq!(launcher.focused_index(), 4, "the last card holds");
    launcher.focus_up(2);
    assert_eq!(launcher.focused_index(), 2);
    launcher.focus_up(9);
    assert_eq!(
        launcher.focused_index(),
        0,
        "a row past the top is the first card"
    );
    launcher.set_focused_index(99);
    assert_eq!(launcher.focused_index(), 4);
    assert!(launcher.columns() >= 1);
}

#[test]
fn a_library_with_no_games_has_nothing_to_focus() {
    let mut launcher = launcher(0, (960, 540));
    assert_eq!(launcher.focused_index(), -1);
    launcher.focus_next();
    launcher.focus_down(3);
    assert_eq!(launcher.focused_index(), -1);
    assert_eq!(launcher.activate_focused(), None);
    assert!(!launcher.press_primary());
    assert!(!launcher.open_focused_actions());
    assert!(launcher.take_events().is_empty());
}

#[test]
fn confirm_starts_the_game_under_the_focus_and_answers_a_sheet_with_its_main_button() {
    let mut launcher = launcher(4, (960, 540));
    launcher.set_focused_index(2);
    assert_eq!(launcher.activate_focused(), Some(2));
    assert!(launcher.press_primary());
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
    // The sheet of a game, then confirm on it plays that game.
    launcher.set_focused_index(0);
    assert!(launcher.open_focused_actions());
    assert!(launcher.has_dialog());
    // While a sheet is up the sheet is answered, not another card started.
    assert!(!launcher.open_focused_actions());
    assert!(launcher.press_primary());
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Launch(0)]);
    // Its Play closes it, by a key as by a finger.
    assert!(!launcher.has_dialog());
}

#[test]
fn select_swaps_the_layout_and_the_shoulders_step_the_order() {
    let mut launcher = launcher(3, (960, 540));
    let first = launcher.layout_mode();
    launcher.toggle_layout();
    assert_ne!(launcher.layout_mode(), first);
    launcher.toggle_layout();
    assert_eq!(launcher.layout_mode(), first);
    let sort = launcher.sort_mode();
    launcher.step_sort(true);
    let next = launcher.sort_mode();
    assert_ne!(next, sort);
    launcher.step_sort(false);
    assert_eq!(launcher.sort_mode(), sort);
}

#[test]
fn the_frames_own_bytes_are_the_frame_drawn_into_pixels() {
    let mut launcher = launcher(3, SIZES[2]);
    let mut pixels = vec![0u32; 960 * 540];
    launcher.render(&mut pixels, 960, 540);
    let from_bytes: Vec<u32> = launcher
        .frame_bytes(960, 540)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]]))
        .collect();
    assert_eq!(from_bytes, pixels);
}

#[test]
fn the_search_row_opens_and_closes_with_the_x_button() {
    let mut launcher = launcher(3, (960, 540));
    assert!(!launcher.is_search_open());
    launcher.toggle_search();
    assert!(launcher.is_search_open());
    launcher.toggle_search();
    assert!(!launcher.is_search_open());
}

/// Writes the frame as a PNG when `LAUNCHER_DUMP` names a folder (a look at the layout).
fn dump(name: &str, launcher: &mut SlintLauncher) {
    let Ok(folder) = std::env::var("LAUNCHER_DUMP") else {
        return;
    };
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    let mut rgb = Vec::with_capacity(frame.len() * 3);
    for pixel in frame {
        let [_, red, green, blue] = pixel.to_be_bytes();
        rgb.extend([red, green, blue]);
    }
    let file = std::fs::File::create(format!("{folder}/{name}.png")).unwrap();
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgb)
        .unwrap();
}

#[test]
fn it_renders_on_every_screen_without_panicking() {
    for size in SIZES {
        for count in [0, 1, 3, 12] {
            let mut launcher = launcher(count, size);
            let mut frame = vec![0xdead_beef_u32; size.0 as usize * size.1 as usize];
            assert!(launcher.render(&mut frame, size.0, size.1) || !launcher.has_fresh_frame());
            // The background is the slate of the Material 3 dark theme, and opaque.
            assert_eq!(frame[0] & 0xff00_0000, 0, "{size:?} {count}");
            let counted = frame
                .iter()
                .filter(|&&pixel| pixel == frame[frame.len() - 1])
                .count();
            assert!(counted > 0 && counted < frame.len(), "{size:?} {count}");
            dump(
                &format!("library_{count}_{}x{}", size.0, size.1),
                &mut launcher,
            );
        }
    }
}

#[test]
fn a_tap_on_a_card_launches_that_game() {
    for size in SIZES {
        let mut launcher = launcher(3, size);
        for at in 0..3 {
            tap(&mut launcher, LauncherSpot::Card(at));
            assert_eq!(
                launcher.take_events(),
                [LauncherUiEvent::Launch(at)],
                "{size:?}"
            );
        }
    }
}

#[test]
fn the_gear_and_add_game_buttons_report_themselves() {
    let mut launcher = launcher(2, SIZES[0]);
    tap(&mut launcher, LauncherSpot::Settings);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenSettings]);
    tap(&mut launcher, LauncherSpot::Add);
    assert!(launcher.has_dialog(), "the add sheet opens");
    assert!(launcher.take_events().is_empty());
    dump("add_sheet", &mut launcher);
    tap(&mut launcher, LauncherSpot::AddFolder);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::AddGameFolder]);
    assert!(!launcher.has_dialog());
    tap(&mut launcher, LauncherSpot::Add);
    tap(&mut launcher, LauncherSpot::AddFile);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::AddGameFile]);
}

#[test]
fn the_empty_library_offers_to_add_a_game() {
    let mut launcher = launcher(0, SIZES[0]);
    tap(&mut launcher, LauncherSpot::EmptyAdd);
    assert!(launcher.has_dialog());
    assert!(launcher.back());
    assert!(!launcher.has_dialog());
    assert!(!launcher.back(), "Back on the bare library leaves");
}

#[test]
fn the_dots_of_a_card_open_its_actions() {
    let mut launcher = launcher(4, SIZES[1]);
    tap(&mut launcher, LauncherSpot::CardMenu(2));
    assert!(launcher.take_acts().is_empty());
    assert!(launcher.has_dialog());
    dump("actions", &mut launcher);
    tap(&mut launcher, LauncherSpot::Play);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Launch(2)]);
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    tap(&mut launcher, LauncherSpot::GameSettings);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::OpenGameSettings(0)]);
}

#[test]
fn the_saves_and_patches_open_inside_the_game_sheet_and_name_its_game() {
    let mut launcher = launcher(3, SIZES[0]);
    // Straight to the saves, as a front end (or a test) may: the sheet knows whose they are.
    launcher.show_saves(2, false);
    launcher.refresh();
    assert!(launcher.has_dialog());
    let item = launcher.ui.get_action_item();
    assert_eq!(item.id, 2);
    assert_eq!(item.title.text, "Game 2");
    assert_eq!(item.path, "/games/Game 2");
    launcher.show_patches(1, &[]);
    assert_eq!(launcher.ui.get_action_item().title.text, "Game 1");
    assert_eq!(launcher.saves_game(), Some(2));
    assert_eq!(launcher.patches_game(), Some(1));
    // Back leaves the sheet at once: there is nothing in it to fold first.
    assert!(launcher.back());
    assert_eq!(launcher.saves_game(), None);
    assert_eq!(launcher.patches_game(), None);
    assert!(!launcher.has_dialog());
    assert!(!launcher.back());
}

#[test]
fn the_sheet_shows_the_counts_the_game_has_now() {
    let mut launcher = launcher(2, SIZES[0]);
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    assert_eq!(launcher.ui.get_action_item().saves_count, 0);
    launcher.set_counts(&[3, 0], &[1, 0]);
    let item = launcher.ui.get_action_item();
    assert_eq!((item.saves_count, item.patches_count), (3, 1));
}

#[test]
fn escape_clears_the_search_and_closes_its_row() {
    let mut launcher = launcher(3, SIZES[0]);
    tap(&mut launcher, LauncherSpot::SearchToggle);
    launcher.type_text("game 1");
    launcher.refresh();
    assert_eq!(launcher.shown_games(), [1]);
    launcher.press_key("\u{1b}");
    launcher.refresh();
    assert_eq!(launcher.search_text(), "");
    assert!(!launcher.is_search_open());
    assert_eq!(launcher.shown_games(), [0, 1, 2], "every card is back");
}

#[test]
fn removing_a_game_asks_first() {
    let mut launcher = launcher(3, SIZES[0]);
    tap(&mut launcher, LauncherSpot::CardMenu(1));
    // On a phone, removing is on the Details tab.
    tap(&mut launcher, LauncherSpot::Tab(2));
    tap(&mut launcher, LauncherSpot::RemoveRow);
    assert!(launcher.take_acts().is_empty(), "the question comes first");
    dump("confirm_remove", &mut launcher);
    tap(&mut launcher, LauncherSpot::CancelRemove);
    assert!(launcher.take_acts().is_empty());
    assert!(!launcher.has_dialog());
    tap(&mut launcher, LauncherSpot::CardMenu(1));
    tap(&mut launcher, LauncherSpot::Tab(2));
    tap(&mut launcher, LauncherSpot::RemoveRow);
    tap(&mut launcher, LauncherSpot::ConfirmRemove);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Remove(1)]);
}

#[test]
fn a_long_press_opens_the_actions_and_does_not_launch() {
    let mut launcher = launcher(3, SIZES[0]);
    launcher.refresh();
    let (x, y) = launcher.spot(LauncherSpot::Card(0));
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    launcher.dispatch_pointer(x, y, PointerPhase::Press);
    std::thread::sleep(Duration::from_millis(700));
    launcher.advance(Duration::from_millis(700));
    launcher.dispatch_pointer(x, y, PointerPhase::Release);
    launcher.refresh();
    assert!(launcher.has_dialog(), "the actions are up");
    assert!(launcher.take_acts().is_empty(), "the release is no tap");
}

#[test]
fn a_drag_scrolls_the_grid_and_launches_nothing() {
    let mut launcher = launcher(40, SIZES[2]);
    launcher.refresh();
    let before = launcher.spot(LauncherSpot::Card(0));
    let (x, mut y) = (before.0 as f32, before.1 as f32);
    launcher.dispatch_pointer(x, y, PointerPhase::Press);
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(8));
        y -= 18.0;
        launcher.advance(Duration::from_millis(8));
        launcher.dispatch_pointer(x, y, PointerPhase::Move);
    }
    launcher.dispatch_pointer(x, y, PointerPhase::Release);
    launcher.refresh();
    assert!(launcher.take_events().is_empty(), "a drag is no tap");
    let after = launcher.spot(LauncherSpot::Card(0));
    assert!(after.1 < before.1, "{before:?} -> {after:?}");
}

#[test]
fn the_import_shows_its_progress_and_can_be_cancelled() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.set_import(Some(&ImportShown {
        title: "Adding Game".to_owned(),
        fraction: 0.4,
        status: "12 of 340 files, 54 of 800 MB".to_owned(),
        indeterminate: false,
    }));
    launcher.refresh();
    assert!(launcher.is_importing());
    assert!(!launcher.is_import_indeterminate());
    // The library stays open to the touch while work runs (the host decides what a tap may start).
    assert!(!launcher.has_dialog());
    dump("importing", &mut launcher);
    tap(&mut launcher, LauncherSpot::Card(0));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);
    tap(&mut launcher, LauncherSpot::CancelImport);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::CancelImport]);
    assert!(launcher.back());
    assert_eq!(launcher.take_events(), [LauncherUiEvent::CancelImport]);
    launcher.set_import(None);
    assert!(!launcher.is_importing());
}

#[test]
fn a_message_shows_and_is_dismissed() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.set_message(Some("Game 0: cannot start"), false);
    launcher.refresh();
    dump("message", &mut launcher);
    tap(&mut launcher, LauncherSpot::Message);
    // The "OK" lies at the right end of the strip; the middle is the text.
    assert!(launcher.take_events().is_empty());
    launcher.set_message(Some("Added"), true);
    launcher.set_message(None, false);
}

#[test]
fn the_saves_sheet_exports_imports_and_undoes() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.show_saves(1, true);
    launcher.set_saves(&one_save());
    launcher.refresh();
    assert_eq!(launcher.saves_game(), Some(1));
    dump("saves", &mut launcher);
    tap(&mut launcher, LauncherSpot::ExportSaves);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::ExportSaves]);
    tap(&mut launcher, LauncherSpot::UndoSaves);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::UndoSaves]);
    tap(&mut launcher, LauncherSpot::ImportSaves);
    assert!(launcher.take_acts().is_empty(), "a choice comes first");
    tap(&mut launcher, LauncherSpot::ImportFolder);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::ImportSavesFolder]);
    tap(&mut launcher, LauncherSpot::ImportSaves);
    tap(&mut launcher, LauncherSpot::ImportFile);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::ImportSavesFile]);
    // With nothing to undo, the row is greyed and does nothing.
    launcher.update_saves(false);
    tap(&mut launcher, LauncherSpot::UndoSaves);
    assert!(launcher.take_acts().is_empty());
    assert!(launcher.back());
    assert_eq!(launcher.saves_game(), None);
}

#[test]
fn the_replace_question_answers_both_ways_and_back_declines() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.show_saves(0, false);
    launcher.ask_import_saves(3, "backup.zip");
    launcher.refresh();
    dump("ask_saves", &mut launcher);
    tap(&mut launcher, LauncherSpot::ReplaceSaves);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::ConfirmSavesImport]);
    launcher.ask_import_saves(1, "backup.zip");
    tap(&mut launcher, LauncherSpot::KeepSaves);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::DeclineSavesImport]);
    launcher.ask_import_saves(1, "backup.zip");
    assert!(launcher.back());
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::DeclineSavesImport]);
}

#[test]
fn the_patches_sheet_lists_and_changes_patches() {
    let mut launcher = launcher(2, SIZES[1]);
    let patches = [
        PatchData {
            name: "Translation".to_owned(),
            enabled: true,
        },
        PatchData {
            name: "Fixes".to_owned(),
            enabled: false,
        },
    ];
    launcher.show_patches(1, &patches);
    launcher.refresh();
    assert_eq!(launcher.patches_game(), Some(1));
    assert_eq!(launcher.patches().len(), 2);
    dump("patches", &mut launcher);
    tap(&mut launcher, LauncherSpot::PatchSwitch(1));
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::TogglePatch(1)]);
    tap(&mut launcher, LauncherSpot::PatchMenu(0));
    tap(&mut launcher, LauncherSpot::MoveDown(0));
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::MovePatchDown(0)]);
    tap(&mut launcher, LauncherSpot::PatchMenu(1));
    tap(&mut launcher, LauncherSpot::MoveUp(1));
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::MovePatchUp(1)]);
    // The top patch cannot go up.
    tap(&mut launcher, LauncherSpot::PatchMenu(0));
    tap(&mut launcher, LauncherSpot::MoveUp(0));
    assert!(launcher.take_acts().is_empty());
    // Its menu is still up, and Back closes that first.
    assert!(launcher.back());
    tap(&mut launcher, LauncherSpot::ResetPatches);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::ResetPatches]);
    // Removing asks first.
    tap(&mut launcher, LauncherSpot::PatchMenu(1));
    tap(&mut launcher, LauncherSpot::RemovePatch(1));
    assert!(launcher.take_acts().is_empty());
    tap(&mut launcher, LauncherSpot::ConfirmRemovePatch);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::RemovePatch(1)]);
    tap(&mut launcher, LauncherSpot::AddPatch);
    tap(&mut launcher, LauncherSpot::AddPatchFolder);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::AddPatchFolder]);
    tap(&mut launcher, LauncherSpot::AddPatch);
    tap(&mut launcher, LauncherSpot::AddPatchFile);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::AddPatchFile]);
    assert!(launcher.back());
    assert_eq!(launcher.patches_game(), None);
}

fn installable(title: &str) -> GameDescriptor {
    GameDescriptor {
        title: title.to_owned(),
        slug: title.to_lowercase().replace(' ', "-"),
        icon: None,
        source_path: std::path::PathBuf::from(format!("/games/{title}.7z")),
        is_archive: true,
        engine_version: "Archive (.7z)".to_owned(),
        game_version: None,
        is_installable: true,
        is_favorite: false,
        is_new: false,
        last_played: None,
    }
}

#[test]
fn an_installable_card_opens_its_sheet_and_installs_instead_of_launching() {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(
        &[descriptor("Played", false), installable("Packed")],
        vec![String::new(); 2],
    );
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(SIZES[0].0, SIZES[0].1);
    launcher.refresh();
    // The shelf is sorted by title: "Packed" is card 0 and game 1 of the list.
    tap(&mut launcher, LauncherSpot::Card(0));
    assert!(
        launcher.take_acts().is_empty(),
        "a tap does not launch an archive"
    );
    assert!(launcher.has_dialog(), "it opens the sheet");
    assert_eq!(launcher.play_row_text(), "Install");
    dump("install_sheet", &mut launcher);
    tap(&mut launcher, LauncherSpot::Play);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::InstallGame(1)]);
    assert!(
        !launcher.has_dialog(),
        "the sheet closes for the progress bar"
    );
    // A game that is installed still plays.
    tap(&mut launcher, LauncherSpot::CardMenu(1));
    assert_eq!(launcher.play_row_text(), "Play");
    tap(&mut launcher, LauncherSpot::Play);
    assert_eq!(launcher.take_acts(), [LauncherUiEvent::Launch(0)]);
}

#[test]
fn the_sheet_of_an_installable_card_folds_the_rows_that_need_a_game() {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&[installable("Packed")], vec![String::new()]);
    launcher.set_saves_available(true);
    launcher.set_patches_available(true);
    launcher.resize(SIZES[0].0, SIZES[0].1);
    launcher.refresh();
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    assert!(launcher.has_dialog());
    assert_eq!(launcher.sheet_parts_shown(), (false, false));
}

#[test]
fn the_question_about_the_original_archive_keeps_or_deletes_it() {
    let mut launcher = launcher(1, SIZES[0]);
    launcher.ask_delete_archive("Packed", "Packed.7z");
    launcher.refresh();
    assert!(launcher.has_dialog());
    assert!(
        launcher
            .dialog_text()
            .contains("'Packed' is installed and ready to play")
    );
    assert!(
        launcher
            .dialog_text()
            .contains("Delete the original archive")
    );
    dump("ask_delete_archive", &mut launcher);
    tap(&mut launcher, LauncherSpot::KeepArchive);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::KeepArchive]);
    assert!(!launcher.has_dialog());
    launcher.ask_delete_archive("Packed", "Packed.7z");
    tap(&mut launcher, LauncherSpot::DeleteArchive);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::DeleteArchive]);
    assert!(!launcher.has_dialog());
    // Back keeps the archive.
    launcher.ask_delete_archive("Packed", "Packed.7z");
    assert!(launcher.back());
    assert_eq!(launcher.take_events(), [LauncherUiEvent::KeepArchive]);
}

#[test]
fn the_shared_folder_question_is_asked_once_over_nothing_else() {
    let mut launcher = launcher(1, SIZES[0]);
    launcher.ask_shared_folder("/storage/emulated/0/EasyWolf");
    launcher.refresh();
    dump("ask_shared", &mut launcher);
    tap(&mut launcher, LauncherSpot::AllowShared);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::AllowSharedFolder]);
    launcher.ask_shared_folder("/storage/emulated/0/EasyWolf");
    tap(&mut launcher, LauncherSpot::SkipShared);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::SkipSharedFolder]);
    tap(&mut launcher, LauncherSpot::Add);
    launcher.ask_shared_folder("/x");
    assert!(launcher.take_events().is_empty(), "not asked over a sheet");
}

#[test]
fn library_options_are_listed_and_chosen() {
    let mut launcher = launcher(1, SIZES[0]);
    launcher.set_options(&[
        ("Choose a file".to_owned(), "Soundfont: Built-in".to_owned()),
        ("Shared folder".to_owned(), "Off, tap to allow".to_owned()),
    ]);
    launcher.refresh();
    tap(&mut launcher, LauncherSpot::Options);
    assert!(launcher.has_dialog());
    dump("options", &mut launcher);
    tap(&mut launcher, LauncherSpot::Option(1));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Option(1)]);
    assert!(!launcher.has_dialog());
}

#[test]
fn a_library_of_more_than_four_games_can_be_searched() {
    let mut launcher = launcher(6, SIZES[0]);
    assert_eq!(launcher.shown_games().len(), 6);
    tap(&mut launcher, LauncherSpot::SearchToggle);
    tap(&mut launcher, LauncherSpot::Search);
    assert!(launcher.wants_text_input(), "the field has the focus");
    launcher.type_text("game 3");
    launcher.refresh();
    assert_eq!(launcher.search_text(), "game 3");
    assert_eq!(launcher.shown_games(), [3]);
    // The card that is left starts the game it names, not the first of the list.
    tap(&mut launcher, LauncherSpot::Card(0));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(3)]);
    dump("search", &mut launcher);
    for _ in 0..6 {
        launcher.backspace();
    }
    launcher.refresh();
    assert_eq!(launcher.shown_games().len(), 6);
}

#[test]
fn a_small_library_has_no_search() {
    let mut launcher = launcher(4, SIZES[0]);
    launcher.refresh();
    tap(&mut launcher, LauncherSpot::Search);
    assert!(!launcher.wants_text_input());
}

#[test]
fn japanese_titles_are_rasterized_and_ascii_ones_are_left_to_slint() {
    let launcher = launcher(1, SIZES[0]);
    let ascii = launcher.label("Wolf Game 2", 15.0);
    assert!(!ascii.has_art);
    assert_eq!(ascii.text, "Wolf Game 2");
    let japanese = launcher.label("狼の冒険", 15.0);
    assert!(japanese.has_art, "Slint's glyphs do not cover it");
    assert!(japanese.art.size().width > 0 && japanese.art.size().height > 0);
}

#[test]
fn a_japanese_game_is_listed_with_its_title_drawn() {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&[descriptor("狼の冒険", false)], vec![String::new()]);
    launcher.resize(1060, 2376);
    launcher.refresh();
    let items = launcher.ui.get_games();
    let item = slint::Model::row_data(&items, 0).unwrap();
    assert!(item.title.has_art);
    dump("japanese", &mut launcher);
}

#[test]
fn the_card_count_follows_the_width() {
    // A 440 logical pixel phone: 3 columns; an unfolded 680: 6; a 924 landscape window: 8.
    let columns = |size: (u32, u32)| {
        let mut launcher = launcher(12, size);
        launcher.refresh();
        let first = launcher.spot(LauncherSpot::Card(0)).1;
        (0..12)
            .take_while(|&at| launcher.spot(LauncherSpot::Card(at)).1 == first)
            .count()
    };
    assert_eq!(columns(SIZES[0]), 3);
    assert_eq!(columns(SIZES[1]), 6);
    assert_eq!(columns(SIZES[2]), 8);
}

#[test]
fn the_layout_switch_toggles_between_the_shelf_and_the_list() {
    for size in SIZES {
        let mut launcher = launcher(3, size);
        assert_eq!(launcher.layout_mode(), LayoutMode::Grid);
        tap(&mut launcher, LauncherSpot::LayoutToggle);
        assert_eq!(launcher.layout_mode(), LayoutMode::List, "{size:?}");
        assert!(
            launcher.take_events().is_empty(),
            "a switch launches nothing"
        );
        tap(&mut launcher, LauncherSpot::LayoutToggle);
        assert_eq!(launcher.layout_mode(), LayoutMode::Grid, "{size:?}");
    }
    // The front end can restore the player's last choice.
    let mut launcher = launcher(3, SIZES[0]);
    launcher.set_layout_mode(LayoutMode::List);
    assert_eq!(launcher.layout_mode(), LayoutMode::List);
}

#[test]
fn the_cards_and_their_dots_are_hit_in_both_layouts() {
    for size in SIZES {
        for mode in [LayoutMode::Grid, LayoutMode::List] {
            let mut launcher = launcher(7, size);
            launcher.set_layout_mode(mode);
            launcher.refresh();
            for at in 0..3 {
                tap(&mut launcher, LauncherSpot::Card(at));
                assert_eq!(
                    launcher.take_acts(),
                    [LauncherUiEvent::Launch(at)],
                    "{size:?} {mode:?}"
                );
                tap(&mut launcher, LauncherSpot::CardMenu(at));
                let events = launcher.take_acts();
                assert!(events.is_empty(), "{size:?} {mode:?} {at}: {events:?}");
                assert!(
                    launcher.has_dialog(),
                    "{size:?} {mode:?} {at}: the actions open"
                );
                tap(&mut launcher, LauncherSpot::Play);
                assert_eq!(
                    launcher.take_acts(),
                    [LauncherUiEvent::Launch(at)],
                    "{size:?} {mode:?}"
                );
            }
        }
    }
}

#[test]
fn the_list_has_one_row_to_a_line_and_the_shelf_several() {
    let mut launcher = launcher(6, SIZES[1]);
    launcher.refresh();
    let shelf_first = launcher.spot(LauncherSpot::Card(0)).1;
    assert_eq!(launcher.spot(LauncherSpot::Card(1)).1, shelf_first);
    launcher.set_layout_mode(LayoutMode::List);
    launcher.refresh();
    let rows: Vec<i32> = (0..3)
        .map(|at| launcher.spot(LauncherSpot::Card(at)).1)
        .collect();
    assert!(rows[0] < rows[1] && rows[1] < rows[2], "{rows:?}");
    // Each row is 68 logical pixels high with 8 between them.
    let step = 76.0 * launcher.scale();
    #[allow(clippy::cast_precision_loss)]
    let measured = (rows[1] - rows[0]) as f32;
    assert!((measured - step).abs() <= 1.0, "{measured} vs {step}");
}

#[test]
fn the_search_row_opens_by_the_button_and_by_the_slash_key() {
    let make_launcher = launcher;
    let mut launcher = launcher(3, SIZES[0]);
    assert!(!launcher.is_search_open(), "a small library starts without");
    tap(&mut launcher, LauncherSpot::SearchToggle);
    assert!(launcher.is_search_open());
    assert!(launcher.wants_text_input(), "the cursor is in the field");
    launcher.type_text("game 1");
    launcher.refresh();
    assert_eq!(launcher.shown_games(), [1]);
    // Closing it clears the search, so no card stays hidden behind a field no one sees.
    tap(&mut launcher, LauncherSpot::SearchToggle);
    assert!(!launcher.is_search_open());
    launcher.refresh();
    assert_eq!(launcher.shown_games().len(), 3);

    let mut second = make_launcher(3, SIZES[0]);
    second.type_text("/");
    second.refresh();
    assert!(second.is_search_open(), "the slash key opens the search");
    assert!(second.wants_text_input());
    assert_eq!(second.search_text(), "", "the slash is not typed into it");
}

/// The bottom `rows` pixel rows of a frame of the launcher.
fn bottom_of(launcher: &mut SlintLauncher, rows: usize) -> Vec<u32> {
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    frame.split_off(frame.len() - rows * width as usize)
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_footer_hints_follow_the_controls_in_use() {
    let mut launcher = launcher(3, SIZES[1]);
    assert_eq!(launcher.input_hint_mode(), InputHintMode::Touch);
    let footer_rows = (32.0 * launcher.scale()).round() as usize - 4;
    let touch = bottom_of(&mut launcher, footer_rows);
    assert!(
        touch.iter().all(|&pixel| pixel == touch[0]),
        "a touch screen has no hints: the bottom is bare"
    );
    launcher.set_input_hint_mode(InputHintMode::Keyboard);
    launcher.refresh();
    assert_eq!(launcher.input_hint_mode(), InputHintMode::Keyboard);
    let keyboard = bottom_of(&mut launcher, footer_rows);
    assert!(
        keyboard.iter().any(|&pixel| pixel != keyboard[0]),
        "a keyboard sees [Enter] [/] [F2]"
    );
    launcher.set_input_hint_mode(InputHintMode::Controller);
    launcher.refresh();
    let controller = bottom_of(&mut launcher, footer_rows);
    assert!(controller.iter().any(|&pixel| pixel != controller[0]));
    assert_ne!(
        keyboard, controller,
        "[A] [Y] [Start] are not the keyboard's"
    );
    launcher.set_input_hint_mode(InputHintMode::Touch);
    launcher.refresh();
    assert_eq!(bottom_of(&mut launcher, footer_rows), touch);
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_controller_hints_name_the_confirm_button_the_pad_has() {
    let mut launcher = launcher(3, SIZES[1]);
    let footer_rows = (32.0 * launcher.scale()).round() as usize - 4;
    launcher.set_input_hint_mode(InputHintMode::Controller);
    launcher.refresh();
    let bottom_right = bottom_of(&mut launcher, footer_rows);
    launcher.set_pad_swap(true);
    launcher.refresh();
    let swapped = bottom_of(&mut launcher, footer_rows);
    assert_ne!(
        bottom_right, swapped,
        "Launch is B, not A, when the right button confirms"
    );
    launcher.set_pad_swap(false);
    launcher.refresh();
    assert_eq!(bottom_of(&mut launcher, footer_rows), bottom_right);
}

#[test]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn the_escape_keycap_of_the_search_is_a_keyboards() {
    let mut launcher = launcher(3, SIZES[1]);
    tap(&mut launcher, LauncherSpot::SearchToggle);
    assert!(launcher.is_search_open());
    let (width, _) = launcher.size();
    let band = |launcher: &mut SlintLauncher| {
        let (_, height) = launcher.size();
        let mut frame = vec![0u32; width as usize * height as usize];
        launcher.render(&mut frame, width, height);
        // The search row: under the 56 px app bar.
        let scale = launcher.scale();
        let (top, bottom) = (
            (56.0 * scale).round() as usize,
            (108.0 * scale).round() as usize,
        );
        frame[top * width as usize..bottom * width as usize].to_vec()
    };
    let touch = band(&mut launcher);
    launcher.set_input_hint_mode(InputHintMode::Keyboard);
    launcher.refresh();
    assert_ne!(band(&mut launcher), touch, "[ESC] shows for a keyboard");
    launcher.set_input_hint_mode(InputHintMode::Touch);
    launcher.refresh();
    assert_eq!(band(&mut launcher), touch);
}

#[test]
fn a_game_is_worded_by_its_saves_and_patches_and_never_by_its_path() {
    use crate::slint_ui::GameText;
    let launcher = launcher(1, SIZES[0]);
    let text = launcher.ui.global::<GameText>();
    assert_eq!(text.invoke_saves(0), "0 Saves");
    assert_eq!(text.invoke_saves(1), "1 Save");
    assert_eq!(text.invoke_saves(3), "3 Saves");
    assert_eq!(text.invoke_patches(0), "0 Patches");
    assert_eq!(text.invoke_patches(1), "1 Patch");
    assert_eq!(text.invoke_patches(2), "2 Patches");
    // The list row takes its subtitle from these two alone.
    let source = include_str!("../../../wolf-ui/ui/launcher/game_card.slint");
    let row = source.split("component GameListRow").nth(1).unwrap();
    let row = row.split("\n}\n").next().unwrap();
    assert!(
        !row.contains("game.path"),
        "a row never shows where the game is"
    );
}

#[test]
fn the_sheet_names_the_engine_version_of_the_game() {
    let mut launcher = launcher(2, SIZES[1]);
    let mut list = games(2);
    list[1].engine_version = "WOLF RPG v2.10".to_owned();
    list[0].engine_version = String::new();
    launcher.set_games(&list, vec![String::new(); 2]);
    launcher.refresh();
    launcher.show_saves(1, false);
    assert_eq!(launcher.ui.get_action_item().engine_label, "WOLF RPG v2.10");
    launcher.show_saves(0, false);
    assert_eq!(launcher.ui.get_action_item().engine_label, "WOLF RPG");
}

#[test]
fn the_game_version_is_apart_from_the_engine_version() {
    let mut launcher = launcher(2, SIZES[1]);
    let mut list = games(2);
    list[1].game_version = Some("v1.05".to_owned());
    launcher.set_games(&list, vec![String::new(); 2]);
    launcher.refresh();

    launcher.show_saves(1, false);
    let item = launcher.ui.get_action_item();
    assert_eq!(item.version_label, "v1.05");
    assert_eq!(
        item.engine_label, "WOLF RPG v3.31",
        "the engine is detected, not typed"
    );
    launcher.show_saves(0, false);
    let item = launcher.ui.get_action_item();
    assert_eq!(item.version_label, "", "a game with no version shows none");
    assert_eq!(item.engine_label, "WOLF RPG v3.31");
}

#[test]
fn the_details_sheet_starts_from_the_game_version_and_leaves_the_engine_alone() {
    let mut launcher = starred_library(&[]);
    let mut list = games(1);
    list[0].game_version = Some("v1.05".to_owned());
    launcher.set_games(&list, vec![String::new()]);
    launcher.refresh();
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    tap(&mut launcher, LauncherSpot::EditRow);
    assert_eq!(launcher.details_form().version, "v1.05");
    assert_eq!(
        launcher.ui.get_action_item().engine_label,
        "WOLF RPG v3.31",
        "the sheet's engine badge reads the detected version"
    );
}

/// A launcher on the desktop shelf: the game sheet offers packaging.
fn packaging_library() -> SlintLauncher {
    let mut launcher = launcher(2, SIZES[1]);
    launcher.set_package_available(true);
    launcher
}

#[test]
fn the_package_row_only_shows_where_the_front_end_packages() {
    let mut phone = launcher(2, SIZES[1]);
    tap(&mut phone, LauncherSpot::CardMenu(0));
    assert!(
        !phone.ui.get_sheet_package_shown(),
        "a phone has no such button"
    );

    let mut desktop = packaging_library();
    tap(&mut desktop, LauncherSpot::CardMenu(0));
    assert!(desktop.ui.get_sheet_package_shown());
}

#[test]
fn the_package_row_asks_the_host_for_the_export_sheet() {
    let mut launcher = packaging_library();
    tap(&mut launcher, LauncherSpot::CardMenu(1));
    tap(&mut launcher, LauncherSpot::PackageRow);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenPackage(1)]);
    assert!(
        !launcher.package_is_open(),
        "the host opens the sheet itself"
    );
    launcher.show_package(
        1,
        "Game 1",
        "Data folder, 12 files, 3 MB",
        None,
        "/out/Game 1",
    );
    assert!(launcher.package_is_open());
    assert!(launcher.has_dialog());
    let form = launcher.package_form();
    assert_eq!(form.game, 1);
    assert_eq!(form.title, "Game 1");
    assert_eq!(form.opened_title, "Game 1");
    assert_eq!(form.out_dir, "/out/Game 1");
    assert!(form.windows && !form.linux && !form.macos && !form.android && !form.web);
    assert_eq!(form.android_key, "");
}

#[test]
fn the_platform_switches_and_the_package_button_report_what_was_chosen() {
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    tap(&mut launcher, LauncherSpot::ExportWindows);
    tap(&mut launcher, LauncherSpot::ExportLinux);
    tap(&mut launcher, LauncherSpot::ExportAndroid);
    tap(&mut launcher, LauncherSpot::ExportWeb);
    let form = launcher.package_form();
    assert!(!form.windows && form.linux && !form.macos && form.android && form.web);
    // Android shows its key field.
    assert!(launcher.ui.get_export_android());
    tap(&mut launcher, LauncherSpot::ExportRun);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::RunPackage(0)]);
}

#[test]
fn the_package_button_does_nothing_with_no_platform() {
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    tap(&mut launcher, LauncherSpot::ExportWindows);
    assert!(!launcher.package_form().windows);
    tap(&mut launcher, LauncherSpot::ExportRun);
    assert_eq!(launcher.take_events(), []);
}

#[test]
fn a_running_export_cannot_be_closed_and_a_finished_one_offers_its_folder() {
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    launcher.set_package_status("Packaging for Windows...", PackageState::Running);
    assert!(launcher.back(), "Back is taken");
    assert!(
        launcher.package_is_open(),
        "but the sheet stays while the work runs"
    );
    launcher.set_package_status("Windows: /out/Game 0", PackageState::Done);
    tap(&mut launcher, LauncherSpot::ExportFolder);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenPackageFolder]);
    assert!(launcher.back());
    assert!(!launcher.package_is_open());
}

#[test]
fn the_distribution_profile_holds_what_the_host_puts_in_it() {
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    assert_eq!(launcher.export_profile(), ExportProfile::default());
    let profiles = [
        ExportProfile {
            preset: PackPreset::Kiosk,
            settings_menu: false,
            quick_bar: false,
            dev_hud: false,
            fullscreen: true,
            window_scale: wolf_host::pack_config::WindowScale::fixed(4),
            resizable: false,
            shown: ShownSettings::NONE,
            ..ExportProfile::default()
        },
        ExportProfile {
            preset: PackPreset::Minimal,
            window_scale: wolf_host::pack_config::WindowScale::fixed(2),
            shown: ShownSettings {
                volumes: true,
                controls: false,
                display: true,
                keys: false,
            },
            ..ExportProfile::default()
        },
        ExportProfile {
            preset: PackPreset::Commercial,
            dev_hud: false,
            ..ExportProfile::default()
        },
        ExportProfile {
            control_mode: Some(wolf_host::pack_config::ControlMode::Gamepad),
            wasd_movement: true,
            pad_buttons: wolf_host::pack_config::PadButtonLayout::Classic,
            ..ExportProfile::default()
        },
    ];
    for profile in profiles {
        launcher.set_export_profile(&profile);
        assert_eq!(launcher.export_profile(), profile);
    }
    launcher.set_export_profile_status("Cannot write", true);
    assert_eq!(
        launcher.export_profile_status(),
        ("Cannot write".to_owned(), true)
    );
}

#[test]
fn the_phase_three_fields_round_trip_through_the_launcher_window() {
    use wolf_host::pack_config::AndroidOrientation;
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    let defaults = launcher.export_profile();
    assert_eq!(defaults.accent_color, "");
    assert!(!defaults.embed_config && defaults.internet && defaults.vibrate);
    assert!(!defaults.mute_on_unfocus);
    assert_eq!(defaults.orientation, AndroidOrientation::SensorLandscape);
    for orientation in AndroidOrientation::ALL {
        let profile = ExportProfile {
            accent_color: "#e11d48".to_owned(),
            embed_config: true,
            package_id: "com.studio.game".to_owned(),
            orientation,
            internet: false,
            vibrate: false,
            mute_on_unfocus: true,
            ..ExportProfile::default()
        };
        launcher.set_export_profile(&profile);
        assert_eq!(launcher.export_profile(), profile, "{orientation:?}");
    }
    // The text the creator typed comes back as it was typed, spelled right or not: the host judges it.
    let typed = ExportProfile {
        accent_color: "not a color".to_owned(),
        package_id: "Bad Id".to_owned(),
        ..ExportProfile::default()
    };
    launcher.set_export_profile(&typed);
    assert_eq!(launcher.export_profile(), typed);
    // A profile put back to the defaults clears them.
    launcher.set_export_profile(&ExportProfile::default());
    assert_eq!(launcher.export_profile(), ExportProfile::default());
}

#[test]
fn the_distribution_profile_folds_open_and_asks_for_presets_and_saving() {
    let mut launcher = packaging_library();
    launcher.show_package(0, "Game 0", "", None, "/out");
    assert!(!launcher.export_profile_is_open(), "it starts folded");
    tap(&mut launcher, LauncherSpot::ExportProfile);
    assert!(launcher.export_profile_is_open());
    // Unfolded, the sheet scrolls: its button is pressed through its callback.
    launcher.ui.invoke_save_export_profile();
    assert_eq!(
        launcher.take_events(),
        [LauncherUiEvent::SavePackageProfile]
    );
    // A preset picked is the host's to answer; one out of range is no event.
    launcher.ui.invoke_export_preset_picked(2);
    launcher.ui.invoke_export_preset_picked(9);
    assert_eq!(
        launcher.take_events(),
        [LauncherUiEvent::PackagePreset(PackPreset::Minimal)]
    );
    // The host setting the preset is no pick.
    launcher.set_export_profile(&ExportProfile {
        preset: PackPreset::Kiosk,
        ..ExportProfile::default()
    });
    assert_eq!(launcher.take_events(), []);
    tap(&mut launcher, LauncherSpot::ExportProfile);
    assert!(!launcher.export_profile_is_open());
}

#[test]
fn a_dropped_game_is_offered_to_play_or_to_package() {
    let mut launcher = packaging_library();
    launcher.show_drop_offer(1, "Game 1 is on the shelf.");
    assert!(launcher.has_dialog());
    tap(&mut launcher, LauncherSpot::DropPackage);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::OpenPackage(1)]);
    assert!(!launcher.has_dialog(), "the offer closes");

    launcher.show_drop_offer(0, "Game 0 is on the shelf.");
    tap(&mut launcher, LauncherSpot::DropPlay);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(0)]);
}

/// Games titled `title`, with `saves` and `patches` each.
fn counted_library() -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    let mut list = Vec::new();
    for title in ["beta", "Alpha", "delta", "Charlie"] {
        list.push(descriptor(title, false));
    }
    launcher.set_games(&list, vec![String::new(); 4]);
    // beta 2/0, Alpha 0/3, delta 5/1, Charlie 2/3.
    launcher.set_counts(&[2, 0, 5, 2], &[0, 3, 1, 3]);
    launcher.resize(SIZES[1].0, SIZES[1].1);
    launcher.refresh();
    launcher
}

#[test]
fn the_sort_chip_cycles_the_orders_and_keeps_each_games_place() {
    let mut launcher = counted_library();
    assert_eq!(launcher.sort_mode(), LauncherSortMode::TitleAsc);
    // Titles A-Z ignoring case: Alpha(1) beta(0) Charlie(3) delta(2).
    assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
    for (mode, shown) in [
        (LauncherSortMode::TitleDesc, [2, 3, 0, 1]),
        // No game is starred: the favorites-first order is the order by title.
        (LauncherSortMode::FavoritesFirst, [1, 0, 3, 2]),
        // Most saves first, ties by title: delta 5, beta 2, Charlie 2, Alpha 0.
        (LauncherSortMode::MostSaves, [2, 0, 3, 1]),
        // Most patches first, ties by title: Alpha 3, Charlie 3, delta 1, beta 0.
        (LauncherSortMode::MostPatches, [1, 3, 2, 0]),
        // No game was played: the order by title.
        (LauncherSortMode::RecentlyPlayed, [1, 0, 3, 2]),
        (LauncherSortMode::TitleAsc, [1, 0, 3, 2]),
    ] {
        tap(&mut launcher, LauncherSpot::Sort);
        launcher.take_events();
        launcher.refresh();
        assert_eq!(launcher.sort_mode(), mode);
        assert_eq!(launcher.shown_games(), shown, "{mode:?}");
    }
}

/// Four games, `beta`, `Alpha`, `delta` and `Charlie` (places 0 to 3), with the places in
/// `starred` starred.
fn starred_library(starred: &[usize]) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    let mut list = Vec::new();
    for (at, title) in ["beta", "Alpha", "delta", "Charlie"]
        .into_iter()
        .enumerate()
    {
        let mut game = descriptor(title, false);
        game.is_favorite = starred.contains(&at);
        list.push(game);
    }
    launcher.set_games(&list, vec![String::new(); 4]);
    launcher.resize(SIZES[1].0, SIZES[1].1);
    launcher.refresh();
    launcher
}

fn frame(launcher: &mut SlintLauncher) -> Vec<u32> {
    let (w, h) = launcher.size();
    let mut pixels = vec![0u32; (w * h) as usize];
    launcher.refresh();
    launcher.render(&mut pixels, w, h);
    pixels
}

#[test]
fn a_starred_game_wears_a_star_on_its_tile_and_its_row() {
    for layout in [LayoutMode::Grid, LayoutMode::List] {
        let mut plain = starred_library(&[]);
        plain.set_layout_mode(layout);
        let mut starred = starred_library(&[1]);
        starred.set_layout_mode(layout);
        assert_ne!(frame(&mut plain), frame(&mut starred), "{layout:?}");
        // The flag reaches the component's own model, and only for the starred game.
        let flags: Vec<bool> = {
            let games = starred.ui.get_games();
            (0..slint::Model::row_count(&games))
                .filter_map(|row| slint::Model::row_data(&games, row))
                .map(|item| item.is_favorite)
                .collect()
        };
        // Shown by title: Alpha (starred), beta, Charlie, delta.
        assert_eq!(flags, [true, false, false, false], "{layout:?}");
    }
}

#[test]
fn the_favorites_chip_lists_the_starred_games_and_all_brings_the_rest_back() {
    let mut launcher = starred_library(&[1, 3]);
    assert!(!launcher.favorites_only());
    assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
    tap(&mut launcher, LauncherSpot::FavoritesChip);
    launcher.take_events();
    launcher.refresh();
    assert!(launcher.favorites_only());
    // Alpha and Charlie, by title.
    assert_eq!(launcher.shown_games(), [1, 3]);
    tap(&mut launcher, LauncherSpot::AllChip);
    launcher.take_events();
    launcher.refresh();
    assert!(!launcher.favorites_only());
    assert_eq!(launcher.shown_games(), [1, 0, 3, 2]);
}

#[test]
fn the_filter_and_the_search_work_together() {
    let mut launcher = starred_library(&[1, 3]);
    tap(&mut launcher, LauncherSpot::FavoritesChip);
    // A library of four games has no search row until the magnifier opens it.
    tap(&mut launcher, LauncherSpot::SearchToggle);
    tap(&mut launcher, LauncherSpot::Search);
    launcher.type_text("char");
    launcher.take_events();
    launcher.refresh();
    assert_eq!(launcher.shown_games(), [3], "starred and matching");
    launcher.type_text("zzz");
    launcher.take_events();
    assert!(launcher.shown_games().is_empty());
    assert_eq!(launcher.empty_note(), "No game matches the search");
}

#[test]
fn with_no_favorite_the_filter_says_so_and_the_chips_stay_to_go_back() {
    let mut launcher = starred_library(&[]);
    tap(&mut launcher, LauncherSpot::FavoritesChip);
    launcher.take_events();
    launcher.refresh();
    assert!(launcher.shown_games().is_empty());
    assert_eq!(
        launcher.empty_note(),
        "No favorite games yet. Tap the star in a game's sheet to pin it here."
    );
    // The way back is still there.
    tap(&mut launcher, LauncherSpot::AllChip);
    launcher.take_events();
    launcher.refresh();
    assert_eq!(launcher.shown_games().len(), 4);
}

#[test]
fn the_favorites_first_order_puts_the_starred_games_ahead_each_group_by_title() {
    let mut launcher = starred_library(&[0, 2]);
    for _ in 0..2 {
        tap(&mut launcher, LauncherSpot::Sort);
        launcher.take_events();
    }
    launcher.refresh();
    assert_eq!(launcher.sort_mode(), LauncherSortMode::FavoritesFirst);
    // beta and delta are starred, then Alpha and Charlie.
    assert_eq!(launcher.shown_games(), [0, 2, 1, 3]);
}

#[test]
fn the_game_sheet_stars_and_unstars_and_says_which() {
    let mut launcher = starred_library(&[]);
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    assert!(!launcher.ui.get_action_item().is_favorite);
    tap(&mut launcher, LauncherSpot::FavoriteRow);
    // `Alpha` is the first card and `beta` is place 1 in A-Z; the sheet is of the first card.
    assert_eq!(launcher.take_events(), [LauncherUiEvent::ToggleFavorite(1)]);
    assert!(launcher.has_dialog(), "the sheet stays up");
    // The host stars the game and lists the games again: the same row now takes the star away.
    let mut list: Vec<GameDescriptor> = ["beta", "Alpha", "delta", "Charlie"]
        .into_iter()
        .map(|title| descriptor(title, false))
        .collect();
    list[1].is_favorite = true;
    launcher.set_games(&list, vec![String::new(); 4]);
    launcher.refresh();
    assert!(launcher.ui.get_action_item().is_favorite);
    assert!(launcher.has_dialog());
}

#[test]
fn the_details_sheet_starts_from_the_title_and_version_shown_and_saves_what_was_typed() {
    let mut launcher = starred_library(&[]);
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    tap(&mut launcher, LauncherSpot::EditRow);
    assert!(launcher.has_dialog());
    let form = launcher.details_form();
    assert_eq!(form.title, "Alpha");
    assert_eq!(
        form.version, "",
        "the engine is no version of the game's own"
    );
    assert_eq!(form.icon, IconEdit::Keep);
    assert!(!launcher.wants_text_input(), "no cursor yet");

    tap(&mut launcher, LauncherSpot::TitleField);
    assert!(launcher.wants_text_input());
    launcher.type_text(" Remix");
    tap(&mut launcher, LauncherSpot::VersionField);
    launcher.type_text("v1.05");
    tap(&mut launcher, LauncherSpot::SaveDetails);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::SaveDetails(1)]);
    assert!(!launcher.has_dialog(), "saving closes the sheet");
    let saved = launcher.details_form();
    assert_eq!(
        (saved.title.as_str(), saved.version.as_str()),
        ("Alpha Remix", "v1.05")
    );
}

#[test]
fn cancel_and_back_close_the_details_sheet_without_saving() {
    let mut launcher = starred_library(&[]);
    for close in [0, 1] {
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        tap(&mut launcher, LauncherSpot::EditRow);
        tap(&mut launcher, LauncherSpot::TitleField);
        launcher.type_text("zzz");
        if close == 0 {
            tap(&mut launcher, LauncherSpot::CancelDetails);
        } else {
            assert!(launcher.back());
        }
        assert!(launcher.take_events().is_empty(), "close {close}");
        assert!(!launcher.has_dialog(), "close {close}");
    }
    // The next time the sheet opens it starts from the game again, not from the typing.
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    tap(&mut launcher, LauncherSpot::EditRow);
    assert_eq!(launcher.details_form().title, "Alpha");
}

#[test]
fn the_icon_of_the_details_sheet_is_changed_by_the_host_and_reset_by_the_sheet() {
    let mut launcher = starred_library(&[]);
    tap(&mut launcher, LauncherSpot::CardMenu(0));
    tap(&mut launcher, LauncherSpot::EditRow);
    tap(&mut launcher, LauncherSpot::ChangeIcon);
    // The sheet asked what the game reads when it opened, and the icon was asked for.
    let events = launcher.take_events();
    assert!(events.contains(&LauncherUiEvent::ChangeIcon), "{events:?}");
    assert!(
        events.iter().all(|event| matches!(
            event,
            LauncherUiEvent::ChangeIcon | LauncherUiEvent::OpenDetails(_)
        )),
        "{events:?}"
    );
    assert!(
        launcher.has_dialog(),
        "the sheet waits for the picked image"
    );
    // What the player picked: a real PNG.
    let png = icon_png();
    assert!(launcher.set_details_icon(png.clone()));
    assert_eq!(launcher.details_form().icon, IconEdit::Replace(png));
    // Bytes that are no image change nothing.
    assert!(!launcher.set_details_icon(b"not an image".to_vec()));
    assert!(matches!(launcher.details_form().icon, IconEdit::Replace(_)));
    tap(&mut launcher, LauncherSpot::ResetIcon);
    assert_eq!(launcher.details_form().icon, IconEdit::Reset);
    // A later pick replaces the reset.
    assert!(launcher.set_details_icon(icon_png()));
    assert!(matches!(launcher.details_form().icon, IconEdit::Replace(_)));
}

#[test]
fn a_sorted_card_launches_and_opens_the_game_it_shows() {
    let mut launcher = counted_library();
    // Z-A puts `delta` (library place 2) first.
    tap(&mut launcher, LauncherSpot::Sort);
    launcher.take_events();
    launcher.refresh();
    tap(&mut launcher, LauncherSpot::Card(0));
    assert_eq!(launcher.take_events(), [LauncherUiEvent::Launch(2)]);
    tap(&mut launcher, LauncherSpot::CardMenu(1));
    launcher.take_events();
    assert_eq!(
        launcher.ui.get_action_item().id,
        3,
        "Charlie is second in Z-A"
    );
    // The order holds through a search.
    assert!(launcher.back());
    launcher.type_text("/");
    launcher.type_text("a");
    launcher.take_events();
    launcher.refresh();
    assert_eq!(launcher.shown_games(), [2, 3, 0, 1]);
}

#[test]
fn the_sub_header_shows_over_the_shelf_too() {
    let launcher = counted_library();
    assert_eq!(launcher.layout_mode(), LayoutMode::Grid);
    // The chip is below the app bar (56 px) and inside the 24 px sub-header.
    let (_, y) = launcher.spot(LauncherSpot::Sort);
    let scale = launcher.scale();
    assert!(
        (y as f32) > 56.0 * scale && (y as f32) < 82.0 * scale,
        "{y}"
    );
    // And the cards sit under it.
    let (_, card_y) = launcher.spot(LauncherSpot::Card(0));
    assert!(card_y > y);
}

#[test]
fn work_that_cannot_be_cancelled_shows_no_cancel_and_swallows_back() {
    let mut launcher = launcher(2, SIZES[0]);
    let shown = ImportShown {
        title: "Removing Game 0".to_owned(),
        fraction: 0.5,
        status: "3 of 6 files".to_owned(),
        indeterminate: false,
    };
    launcher.set_import(Some(&shown));
    launcher.set_import_cancellable(false);
    launcher.refresh();
    assert!(launcher.is_importing());
    assert!(!launcher.ui.get_import_cancellable());
    // A progress update keeps it so.
    launcher.set_import(Some(&shown));
    assert!(!launcher.ui.get_import_cancellable());
    tap(&mut launcher, LauncherSpot::CancelImport);
    assert!(
        launcher.take_events().is_empty(),
        "the hidden button does nothing"
    );
    assert!(launcher.back(), "Back is taken, not passed on");
    assert!(launcher.take_events().is_empty(), "and cancels nothing");
    launcher.set_import(None);
    assert!(
        launcher.ui.get_import_cancellable(),
        "the next work can be cancelled"
    );
}

#[test]
fn a_library_that_outgrows_four_games_leaves_its_search_shut() {
    let mut launcher = launcher(5, SIZES[0]);
    assert!(!launcher.is_search_open(), "a phone shows more cards first");
    let list = games(6);
    launcher.set_games(&list, vec![String::new(); 6]);
    assert!(!launcher.is_search_open());
    tap(&mut launcher, LauncherSpot::SearchToggle);
    assert!(launcher.is_search_open());
    launcher.set_games(&games(7), vec![String::new(); 7]);
    assert!(launcher.is_search_open(), "an open search stays open");
    launcher.set_games(&[], Vec::new());
    assert!(!launcher.is_search_open());
}

/// A 32 x 32 icon: a diagonal wash, as a PNG.
fn icon_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 32, 32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut data = Vec::new();
        for y in 0..32u8 {
            for x in 0..32u8 {
                data.extend([x * 8, 90 + y * 4, 200u8.saturating_sub(x * 4), 255]);
            }
        }
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&data)
            .unwrap();
    }
    bytes
}

/// The views the redesign is judged by, at a phone's and an unfolded foldable's size, written
/// out when `LAUNCHER_DUMP` names a folder.
#[test]
fn the_console_views_are_dumped_for_a_look() {
    if std::env::var("LAUNCHER_DUMP").is_err() {
        return;
    }
    for (tag, size) in [("phone", (1080, 2400)), ("foldable", (2156, 2344))] {
        let mut list = games(6);
        list[0].title = "A Very Long Game Title That Wraps Onto A Second Line".to_owned();
        list[0].icon = Some(icon_png());
        list[2].icon = Some(icon_png());
        let mut launcher = SlintLauncher::new();
        launcher.set_games(&list, vec!["This only forgets the game.".to_owned(); 6]);
        launcher.set_counts(&[3, 0, 1, 0, 0, 0], &[1, 0, 0, 0, 0, 2]);
        launcher.set_saves_available(true);
        launcher.set_patches_available(true);
        launcher.set_options(&[("Choose a file".to_owned(), "Soundfont: Built-in".to_owned())]);
        launcher.resize(size.0, size.1);
        launcher.refresh();
        dump(&format!("console_grid_{tag}"), &mut launcher);
        launcher.set_layout_mode(LayoutMode::List);
        launcher.refresh();
        dump(&format!("console_list_{tag}"), &mut launcher);
        launcher.set_layout_mode(LayoutMode::Grid);
        tap(&mut launcher, LauncherSpot::CardMenu(0));
        dump(&format!("console_actions_{tag}"), &mut launcher);
        launcher.back();
        launcher.show_saves(0, true);
        launcher.set_saves(&one_save());
        launcher.refresh();
        dump(&format!("console_saves_{tag}"), &mut launcher);
        launcher.back();
        launcher.show_patches(
            5,
            &[
                PatchData {
                    name: "Translation".to_owned(),
                    enabled: true,
                },
                PatchData {
                    name: "Fixes".to_owned(),
                    enabled: false,
                },
            ],
        );
        launcher.refresh();
        dump(&format!("console_patches_{tag}"), &mut launcher);
        launcher.back();
        launcher.set_message(Some("Added Game 3"), true);
        launcher.refresh();
        dump(&format!("console_notice_{tag}"), &mut launcher);
        launcher.set_message(Some("Game 3: cannot start"), false);
        launcher.refresh();
        dump(&format!("console_error_{tag}"), &mut launcher);
        let mut empty = SlintLauncher::new();
        empty.resize(size.0, size.1);
        empty.refresh();
        dump(&format!("console_empty_{tag}"), &mut empty);
    }
}

#[test]
fn a_second_launcher_and_a_modal_share_a_thread() {
    let first = launcher(1, SIZES[2]);
    let mut second = launcher(2, SIZES[2]);
    assert!(second.refresh() || second.has_fresh_frame());
    drop(first);
}

#[test]
fn the_same_size_is_left_alone_and_a_new_one_draws_again() {
    let mut launcher = launcher(3, SIZES[2]);
    let mut frame = vec![0u32; 960 * 540];
    launcher.render(&mut frame, 960, 540);
    assert!(!launcher.render(&mut frame, 960, 540), "nothing changed");
    let mut tall = vec![0u32; 1060 * 2376];
    assert!(launcher.render(&mut tall, 1060, 2376));
    assert_eq!(launcher.size(), (1060, 2376));
}

#[test]
fn the_cards_stay_where_their_spots_are_while_an_import_runs() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.set_import(Some(&ImportShown {
        title: "Adding Game".to_owned(),
        fraction: 0.5,
        status: String::new(),
        indeterminate: false,
    }));
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    let background = frame[width as usize * 600];
    let (x, y) = launcher.spot(LauncherSpot::CardMenu(0));
    let at = y as usize * width as usize + x as usize;
    // The tile's well is drawn there, not the empty background above a card that sank.
    assert_ne!(frame[at], background);
}

#[test]
fn the_cards_are_square_console_tiles_a_row_apart_below_a_roomy_sub_header() {
    let mut launcher = launcher(4, SIZES[0]);
    let scale = scale_for(SIZES[0].0, SIZES[0].1, 1.0);
    let first = launcher.spot(LauncherSpot::Card(0));
    let second = launcher.spot(LauncherSpot::Card(1));
    let below = launcher.spot(LauncherSpot::Card(3));
    // A tile and the gap beside it, then the same under it: the well is as wide as the tile is
    // and the title strip adds its 46 logical pixels to the height.
    let across = (second.0 - first.0) as f32 / scale;
    let down = (below.1 - first.1) as f32 / scale;
    assert!((down - across - 46.0).abs() < 1.0, "{across} {down}");
    // Three columns on a 440-pixel phone: (408 - 2 * 14) / 3 wide with 14 between them.
    assert!((across - (380.0 / 3.0 + 14.0)).abs() < 1.0, "{across}");
    // Under the 56-pixel bar and the 38-pixel sub-header, a gap, and half of a tile.
    let tile = across - 14.0 + 46.0;
    let top = first.1 as f32 / scale - tile / 2.0;
    assert!((top - (56.0 + 38.0 + 14.0)).abs() < 1.0, "{top}");
    // The tile has no dots: its menu spot is the middle of the well, above the tile's middle
    // by half the title strip.
    let menu = launcher.spot(LauncherSpot::CardMenu(0));
    assert_eq!(menu.0, first.0);
    assert!(((first.1 - menu.1) as f32 / scale - 23.0).abs() < 1.0);
    // The list's rows are still 68 high.
    launcher.set_layout_mode(LayoutMode::List);
    launcher.refresh();
    let rows = launcher.spot(LauncherSpot::Card(1)).1 - launcher.spot(LauncherSpot::Card(0)).1;
    assert!((rows as f32 / scale - 76.0).abs() < 1.0);
}

#[test]
fn a_jump_to_the_end_of_a_long_list_draws_the_cards_there_at_once() {
    // Only the cards near the view are built: a jump lands among cards that were not.
    for layout in [LayoutMode::Grid, LayoutMode::List] {
        let mut jumped = launcher(200, SIZES[0]);
        jumped.set_layout_mode(layout);
        let (width, height) = jumped.size();
        let mut frame = vec![0u32; width as usize * height as usize];
        jumped.render(&mut frame, width, height);
        jumped.set_focused_index(199);
        jumped.refresh();
        jumped.render(&mut frame, width, height);
        let (x, y) = jumped.spot(LauncherSpot::Card(199));
        let at = |x: i32, y: i32| frame[y as usize * width as usize + x as usize];
        let page = at(2, y);
        assert!(
            (x - 40..x + 40).any(|x| at(x, y) != page),
            "{layout:?}: the last card is on the screen"
        );
    }
}

#[test]
fn the_card_that_lands_under_a_resting_mouse_lights_up_at_once() {
    // The wheel jumps over several rows: the cards it lands on were not built before it.
    let mut lit = 0;
    for layout in [LayoutMode::Grid, LayoutMode::List] {
        for turns in [-370.0, -1500.0, -20000.0] {
            let mut shelf = launcher(200, SIZES[2]);
            shelf.set_desktop("Ctrl+F");
            shelf.set_layout_mode(layout);
            let (width, height) = shelf.size();
            let mut frame = vec![0u32; width as usize * height as usize];
            shelf.render(&mut frame, width, height);
            let (x, y) = shelf.spot(LauncherSpot::Card(0));
            assert!(shelf.scroll(x, y, 0.0, turns));
            settle(&mut shelf, &mut frame);
            let resting = frame.clone();
            #[allow(clippy::cast_precision_loss)]
            shelf.dispatch_pointer(x as f32, y as f32, PointerPhase::Move);
            settle(&mut shelf, &mut frame);
            let differ = resting.iter().zip(&frame).filter(|(a, b)| a != b).count();
            assert_eq!(differ, 0, "{layout:?}, a turn of {turns}");
            shelf.dispatch_pointer(1.0, 1.0, PointerPhase::Move);
            settle(&mut shelf, &mut frame);
            lit += usize::from(resting != frame);
        }
    }
    assert!(lit >= 5, "the mouse rested on a card in {lit} of the turns");
}

fn settle(shelf: &mut SlintLauncher, frame: &mut [u32]) {
    let (width, height) = shelf.size();
    for _ in 0..40 {
        shelf.advance(Duration::from_millis(50));
        shelf.refresh();
    }
    shelf.render(frame, width, height);
}

#[test]
fn a_click_after_the_wheel_without_moving_the_mouse_takes_the_card_under_it() {
    let mut shelf = launcher(200, SIZES[2]);
    shelf.set_desktop("Ctrl+F");
    let (width, height) = shelf.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    shelf.render(&mut frame, width, height);
    let (x, y) = shelf.spot(LauncherSpot::Card(0));
    assert!(shelf.scroll(x, y, 0.0, -1500.0));
    settle(&mut shelf, &mut frame);
    #[allow(clippy::cast_precision_loss)]
    for phase in [PointerPhase::Press, PointerPhase::Release] {
        shelf.dispatch_pointer(x as f32, y as f32, phase);
    }
    let taken = shelf.focused_index();
    assert!(taken > 0, "card {taken}");
}

#[test]
fn the_wheel_scrolls_the_shelf() {
    let mut launcher = launcher(24, SIZES[2]);
    let (width, height) = launcher.size();
    let mut before = vec![0u32; width as usize * height as usize];
    launcher.render(&mut before, width, height);
    assert!(launcher.scroll(480, 300, 0.0, -400.0));
    let mut after = vec![0u32; width as usize * height as usize];
    assert!(
        launcher.render(&mut after, width, height),
        "the shelf moved"
    );
    assert!(before != after);
    let mut blank = SlintLauncher::new();
    assert!(
        !blank.scroll(1, 1, 0.0, -10.0),
        "no size, nothing to scroll"
    );
}

#[test]
fn the_theme_switches_the_palette_and_the_baked_text() {
    let mut launcher = launcher(3, SIZES[2]);
    let (width, height) = launcher.size();
    let mut dark = vec![0u32; width as usize * height as usize];
    launcher.render(&mut dark, width, height);
    launcher.set_theme(ThemeMode::Light);
    assert!(launcher.ui.global::<Pal>().get_light());
    let mut light = vec![0u32; width as usize * height as usize];
    assert!(launcher.render(&mut light, width, height));
    assert!(light != dark);
    launcher.set_theme(ThemeMode::System);
    assert!(!launcher.ui.global::<Pal>().get_light(), "unknown is dark");
    launcher.set_system_light(Some(true));
    assert!(launcher.ui.global::<Pal>().get_light());
    launcher.set_theme(ThemeMode::Dark);
    assert!(!launcher.ui.global::<Pal>().get_light());
}

#[test]
fn a_new_game_carries_its_mark_to_the_card() {
    let mut launcher = SlintLauncher::new();
    let mut fresh = descriptor("Fresh", false);
    fresh.is_new = true;
    launcher.set_games(&[fresh, descriptor("Old", false)], vec![String::new(); 2]);
    launcher.resize(SIZES[0].0, SIZES[0].1);
    launcher.refresh();
    let items = launcher.ui.get_games();
    let marks: Vec<bool> = (0..2)
        .map(|row| slint::Model::row_data(&items, row).unwrap().is_new)
        .collect();
    assert_eq!(marks, [true, false]);
}

#[test]
fn a_library_that_grows_past_four_games_leaves_its_search_shut() {
    let mut launcher = launcher(6, SIZES[0]);
    launcher.refresh();
    assert!(!launcher.wants_text_input());
    launcher.set_games(&games(8), vec![String::new(); 8]);
    launcher.refresh();
    assert!(!launcher.wants_text_input(), "no search opens by itself");
}

#[test]
fn a_notice_goes_by_itself_after_four_seconds_and_an_error_stays() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.set_message(Some("Game extracted"), true);
    let deadline = launcher.notice_deadline().expect("a notice has a deadline");
    assert!(launcher.has_message());
    assert!(
        launcher.is_animating(),
        "the host keeps ticking until it goes"
    );
    launcher.expire_notice(deadline - Duration::from_millis(1));
    assert!(launcher.has_message(), "not yet");
    launcher.expire_notice(deadline);
    assert!(!launcher.has_message());
    assert_eq!(launcher.notice_deadline(), None);

    launcher.set_message(Some("Cannot start"), false);
    assert_eq!(
        launcher.notice_deadline(),
        None,
        "an error sets no deadline"
    );
    launcher.expire_notice(deadline + Duration::from_secs(3600));
    assert!(
        launcher.has_message(),
        "an error stays until it is dismissed"
    );
}

#[test]
fn the_recently_played_order_puts_the_latest_first_and_the_unplayed_by_title() {
    let mut launcher = SlintLauncher::new();
    let mut list = Vec::new();
    for (title, played) in [
        ("beta", Some(100)),
        ("Alpha", None),
        ("delta", Some(300)),
        ("Charlie", Some(200)),
        ("Bravo", None),
    ] {
        let mut game = descriptor(title, false);
        game.last_played = played;
        list.push(game);
    }
    launcher.set_games(&list, vec![String::new(); 5]);
    launcher.resize(SIZES[1].0, SIZES[1].1);
    launcher.refresh();
    for _ in 0..5 {
        tap(&mut launcher, LauncherSpot::Sort);
    }
    launcher.take_events();
    launcher.refresh();
    assert_eq!(launcher.sort_mode(), LauncherSortMode::RecentlyPlayed);
    // delta 300, Charlie 200, beta 100, then the unplayed by title: Alpha, Bravo.
    assert_eq!(launcher.shown_games(), [2, 3, 0, 1, 4]);
}

#[test]
fn work_with_no_size_yet_shows_an_indeterminate_bar() {
    let mut launcher = launcher(2, SIZES[0]);
    let shown = |indeterminate| ImportShown {
        title: "Extracting".to_owned(),
        fraction: 0.0,
        status: String::new(),
        indeterminate,
    };
    launcher.set_import(Some(&shown(true)));
    assert!(launcher.is_importing() && launcher.is_import_indeterminate());
    assert!(launcher.is_animating(), "the bar moves");
    launcher.set_import(Some(&shown(false)));
    assert!(!launcher.is_import_indeterminate());
    launcher.set_import(None);
    assert!(!launcher.is_importing());
}

#[test]
fn the_extract_row_and_the_duplicate_sheet_report_their_answers() {
    let mut launcher = launcher(2, SIZES[0]);
    launcher.set_extract_available(true);
    launcher.ui.invoke_extract_game(1);
    assert_eq!(launcher.take_events(), [LauncherUiEvent::ExtractGame(1)]);

    launcher.ask_duplicate("\"Hero\" is already in the library.", true, true);
    launcher.refresh();
    assert!(launcher.has_dialog());
    launcher.ui.invoke_duplicate_keep_both();
    launcher.ui.invoke_duplicate_replace();
    assert_eq!(
        launcher.take_events(),
        [
            LauncherUiEvent::DuplicateKeepBoth,
            LauncherUiEvent::DuplicateReplace
        ]
    );
    assert!(launcher.back(), "back answers the sheet");
    assert_eq!(launcher.take_events(), [LauncherUiEvent::DuplicateCancel]);
    assert!(!launcher.has_dialog());
}

/// Whether this machine can be expected to have a Japanese font. Windows and macOS ship one;
/// a Linux machine may have none, and fontconfig is asked.
fn has_a_japanese_font() -> bool {
    if cfg!(any(windows, target_os = "macos", target_os = "android")) {
        return true;
    }
    std::process::Command::new("fc-list")
        .arg(":lang=ja")
        .output()
        .is_ok_and(|found| !found.stdout.is_empty())
}

#[test]
fn a_japanese_folder_path_is_drawn_with_no_blank_letter() {
    if !has_a_japanese_font() {
        eprintln!("skipped: this machine has no Japanese font");
        return;
    }
    let (width, height) = (1280, 720);
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&[], Vec::new());
    launcher.resize(width, height);
    // An empty library shows the folder it looks in.
    let mut draw = |home: &str| {
        launcher.set_home(Some(home));
        launcher.refresh();
        let mut pixels = vec![0; (width * height) as usize];
        launcher.render(&mut pixels, width, height);
        pixels
    };
    // An ideographic space is laid out by the same fonts and leaves no ink.
    let blank = draw("\u{3000}");
    let mut seen: Vec<(char, Vec<u32>)> = Vec::new();
    for letter in "ゲーム置場の物語庭星降る".chars() {
        if seen.iter().any(|&(other, _)| other == letter) {
            continue;
        }
        let frame = draw(&letter.to_string());
        assert!(frame != blank, "{letter} is blank");
        // A missing-glyph box would look the same for every letter.
        for (other, earlier) in &seen {
            assert!(frame != *earlier, "{letter} is drawn as {other} is");
        }
        seen.push((letter, frame));
    }
}

#[test]
fn a_title_the_image_fonts_lack_letters_for_is_left_to_the_system_fonts() {
    let launcher = SlintLauncher::new();
    let label = |text: &str| launcher.label(text, 14.0);
    // The built-in font has Japanese, so it is drawn as an image; it has no Hangul.
    assert!(label("星降る庭").has_art);
    assert!(!label("별의 정원").has_art);
    assert_eq!(label("별의 정원").text, "별의 정원");
}
