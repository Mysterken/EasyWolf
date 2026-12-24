//! The parts of the library that are the Android front end's: where a game's MIDI music finds a
//! SoundFont, and the shared folder of the storage build. The library itself is
//! [`wolf_host::library`], tested there.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::location::AppFolders;
use crate::midi::{SoundFontPlan, SoundFontSource};
use crate::platform::AndroidPlatform;
use pretty_assertions::assert_eq;
use std::sync::atomic::{AtomicU32, Ordering};
use wolf_host::library::{DiskLibrary, GameLibrary, LibraryPaths};
use wolf_host::sideload::GameDescriptor;
use wolf_host::sideload::test_support::zip;

/// A fresh empty directory under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-library-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The blank project's `Game.dat`, titled "`EasyWolf` Blank Project" (checked in).
fn game_dat() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
    )
    .unwrap()
}

/// A library of an unpacked game, a zipped one, a packed one and clutter.
fn library() -> TempDir {
    let temp = TempDir::new();
    temp.write("Games/Fixture Game/Data/BasicData/Game.dat", &game_dat());
    temp.write("Games/Fixture Game/Game.exe", b"MZ");
    temp.write(
        "Games/Sample.zip",
        &zip(&[
            (b"Sample/Data/BasicData/Game.dat", &game_dat(), true),
            (b"Sample/Data/MapData/a.mps", b"map", true),
        ]),
    );
    temp.write("Games/Packed Game/Data.wolf", b"x");
    temp.write("Games/notes.txt", b"not a game");
    temp.write("Games/Empty/readme.txt", b"no game");
    temp.write("Games/.hidden/BasicData/Game.dat", &game_dat());
    temp.write("Games/broken.zip", b"not a zip");
    temp
}

/// A library whose games look for a SoundFont as the app does: the settings file and the
/// folder of copies are in `internal`, and the APK carries one.
fn library_with_soundfonts(temp: &TempDir) -> (DiskLibrary, crate::midi::AppAsset) {
    let asset = crate::midi::tests::app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
    let library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(AndroidPlatform::new(SoundFontPlan {
            settings_file: Some(temp.0.join("internal/settings.ini")),
            soundfonts_dir: Some(temp.0.join("Soundfonts")),
            env: None,
            app_asset: Some(asset.clone()),
            extra_dirs: Vec::new(),
        })),
        patches: None,
    };
    (library, asset)
}

fn first_game(library: &mut DiskLibrary) -> GameDescriptor {
    library
        .scan()
        .into_iter()
        .find(|game| game.slug == "fixture-game")
        .unwrap()
}

#[test]
fn a_game_with_no_soundfont_of_its_own_plays_through_the_apps() {
    let temp = library();
    let (mut library, asset) = library_with_soundfonts(&temp);
    let game = first_game(&mut library);
    let session = library.start(&game).unwrap();
    assert_eq!(
        session.soundfont,
        Some(SoundFontSource::App(asset).describe())
    );
}

#[test]
#[cfg(unix)]
fn the_players_choice_is_read_when_a_game_starts_and_not_before() {
    let temp = library();
    let (mut library, asset) = library_with_soundfonts(&temp);
    let game = first_game(&mut library);
    temp.write("Soundfonts/Piano.sf2", b"sf2");
    // Chosen after the library was made: the next game start sees it.
    temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")).describe())
    );
    // Back to the built-in one.
    temp.write("internal/settings.ini", b"soundfont=builtin\n");
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::App(asset).describe())
    );
}

#[test]
#[cfg(unix)]
fn a_chosen_file_that_vanished_falls_back_to_the_next_entry() {
    let temp = library();
    let (mut library, asset) = library_with_soundfonts(&temp);
    let game = first_game(&mut library);
    temp.write("internal/settings.ini", b"soundfont=file:Gone.sf2\n");
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::App(asset).describe())
    );
    // The game's own is the next entry when it has one.
    temp.write("Games/Fixture Game/GM.sf2", b"sf2");
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::File(temp.0.join("Games/Fixture Game/GM.sf2")).describe())
    );
}

#[test]
#[cfg(unix)]
fn a_game_that_carries_its_own_soundfont_keeps_it_over_the_apps() {
    let temp = library();
    temp.write("Games/Fixture Game/GM.sf2", b"sf2");
    let (mut library, _) = library_with_soundfonts(&temp);
    let game = first_game(&mut library);
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::File(temp.0.join("Games/Fixture Game/GM.sf2")).describe())
    );
    // The player's choice still comes first.
    temp.write("Soundfonts/Piano.sf2", b"sf2");
    temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
    assert_eq!(
        library.start(&game).unwrap().soundfont,
        Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")).describe())
    );
}

#[test]
fn a_library_with_no_asset_and_no_choice_starts_games_in_silence() {
    let temp = library();
    let mut plain = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: None,
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(AndroidPlatform::default()),
        patches: None,
    };
    let game = first_game(&mut plain);
    assert_eq!(plain.start(&game).unwrap().soundfont, None);
}

/// The library over the storage build's location, with the access a test flips.
#[cfg(feature = "all-files")]
mod shared_folder {
    use super::*;
    use crate::location::test_support::FakeAccess;
    use crate::location::{AppFolders, SharedFolder};
    use pretty_assertions::assert_eq;
    use std::cell::Cell;

    /// Games in `temp/app/Games` (the app's folder) and the shared root `temp/sd/EasyWolf`.
    fn shared_library(temp: &TempDir, sdk: i32, granted: bool) -> (DiskLibrary, Rc<Cell<bool>>) {
        let flag = Rc::new(Cell::new(granted));
        let library = DiskLibrary {
            location: Box::new(SharedFolder::new(
                AppFolders::new(Some(temp.0.join("app"))),
                Some(temp.0.join("sd/EasyWolf")),
                Box::new(FakeAccess {
                    sdk,
                    granted: flag.clone(),
                }),
            )),
            legacy: None,
            key_file: None,
            paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
            with_audio: false,
            registry: Rc::default(),
            platform: Rc::new(AndroidPlatform::default()),
            patches: None,
        };
        (library, flag)
    }

    fn add_game(temp: &TempDir, folder: &str) -> PathBuf {
        temp.write(&format!("{folder}/Data/BasicData/Game.dat"), &game_dat());
        temp.0.join(folder)
    }

    #[test]
    fn a_game_in_the_shared_folder_is_listed_and_starts_in_place_only_while_access_is_on() {
        let temp = TempDir::new();
        let place = add_game(&temp, "sd/EasyWolf/Games/Hand Copied");
        let (mut library, access) = shared_library(&temp, 34, false);
        assert_eq!(
            library.scan(),
            vec![],
            "access off: the shared games are hidden"
        );

        access.set(true);
        let games = library.scan();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].source_path, place);
        // It runs where it lies: no copy was made anywhere.
        let session = library.start(&games[0]).unwrap();
        assert_eq!(session.fps, 60);
        drop(session);
        assert!(!temp.0.join("app").exists());

        access.set(false);
        assert_eq!(library.scan(), vec![], "revoked: hidden again");
        assert_eq!(
            std::fs::read(place.join("Data/BasicData/Game.dat")).unwrap(),
            game_dat(),
            "nothing was deleted or changed"
        );

        access.set(true);
        assert_eq!(library.scan().len(), 1, "granted again: back");
    }

    #[test]
    fn on_android_10_the_shared_games_stay_hidden_even_if_the_system_says_yes() {
        let temp = TempDir::new();
        add_game(&temp, "sd/EasyWolf/Games/Hand Copied");
        let (mut library, _) = shared_library(&temp, 29, true);
        assert_eq!(library.scan(), vec![]);
    }

    #[test]
    fn a_game_in_both_folders_is_listed_once_per_source_with_one_saves_slug() {
        let temp = TempDir::new();
        add_game(&temp, "sd/EasyWolf/Games/Same Game");
        add_game(&temp, "app/Games/Same Game");
        let (mut library, _) = shared_library(&temp, 34, true);
        let games = library.scan();
        // As the scan does for equal names today: every place is a source of its own.
        assert_eq!(games.len(), 2);
        let mut places: Vec<&Path> = games.iter().map(|g| g.source_path.as_path()).collect();
        places.sort();
        assert_eq!(
            places,
            vec![
                temp.0.join("app/Games/Same Game").as_path(),
                temp.0.join("sd/EasyWolf/Games/Same Game").as_path()
            ]
        );
        assert_eq!(games[0].slug, games[1].slug);
        assert_eq!(
            library.save_folder(&games[0]),
            library.save_folder(&games[1])
        );
    }

    #[test]
    fn games_are_added_to_the_shared_folder_and_the_marker_goes_above_it() {
        let temp = TempDir::new();
        let (library, access) = shared_library(&temp, 34, false);
        assert_eq!(library.import_dir(), Some(temp.0.join("app/Games")));
        access.set(true);
        assert_eq!(library.import_dir(), Some(temp.0.join("sd/EasyWolf/Games")));
        library.prepare();
        library.hide_from_media_scanner();
        assert!(temp.0.join("sd/EasyWolf/Games").is_dir());
        assert!(temp.0.join("sd/EasyWolf/.nomedia").is_file());
        assert!(!temp.0.join("sd/EasyWolf/Games/.nomedia").exists());
    }

    #[test]
    fn removing_a_shared_game_deletes_its_folder_and_only_while_it_is_listed() {
        let temp = TempDir::new();
        let place = add_game(&temp, "sd/EasyWolf/Games/Hand Copied");
        let (mut library, access) = shared_library(&temp, 34, true);
        let game = library.scan().remove(0);
        // Access revoked meanwhile: the folder is no longer the library's to delete.
        access.set(false);
        assert!(library.remove(&game).is_err());
        assert!(place.is_dir());
        access.set(true);
        library.remove(&game).unwrap();
        assert!(!place.exists());
        assert_eq!(library.scan(), vec![]);
    }

    #[test]
    fn the_soundfont_search_adds_the_shared_folders_between_the_game_and_the_app() {
        let temp = TempDir::new();
        add_game(&temp, "app/Games/Fixture Game");
        let (mut library, access) = shared_library(&temp, 34, false);
        let asset = crate::midi::tests::app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        library.platform = Rc::new(AndroidPlatform::new(SoundFontPlan {
            settings_file: Some(temp.0.join("internal/settings.ini")),
            soundfonts_dir: Some(temp.0.join("app/Soundfonts")),
            env: None,
            app_asset: Some(asset.clone()),
            extra_dirs: Vec::new(),
        }));
        let font_of = |library: &mut DiskLibrary| {
            let game = first_game(library);
            library.start(&game).unwrap().soundfont
        };
        // Access off: the app's own SoundFont.
        temp.write("sd/EasyWolf/soundfont.sf2", b"sf2");
        assert_eq!(
            font_of(&mut library),
            Some(SoundFontSource::App(asset.clone()).describe())
        );

        access.set(true);
        assert_eq!(
            font_of(&mut library),
            Some(SoundFontSource::File(temp.0.join("sd/EasyWolf/soundfont.sf2")).describe())
        );
        // The folder of SoundFonts is searched first, by name.
        temp.write("sd/EasyWolf/Soundfonts/b.sf2", b"sf2");
        temp.write("sd/EasyWolf/Soundfonts/a.sf2", b"sf2");
        assert_eq!(
            font_of(&mut library),
            Some(SoundFontSource::File(temp.0.join("sd/EasyWolf/Soundfonts/a.sf2")).describe())
        );
        // A SoundFont of the game itself keeps its priority.
        temp.write("app/Games/Fixture Game/own.sf2", b"sf2");
        assert_eq!(
            font_of(&mut library),
            Some(SoundFontSource::File(temp.0.join("app/Games/Fixture Game/own.sf2")).describe())
        );
        std::fs::remove_file(temp.0.join("app/Games/Fixture Game/own.sf2")).unwrap();
        // The player's choice beats them all.
        temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
        temp.write("app/Soundfonts/Piano.sf2", b"sf2");
        assert_eq!(
            font_of(&mut library),
            Some(SoundFontSource::File(temp.0.join("app/Soundfonts/Piano.sf2")).describe())
        );
    }
}
