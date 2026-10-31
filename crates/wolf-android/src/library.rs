// crates/wolf-android/src/library.rs
//! The library of games on the device: the folders and `.zip` archives in the
//! `Games` folders, described without loading them ([`scan_dirs`]), and the
//! engine started for the one the player picks ([`DiskLibrary::start`]).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_host::sideload::{GameDescriptor, Sideloaded, locate_game_dir, open_zip_file};
use wolf_host::{AssetLoader, ContainerRegistry, DiskGameFolder, EngineHost, GameFiles};

use crate::audio::{AndroidAudio, AudioControl};
use crate::files::font_files_in;
use crate::midi::{SoundFontPlan, SoundFontSource};

/// A running game: its engine, its tick rate and the handle that pauses its
/// audio with the activity.
pub struct Session {
    pub host: EngineHost,
    pub fps: u32,
    pub audio: AudioControl,
    /// The SoundFont the game's MIDI music plays through, if any was found.
    pub soundfont: Option<SoundFontSource>,
}

/// What the launcher lists and starts.
pub trait GameLibrary {
    /// The games now in the library, by title.
    fn scan(&mut self) -> Vec<GameDescriptor>;

    /// The engine for `game`, saves isolated from the other games'.
    ///
    /// # Errors
    ///
    /// The game cannot be read; the message is for the player.
    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String>;

    /// The folder an added game is copied into; `None` when the library takes no new game.
    fn import_dir(&self) -> Option<PathBuf> {
        None
    }

    /// Keeps the library's files out of the system's media scanner, whenever that is needed: at
    /// start-up and after an import, which can find the marker gone (the app's data cleared by a
    /// file manager). Never fails; the default does nothing.
    fn hide_from_media_scanner(&self) {}

    /// Deletes the files of `game` from the library. Its saves are kept: adding the game again
    /// finds them.
    ///
    /// # Errors
    ///
    /// The game is not one the library holds, or its files cannot be deleted; the message is for
    /// the player.
    fn remove(&mut self, _game: &GameDescriptor) -> Result<(), String> {
        Err("This game cannot be removed.".to_owned())
    }
}

/// True if `path` names a `.zip` file.
fn is_zip_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// The games in `dirs`, one per folder or `.zip` file directly inside them
/// that holds a WOLF game, then each of `singles` (a game folder given as
/// it is), sorted by title and then path. A game reached twice (`dirs` or
/// links naming one place) is listed once. Hidden entries are skipped.
pub fn scan_dirs(dirs: &[PathBuf], singles: &[PathBuf]) -> Vec<GameDescriptor> {
    let mut sources: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        sources.extend(entries);
    }
    sources.extend(singles.iter().cloned());

    let mut seen: Vec<PathBuf> = Vec::new();
    let mut games = Vec::new();
    for source in sources {
        let canonical = std::fs::canonicalize(&source).unwrap_or_else(|_| source.clone());
        if seen.contains(&canonical) {
            continue;
        }
        let game = if source.is_dir() {
            GameDescriptor::from_dir(&source)
        } else if source.is_file() && is_zip_name(&source) {
            GameDescriptor::from_zip(&source)
        } else {
            None
        };
        if let Some(game) = game {
            seen.push(canonical);
            games.push(game);
        }
    }
    games.sort_by_cached_key(|game| (game.title.to_lowercase(), game.source_path.clone()));
    games
}

/// The engine for a game whose `files` are read as given: `data_dir` is the
/// sideloaded `Data` folder, if that is where they are, and `fonts` are the
/// font files shipped beside it. `soundfonts` says where its MIDI music finds
/// a SoundFont.
pub fn start_session(
    files: Option<Rc<dyn GameFiles>>,
    data_dir: Option<&Path>,
    fonts: Vec<Vec<u8>>,
    save_folder: Option<&Path>,
    with_audio: bool,
    key_file: Option<&Path>,
    soundfonts: &SoundFontPlan,
) -> Result<Session, String> {
    let soundfont = soundfonts.find(files.as_ref(), data_dir);
    match &soundfont {
        Some(source) => log::info!("MIDI SoundFont: {}", source.describe()),
        None => log::info!("MIDI SoundFont: none"),
    }
    let audio = if with_audio {
        AndroidAudio::new(files.clone(), soundfont.clone())
    } else {
        AndroidAudio::silent(files.clone())
    };
    let control = audio.control();
    let loaded = AssetLoader::load_from(files);
    if let Some(refusal) = loaded.refusal {
        return Err(refusal_message(refusal, key_file));
    }
    let fps = loaded.fps;
    let mut host = EngineHost::new(loaded);
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    host.set_audio(Box::new(audio));
    if let Some(dir) = save_folder {
        host.set_game_folder(Rc::new(DiskGameFolder::new(dir)));
    }
    host.add_game_fonts(fonts);
    host.use_system_fonts();
    // A new run rolls new numbers; tests keep the default seed.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events.world.random = wolf_core::SeededRandom::new(seed);
    Ok(Session {
        host,
        fps,
        audio: control,
        soundfont,
    })
}

/// What a player is told when `refusal` stops a game. A key can lift some refusals: it is left
/// in `key_file` (the app's files folder, [`crate::files::archive_key_file`]).
pub fn refusal_message(refusal: wolf_host::Refusal, key_file: Option<&Path>) -> String {
    match key_file {
        Some(file) if refusal.wants_key() => {
            format!(
                "{refusal} Put its key in hexadecimal in {}.",
                file.display()
            )
        }
        _ => refusal.to_string(),
    }
}

/// The library on the device's storage.
pub struct DiskLibrary {
    /// The folders holding the games ([`crate::files::library_dirs`]); the first takes the games
    /// that are added.
    pub dirs: Vec<PathBuf>,
    /// Where the player leaves the key of a game its creator keyed
    /// ([`crate::files::archive_key_file`]), for the message that asks for it.
    pub key_file: Option<PathBuf>,
    /// The legacy single `Data` folder, listed too when games are installed.
    pub legacy: Option<PathBuf>,
    /// The app's private folder; each game's saves go to `Saves/<slug>` in it.
    pub saves_root: Option<PathBuf>,
    /// Whether the games play sound (off in tests: no output device).
    pub with_audio: bool,
    /// The container formats the games' files are read from.
    pub registry: Rc<ContainerRegistry>,
    /// Where the SoundFont of a game's MIDI music is looked for besides the game's own files.
    pub soundfonts: SoundFontPlan,
}

impl DiskLibrary {
    /// Where the saves of `game` live: `Saves/<slug>` below the app's folder.
    pub fn save_folder(&self, game: &GameDescriptor) -> Option<PathBuf> {
        Some(self.saves_root.as_ref()?.join("Saves").join(&game.slug))
    }
}

impl GameLibrary for DiskLibrary {
    fn scan(&mut self) -> Vec<GameDescriptor> {
        scan_dirs(&self.dirs, self.legacy.as_slice())
    }

    fn import_dir(&self) -> Option<PathBuf> {
        self.dirs.first().cloned()
    }

    fn hide_from_media_scanner(&self) {
        // The root holding `Games` (and `Soundfonts`): the app's external files folder.
        crate::files::hide_from_media_scanner(self.dirs.first().and_then(|dir| dir.parent()));
    }

    fn remove(&mut self, game: &GameDescriptor) -> Result<(), String> {
        let held = game.source_path.parent().is_some_and(|parent| {
            self.dirs.iter().any(|dir| {
                parent == dir.as_path()
                    || matches!(
                        (std::fs::canonicalize(parent), std::fs::canonicalize(dir)),
                        (Ok(a), Ok(b)) if a == b
                    )
            })
        });
        if !held {
            return Err("Only a game added to the app can be removed.".to_owned());
        }
        let removed = if game.source_path.is_dir() {
            std::fs::remove_dir_all(&game.source_path)
        } else {
            std::fs::remove_file(&game.source_path)
        };
        removed.map_err(|error| format!("{} could not be removed: {error}", game.title))
    }

    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String> {
        let save_folder = self.save_folder(game);
        if game.is_archive {
            let Sideloaded { files, fonts, .. } =
                open_zip_file(&game.source_path).map_err(|error| error.to_string())?;
            let files = wolf_host::open_memory_files_with(files, &self.registry);
            return start_session(
                Some(files),
                None,
                fonts,
                save_folder.as_deref(),
                self.with_audio,
                self.key_file.as_deref(),
                &self.soundfonts,
            );
        }
        let found = locate_game_dir(&game.source_path).ok_or_else(|| {
            wolf_host::sideload::disk_refusal(&game.source_path).map_or_else(
                || format!("{} holds no game", game.source_path.display()),
                |refusal| refusal.to_string(),
            )
        })?;
        let fonts = found
            .game_dirs
            .first()
            .map(|dir| font_files_in(dir))
            .unwrap_or_default();
        start_session(
            Some(wolf_host::open_dir_files_with(
                &found.data_dir,
                &self.registry,
            )),
            Some(&found.data_dir),
            fonts,
            save_folder.as_deref(),
            self.with_audio,
            self.key_file.as_deref(),
            &self.soundfonts,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};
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

    /// The blank project's `Game.dat`, titled "New Game" (checked in).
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
                ("New Game", "fixture-game", false),
                ("New Game", "sample", true),
                ("Packed Game", "packed-game", false),
            ]
        );
        assert_eq!(games[0].source_path, temp.0.join("Games/Fixture Game"));
        assert_eq!(games[1].source_path, temp.0.join("Games/Sample.zip"));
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
    fn a_game_reached_twice_is_listed_once() {
        let temp = library();
        let games_dir = temp.0.join("Games");
        let again = scan_dirs(
            &[games_dir.clone(), games_dir.join("../Games")],
            &[games_dir.join("Fixture Game")],
        );
        assert_eq!(again.len(), 3);
    }

    #[test]
    fn the_legacy_data_folder_is_listed_beside_the_library() {
        let temp = library();
        temp.write("Legacy/Data/BasicData/Game.dat", &game_dat());
        let legacy = temp.0.join("Legacy/Data");
        let games = scan_dirs(&[temp.0.join("Games")], std::slice::from_ref(&legacy));
        assert_eq!(games.len(), 4);
        assert!(games.iter().any(|game| game.source_path == legacy));
    }

    #[test]
    fn the_library_writes_the_nomedia_file_in_the_root_above_games() {
        let temp = library();
        let library = DiskLibrary {
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        library.saves_root = None;
        assert_eq!(library.save_folder(&games[0]), None);
    }

    #[test]
    fn a_picked_game_starts_with_its_own_title_and_save_folder() {
        let temp = library();
        let mut library = DiskLibrary {
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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

    /// A library whose games look for a SoundFont as the app does: the settings file and the
    /// folder of copies are in `internal`, and the APK carries one.
    fn library_with_soundfonts(temp: &TempDir) -> (DiskLibrary, crate::midi::AppAsset) {
        let asset = crate::midi::tests::app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        let library = DiskLibrary {
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan {
                settings_file: Some(temp.0.join("internal/settings.txt")),
                soundfonts_dir: Some(temp.0.join("Soundfonts")),
                env: None,
                app_asset: Some(asset.clone()),
            },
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
        assert_eq!(session.soundfont, Some(SoundFontSource::App(asset)));
    }

    #[test]
    fn the_players_choice_is_read_when_a_game_starts_and_not_before() {
        let temp = library();
        let (mut library, asset) = library_with_soundfonts(&temp);
        let game = first_game(&mut library);
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        // Chosen after the library was made: the next game start sees it.
        temp.write("internal/settings.txt", b"soundfont=file:Piano.sf2\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")))
        );
        // Back to the built-in one.
        temp.write("internal/settings.txt", b"soundfont=builtin\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::App(asset))
        );
    }

    #[test]
    fn a_chosen_file_that_vanished_falls_back_to_the_next_entry() {
        let temp = library();
        let (mut library, asset) = library_with_soundfonts(&temp);
        let game = first_game(&mut library);
        temp.write("internal/settings.txt", b"soundfont=file:Gone.sf2\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::App(asset))
        );
        // The game's own is the next entry when it has one.
        temp.write("Games/Fixture Game/GM.sf2", b"sf2");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(
                temp.0.join("Games/Fixture Game/GM.sf2")
            ))
        );
    }

    #[test]
    fn a_game_that_carries_its_own_soundfont_keeps_it_over_the_apps() {
        let temp = library();
        temp.write("Games/Fixture Game/GM.sf2", b"sf2");
        let (mut library, _) = library_with_soundfonts(&temp);
        let game = first_game(&mut library);
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(
                temp.0.join("Games/Fixture Game/GM.sf2")
            ))
        );
        // The player's choice still comes first.
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        temp.write("internal/settings.txt", b"soundfont=file:Piano.sf2\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")))
        );
    }

    #[test]
    fn a_library_with_no_asset_and_no_choice_starts_games_in_silence() {
        let temp = library();
        let mut plain = DiskLibrary {
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
        };
        let game = first_game(&mut plain);
        assert_eq!(plain.start(&game).unwrap().soundfont, None);
    }

    #[test]
    fn a_game_that_vanished_is_an_error_for_the_player() {
        let temp = library();
        let mut library = DiskLibrary {
            dirs: Vec::new(),
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
        };
        let gone = GameDescriptor {
            title: "Gone".to_owned(),
            slug: "gone".to_owned(),
            icon: None,
            source_path: temp.0.join("Games/Missing"),
            is_archive: false,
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
            dirs: vec![temp.0.join("Games")],
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        assert_eq!(library.scan().len(), 1);
    }

    #[test]
    fn only_a_game_in_the_library_folder_can_be_removed() {
        let temp = library();
        temp.write("Elsewhere/Mine/Data/BasicData/Game.dat", &game_dat());
        let mut library = DiskLibrary {
            dirs: vec![temp.0.join("Games")],
            legacy: Some(temp.0.join("Elsewhere/Mine/Data")),
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        };
        assert!(library.remove(&outside).is_err());
        assert!(temp.0.join("Elsewhere/Mine").is_dir());
    }

    #[test]
    fn games_are_added_to_the_first_library_folder() {
        let library = DiskLibrary {
            dirs: vec![PathBuf::from("/ext/Games"), PathBuf::from("/int/Games")],
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
        };
        assert_eq!(library.import_dir(), Some(PathBuf::from("/ext/Games")));
    }

    #[test]
    fn the_message_for_a_locked_game_names_the_key_file() {
        let key = Path::new("/ext/files/game-passphrase.txt");
        let message = refusal_message(wolf_host::Refusal::NeedsKey, Some(key));
        assert!(message.contains("/ext/files/game-passphrase.txt"), "{message}");
        assert!(!message.contains("/sdcard"));
        // A refusal no key lifts says nothing of one.
        let protected = refusal_message(wolf_host::Refusal::Protected, Some(key));
        assert!(!protected.contains("game-passphrase"));
    }
}
