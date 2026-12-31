//! What the desktop shelf does as a PC app, pressed as a player presses it.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use winit::keyboard::{KeyCode, NamedKey};
use wolf_host::ContainerRegistry;
use wolf_host::preferences::SettingsStore;
use wolf_host_ui::{LauncherSpot, PointerPhase};

use super::*;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// A games folder of its own, removed when the test ends.
struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str, games: &[&str]) -> Self {
        let root =
            std::env::temp_dir().join(format!("easywolf-pc-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for game in games {
            let data = root.join("Games").join(game).join("Data/BasicData");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("Game.dat"), b"x").unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn store(&self) -> SettingsStore {
        SettingsStore::new(self.root.join("settings.ini"))
    }

    fn shelf(&self) -> Shelf {
        let mut shelf = Shelf::new(
            disk_library(self.root.clone(), Rc::new(ContainerRegistry::default())),
            self.store(),
        );
        draw(&mut shelf);
        shelf
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn draw(shelf: &mut Shelf) -> Vec<u32> {
    let mut buffer = vec![0; (WIDTH * HEIGHT) as usize];
    shelf.render(&mut buffer, WIDTH, HEIGHT);
    buffer
}

/// Presses and lifts the left button on `spot`, and answers what that raised.
fn tap(shelf: &mut Shelf, spot: LauncherSpot) -> Option<PathBuf> {
    draw(shelf);
    let (x, y) = shelf.screen.spot(spot);
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    shelf.screen.dispatch_pointer(x, y, PointerPhase::Press);
    shelf.screen.dispatch_pointer(x, y, PointerPhase::Release);
    draw(shelf);
    shelf.pump()
}

/// Opens the sheet of the game with the focus.
fn open_sheet(shelf: &mut Shelf) {
    assert!(shelf.screen.open_focused_actions());
    draw(shelf);
    // The sheet asks for the game's saves and patches as it comes up.
    shelf.pump();
    draw(shelf);
}

fn title_of(shelf: &Shelf, at: usize) -> String {
    shelf.games[at].title.clone()
}

/// Clears the field that has the cursor and types `text` into it.
fn replace_text(shelf: &mut Shelf, old: &str, text: &str) {
    for _ in old.chars() {
        shelf.screen.backspace();
    }
    shelf.screen.type_text(text);
}

#[test]
fn save_changes_keeps_the_title_and_version_at_once_and_after_a_restart() {
    let rig = Rig::new("details", &["Alpha"]);
    let mut shelf = rig.shelf();
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::EditRow);
    tap(&mut shelf, LauncherSpot::TitleField);
    let old = title_of(&shelf, 0);
    replace_text(&mut shelf, &old, "Renamed");
    tap(&mut shelf, LauncherSpot::VersionField);
    shelf.screen.type_text("1.2");
    tap(&mut shelf, LauncherSpot::SaveDetails);
    assert_eq!(title_of(&shelf, 0), "Renamed");
    assert_eq!(shelf.games[0].game_version.as_deref(), Some("1.2"));
    let again = rig.shelf();
    assert_eq!(title_of(&again, 0), "Renamed");
    assert_eq!(again.games[0].game_version.as_deref(), Some("1.2"));
}

#[test]
fn a_change_that_cannot_be_saved_is_told_to_the_player() {
    let rig = Rig::new("details-error", &["Alpha"]);
    let mut shelf = rig.shelf();
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::EditRow);
    tap(&mut shelf, LauncherSpot::TitleField);
    let old = title_of(&shelf, 0);
    replace_text(&mut shelf, &old, "Renamed");
    // A file where the details' folder is: nothing can be written below it.
    let folder = wolf_host::library::LibraryPaths::in_root(&rig.root).metadata_dir;
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::write(&folder, b"in the way").unwrap();
    tap(&mut shelf, LauncherSpot::SaveDetails);
    assert!(shelf.screen.has_message());
}

#[test]
fn a_favorite_is_kept_and_the_favorites_filter_shows_it() {
    let rig = Rig::new("favorite", &["Alpha", "Beta"]);
    let mut shelf = rig.shelf();
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::FavoriteRow);
    assert!(shelf.games[0].is_favorite);
    let mut again = rig.shelf();
    assert!(again.games[0].is_favorite);
    assert!(!again.games[1].is_favorite);
    tap(&mut again, LauncherSpot::SectionFavorites);
    assert_eq!(again.screen.shown_games(), [0]);
}

#[test]
fn game_settings_opens_the_settings_of_the_game_and_keeps_them_in_its_file() {
    let rig = Rig::new("game-settings", &["Alpha"]);
    let mut shelf = rig.shelf();
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::GameSettings);
    assert!(shelf.settings_are_open(), "the modal opens");
    let title = title_of(&shelf, 0);
    assert!(
        matches!(
            shelf.session.context(),
            SettingsContext::Game { title: of, .. } if *of == title
        ),
        "{:?}",
        shelf.session.context()
    );
}

#[test]
fn a_games_own_settings_are_written_beside_the_system_ones_and_given_to_the_player() {
    let rig = Rig::new("own-settings", &["Alpha"]);
    rig.store().save(&wolf_host::PlayerSettings {
        master_volume: 40,
        ..Default::default()
    });
    let mut shelf = rig.shelf();
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::GameSettings);
    shelf.session.open_tab(wolf_host_ui::SettingsTab::Audio);
    // Reset to defaults acts on the tab shown, so the master volume moves.
    assert!(shelf.settings_key(winit::keyboard::KeyCode::Delete, false));
    assert!(shelf.settings_key(winit::keyboard::KeyCode::F2, false));
    assert!(!shelf.settings_are_open());
    assert_eq!(
        rig.store().load().master_volume,
        40,
        "the system keeps its own"
    );
    let slug = shelf.games[0].slug.clone();
    let file = wolf_host::library::LibraryPaths::in_root(&rig.root)
        .settings_dir
        .join(format!("{slug}.ini"));
    assert!(file.is_file(), "{}", file.display());
    assert_eq!(
        shelf.session.settings().master_volume,
        40,
        "the shelf is back"
    );
    assert!(shelf.handle(LauncherUiEvent::Launch(0)).is_some());
    let play = shelf.take_chosen().unwrap();
    let chosen = crate::options::LibraryGame {
        root: play.library,
        slug: play.slug,
    };
    assert_eq!(chosen.settings_file(), Some(file));
}

/// A picker that answers with `path` and remembers what it was asked.
fn answering(shelf: &mut Shelf, path: PathBuf) -> Rc<std::cell::RefCell<Vec<PickKind>>> {
    let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&asked);
    shelf.picker = Box::new(move |kind| {
        seen.borrow_mut().push(kind);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Some(path.clone())).unwrap();
        receiver
    });
    asked
}

#[test]
fn add_game_opens_a_picker_and_adds_what_was_picked() {
    let rig = Rig::new("pick", &[]);
    let source = rig.root.join("elsewhere/Gamma");
    std::fs::create_dir_all(source.join("Data/BasicData")).unwrap();
    std::fs::write(source.join("Data/BasicData/Game.dat"), b"x").unwrap();
    let mut shelf = rig.shelf();
    let asked = answering(&mut shelf, source);
    tap(&mut shelf, LauncherSpot::EmptyAdd);
    tap(&mut shelf, LauncherSpot::AddFolder);
    shelf.pump();
    assert_eq!(*asked.borrow(), [PickKind::GameFolder]);
    assert_eq!(shelf.games.len(), 1);
    assert!(shelf.games[0].source_path.ends_with("elsewhere/Gamma"));
    assert!(!rig.root.join("Games/Gamma").exists(), "nothing is copied");
}

/// The player's own game folder, outside the library.
fn own_game(rig: &Rig, name: &str) -> PathBuf {
    let folder = rig.root.join("mine").join(name);
    std::fs::create_dir_all(folder.join("Data/BasicData")).unwrap();
    std::fs::write(folder.join("Data/BasicData/Game.dat"), b"x").unwrap();
    std::fs::create_dir_all(folder.join("Save")).unwrap();
    std::fs::write(folder.join("Save/SaveData01.sav"), b"save").unwrap();
    folder
}

/// Adds `folder` and puts away the offer to play or package it.
fn add(shelf: &mut Shelf, folder: &std::path::Path) {
    shelf.add_dropped(folder);
    shelf.screen.back();
    draw(shelf);
}

/// Every file below `root` with what it holds.
fn files_of(root: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push((path.clone(), std::fs::read(path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

/// The safety rule: however a removal is asked for, a game used where it is is only forgotten.
#[test]
fn no_way_of_removing_a_game_touches_the_players_folder() {
    let rig = Rig::new("safety", &[]);
    let mine = own_game(&rig, "Precious");
    let before = files_of(&rig.root.join("mine"));
    let mut shelf = rig.shelf();

    // The row of the game's sheet, then "Remove" of the question.
    add(&mut shelf, &mine);
    shelf.screen.set_focused_index(0);
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::RemoveRow);
    tap(&mut shelf, LauncherSpot::ConfirmRemove);
    assert!(shelf.games.is_empty());
    assert_eq!(files_of(&rig.root.join("mine")), before);

    // The Delete key.
    add(&mut shelf, &mine);
    shelf.focus_key(NamedKey::ArrowRight);
    assert!(shelf.shortcut(KeyCode::Delete, false));
    tap(&mut shelf, LauncherSpot::ConfirmRemove);
    assert!(shelf.games.is_empty());
    assert_eq!(files_of(&rig.root.join("mine")), before);

    // The event itself, as the right-click menu raises it.
    add(&mut shelf, &mine);
    shelf.handle(LauncherUiEvent::Remove(0));
    assert!(shelf.games.is_empty());
    assert_eq!(files_of(&rig.root.join("mine")), before);
}

#[test]
fn a_moved_game_says_so_instead_of_starting() {
    let rig = Rig::new("moved", &[]);
    let mine = own_game(&rig, "Wander");
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    std::fs::rename(&mine, rig.root.join("mine/Elsewhere")).unwrap();
    shelf.refresh();
    assert_eq!(shelf.games.len(), 1);
    assert!(shelf.handle(LauncherUiEvent::Launch(0)).is_none());
    assert!(shelf.screen.has_message());
    assert!(shelf.take_chosen().is_none());
}

#[test]
fn a_folder_that_takes_no_save_warns_before_it_plays() {
    let rig = Rig::new("readonly", &[]);
    let mine = own_game(&rig, "Sealed");
    // A file where the saves folder would be: nothing can be written into it.
    std::fs::remove_dir_all(mine.join("Save")).unwrap();
    std::fs::write(mine.join("Save"), b"not a folder").unwrap();
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    assert!(shelf.handle(LauncherUiEvent::Launch(0)).is_none(), "warned");
    assert!(shelf.screen.has_message());
    assert!(
        shelf.handle(LauncherUiEvent::Launch(0)).is_some(),
        "asked again, it plays"
    );
}

#[test]
fn playing_a_game_keeps_when_it_was_played_and_a_closed_game_leaves_the_shelf() {
    let rig = Rig::new("played", &[]);
    let mine = own_game(&rig, "Again");
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    assert!(shelf.games[0].last_played.is_none());
    assert!(shelf.handle(LauncherUiEvent::Launch(0)).is_some());
    shelf.game_closed(true);
    assert!(shelf.games[0].last_played.is_some());
    assert!(!shelf.screen.has_message());
    shelf.game_closed(false);
    assert!(shelf.screen.has_message());
}

#[test]
fn change_icon_picks_an_image_that_the_shelf_keeps() {
    let rig = Rig::new("icon", &["Alpha"]);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 10, 10, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let picture = rig.root.join("icon.png");
    std::fs::write(&picture, png.into_inner()).unwrap();
    let mut shelf = rig.shelf();
    let asked = answering(&mut shelf, picture);
    open_sheet(&mut shelf);
    tap(&mut shelf, LauncherSpot::EditRow);
    tap(&mut shelf, LauncherSpot::ChangeIcon);
    shelf.pump();
    tap(&mut shelf, LauncherSpot::SaveDetails);
    assert_eq!(*asked.borrow(), [PickKind::Image]);
    assert!(rig.shelf().games[0].icon.is_some());
}

/// Presses and lifts the right button on `spot`, and answers what that raised.
fn right_click(shelf: &mut Shelf, spot: LauncherSpot) {
    draw(shelf);
    let (x, y) = shelf.screen.spot(spot);
    #[allow(clippy::cast_precision_loss)]
    shelf.screen.dispatch_secondary(x as f32, y as f32);
    draw(shelf);
    shelf.pump();
}

#[test]
fn a_right_click_opens_that_games_menu_inside_the_window() {
    let rig = Rig::new(
        "menu",
        &["Alpha", "Beta", "Gamma", "Delta", "Eps", "Zeta", "Eta"],
    );
    let mut shelf = rig.shelf();
    right_click(&mut shelf, LauncherSpot::Card(6));
    assert!(shelf.screen.menu_is_open());
    let (x, y, width, height) = shelf.screen.menu_rect();
    assert!(x >= 0 && y >= 0, "{x} {y}");
    assert!(
        x + width <= 1280 && y + height <= 720,
        "{x} {y} {width} {height}"
    );
    tap(&mut shelf, LauncherSpot::MenuFavorite);
    assert!(!shelf.screen.menu_is_open(), "a choice closes the menu");
    assert!(shelf.games[6].is_favorite, "the menu is the clicked game's");
}

#[test]
fn escape_and_a_click_outside_close_the_menu() {
    let rig = Rig::new("menu-close", &["Alpha"]);
    let mut shelf = rig.shelf();
    right_click(&mut shelf, LauncherSpot::Card(0));
    assert!(shelf.screen.back());
    assert!(!shelf.screen.menu_is_open());
    right_click(&mut shelf, LauncherSpot::Card(0));
    shelf
        .screen
        .dispatch_pointer(1270.0, 710.0, PointerPhase::Press);
    shelf
        .screen
        .dispatch_pointer(1270.0, 710.0, PointerPhase::Release);
    assert!(!shelf.screen.menu_is_open());
    assert_eq!(shelf.pump(), None, "the click only closes the menu");
}

#[test]
fn hover_draws_the_window_again_only_when_something_changes() {
    let rig = Rig::new("hover", &["Alpha", "Beta"]);
    let mut shelf = rig.shelf();
    let plain = draw(&mut shelf);
    let (x, y) = shelf.screen.spot(LauncherSpot::Card(0));
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (x as f32, y as f32);
    assert!(shelf.hover(x, y), "a card under the pointer is highlighted");
    assert_ne!(draw(&mut shelf), plain);
    assert!(
        !shelf.hover(x + 1.0, y + 1.0),
        "the same card draws nothing"
    );
}

#[test]
fn cards_keep_their_size_and_a_wider_window_has_more_columns() {
    let names: Vec<String> = (0..20).map(|at| format!("Game {at:02}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let rig = Rig::new("columns", &names);
    let mut shelf = rig.shelf();
    let mut seen = Vec::new();
    for width in [800_u32, 1280, 2560] {
        let mut buffer = vec![0; (width * 720) as usize];
        shelf.render(&mut buffer, width, 720);
        let columns = shelf.screen.columns();
        let pitch =
            shelf.screen.spot(LauncherSpot::Card(1)).0 - shelf.screen.spot(LauncherSpot::Card(0)).0;
        // A card is about 115 pixels, with a gap of 16.
        assert!(
            (120..=145).contains(&pitch),
            "{width}: {columns} of {pitch}"
        );
        seen.push(columns);
    }
    assert!(seen[0] < seen[1] && seen[1] < seen[2], "{seen:?}");
    assert!(seen[2] > 7);
}

#[test]
fn ctrl_f_opens_the_search_and_types_in_it() {
    let rig = Rig::new("ctrl-f", &["Alpha"]);
    let mut shelf = rig.shelf();
    assert!(shelf.shortcut(KeyCode::KeyF, true));
    draw(&mut shelf);
    assert!(shelf.screen.wants_text_input());
}

#[test]
fn f2_edits_the_focused_game_and_delete_asks_before_removing_it() {
    let rig = Rig::new("keys", &["Alpha", "Beta"]);
    let mut shelf = rig.shelf();
    // One game is selected from the start, so F2 and Delete act on it.
    shelf.focus_key(NamedKey::ArrowRight);
    assert!(shelf.settings_key(KeyCode::F2, false));
    draw(&mut shelf);
    assert!(shelf.screen.has_dialog());
    assert!(!shelf.settings_are_open(), "the details, not the settings");
    shelf.screen.back();
    assert!(shelf.shortcut(KeyCode::Delete, false));
    assert!(shelf.screen.has_dialog());
    assert_eq!(shelf.games.len(), 2, "nothing is removed yet");
    tap(&mut shelf, LauncherSpot::ConfirmRemove);
    assert_eq!(shelf.games.len(), 1);
    assert!(!rig.root.join("Games/Beta").exists());
}

#[test]
fn a_key_of_the_shelf_does_nothing_while_text_is_typed_or_a_sheet_is_up() {
    let rig = Rig::new("keys-busy", &["Alpha"]);
    let mut shelf = rig.shelf();
    shelf.focus_key(NamedKey::ArrowLeft);
    assert!(shelf.shortcut(KeyCode::KeyF, true));
    draw(&mut shelf);
    assert!(
        !shelf.shortcut(KeyCode::Delete, false),
        "the field has the key"
    );
    assert!(shelf.settings_key(KeyCode::F2, false));
    assert!(!shelf.screen.has_dialog() && !shelf.settings_are_open());
    shelf.screen.back();
    open_sheet(&mut shelf);
    assert!(!shelf.shortcut(KeyCode::Delete, false));
    assert!(!shelf.shortcut(KeyCode::KeyF, true));
    assert!(shelf.settings_key(KeyCode::F2, false));
    assert!(!shelf.settings_are_open());
}

/// The shelf has no dialog to wait for, so what a button asks is counted.
fn counting(shelf: &mut Shelf) -> Rc<std::cell::RefCell<Vec<PickKind>>> {
    let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&asked);
    shelf.picker = Box::new(move |kind| {
        seen.borrow_mut().push(kind);
        std::sync::mpsc::channel().1
    });
    asked
}

#[test]
fn f2_opens_the_settings_when_there_is_no_game() {
    let rig = Rig::new("keys-empty", &[]);
    let mut shelf = rig.shelf();
    assert!(!shelf.shortcut(KeyCode::Delete, false));
    assert!(shelf.settings_key(KeyCode::F2, false));
    assert!(shelf.settings_are_open());
}

#[test]
fn every_button_the_desktop_shows_does_something() {
    use LauncherSpot as S;
    // Where the button is (the sheet of the first game, its menu, or the window), the button,
    // and what tells that it did something.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum At {
        Window,
        Sheet,
        Menu,
    }
    type Did = fn(&Shelf, Option<PathBuf>, &[PickKind]) -> bool;
    let chosen: Did = |_, chosen, _| chosen.is_some();
    let sheet: Did = |shelf, _, _| shelf.screen.has_dialog();
    let settings: Did = |shelf, _, _| shelf.settings_are_open();
    let starred: Did = |shelf, _, _| shelf.games[0].is_favorite;
    let table: [(At, S, Did); 18] = [
        (At::Window, S::Settings, settings),
        (At::Window, S::Add, sheet),
        (At::Window, S::SelectionPlay, chosen),
        (At::Sheet, S::Play, chosen),
        (At::Sheet, S::GameSettings, settings),
        (At::Sheet, S::FavoriteRow, starred),
        (At::Sheet, S::EditRow, sheet),
        (At::Sheet, S::PackageRow, sheet),
        (At::Sheet, S::RemoveRow, sheet),
        (At::Menu, S::MenuPlay, chosen),
        (At::Menu, S::MenuFavorite, starred),
        (At::Menu, S::MenuSettings, settings),
        (At::Menu, S::MenuEdit, sheet),
        (At::Menu, S::MenuExport, sheet),
        (At::Sheet, S::ImportSaves, sheet),
        (At::Sheet, S::AddPatch, sheet),
        (At::Menu, S::MenuSavesManager, sheet),
        (At::Menu, S::MenuPatchManager, sheet),
    ];
    for (at, spot, did) in table {
        let rig = Rig::new("guard", &["Alpha"]);
        let mut shelf = rig.shelf();
        match at {
            At::Window => {}
            At::Sheet => open_sheet(&mut shelf),
            At::Menu => right_click(&mut shelf, S::Card(0)),
        }
        let asked = counting(&mut shelf);
        let chosen = tap(&mut shelf, spot);
        assert!(did(&shelf, chosen, &asked.borrow()), "{at:?} {spot:?}");
        assert!(!shelf.screen.has_message(), "{at:?} {spot:?}");
    }
}

#[test]
fn the_add_sheet_opens_the_right_dialog_and_the_menu_asks_before_removing() {
    let rig = Rig::new("guard-add", &["Alpha"]);
    for (spot, kind) in [
        (LauncherSpot::AddFolder, PickKind::GameFolder),
        (LauncherSpot::AddFile, PickKind::GameFile),
    ] {
        let mut shelf = rig.shelf();
        let asked = counting(&mut shelf);
        tap(&mut shelf, LauncherSpot::Add);
        tap(&mut shelf, spot);
        assert_eq!(*asked.borrow(), [kind]);
    }
    let mut shelf = rig.shelf();
    right_click(&mut shelf, LauncherSpot::Card(0));
    tap(&mut shelf, LauncherSpot::MenuRemove);
    assert_eq!(shelf.games.len(), 1);
    tap(&mut shelf, LauncherSpot::ConfirmRemove);
    assert!(shelf.games.is_empty());
}

#[test]
fn the_view_and_the_card_size_are_as_the_player_left_them() {
    let rig = Rig::new("memory", &["Alpha", "Beta"]);
    let mut shelf = rig.shelf();
    tap(&mut shelf, LauncherSpot::SizeEnd);
    tap(&mut shelf, LauncherSpot::LayoutToggle);
    shelf
        .screen
        .set_sort_order(wolf_host_ui::SortColumn::Saves, true);
    shelf.remember(None);
    let again = rig.shelf();
    assert_eq!(again.screen.layout_mode(), wolf_host_ui::LayoutMode::List);
    assert!(again.screen.card_size() > 250.0);
    assert_eq!(
        again.screen.sort_order(),
        (wolf_host_ui::SortColumn::Saves, true)
    );
}

/// Lets the dialog answer and whatever it started run to its end.
fn finish_work(shelf: &mut Shelf) {
    for _ in 0..4000 {
        shelf.pump();
        if shelf.work.is_idle() {
            draw(shelf);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the work did not end");
}

#[test]
fn saves_are_exported_restored_and_undone_where_the_player_keeps_them() {
    let rig = Rig::new("saves", &[]);
    let mine = own_game(&rig, "Gamma");
    let data = files_of(&mine.join("Data"));
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    open_sheet(&mut shelf);
    assert_eq!(shelf.screen.saves_game(), Some(0));

    let zip = rig.root.join("export.zip");
    let asked = answering(&mut shelf, zip.clone());
    tap(&mut shelf, LauncherSpot::ExportSaves);
    finish_work(&mut shelf);
    assert!(
        matches!(&asked.borrow()[..], [PickKind::SavesExport(name)] if name.ends_with(".zip")),
        "{asked:?}"
    );
    assert!(zip.is_file());

    let restored = rig.root.join("restored");
    std::fs::create_dir_all(&restored).unwrap();
    std::fs::write(restored.join("SaveData01.sav"), b"newer").unwrap();
    answering(&mut shelf, restored);
    shelf.handle(LauncherUiEvent::ImportSavesFolder);
    finish_work(&mut shelf);
    let save = mine.join("Save/SaveData01.sav");
    assert_eq!(std::fs::read(&save).unwrap(), b"save", "asked first");
    tap(&mut shelf, LauncherSpot::ReplaceSaves);
    finish_work(&mut shelf);
    assert_eq!(std::fs::read(&save).unwrap(), b"newer");

    // The export brings back what was there when it was made.
    answering(&mut shelf, zip);
    shelf.handle(LauncherUiEvent::ImportSavesFile);
    finish_work(&mut shelf);
    tap(&mut shelf, LauncherSpot::ReplaceSaves);
    finish_work(&mut shelf);
    assert_eq!(std::fs::read(&save).unwrap(), b"save");
    shelf.handle(LauncherUiEvent::UndoSaves);
    assert_eq!(std::fs::read(&save).unwrap(), b"newer");
    assert_eq!(files_of(&mine.join("Data")), data);
}

#[test]
fn a_patch_is_added_turned_off_and_removed_without_touching_the_game() {
    let rig = Rig::new("patches", &[]);
    let mine = own_game(&rig, "Gamma");
    let before = files_of(&mine);
    let patch = rig.root.join("fix");
    std::fs::create_dir_all(patch.join("Data/BasicData")).unwrap();
    std::fs::write(patch.join("Data/BasicData/Game.dat"), b"patched").unwrap();
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    let slug = shelf.games[0].slug.clone();
    shelf.handle(LauncherUiEvent::OpenPatches(0));
    draw(&mut shelf);
    let asked = answering(&mut shelf, patch);
    shelf.handle(LauncherUiEvent::AddPatchFolder);
    finish_work(&mut shelf);
    assert_eq!(*asked.borrow(), [PickKind::PatchFolder]);
    assert_eq!(shelf.patches_on(&slug), 1);
    assert_eq!(shelf.screen.patches().len(), 1);
    shelf.handle(LauncherUiEvent::TogglePatch(0));
    assert_eq!(shelf.patches_on(&slug), 0);
    shelf.handle(LauncherUiEvent::RemovePatch(0));
    assert!(shelf.screen.patches().is_empty());
    assert_eq!(files_of(&mine), before);
}

#[test]
fn an_earlier_copy_of_a_save_is_restored_after_asking_and_nothing_else_changes() {
    use wolf_core::SaveFiles;
    let rig = Rig::new("copies", &[]);
    let mine = own_game(&rig, "Gamma");
    {
        let game = wolf_host::DiskGameFolder::new(&mine)
            .keeping_history(wolf_host::save_history::SaveHistory::of_game_folder(&mine));
        assert!(game.write("Save/SaveData01.sav", b"newer"));
    }
    let data = files_of(&mine.join("Data"));
    let mut shelf = rig.shelf();
    add(&mut shelf, &mine);
    open_sheet(&mut shelf);
    assert_eq!(shelf.screen.saves().rows[0].name, "Save 1");
    assert_eq!(shelf.screen.saves().rows[0].copies.len(), 1);
    let save = mine.join("Save/SaveData01.sav");
    tap(&mut shelf, LauncherSpot::RestoreCopy(0));
    assert_eq!(std::fs::read(&save).unwrap(), b"newer", "asked first");
    tap(&mut shelf, LauncherSpot::ConfirmRestoreCopy);
    assert_eq!(std::fs::read(&save).unwrap(), b"save");
    assert_eq!(
        shelf.screen.saves().rows[0].copies.len(),
        2,
        "the replaced one is kept"
    );
    assert_eq!(files_of(&mine.join("Data")), data);
}

#[test]
fn an_archive_that_came_with_saves_asks_before_it_starts() {
    let rig = Rig::new("own-saves", &[]);
    std::fs::create_dir_all(rig.root.join("Games")).unwrap();
    let zipped = wolf_host::sideload::test_support::zip(&[
        (b"G/Data/BasicData/Game.dat", b"x", true),
        (b"G/Save/SaveData01.sav", b"author's", true),
    ]);
    std::fs::write(rig.root.join("Games/Zipped.zip"), zipped).unwrap();
    let kept = rig.root.join("Games/Zipped.saves/Save/SaveData01.sav");

    // "Import" copies them in, then the game is the chosen one.
    let mut shelf = rig.shelf();
    assert_eq!(shelf.handle(LauncherUiEvent::Launch(0)), None);
    tap(&mut shelf, LauncherSpot::ReplaceSaves);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while shelf.pump().is_none() {
        assert!(std::time::Instant::now() < until, "gave up waiting");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(&kept).unwrap(), b"author's");
    assert!(shelf.take_chosen().is_some());

    // Saves are kept now: nothing is asked.
    assert!(rig.shelf().handle(LauncherUiEvent::Launch(0)).is_some());

    // "Not now" starts the game and is remembered.
    std::fs::remove_dir_all(rig.root.join("Games/Zipped.saves")).unwrap();
    let mut shelf = rig.shelf();
    assert_eq!(shelf.handle(LauncherUiEvent::Launch(0)), None);
    assert!(shelf.handle(LauncherUiEvent::DeclineSavesImport).is_some());
    assert!(rig.shelf().handle(LauncherUiEvent::Launch(0)).is_some());
    assert!(!kept.exists());
}
