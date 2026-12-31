//! Home screen shortcuts: what a tap on one does in each state of the app, with Android's side
//! stood in for.

use std::sync::Mutex;

use pretty_assertions::assert_eq;
use wolf_host::import::GameSource;
use wolf_host::picker::HomeShortcut;

use super::*;

/// The home screen and the system's dialogs, as the app sees them.
#[derive(Default)]
struct Home {
    asked: Mutex<Option<String>>,
    answer: Mutex<Option<bool>>,
    pinned: Mutex<Vec<HomeShortcut>>,
    refreshed: Mutex<Vec<String>>,
    disabled: Mutex<Vec<String>>,
    questions: Mutex<Vec<String>>,
    dismissed: Mutex<u32>,
    toasts: Mutex<Vec<String>>,
    unsupported: bool,
}

impl Picker for Home {
    fn pick_folder(&self) {}
    fn pick_file(&self) {}
    fn pick_soundfont(&self) {}
    fn take_picked(&self) -> Option<Picked> {
        None
    }
    fn open_source<'a>(&'a self, _: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
        Err("no picks here".to_owned())
    }
    fn free_bytes(&self, _: &std::path::Path) -> Option<u64> {
        None
    }
    fn can_pin_shortcuts(&self) -> bool {
        !self.unsupported
    }
    fn pin_shortcut(&self, shortcut: &HomeShortcut) -> bool {
        self.pinned.lock().unwrap().push(shortcut.clone());
        true
    }
    fn pinned_shortcuts(&self) -> Vec<String> {
        let pinned = self.pinned.lock().unwrap();
        pinned
            .iter()
            .map(|shortcut| shortcut.slug.clone())
            .collect()
    }
    fn refresh_shortcut(&self, shortcut: &HomeShortcut) {
        self.refreshed.lock().unwrap().push(shortcut.slug.clone());
    }
    fn disable_shortcut(&self, slug: &str, _: &str) {
        self.disabled.lock().unwrap().push(slug.to_owned());
    }
    fn take_shortcut(&self) -> Option<String> {
        self.asked.lock().unwrap().take()
    }
    fn ask_switch_game(&self, message: &str, _: &str, _: &str) {
        self.questions.lock().unwrap().push(message.to_owned());
    }
    fn take_switch_answer(&self) -> Option<bool> {
        self.answer.lock().unwrap().take()
    }
    fn dismiss_switch_question(&self) {
        *self.dismissed.lock().unwrap() += 1;
    }
    fn show_toast(&self, message: &str) {
        self.toasts.lock().unwrap().push(message.to_owned());
    }
}

fn home() -> (MobileApp, Started, Arc<Home>) {
    let (mut app, started, _) = launcher(3);
    let picker = Arc::new(Home::default());
    app.set_picker(picker.clone());
    (app, started, picker)
}

/// Taps the shortcut that carries `text`.
fn shortcut(app: &mut MobileApp, picker: &Home, text: &str) {
    *picker.asked.lock().unwrap() = Some(text.to_owned());
    tick(app);
}

/// Whether the library screen, as a frame of it would be drawn now, shows nothing but its
/// background.
fn blank(app: &mut MobileApp) -> bool {
    let Mode::Launcher(scene) = &mut app.mode else {
        panic!("a game runs");
    };
    let mut pixels = vec![0; 400 * 800];
    scene.draw(&mut pixels, 400, 800);
    pixels.iter().all(|&pixel| pixel == pixels[0])
}

#[test]
fn nothing_of_the_library_is_drawn_between_a_start_from_an_icon_and_the_game() {
    // The app was not running: the icon is read before the first frame.
    let (mut app, started, _) = launcher(3);
    assert!(!blank(&mut app));
    let picker = Arc::new(Home::default());
    *picker.asked.lock().unwrap() = Some("game-2".to_owned());
    app.set_picker(picker);
    assert!(blank(&mut app));
    tick(&mut app);
    assert_eq!(*started.borrow(), ["game-2"]);

    // It was open on the library: the icon is read before the next frame.
    let (mut app, started, picker) = home();
    assert!(!blank(&mut app));
    *picker.asked.lock().unwrap() = Some("game-1".to_owned());
    app.take_shortcut();
    assert!(blank(&mut app));
    tick(&mut app);
    assert_eq!(*started.borrow(), ["game-1"]);

    // The icon was just made: the sheet it was made from is still open.
    let (mut app, started, picker) = home();
    tap_spot(&mut app, LauncherSpot::CardMenu(0));
    tap_spot(&mut app, LauncherSpot::HomeShortcutRow);
    *picker.asked.lock().unwrap() = Some("game-0".to_owned());
    app.take_shortcut();
    assert!(blank(&mut app), "the sheet shows over the veil");
    tick(&mut app);
    assert_eq!(*started.borrow(), ["game-0"]);
}

#[test]
fn the_library_shows_again_when_an_icons_game_cannot_start() {
    let (mut app, _, picker) = home();
    shortcut(&mut app, &picker, "gone");
    assert!(!blank(&mut app));
}

#[test]
fn a_shortcut_starts_its_game_once_however_often_it_is_tapped() {
    let (mut app, started, picker) = home();
    shortcut(&mut app, &picker, "game-2");
    assert!(matches!(app.mode, Mode::Game));
    shortcut(&mut app, &picker, "game-2");
    assert_eq!(*started.borrow(), ["game-2"]);
    assert!(picker.questions.lock().unwrap().is_empty());
}

#[test]
fn a_shortcut_that_names_no_game_of_the_library_leaves_it_up_with_the_reason() {
    for text in ["gone", "../games/0", "--load-state", "", "GAME-0"] {
        let (mut app, started, picker) = home();
        shortcut(&mut app, &picker, text);
        assert!(started.borrow().is_empty(), "{text}");
        let message = app.scene().and_then(LauncherScene::message);
        assert!(
            message.is_some_and(|message| message.contains("game")),
            "{text}: {message:?}"
        );
    }
}

#[test]
fn another_shortcut_asks_before_the_running_game_is_left() {
    let (mut app, started, picker) = home();
    shortcut(&mut app, &picker, "game-0");
    shortcut(&mut app, &picker, "game-2");
    // Tapped twice, asked once; the game waits for the answer.
    shortcut(&mut app, &picker, "game-2");
    assert_eq!(picker.questions.lock().unwrap().len(), 1);
    assert!(picker.questions.lock().unwrap()[0].contains("Game 0 is running"));
    assert!(app.game_stands_still());
    assert_eq!(*started.borrow(), ["game-0"]);

    *picker.answer.lock().unwrap() = Some(false);
    tick(&mut app);
    assert!(matches!(app.mode, Mode::Game));
    assert!(!app.game_stands_still());
    assert_eq!(*started.borrow(), ["game-0"]);

    shortcut(&mut app, &picker, "game-2");
    *picker.answer.lock().unwrap() = Some(true);
    tick(&mut app);
    assert_eq!(*started.borrow(), ["game-0", "game-2"]);
    assert!(matches!(app.mode, Mode::Game));
}

#[test]
fn the_running_games_shortcut_takes_back_a_question_about_another() {
    let (mut app, started, picker) = home();
    shortcut(&mut app, &picker, "game-0");
    shortcut(&mut app, &picker, "game-2");
    shortcut(&mut app, &picker, "game-0");
    assert_eq!(*picker.dismissed.lock().unwrap(), 1);
    assert!(!app.game_stands_still());
    assert_eq!(*started.borrow(), ["game-0"]);
}

#[test]
fn an_unknown_shortcut_over_a_running_game_only_says_so() {
    let (mut app, _, picker) = home();
    shortcut(&mut app, &picker, "game-0");
    shortcut(&mut app, &picker, "gone");
    assert!(matches!(app.mode, Mode::Game));
    assert!(!app.game_stands_still());
    assert!(picker.questions.lock().unwrap().is_empty());
    assert_eq!(picker.toasts.lock().unwrap().len(), 1);
}

#[test]
fn the_sheet_makes_a_shortcut_which_follows_the_library() {
    let (mut app, _, picker) = home();
    tap_spot(&mut app, LauncherSpot::CardMenu(0));
    tap_spot(&mut app, LauncherSpot::HomeShortcutRow);
    let pinned = picker.pinned.lock().unwrap().clone();
    assert_eq!(pinned.len(), 1);
    assert_eq!(
        (pinned[0].slug.as_str(), pinned[0].title.as_str()),
        ("game-0", "Game 0")
    );
    app.refresh_games();
    assert_eq!(picker.refreshed.lock().unwrap().last().unwrap(), "game-0");
    // The fake library drops its last game, so the pinned one stays in it, and stays on.
    app.remove_game(2);
    assert!(
        !picker
            .disabled
            .lock()
            .unwrap()
            .contains(&"game-0".to_owned())
    );
}

#[test]
fn removing_a_game_turns_its_shortcut_off() {
    let (mut app, _, picker) = home();
    app.remove_game(2);
    assert_eq!(*picker.disabled.lock().unwrap(), ["game-2"]);
}

#[test]
fn a_packaged_game_takes_no_shortcut() {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 30);
    let picker = Arc::new(Home::default());
    app.set_picker(picker.clone());
    *picker.asked.lock().unwrap() = Some("game-0".to_owned());
    tick(&mut app);
    assert!(picker.asked.lock().unwrap().is_some(), "not even read");
}
