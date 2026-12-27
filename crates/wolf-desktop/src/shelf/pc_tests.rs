//! What the desktop shelf does as a PC app, pressed as a player presses it.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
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
    tap(&mut again, LauncherSpot::FavoritesChip);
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
    assert_eq!(shelf.chosen_settings, Some(file));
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
    shelf.finish_work();
    assert_eq!(*asked.borrow(), [PickKind::GameFolder]);
    assert_eq!(shelf.games.len(), 1);
    assert!(
        rig.root
            .join("Games/Gamma/Data/BasicData/Game.dat")
            .is_file()
    );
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
