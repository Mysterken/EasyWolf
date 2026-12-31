//! The app over a real library holding two games of one suggested name, and a game that came
//! with saves of its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use pretty_assertions::{assert_eq, assert_ne};
use wolf_host::import::GameSource;
use wolf_host::library::test_support::namesakes;

use super::*;

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-identities-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn app(&self) -> MobileApp {
        let library = crate::library::DiskLibrary {
            location: Box::new(crate::location::AppFolders::new(Some(self.0.clone()))),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &self.0.join("internal"),
            )),
            with_audio: false,
            registry: Rc::default(),
            platform: Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        };
        let mut app = MobileApp::launcher(Box::new(library));
        app.set_settings(
            self.0.join("internal/settings.ini"),
            self.0.join("Soundfonts"),
        );
        app.set_picker(Arc::new(Files));
        app.on_resize(PhysicalSize::new(W, H));
        app
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A device with nothing to pick and room for anything.
struct Files;

impl Picker for Files {
    fn pick_folder(&self) {}
    fn pick_file(&self) {}
    fn pick_soundfont(&self) {}
    fn take_picked(&self) -> Option<Picked> {
        None
    }
    fn open_source<'a>(&'a self, _: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
        Err("no picks here".to_owned())
    }
    fn free_bytes(&self, _: &Path) -> Option<u64> {
        None
    }
}

fn slugs(app: &MobileApp) -> Vec<String> {
    let scene = app.scene().unwrap();
    scene.games().iter().map(|game| game.slug.clone()).collect()
}

fn question(app: &MobileApp) -> String {
    app.scene().unwrap().dialog_text_for_test()
}

#[test]
fn two_games_of_one_name_each_keep_the_star_they_shared() {
    let root = Root::new();
    namesakes(&root.0.join("Games"));
    root.write("internal/settings.ini", b"favorite=game\n");
    let app = root.app();
    let slugs = slugs(&app);
    assert_eq!(slugs.len(), 2);
    assert_ne!(slugs[0], slugs[1]);
    let favorites = &app.settings.as_ref().unwrap().settings().favorites;
    assert!(
        slugs.iter().all(|slug| favorites.contains(slug)),
        "{favorites:?}"
    );
}

/// A library of one game that came with a save.
fn came_with_a_save() -> Root {
    let root = Root::new();
    root.write("Games/Sample/Data.wolf", b"x");
    root.write("Games/Sample/Save/SaveData01.sav", b"author's");
    root
}

#[test]
fn a_games_own_saves_are_imported_when_the_player_says_so() {
    let root = came_with_a_save();
    let mut app = root.app();
    app.start_game(0);
    // The game is read first, its own saves with it.
    tick_until(&mut app, |app| app.start_job.is_none());
    assert!(question(&app).contains("came with 1 save"));
    let note = app.scene().unwrap().saves_note_for_test();
    assert!(note.starts_with("It is copied;"), "{note}");
    tap_spot(&mut app, LauncherSpot::ReplaceSaves);
    let kept = root.0.join("internal/Saves/sample/Save/SaveData01.sav");
    tick_until(&mut app, |app| app.own_saves_start.is_none());
    assert_eq!(std::fs::read(kept).unwrap(), b"author's");
    let own = std::fs::read(root.0.join("Games/Sample/Save/SaveData01.sav"));
    assert_eq!(own.unwrap(), b"author's");
}

#[test]
fn not_now_is_remembered_and_nothing_is_copied() {
    let root = came_with_a_save();
    let mut app = root.app();
    app.start_game(0);
    // The game is read first, its own saves with it.
    tick_until(&mut app, |app| app.start_job.is_none());
    tap_spot(&mut app, LauncherSpot::KeepSaves);
    tick(&mut app);
    assert!(app.own_saves_asked.is_none());
    assert!(!root.0.join("internal/Saves/sample/Save").exists());
    let mut again = root.app();
    again.start_game(0);
    tick_until(&mut again, |app| app.start_job.is_none());
    assert!(again.own_saves_asked.is_none());
}

#[test]
fn an_icons_zipped_game_is_read_off_the_drawing_thread_with_its_saves() {
    let root = Root::new();
    let archive = wolf_host::sideload::test_support::zip(&[
        (b"Data.wolf", b"x", false),
        (b"Save/SaveData01.sav", b"author's", false),
    ]);
    root.write("Games/Zipped.zip", &archive);
    let mut app = root.app();
    assert!(app.scene().unwrap().games()[0].is_archive);
    // As a tap on its home screen icon leaves the app.
    app.shortcut_wanted = Some(slugs(&app)[0].clone());
    tick(&mut app);
    // The draw thread came back with the archive still being read: nothing is asked yet.
    assert!(app.start_job.is_some());
    assert!(app.own_saves_asked.is_none());
    assert!(app.scene().unwrap().is_loading());
    tick_until(&mut app, |app| app.start_job.is_none());
    assert!(question(&app).contains("came with 1 save"));
}
