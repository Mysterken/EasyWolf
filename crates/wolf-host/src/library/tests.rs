use super::*;
use crate::library::test_support::{FixedDirs, NAMESAKES, namesakes};
use crate::sideload::test_support::zip;
use pretty_assertions::assert_eq;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh empty directory under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-library-{}-{}",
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
    namesakes(&temp.0.join("Games"));
    temp
}

#[test]
fn folders_and_zips_with_a_game_are_listed_by_title() {
    let temp = library();
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    let summary: Vec<(&str, &str, bool)> = games
        .iter()
        .map(|game| (game.title.as_str(), game.slug.as_str(), game.is_archive))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("EasyWolf Blank Project", "fixture-game", false),
            ("EasyWolf Blank Project", "sample", true),
            ("Packed Game", "packed-game", false),
            (NAMESAKES[0], "game", false),
            (NAMESAKES[1], "game", false),
        ]
    );
    assert_eq!(games[0].source_path, temp.0.join("Games/Fixture Game"));
    assert_eq!(games[1].source_path, temp.0.join("Games/Sample.zip"));
}

#[test]
fn a_hand_placed_7z_or_rar_is_listed_as_an_installable_card() {
    let temp = TempDir::new();
    let seven = temp.write("Games/Seven Game.7z", b"7z");
    let rar = temp.write("Games/Rar Game.RAR", b"rar");
    temp.write("Games/readme.txt", b"not a game");
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    let summary: Vec<(&str, &str, bool, bool)> = games
        .iter()
        .map(|game| {
            (
                game.title.as_str(),
                game.slug.as_str(),
                game.is_archive,
                game.is_installable,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Rar Game", "rar-game", true, true),
            ("Seven Game", "seven-game", true, true),
        ]
    );
    assert_eq!(games[0].source_path, rar);
    assert_eq!(games[1].source_path, seven);
}

#[test]
fn an_archive_beside_its_extracted_folder_is_not_listed() {
    let temp = library();
    // "Fixture Game" is the folder of the library; its archives sit beside it.
    temp.write("Games/Fixture Game.7z", b"7z");
    temp.write("Games/fixture-game.rar", b"rar");
    // Sample.zip is listed as a game of the slug "sample".
    temp.write("Games/Sample.7z", b"7z");
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    assert!(games.iter().all(|game| !game.is_installable), "{games:?}");
    assert_eq!(games.len(), 5);
}

#[test]
fn an_archive_is_listed_again_once_its_game_is_gone() {
    let temp = library();
    temp.write("Games/Fixture Game.7z", b"7z");
    std::fs::remove_dir_all(temp.0.join("Games/Fixture Game")).unwrap();
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    assert_eq!(games.iter().filter(|game| game.is_installable).count(), 1);
}

#[test]
fn archives_named_without_latin_letters_do_not_hide_each_other() {
    let temp = TempDir::new();
    temp.write("Games/星降る庭.7z", b"7z");
    temp.write("Games/game/Data/BasicData/Game.dat", &game_dat());
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    assert_eq!(games.iter().filter(|game| game.is_installable).count(), 1);
}

#[test]
fn a_folder_being_imported_stays_out_of_the_library() {
    let temp = TempDir::new();
    temp.write(
        "Games/.importing-fixture-game/Data/BasicData/Game.dat",
        &game_dat(),
    );
    assert_eq!(scan_dirs(&[temp.0.join("Games")], &[]), vec![]);
    // Renamed into place, it is a game.
    std::fs::rename(
        temp.0.join("Games/.importing-fixture-game"),
        temp.0.join("Games/fixture-game"),
    )
    .unwrap();
    assert_eq!(scan_dirs(&[temp.0.join("Games")], &[]).len(), 1);
}

#[test]
fn a_missing_or_empty_library_lists_nothing() {
    let temp = TempDir::new();
    assert_eq!(scan_dirs(&[temp.0.join("Games")], &[]), vec![]);
    std::fs::create_dir(temp.0.join("Games")).unwrap();
    assert_eq!(scan_dirs(&[temp.0.join("Games")], &[]), vec![]);
    assert_eq!(scan_dirs(&[], &[]), vec![]);
}

#[test]
fn a_folder_holds_a_game_when_the_scan_would_list_one() {
    let temp = TempDir::new();
    let games = temp.0.join("Games");
    assert!(!holds_a_game(std::slice::from_ref(&games)));
    std::fs::create_dir_all(games.join("Not a game")).unwrap();
    assert!(!holds_a_game(std::slice::from_ref(&games)));
    let listed = library();
    assert!(holds_a_game(&[games, listed.0.join("Games")]));
}

#[test]
fn a_game_reached_twice_is_listed_once() {
    let temp = library();
    let games_dir = temp.0.join("Games");
    let again = scan_dirs(
        &[games_dir.clone(), games_dir.join("../Games")],
        &[games_dir.join("Fixture Game")],
    );
    assert_eq!(again.len(), 5);
}

#[test]
fn the_legacy_data_folder_is_listed_beside_the_library() {
    let temp = library();
    temp.write("Legacy/Data/BasicData/Game.dat", &game_dat());
    let legacy = temp.0.join("Legacy/Data");
    let games = scan_dirs(&[temp.0.join("Games")], std::slice::from_ref(&legacy));
    assert_eq!(games.len(), 6);
    assert!(games.iter().any(|game| game.source_path == legacy));
}

#[test]
fn the_library_writes_the_nomedia_file_in_the_root_above_games() {
    let temp = library();
    let library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: None,
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    assert!(!temp.0.join(".nomedia").exists());
    library.hide_from_media_scanner();
    assert!(temp.0.join(".nomedia").is_file());
    assert!(!temp.0.join("Games/.nomedia").exists());
}

#[test]
fn saves_are_isolated_per_game() {
    let temp = library();
    let library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    let mut library = library;
    let games = library.scan();
    assert_eq!(
        library.save_folder(&games[0]),
        Some(temp.0.join("internal/Saves/fixture-game"))
    );
    assert_eq!(
        library.save_folder(&games[1]),
        Some(temp.0.join("internal/Saves/sample"))
    );
    library.paths = None;
    assert_eq!(library.save_folder(&games[0]), None);
}

#[test]
fn a_picked_game_starts_with_its_own_title_and_save_folder() {
    let temp = library();
    let mut library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    for game in library.scan().iter().take(2) {
        let session = library.start(game).unwrap();
        assert_eq!(session.fps, 60);
        // The game saves into its folder, not the other game's.
        let saved = session
            .host
            .events
            .world
            .strings
            .write_file("Save/SaveData01.sav", b"x");
        assert!(saved);
        assert!(
            temp.0
                .join("internal/Saves")
                .join(&game.slug)
                .join("Save/SaveData01.sav")
                .is_file()
        );
    }
    let other = temp.0.join("internal/Saves/sample");
    assert!(other.is_dir());
    assert!(!other.join("Save/SaveData02.sav").exists());
}

#[test]
fn a_save_folder_inside_a_game_folder_is_not_what_the_game_reads() {
    let temp = library();
    let shipped = temp.0.join("Games/Fixture Game/Save");
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::write(shipped.join("SaveData01.sav"), b"from a computer").unwrap();
    let mut library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    let games = library.scan();
    let game = games
        .iter()
        .find(|game| game.slug == "fixture-game")
        .unwrap();
    let session = library.start(game).unwrap();
    let strings = &session.host.events.world.strings;
    assert!(strings.read_file("Save/SaveData01.sav").is_none());
}

#[test]
fn a_game_that_vanished_is_an_error_for_the_player() {
    let temp = library();
    let mut library = DiskLibrary {
        location: Box::new(AppFolders::new(None)),
        legacy: None,
        key_file: None,
        paths: None,
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    let gone = GameDescriptor {
        title: "Gone".to_owned(),
        slug: "gone".to_owned(),
        icon: None,
        source_path: temp.0.join("Games/Missing"),
        is_archive: false,
        engine_version: "WOLF RPG v3.50".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: false,
        is_new: false,
        last_played: None,
    };
    assert!(library.start(&gone).err().unwrap().contains("Missing"));
    let zipped = GameDescriptor {
        is_archive: true,
        source_path: temp.0.join("Games/broken.zip"),
        ..gone
    };
    assert!(library.start(&zipped).is_err());
}

#[test]
fn a_game_is_removed_and_its_saves_stay() {
    let temp = library();
    temp.write("internal/Saves/fixture-game/Save/SaveData01.sav", b"save");
    let mut library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    let games = library.scan();
    let folder = games
        .iter()
        .find(|game| game.slug == "fixture-game")
        .unwrap();
    let zipped = games.iter().find(|game| game.slug == "sample").unwrap();
    library.remove(folder).unwrap();
    library.remove(zipped).unwrap();
    assert!(!temp.0.join("Games/Fixture Game").exists());
    assert!(!temp.0.join("Games/Sample.zip").exists());
    assert!(temp.0.join("Games/Packed Game").is_dir(), "the others stay");
    assert!(
        temp.0
            .join("internal/Saves/fixture-game/Save/SaveData01.sav")
            .is_file()
    );
    assert_eq!(library.scan().len(), 3);
}

fn disk_library(temp: &TempDir) -> DiskLibrary {
    DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    }
}

/// The app's folders, with the list of the games used where they are.
struct Linking(AppFolders, PathBuf);

impl LibraryLocation for Linking {
    fn game_dirs(&self) -> Vec<PathBuf> {
        self.0.game_dirs()
    }
    fn media_marker_root(&self) -> Option<PathBuf> {
        None
    }
    fn soundfont_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn describe(&self) -> String {
        String::new()
    }
    fn linked_games(&self) -> Option<LinkedGames> {
        Some(LinkedGames::new(self.1.clone()))
    }
}

/// Every file and folder below `root`, with what each file holds and when it was written.
fn snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>, std::time::SystemTime)> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let bytes = meta.is_file().then(|| std::fs::read(&path).unwrap());
            if meta.is_dir() {
                folders.push(path.clone());
            }
            found.push((path, bytes, meta.modified().unwrap()));
        }
    }
    found.sort();
    found
}

/// The player's own folder, with a game, a save and an archive, beside the app's.
fn players_own(temp: &TempDir) -> PathBuf {
    temp.write("Mine/My Game/Data/BasicData/Game.dat", &game_dat());
    temp.write("Mine/My Game/Save/SaveData01.sav", b"save");
    temp.write(
        "Mine/Packed.zip",
        &zip(&[(b"P/Data/BasicData/Game.dat", &game_dat(), true)]),
    );
    temp.write("Mine/Kept.7z", b"7z");
    temp.0.join("Mine")
}

fn linking_library(temp: &TempDir) -> DiskLibrary {
    let mut library = disk_library(temp);
    library.location = Box::new(Linking(
        AppFolders::new(Some(temp.0.clone())),
        temp.0.join("internal/linked_games.txt"),
    ));
    library
}

#[test]
fn a_game_added_where_it_is_is_listed_and_not_copied() {
    let temp = library();
    let mine = players_own(&temp);
    let mut library = linking_library(&temp);
    let before = snapshot(&mine);
    let listed = library.link_game(&mine.join("My Game")).unwrap();
    library.link_game(&mine.join("Packed.zip")).unwrap();
    library.link_game(&mine.join("Kept.7z")).unwrap();
    let games = library.scan();
    assert!(games.iter().any(|game| game.source_path == listed));
    assert!(
        games
            .iter()
            .all(|game| !game.is_installable || !library.is_linked(&game.source_path))
    );
    assert!(!temp.0.join("Games/My Game").exists());
    assert_eq!(snapshot(&mine), before);
    assert!(
        library.link_game(&mine.join("My Game")).is_err(),
        "it is there already"
    );
    assert!(
        library
            .link_game(&temp.0.join("Games/Fixture Game"))
            .is_err()
    );
    assert!(library.link_game(&temp.0.join("Games/Empty")).is_err());
}

/// The safety rule: nothing outside the app's `Games` folder is ever deleted, moved or changed.
#[test]
fn removing_a_game_used_where_it_is_only_forgets_it() {
    let temp = library();
    let mine = players_own(&temp);
    let mut library = linking_library(&temp);
    for name in ["My Game", "Packed.zip", "Kept.7z"] {
        library.link_game(&mine.join(name)).unwrap();
    }
    let before = snapshot(&mine);
    let games = snapshot(&temp.0.join("Games"));
    let linked: Vec<GameDescriptor> = library
        .scan()
        .into_iter()
        .filter(|game| game.source_path.starts_with(&mine))
        .collect();
    assert_eq!(linked.len(), 3);
    for game in &linked {
        assert!(
            library.removal(game).is_none(),
            "no deleting job is offered"
        );
        assert!(library.delete_archive_file(&game.source_path).is_err());
        library.remove(game).unwrap();
        // A second removal of a game already forgotten deletes nothing either.
        assert!(library.remove(game).is_err());
    }
    assert_eq!(snapshot(&mine), before);
    assert_eq!(snapshot(&temp.0.join("Games")), games);
    assert!(
        library
            .scan()
            .iter()
            .all(|game| !game.source_path.starts_with(&mine))
    );
}

#[test]
fn a_moved_game_stays_listed_as_not_found_and_can_be_forgotten() {
    let temp = library();
    let mine = players_own(&temp);
    let mut library = linking_library(&temp);
    library.link_game(&mine.join("My Game")).unwrap();
    let title = library
        .scan()
        .into_iter()
        .find(|game| game.slug == "my-game")
        .unwrap()
        .title;
    std::fs::rename(mine.join("My Game"), mine.join("Renamed")).unwrap();
    let gone = library
        .scan()
        .into_iter()
        .find(|game| game.slug == "my-game")
        .unwrap();
    assert_eq!(gone.engine_version, not_found_label());
    assert_eq!(gone.title, title);
    library.remove(&gone).unwrap();
    assert!(mine.join("Renamed/Save/SaveData01.sav").is_file());
}

/// A link put into `Games` by hand is removed as a link: what it points at stays.
#[test]
fn removing_a_link_in_the_games_folder_keeps_what_it_points_at() {
    let temp = library();
    let mine = players_own(&temp);
    let link = temp.0.join("Games/Linked Folder");
    #[cfg(windows)]
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(mine.join("My Game"))
        .output()
        .unwrap()
        .status
        .success();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(mine.join("My Game"), &link).is_ok();
    assert!(made, "the link is made");
    let mut library = disk_library(&temp);
    let before = snapshot(&mine);
    let game = library
        .scan()
        .into_iter()
        .find(|game| game.source_path == link)
        .unwrap();
    library.remove(&game).unwrap();
    assert!(!link.exists());
    assert_eq!(snapshot(&mine), before);
}

#[test]
fn the_original_archive_is_deleted_and_the_installed_game_stays() {
    let temp = library();
    let seven = temp.write("Games/Fixture Game.7z", b"7z");
    let rar = temp.write("Games/Other.RAR", b"rar");
    let mut library = disk_library(&temp);
    library.delete_archive_file(&seven).unwrap();
    library.delete_archive_file(&rar).unwrap();
    assert!(!seven.exists() && !rar.exists());
    assert!(temp.0.join("Games/Fixture Game/Game.exe").is_file());
    assert_eq!(library.scan().len(), 5, "the games are all still listed");
}

#[test]
fn only_an_archive_file_in_the_library_folder_is_deleted_as_an_archive() {
    let temp = library();
    let mut library = disk_library(&temp);
    let elsewhere = temp.write("Elsewhere/Mine.7z", b"7z");
    let notes = temp.0.join("Games/notes.txt");
    let folder = temp.0.join("Games/Fixture Game");
    let missing = temp.0.join("Games/missing.7z");
    let nested = temp.write("Games/Fixture Game/inner.7z", b"7z");
    let escaping = temp.0.join("Games/../Elsewhere/Mine.7z");
    for refused in [&elsewhere, &notes, &folder, &missing, &nested, &escaping] {
        assert!(library.delete_archive_file(refused).is_err(), "{refused:?}");
    }
    assert!(elsewhere.is_file() && notes.is_file() && nested.is_file());
    assert!(folder.is_dir());
}

#[test]
fn a_zip_in_the_library_folder_is_deleted_and_one_outside_it_is_not() {
    let temp = library();
    let mut library = disk_library(&temp);
    let inside = temp.0.join("Games/Sample.zip");
    let outside = temp.write("Elsewhere/Mine.ZIP", b"PK");
    assert!(library.delete_archive_file(&outside).is_err());
    assert!(outside.is_file());
    library.delete_archive_file(&inside).unwrap();
    assert!(!inside.exists());
}

#[test]
fn a_background_removal_deletes_the_same_files_and_refuses_the_same_games() {
    let temp = library();
    temp.write("internal/Saves/fixture-game/Save/SaveData01.sav", b"save");
    let mut scanning = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    let games = scanning.scan();
    let folder = games
        .iter()
        .find(|game| game.slug == "fixture-game")
        .unwrap();
    let mut job = scanning
        .removal(folder)
        .expect("a disk library removes in the background")
        .expect("the game is the app's");
    assert_eq!(job.name(), folder.title);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let outcome = loop {
        if let Some(outcome) = job.finished() {
            break outcome;
        }
        assert!(std::time::Instant::now() < until, "the removal hangs");
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert_eq!(outcome, Ok(()));
    assert!(!temp.0.join("Games/Fixture Game").exists());
    assert!(
        temp.0
            .join("internal/Saves/fixture-game/Save/SaveData01.sav")
            .is_file(),
        "the saves stay"
    );
    // A game outside the library's folders is refused before anything starts.
    let outside = GameDescriptor {
        source_path: temp.0.join("Elsewhere/Mine"),
        ..folder.clone()
    };
    let refused = scanning.removal(&outside).expect("the library can remove");
    assert!(refused.is_err());
}

#[test]
fn only_a_game_in_the_library_folder_can_be_removed() {
    let temp = library();
    temp.write("Elsewhere/Mine/Data/BasicData/Game.dat", &game_dat());
    let mut library = DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: Some(temp.0.join("Elsewhere/Mine/Data")),
        key_file: None,
        paths: None,
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    for game in library
        .scan()
        .iter()
        .filter(|game| game.source_path.starts_with(temp.0.join("Elsewhere")))
    {
        assert!(library.remove(game).is_err());
    }
    assert!(
        temp.0
            .join("Elsewhere/Mine/Data/BasicData/Game.dat")
            .is_file()
    );
    // Not even by a path that steps out of the folder.
    let outside = GameDescriptor {
        title: "Out".to_owned(),
        slug: "out".to_owned(),
        icon: None,
        source_path: temp.0.join("Games/../Elsewhere/Mine"),
        is_archive: false,
        engine_version: "WOLF RPG v3.50".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: false,
        is_new: false,
        last_played: None,
    };
    assert!(library.remove(&outside).is_err());
    assert!(temp.0.join("Elsewhere/Mine").is_dir());
}

/// A library of `library()`'s games whose overrides are kept below `internal`.
fn customizable_library(temp: &TempDir) -> DiskLibrary {
    DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    }
}

fn form(title: &str, version: &str, icon: IconEdit) -> DetailsForm {
    DetailsForm {
        title: title.to_owned(),
        version: version.to_owned(),
        icon,
    }
}

#[test]
fn saved_details_show_in_the_next_scan_and_a_blank_field_gives_the_game_back() {
    let temp = library();
    let mut library = customizable_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    let own = (game.title.clone(), game.engine_version.clone());
    assert_eq!(game.game_version, None);

    library
        .save_details(&game, &form("My Title", "v1.05", IconEdit::Keep))
        .unwrap();
    let again = game_named(&mut library, "fixture-game");
    assert_eq!(again.title, "My Title");
    assert_eq!(again.game_version.as_deref(), Some("v1.05"));
    assert_eq!(
        again.engine_version, own.1,
        "the engine version is not editable"
    );

    // The sheet starts from what is shown: saving it unchanged keeps the override.
    library
        .save_details(&again, &form("My Title", "v1.05", IconEdit::Keep))
        .unwrap();
    assert_eq!(game_named(&mut library, "fixture-game").title, "My Title");

    // Blank fields: the game's own again.
    library
        .save_details(&again, &form("", "", IconEdit::Keep))
        .unwrap();
    let back = game_named(&mut library, "fixture-game");
    assert_eq!(back.game_version, None);
    assert_eq!((back.title, back.engine_version), own);
}

#[test]
fn a_title_left_as_the_game_shows_it_is_no_override() {
    let temp = library();
    let mut library = customizable_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    library
        .save_details(&game, &form(&game.title, "", IconEdit::Keep))
        .unwrap();
    let store = MetadataStore::new(LibraryPaths::in_root(&temp.0.join("internal")).metadata_dir);
    assert!(store.load("fixture-game").is_empty());
}

#[test]
fn a_replaced_icon_is_kept_with_the_game_and_reset_takes_it_away() {
    let temp = library();
    let mut library = customizable_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    // The store checks the file's signature, not its pixels.
    let png = b"\x89PNG\r\n\x1a\nicon".to_vec();
    library
        .save_details(
            &game,
            &form(&game.title, "", IconEdit::Replace(png.clone())),
        )
        .unwrap();
    assert_eq!(
        game_named(&mut library, "fixture-game").icon.as_deref(),
        Some(png.as_slice())
    );
    library
        .save_details(&game, &form(&game.title, "", IconEdit::Keep))
        .unwrap();
    assert!(game_named(&mut library, "fixture-game").icon.is_some());
    library
        .save_details(&game, &form(&game.title, "", IconEdit::Reset))
        .unwrap();
    assert_eq!(game_named(&mut library, "fixture-game").icon, game.icon);
}

#[test]
fn a_library_without_a_private_folder_keeps_no_details() {
    let temp = library();
    let mut library = customizable_library(&temp);
    library.paths = None;
    let game = game_named(&mut library, "fixture-game");
    let error = library
        .save_details(&game, &form("X", "", IconEdit::Keep))
        .unwrap_err();
    assert!(!error.is_empty());
}

#[test]
fn games_are_added_to_the_first_library_folder() {
    let library = DiskLibrary {
        location: Box::new(FixedDirs(vec![
            PathBuf::from("/ext/Games"),
            PathBuf::from("/int/Games"),
        ])),
        legacy: None,
        key_file: None,
        paths: None,
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: None,
    };
    assert_eq!(library.import_dir(), Some(PathBuf::from("/ext/Games")));
}

#[test]
fn the_message_for_a_locked_game_names_the_key_file() {
    let key = Path::new("/ext/files/game-passphrase.txt");
    let message = refusal_message(crate::Refusal::NeedsKey, Some(key));
    assert!(
        message.contains("/ext/files/game-passphrase.txt"),
        "{message}"
    );
    assert!(!message.contains("/sdcard"));
    // A refusal no key lifts says nothing of one.
    let protected = refusal_message(crate::Refusal::Protected, Some(key));
    assert!(!protected.contains("game-passphrase"));
}

/// The library of [`library`] with a store of patches in `Patches`.
fn patched_library(temp: &TempDir) -> DiskLibrary {
    DiskLibrary {
        location: Box::new(AppFolders::new(Some(temp.0.clone()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&temp.0.join("internal"))),
        with_audio: false,
        registry: Rc::default(),
        platform: Rc::new(SilentPlatform),
        patches: Some(PatchStore::new(temp.0.join("Patches"))),
    }
}

/// Adds a patch to game `slug`, as an import of these files would.
fn add_patch(library: &DiskLibrary, slug: &str, name: &str, files: &[(&str, &[u8])]) {
    use crate::import::ImportOptions;
    use crate::import::test_support::MemorySource;
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 2,
        cancel: &cancel,
        free_bytes: &|_| Some(u64::MAX),
    };
    library
        .patches
        .as_ref()
        .unwrap()
        .import(&MemorySource::new(files), slug, name, &options, &|_| {})
        .unwrap();
}

/// What a started game reads: every file of a few folders, with the listing.
fn served(session: &Session) -> Vec<(String, Option<Vec<u8>>)> {
    let files = session.host.files.as_ref().unwrap();
    let mut out = Vec::new();
    for dir in ["", "BasicData", "MapData", "Extra"] {
        for path in files.list(dir) {
            let bytes = files.read(&path);
            out.push((path, bytes));
        }
    }
    out.push(("MapData/Missing.mps".to_owned(), None));
    out
}

fn game_named(library: &mut DiskLibrary, slug: &str) -> GameDescriptor {
    library
        .scan()
        .into_iter()
        .find(|game| game.slug == slug)
        .unwrap()
}

#[test]
fn a_patched_folder_game_starts_with_the_patch_and_without_it_when_it_is_off() {
    let temp = library();
    temp.write("Games/Fixture Game/Data/MapData/a.mps", b"base map");
    temp.write("Games/Fixture Game/Data/Extra/keep.txt", b"keep");
    let mut library = patched_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    let original = served(&library.start(&game).unwrap());
    assert!(
        original
            .iter()
            .any(|(path, bytes)| path == "MapData/a.mps" && bytes.as_deref() == Some(b"base map"))
    );

    // A Windows patch: the same file with other casing, and a new one.
    add_patch(
        &library,
        "fixture-game",
        "Fix",
        &[
            ("Fix/Data/mapdata/A.MPS", b"patched map"),
            ("Fix/Data/MapData/new.mps", b"new map"),
            ("Fix/Game.exe", b"MZ"),
        ],
    );
    let session = library.start(&game).unwrap();
    let files = session.host.files.as_ref().unwrap();
    assert_eq!(files.read("MapData/a.mps"), Some(b"patched map".to_vec()));
    assert_eq!(files.read("MapData/new.mps"), Some(b"new map".to_vec()));
    assert_eq!(files.read("Extra/keep.txt"), Some(b"keep".to_vec()));
    let map_files: Vec<String> = files.list("MapData");
    assert_eq!(map_files.len(), 2, "no duplicate: {map_files:?}");

    // Off, reset and removed: the same as the game alone, file by file.
    let store = library.patches.clone().unwrap();
    store.set_enabled("fixture-game", "fix", false).unwrap();
    assert_eq!(served(&library.start(&game).unwrap()), original);
    store.set_enabled("fixture-game", "fix", true).unwrap();
    assert_ne!(served(&library.start(&game).unwrap()), original);
    store.reset("fixture-game").unwrap();
    assert_eq!(served(&library.start(&game).unwrap()), original);
    store.set_enabled("fixture-game", "fix", true).unwrap();
    store.remove("fixture-game", "fix").unwrap();
    assert_eq!(served(&library.start(&game).unwrap()), original);
    // The game's own files were never touched.
    assert_eq!(
        std::fs::read(temp.0.join("Games/Fixture Game/Data/MapData/a.mps")).unwrap(),
        b"base map"
    );
}

#[test]
fn two_patches_of_a_game_start_in_the_players_order() {
    let temp = library();
    temp.write("Games/Fixture Game/Data/MapData/a.mps", b"base map");
    let mut library = patched_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    add_patch(
        &library,
        "fixture-game",
        "Older",
        &[("MapData/a.mps", b"older")],
    );
    add_patch(
        &library,
        "fixture-game",
        "Newer",
        &[("MapData/a.mps", b"newer")],
    );
    let read = |library: &mut DiskLibrary| {
        let session = library.start(&game).unwrap();
        session.host.files.as_ref().unwrap().read("MapData/a.mps")
    };
    assert_eq!(read(&mut library), Some(b"newer".to_vec()));
    let store = library.patches.clone().unwrap();
    store.move_patch("fixture-game", "newer", false).unwrap();
    assert_eq!(read(&mut library), Some(b"older".to_vec()));
}

#[test]
fn a_zipped_game_starts_with_the_patch_and_without_it_when_it_is_off() {
    let temp = library();
    let mut library = patched_library(&temp);
    let game = game_named(&mut library, "sample");
    assert!(game.is_archive);
    let original = served(&library.start(&game).unwrap());
    add_patch(
        &library,
        "sample",
        "Zip fix",
        &[("Data/mapdata/A.mps", b"patched in zip game")],
    );
    let session = library.start(&game).unwrap();
    let files = session.host.files.as_ref().unwrap();
    // The zip's own spelling and the patch's both reach the patch, once.
    assert_eq!(
        files.read("MapData/a.mps"),
        Some(b"patched in zip game".to_vec())
    );
    assert_eq!(files.list("MapData").len(), 1);
    library
        .patches
        .as_ref()
        .unwrap()
        .set_enabled("sample", "zip-fix", false)
        .unwrap();
    assert_eq!(served(&library.start(&game).unwrap()), original);
    assert!(temp.0.join("Games/Sample.zip").is_file());
}

#[test]
fn a_game_without_a_store_of_patches_starts_as_before() {
    let temp = library();
    temp.write("Patches/fixture-game/patches.txt", b"patch=on\tfix\tFix\n");
    temp.write("Patches/fixture-game/fix/MapData/a.mps", b"ignored");
    let mut plain = DiskLibrary {
        patches: None,
        ..patched_library(&temp)
    };
    assert!(plain.patches().is_none());
    let game = game_named(&mut plain, "fixture-game");
    let session = plain.start(&game).unwrap();
    assert_eq!(
        session.host.files.as_ref().unwrap().read("MapData/a.mps"),
        None
    );
}

#[test]
fn removing_a_game_removes_its_patches_and_only_its_own() {
    let temp = library();
    let mut library = patched_library(&temp);
    let (folder, zipped) = (
        game_named(&mut library, "fixture-game"),
        game_named(&mut library, "sample"),
    );
    let files: &[(&str, &[u8])] = &[("MapData/a.mps", b"p")];
    add_patch(&library, "fixture-game", "One", files);
    add_patch(&library, "sample", "Two", files);
    assert!(temp.0.join("Patches/fixture-game/one").is_dir());
    library.remove(&folder).unwrap();
    assert!(!temp.0.join("Patches/fixture-game").exists());
    assert!(temp.0.join("Patches/sample/two").is_dir(), "another game's");
    library.remove(&zipped).unwrap();
    assert!(!temp.0.join("Patches/sample").exists());
    // Its saves stay, as before.
    let again = library.remove(&folder);
    assert!(again.is_err(), "already gone");
}

/// Waits for a saves job to end.
macro_rules! wait_for {
    ($job:expr) => {{
        let start = std::time::Instant::now();
        loop {
            if let Some(outcome) = $job.finished() {
                break outcome;
            }
            assert!(start.elapsed().as_secs() < 20, "the job hangs");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }};
}

#[test]
fn exported_saves_wiped_and_imported_back_are_read_by_the_started_game() {
    use crate::picker::fake::FakePicker;
    use crate::picker::{Picked, Picker};
    use crate::saves_jobs::{ExportDetails, SavesExportJob, SavesImportJob, export_file_name};
    use std::sync::Arc;

    let temp = library();
    let mut library = patched_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    let store = library.saves().unwrap();

    // The game saves, as it does when it is played.
    let session = library.start(&game).unwrap();
    let strings = &session.host.events.world.strings;
    assert!(strings.write_file("Save/SaveData01.sav", b"slot one"));
    assert!(strings.write_file("Save/System.sav", b"system"));
    drop(session);
    assert_eq!(store.summary(&game.slug).files, 1);

    // Export through the save-to dialog.
    let exported = temp.0.join("exported.zip");
    let picker = Arc::new(FakePicker {
        create_answer: std::sync::Mutex::new(Some(
            Picked::parse("file\tcontent://made/1\tfixture-game-saves-20261031.zip").unwrap(),
        )),
        output: std::sync::Mutex::new(Some(exported.clone())),
        ..FakePicker::default()
    });
    picker.create_zip(&export_file_name(&game.slug, "20261031"));
    assert_eq!(
        *picker.created_names.lock().unwrap(),
        ["fixture-game-saves-20261031.zip"]
    );
    let document = picker.take_created().unwrap();
    let mut job = SavesExportJob::start(
        picker,
        document,
        store.clone(),
        ExportDetails {
            slug: game.slug.clone(),
            title: game.title.clone(),
            date: "2026-10-31".into(),
            engine: "0.1.0".into(),
            now: 1_793_470_807,
        },
        "export".into(),
    );
    assert_eq!(wait_for!(job).unwrap().files, 2);

    // Wipe: the game starts and finds no saves.
    std::fs::remove_dir_all(library.save_folder(&game).unwrap()).unwrap();
    let session = library.start(&game).unwrap();
    assert_eq!(
        session
            .host
            .events
            .world
            .strings
            .read_file("Save/SaveData01.sav"),
        None
    );
    drop(session);

    // Import the export (a picked zip).
    let archive = std::fs::read(&exported).unwrap();
    let pick = Picked::parse("file\tdoc\texported.zip").unwrap();
    let picker = Arc::new(FakePicker::answering_zip(pick.clone(), &archive));
    let mut job = SavesImportJob::start(
        picker,
        pick,
        store.clone(),
        game.slug.clone(),
        "exported.zip".into(),
    );
    let imported = wait_for!(job).unwrap();
    assert_eq!((imported.files, imported.marked), (2, true));

    // The game starts and reads them.
    let session = library.start(&game).unwrap();
    let strings = &session.host.events.world.strings;
    assert_eq!(
        strings.read_file("Save/SaveData01.sav"),
        Some(b"slot one".to_vec())
    );
    assert_eq!(
        strings.read_file("Save/System.sav"),
        Some(b"system".to_vec())
    );
    assert_eq!(
        strings.read_file("easywolf-saves.txt"),
        None,
        "the marker is no save"
    );
}

#[test]
fn a_library_with_an_internal_folder_offers_the_save_store_where_the_games_save() {
    let temp = library();
    let mut with = patched_library(&temp);
    let store = with.saves().unwrap();
    assert_eq!(store.saves_root(), temp.0.join("internal/Saves"));
    assert_eq!(store.backup_root(), temp.0.join("internal/SavesBackup"));
    // The folder the store reads is the folder the game writes.
    let game = game_named(&mut with, "fixture-game");
    assert_eq!(
        with.save_folder(&game),
        store.save_dir("fixture-game"),
        "export and import work on the game's own save folder"
    );
    // A library with no internal folder keeps saves nowhere the app can reach.
    let without = DiskLibrary {
        paths: None,
        ..patched_library(&temp)
    };
    assert!(without.saves().is_none());
}

#[test]
fn a_library_with_a_store_offers_it_and_the_default_does_not() {
    let temp = library();
    assert_eq!(
        patched_library(&temp).patches().map(PatchStore::root),
        Some(temp.0.join("Patches").as_path())
    );
    struct Bare;
    impl GameLibrary for Bare {
        fn scan(&mut self) -> Vec<GameDescriptor> {
            Vec::new()
        }
        fn start(&mut self, _: &GameDescriptor) -> Result<Session, String> {
            Err(String::new())
        }
    }
    assert!(Bare.patches().is_none());
    assert!(Bare.saves().is_none());
}

/// The outcome of a start in the background, waited for.
fn started_in_background(
    library: &mut DiskLibrary,
    game: &GameDescriptor,
    needs_scan_files: bool,
) -> Result<(Session, Option<Arc<dyn GameFiles>>), String> {
    let mut job = library
        .prepare_start(game, needs_scan_files)
        .expect("a disk library starts in the background")
        .expect("the job is created");
    assert_eq!(job.title(), game.title);
    let prepared = job.wait().expect("the outcome is there")?;
    assert!(job.wait().is_none(), "the outcome is handed over once");
    assert!(job.finished().is_none());
    library.finish_start(game, prepared)
}

#[test]
fn a_folder_game_started_in_the_background_serves_what_the_direct_start_serves() {
    let temp = library();
    temp.write("Games/Fixture Game/Data/MapData/a.mps", b"base map");
    let mut library = disk_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    let (session, scan_files) = started_in_background(&mut library, &game, true).unwrap();
    assert!(
        scan_files.is_some(),
        "the files come back for the scan of the controls"
    );
    assert_eq!(session.fps, library.start(&game).unwrap().fps);
    assert_eq!(
        served(&session),
        served(&library.start(&game).unwrap()),
        "both read the same files"
    );
}

#[test]
fn a_zipped_game_started_in_the_background_serves_its_files() {
    let temp = library();
    let mut library = disk_library(&temp);
    let game = game_named(&mut library, "sample");
    let (session, scan_files) = started_in_background(&mut library, &game, false).unwrap();
    assert!(
        scan_files.is_none(),
        "the scan files come back only when asked for"
    );
    let files = session.host.files.as_ref().unwrap();
    assert_eq!(files.read("MapData/a.mps"), Some(b"map".to_vec()));
}

#[test]
fn a_game_that_vanished_fails_in_the_background_with_a_message() {
    let temp = library();
    let mut library = disk_library(&temp);
    let gone = GameDescriptor {
        title: "Gone".to_owned(),
        slug: "gone".to_owned(),
        icon: None,
        source_path: temp.0.join("Games/Missing"),
        is_archive: false,
        engine_version: "WOLF RPG v3.50".to_owned(),
        game_version: None,
        is_installable: false,
        is_favorite: false,
        is_new: false,
        last_played: None,
    };
    let error = started_in_background(&mut library, &gone, false)
        .err()
        .unwrap();
    assert!(error.contains("Missing"), "{error}");
    let broken = GameDescriptor {
        is_archive: true,
        source_path: temp.0.join("Games/broken.zip"),
        ..gone
    };
    assert!(started_in_background(&mut library, &broken, false).is_err());
}

#[test]
fn a_start_job_polled_with_finished_ends_once() {
    let temp = library();
    let mut library = disk_library(&temp);
    let game = game_named(&mut library, "fixture-game");
    let mut job = library.prepare_start(&game, false).unwrap().unwrap();
    let outcome = loop {
        if let Some(outcome) = job.finished() {
            break outcome;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(outcome.is_ok());
    assert!(job.finished().is_none());
}

#[test]
fn a_start_job_whose_thread_could_not_be_spawned_ends_with_the_error() {
    let mut job = StartJob::failed("Fixture", "no thread");
    assert_eq!(job.title(), "Fixture");
    assert_eq!(job.finished().unwrap().err().as_deref(), Some("no thread"));
    assert!(job.finished().is_none());
    let mut waited = StartJob::failed("Fixture", "no thread");
    assert_eq!(waited.wait().unwrap().err().as_deref(), Some("no thread"));
    assert!(waited.wait().is_none());
}

fn listed(games: &[GameDescriptor]) -> Vec<String> {
    let mut slugs: Vec<String> = games.iter().map(|game| game.slug.clone()).collect();
    slugs.sort();
    slugs
}

#[test]
fn a_zip_beside_the_folder_it_was_extracted_to_is_listed_once() {
    let temp = library();
    let zipped = zip(&[(b"Data/BasicData/Game.dat", &game_dat(), true)]);
    temp.write("Games/Fixture Game.zip", &zipped);
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    assert_eq!(
        listed(&games),
        ["fixture-game", "game", "game", "packed-game", "sample"]
    );
    assert!(
        games
            .iter()
            .filter(|game| game.slug == "fixture-game")
            .all(|game| !game.is_archive),
        "the folder is the one that stays"
    );
}

#[test]
fn a_zip_whose_slug_is_a_folders_is_hidden_and_comes_back_when_the_folder_goes() {
    let temp = library();
    let zipped = zip(&[(b"Data/BasicData/Game.dat", &game_dat(), true)]);
    // `Fixture-Game.zip` has the slug of `Fixture Game/` but not its name.
    temp.write("Games/Fixture-Game.zip", &zipped);
    let before = scan_dirs(&[temp.0.join("Games")], &[]);
    assert!(
        before
            .iter()
            .all(|game| !game.is_archive || game.slug == "sample")
    );

    std::fs::remove_dir_all(temp.0.join("Games/Fixture Game")).unwrap();
    let after = scan_dirs(&[temp.0.join("Games")], &[]);
    assert!(
        after
            .iter()
            .any(|game| game.is_archive && game.slug == "fixture-game"),
        "with no folder the zip is the game"
    );
}

#[test]
fn a_zip_beside_an_unrelated_folder_stays_listed() {
    let temp = library();
    let games = scan_dirs(&[temp.0.join("Games")], &[]);
    assert!(
        games
            .iter()
            .any(|game| game.is_archive && game.slug == "sample")
    );
}

#[test]
fn the_new_and_played_marks_are_kept_apart_from_the_games() {
    let temp = TempDir::new();
    let state = LibraryState::new(temp.0.join("state"));
    assert!(state.new_slugs().is_empty());
    state.mark_new("a");
    state.mark_new("b");
    state.mark_new("a");
    assert_eq!(state.new_slugs().len(), 2, "marking twice keeps one mark");
    assert!(state.clear_new("a"));
    assert!(!state.clear_new("a"), "nothing left to clear");
    assert_eq!(state.new_slugs().into_iter().collect::<Vec<_>>(), ["b"]);

    state.record_played("b", 100);
    state.record_played("b", 250);
    assert_eq!(state.last_played().get("b"), Some(&250));
    state.forget("b");
    assert!(state.new_slugs().is_empty());
    assert!(state.last_played().is_empty());
}

#[test]
fn a_scan_carries_the_marks_to_the_games() {
    let temp = library();
    let mut library = disk_library(&temp);
    let state = library.state().expect("a library with a private folder");
    state.mark_new("sample");
    state.record_played("fixture-game", 4242);
    let games = library.scan();
    let sample = games.iter().find(|game| game.slug == "sample").unwrap();
    let fixture = games
        .iter()
        .find(|game| game.slug == "fixture-game")
        .unwrap();
    assert!(sample.is_new && !fixture.is_new);
    assert_eq!(
        (fixture.last_played, sample.last_played),
        (Some(4242), None)
    );
    state.clear_new("sample");
    let games = library.scan();
    assert!(games.iter().all(|game| !game.is_new));
}

#[test]
fn the_fonts_beside_the_game_load_for_both_layouts() {
    use crate::assets::GameFonts;
    use wolf_render::test_font::synthetic_font;
    let root = TempDir::new();
    // A loose `Data` folder: the font is beside it.
    std::fs::create_dir_all(root.0.join("Loose/Data/BasicData")).unwrap();
    root.write("Loose/Own.ttf", &synthetic_font("Own"));
    // `Data.wolf` beside `Game.exe`: the data source is the game folder itself.
    root.write("Archived/Data.wolf", b"");
    root.write("Archived/Own.ttf", &synthetic_font("Own"));
    for data_dir in [root.0.join("Loose/Data"), root.0.join("Archived")] {
        let mut game = AssetLoader::load_from(None);
        game.fonts = GameFonts {
            base_size: 20,
            names: ["Own", "", "", ""].map(str::to_owned),
        };
        let mut host = EngineHost::new(game);
        load_game_fonts(&mut host, Some(&data_dir));
        let fonts = host.fonts.borrow();
        assert_eq!(fonts.font_name(0), Some("Own"), "{}", data_dir.display());
    }
}

#[test]
fn the_game_folder_is_the_folder_around_the_data_or_the_one_holding_the_archive() {
    let root = TempDir::new();
    // A loose `Data` folder: its parent is the game folder.
    let loose = root.0.join("Game/Data");
    std::fs::create_dir_all(loose.join("BasicData")).unwrap();
    assert_eq!(game_folder(&loose), Some(root.0.join("Game").as_path()));
    // `Data.wolf` beside `Game.exe`: the data source is the game folder itself.
    let archived = root.0.join("Archived");
    std::fs::create_dir_all(&archived).unwrap();
    std::fs::write(archived.join("Data.wolf"), b"").unwrap();
    assert_eq!(game_folder(&archived), Some(archived.as_path()));
    // The split `BasicData.wolf` too.
    let split = root.0.join("Split");
    std::fs::create_dir_all(&split).unwrap();
    std::fs::write(split.join("BasicData.wolf"), b"").unwrap();
    assert_eq!(game_folder(&split), Some(split.as_path()));
    // An archive file given as the data source: the folder it is in.
    assert_eq!(
        game_folder(&archived.join("Data.wolf")),
        Some(archived.as_path())
    );
    // A `Data` folder that also holds an archive (`SE.wolf`) is still a `Data` folder.
    std::fs::create_dir_all(loose.join("MapData")).unwrap();
    std::fs::write(loose.join("Data.wolf"), b"").unwrap();
    assert_eq!(game_folder(&loose), Some(root.0.join("Game").as_path()));
    // A `Data` folder holding only the split archives (no loose `BasicData` or `MapData`)
    // is the data folder too, whatever its case: the game folder is its parent.
    for name in ["Data", "data", "DATA"] {
        let game = root.0.join(format!("SplitData-{name}"));
        let data = game.join(name);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("BasicData.wolf"), b"").unwrap();
        std::fs::write(data.join("MapData.wolf"), b"").unwrap();
        assert_eq!(game_folder(&data), Some(game.as_path()), "{name}");
    }
}

/// The identities of the two [`NAMESAKES`], in their order.
fn namesake_slugs(library: &mut DiskLibrary) -> [String; 2] {
    let games = library.scan();
    NAMESAKES.map(|name| {
        games
            .iter()
            .find(|game| game.source_path.ends_with(name))
            .unwrap()
            .slug
            .clone()
    })
}

#[test]
fn two_games_never_share_what_is_kept_by_game() {
    let temp = library();
    temp.write("internal/Saves/game/Save/SaveData01.sav", b"shared");
    temp.write("internal/GameSettings/game.ini", b"volume=3");
    let mut library = disk_library(&temp);
    let [star, moon] = namesake_slugs(&mut library);
    assert_ne!(star, moon);
    for slug in [&star, &moon] {
        let game = library
            .scan()
            .into_iter()
            .find(|game| game.slug == *slug)
            .unwrap();
        let saves = library.save_folder(&game).unwrap();
        assert!(saves.join("Save/SaveData01.sav").is_file());
        let settings = library.settings_file(&game).unwrap();
        assert_eq!(std::fs::read(settings).unwrap(), b"volume=3");
        assert!(library.saves().unwrap().has_save_files(slug));
    }
    let splits = library.split_games();
    assert_eq!(splits.len(), 2);
    library.split_games_carried(&splits);
    assert_eq!(library.split_games(), []);
    assert_eq!(namesake_slugs(&mut library), [star, moon]);
}

#[test]
fn removing_a_game_leaves_the_others_files_and_name() {
    let temp = library();
    let mut library = disk_library(&temp);
    library.patches = Some(PatchStore::new(temp.0.join("internal/Patches")));
    let [star, moon] = namesake_slugs(&mut library);
    temp.write(&format!("internal/Patches/{star}/one/a"), b"a");
    temp.write(&format!("internal/Patches/{moon}/one/a"), b"a");
    let games = library.scan();
    let removed = games.iter().find(|game| game.slug == star).unwrap();
    library.remove(removed).unwrap();
    assert!(!temp.0.join("internal/Patches").join(&star).exists());
    assert!(temp.0.join("internal/Patches").join(&moon).is_dir());
    let left = library.scan();
    assert!(left.iter().any(|game| game.slug == moon));
}

#[test]
fn a_linked_game_does_not_take_the_name_of_a_game_that_was_forgotten() {
    let temp = library();
    for name in NAMESAKES {
        temp.write(&format!("Mine/{name}/Data.wolf"), name.as_bytes());
    }
    let mut library = linking_library(&temp);
    std::fs::remove_dir_all(temp.0.join("Games")).unwrap();
    let slug_of = |library: &mut DiskLibrary, path: &Path| {
        library
            .scan()
            .into_iter()
            .find(|game| game.source_path == path)
            .unwrap()
            .slug
    };
    let first = library
        .link_game(&temp.0.join("Mine").join(NAMESAKES[0]))
        .unwrap();
    let first_slug = slug_of(&mut library, &first);
    let game = library.scan().remove(0);
    library.remove(&game).unwrap();
    let second = library
        .link_game(&temp.0.join("Mine").join(NAMESAKES[1]))
        .unwrap();
    assert_ne!(slug_of(&mut library, &second), first_slug);
    library.link_game(&first).unwrap();
    assert_eq!(slug_of(&mut library, &first), first_slug);
}

#[test]
fn a_game_with_saves_of_its_own_is_offered_them_once() {
    let temp = library();
    let mut library = disk_library(&temp);
    let dir = "Games/Fixture Game";
    temp.write(&format!("{dir}/Save/System.sav"), b"system");
    temp.write(&format!("{dir}/Save/SaveData09.sav"), b"");
    let fixture = |library: &mut DiskLibrary| {
        library
            .scan()
            .into_iter()
            .find(|game| game.slug == "fixture-game")
            .unwrap()
    };
    let game = fixture(&mut library);
    assert!(library.own_saves(&game).is_none(), "nothing to play");
    temp.write(&format!("{dir}/Save/SaveData01.sav"), b"one");
    temp.write(&format!("{dir}/save-notes.txt"), b"not a save");
    let found = library.own_saves(&game).unwrap();
    assert_eq!(found.files, 1);

    library.decline_own_saves(&game);
    assert!(library.own_saves(&game).is_none(), "declined");

    std::fs::remove_file(temp.0.join("internal/LibraryState/own_saves_declined.txt")).unwrap();
    temp.write("internal/Saves/fixture-game/Save/SaveData02.sav", b"mine");
    assert!(library.own_saves(&game).is_none(), "EasyWolf has saves");
}

#[test]
fn a_zipped_game_is_offered_the_saves_in_its_save_folder() {
    let temp = TempDir::new();
    temp.write(
        "Games/Zipped.zip",
        &zip(&[
            (b"G/Data/BasicData/Game.dat", &game_dat(), true),
            (b"G/Save/SaveData01.sav", b"one", true),
            (b"G/Save/SaveData02.sav", b"two", true),
        ]),
    );
    temp.write(
        "Games/Loose.zip",
        &zip(&[
            (b"Data/BasicData/Game.dat", &game_dat(), true),
            (b"SaveData01.sav", b"not below Save", true),
        ]),
    );
    let mut library = disk_library(&temp);
    let offered: Vec<Option<usize>> = library
        .scan()
        .iter()
        .map(|game| library.own_saves(game).map(|found| found.files))
        .collect();
    assert_eq!(offered.iter().flatten().collect::<Vec<_>>(), [&2]);
}
