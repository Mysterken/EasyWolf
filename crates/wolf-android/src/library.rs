// crates/wolf-android/src/library.rs
//! The library of games on the device: the folders and `.zip` archives in the
//! `Games` folders, described without loading them ([`scan_dirs`]), and the
//! engine started for the one the player picks ([`DiskLibrary::start`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_host::game_controls::ControlsCache;
use wolf_host::game_metadata::{GameMetadata, MetadataStore};
use wolf_host::saves::SaveStore;
use wolf_host::sideload::{GameDescriptor, locate_game_dir};
use wolf_host::slint_launcher::{DetailsForm, IconEdit};
use wolf_host::zip_files::{ZipGame, open_zip_game};
use wolf_host::{
    AssetLoader, ContainerRegistry, DiskGameFolder, EngineHost, GameFiles, PatchStore,
};

use crate::audio::{AndroidAudio, AudioControl};
use crate::files::{
    controls_dir, font_files_in, game_settings_dir, metadata_dir, saves_backup_dir, saves_dir,
};
use crate::importer::RemoveJob;
use crate::location::{LibraryLocation, SharedFolderState};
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

    /// Deletes the `.7z` or `.rar` file `path`, the original of a game that was unpacked into
    /// the library. Only such a file directly in a games folder is deleted; the unpacked game
    /// is not touched.
    ///
    /// # Errors
    ///
    /// `path` is not a `.7z` or `.rar` file in a games folder, or cannot be deleted; the message
    /// is for the player.
    fn delete_archive_file(&mut self, _path: &Path) -> Result<(), String> {
        Err("This archive cannot be deleted.".to_owned())
    }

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

    /// Starts deleting `game` on a worker thread, with what [`GameLibrary::remove`] deletes, so
    /// that the screen shows the progress instead of waiting; `None` when the library cannot
    /// remove in the background, and the app falls back to [`GameLibrary::remove`].
    ///
    /// # Errors
    ///
    /// The game is not one the library holds; the message is for the player.
    fn removal(&self, _game: &GameDescriptor) -> Option<Result<RemoveJob, String>> {
        None
    }

    /// Where what was found of the controls each game reads is kept; `None` when the library keeps
    /// nothing, and a game is scanned at each start.
    fn controls_cache(&self) -> Option<ControlsCache> {
        None
    }

    /// The files of `game` for the scan of the controls it reads, without the patches; `None`
    /// when the library cannot open them (the game is then not scanned).
    fn scan_files(&self, _game: &GameDescriptor) -> Option<Rc<dyn GameFiles>> {
        None
    }

    /// Makes the folders the library needs and its media-scanner marker. Run at start-up and
    /// whenever [`GameLibrary::shared_folder`] changes; the default does nothing.
    fn prepare(&self) {}

    /// One line saying where the games are kept ("App folder", "Shared folder: ..."); `None` for
    /// a library that has no such place to tell.
    fn describe_location(&self) -> Option<String> {
        None
    }

    /// What the Settings screen says of the shared folder, asked each time it matters; the
    /// default has none and the app shows nothing about it.
    fn shared_folder(&self) -> SharedFolderState {
        SharedFolderState::Hidden
    }

    /// The file the settings `game` overrides are kept in; `None` when the library keeps none, and
    /// the game follows the system settings.
    fn settings_file(&self, _game: &GameDescriptor) -> Option<PathBuf> {
        None
    }

    /// Whether the player can choose the folder the games are kept in now (the shared folder is
    /// in use). The default cannot.
    fn can_choose_games_dir(&self) -> bool {
        false
    }

    /// Keeps the games in `dir`, a folder the player chose (`None`: the default one again).
    /// Returns whether the library can. The folder is made by [`GameLibrary::prepare`], which the
    /// caller runs next.
    fn set_custom_games_dir(&mut self, _dir: Option<PathBuf>) -> bool {
        false
    }

    /// Keeps the title, version and icon the details sheet holds as `game`'s own from now on: a
    /// field left as the game shows it is not an override, a blank one gives the game's own back.
    ///
    /// # Errors
    ///
    /// The library keeps no details, or they cannot be written; the message is for the player.
    fn save_details(&mut self, _game: &GameDescriptor, _form: &DetailsForm) -> Result<(), String> {
        Err("The details of this game cannot be changed here.".to_owned())
    }

    /// Where the patches of the games are kept; `None` when the library takes none, and the app
    /// shows nothing about patches.
    fn patches(&self) -> Option<&PatchStore> {
        None
    }

    /// Where the saves of the games are kept, for exporting and importing them; `None` when the
    /// library keeps them nowhere the app can reach, and the app shows nothing about saves.
    fn saves(&self) -> Option<SaveStore> {
        None
    }
}

/// The overrides of `game` once the details sheet `form` is saved over the `current` ones. The
/// sheet starts from what the game shows, so a field equal to that is left as it was; a blank one
/// is cleared; the icon is replaced, kept or taken away as the sheet says.
fn edited_metadata(
    current: &GameMetadata,
    game: &GameDescriptor,
    form: &DetailsForm,
) -> GameMetadata {
    let field = |typed: &str, shown: &str, kept: &Option<String>| {
        if typed.trim().is_empty() {
            None
        } else if typed == shown {
            kept.clone()
        } else {
            Some(typed.to_owned())
        }
    };
    GameMetadata {
        title: field(&form.title, &game.title, &current.title),
        version: field(
            &form.version,
            game.game_version.as_deref().unwrap_or_default(),
            &current.version,
        ),
        icon: match &form.icon {
            IconEdit::Keep => current.icon.clone(),
            IconEdit::Replace(bytes) => Some(bytes.clone()),
            IconEdit::Reset => None,
        },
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
    games.extend(unextracted_archives(dirs, &games));
    games.sort_by_cached_key(|game| (game.title.to_lowercase(), game.source_path.clone()));
    games
}

/// The slug of a source whose name has no Latin letters or digits: it names no game in
/// particular, so it never says that an archive was unpacked.
const GENERIC_SLUG: &str = "game";

/// A card for each `.7z` or `.rar` file directly inside `dirs` whose game is not in `games`
/// yet, as it was put there by hand and not unpacked. An archive is taken for unpacked when
/// a listed game has its slug or when a game folder or `.zip` is named like it.
fn unextracted_archives(dirs: &[PathBuf], games: &[GameDescriptor]) -> Vec<GameDescriptor> {
    let source_names: HashSet<String> = games
        .iter()
        .filter_map(|game| {
            let name = game.source_path.file_name()?.to_string_lossy();
            let name = if game.is_archive {
                wolf_host::patches::strip_archive_extension(&name)
            } else {
                &name
            };
            Some(name.to_lowercase())
        })
        .collect();
    let slugs: HashSet<&str> = games.iter().map(|game| game.slug.as_str()).collect();

    let mut cards: Vec<GameDescriptor> = Vec::new();
    for dir in dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .map(|entry| entry.path())
            .collect();
        files.sort();
        for source in files {
            let Some(card) = GameDescriptor::from_unextracted_archive(&source) else {
                continue;
            };
            let stem = card.title.to_lowercase();
            let unpacked = source_names.contains(&stem)
                || (card.slug != GENERIC_SLUG && slugs.contains(card.slug.as_str()));
            let listed = cards.iter().any(|other| {
                std::fs::canonicalize(&other.source_path).ok()
                    == std::fs::canonicalize(&card.source_path).ok()
            });
            if !unpacked && !listed {
                cards.push(card);
            }
        }
    }
    cards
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
    host.set_texture_budget(Some(crate::memory::texture_budget()));
    host.set_audio(Box::new(audio));
    if let Some(dir) = save_folder {
        host.set_game_folder(Rc::new(DiskGameFolder::with_data(dir, host.files.clone())));
    }
    host.add_game_fonts(fonts);
    host.use_system_fonts();
    // A new run rolls new numbers; tests keep the default seed.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events
        .world
        .set_random(wolf_core::SeededRandom::new(seed));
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
    /// Where the library lives, asked each time it scans, imports, hides its files from the media
    /// scanner, removes a game or starts one ([`crate::location::LibraryLocation`]).
    pub location: Box<dyn LibraryLocation>,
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
    /// The patches laid over the games ([`crate::files::patches_dir`]); `None` for a library
    /// that takes none.
    pub patches: Option<PatchStore>,
}

impl DiskLibrary {
    /// Where the saves of `game` live: `Saves/<slug>` below the app's folder.
    pub fn save_folder(&self, game: &GameDescriptor) -> Option<PathBuf> {
        Some(saves_dir(self.saves_root.as_ref()?).join(&game.slug))
    }

    /// True if `game` sits directly in one of the folders the app keeps its games in, which is
    /// what makes it the app's to delete.
    fn holds(&self, game: &GameDescriptor) -> bool {
        self.holds_path(&game.source_path)
    }

    /// True if `path` sits directly in one of the folders the app keeps its games in.
    fn holds_path(&self, path: &Path) -> bool {
        let dirs = self.location.game_dirs();
        path.parent().is_some_and(|parent| {
            dirs.iter().any(|dir| {
                parent == dir.as_path()
                    || matches!(
                        (std::fs::canonicalize(parent), std::fs::canonicalize(dir)),
                        (Ok(a), Ok(b)) if a == b
                    )
            })
        })
    }

    /// Where the player's changes to the games' details are kept; `None` without a private folder.
    fn metadata_store(&self) -> Option<MetadataStore> {
        Some(MetadataStore::new(metadata_dir(self.saves_root.as_ref()?)))
    }

    /// The SoundFont plan for a game starting now: the app's, with the folders the location adds.
    fn soundfont_plan(&self) -> SoundFontPlan {
        SoundFontPlan {
            extra_dirs: self.location.soundfont_dirs(),
            ..self.soundfonts.clone()
        }
    }

    /// `files`, the files of `game`, with the patches of the game that are on laid over them:
    /// `files` itself when there are none. Read when the game starts, so a change made later
    /// shows at the next start.
    fn patched(&self, game: &GameDescriptor, files: Rc<dyn GameFiles>) -> Rc<dyn GameFiles> {
        match &self.patches {
            Some(store) => store.with_patches(&game.slug, files),
            None => files,
        }
    }
}

impl GameLibrary for DiskLibrary {
    fn scan(&mut self) -> Vec<GameDescriptor> {
        let mut games = scan_dirs(&self.location.game_dirs(), self.legacy.as_slice());
        if let Some(store) = self.metadata_store() {
            store.apply_all(&mut games);
        }
        games
    }

    fn save_details(&mut self, game: &GameDescriptor, form: &DetailsForm) -> Result<(), String> {
        let store = self
            .metadata_store()
            .ok_or_else(|| "The details of this game cannot be changed here.".to_owned())?;
        let edited = edited_metadata(&store.load(&game.slug), game, form);
        store
            .save(&game.slug, edited)
            .map_err(|error| format!("The details could not be saved: {error}"))
    }

    fn import_dir(&self) -> Option<PathBuf> {
        self.location.game_dirs().into_iter().next()
    }

    fn hide_from_media_scanner(&self) {
        // The root holding `Games` (and `Soundfonts`).
        crate::files::hide_from_media_scanner(self.location.media_marker_root().as_deref());
    }

    fn prepare(&self) {
        self.location.prepare();
    }

    fn can_choose_games_dir(&self) -> bool {
        self.location.can_choose_games_dir()
    }

    fn set_custom_games_dir(&mut self, dir: Option<PathBuf>) -> bool {
        self.location.set_custom_games_dir(dir)
    }

    fn describe_location(&self) -> Option<String> {
        Some(self.location.describe())
    }

    fn shared_folder(&self) -> SharedFolderState {
        self.location.shared_folder()
    }

    fn removal(&self, game: &GameDescriptor) -> Option<Result<RemoveJob, String>> {
        if !self.holds(game) {
            return Some(Err(
                "Only a game added to the app can be removed.".to_owned()
            ));
        }
        Some(Ok(RemoveJob::start(
            game.title.clone(),
            game.source_path.clone(),
            self.patches
                .as_ref()
                .map(|store| store.root().to_path_buf()),
            game.slug.clone(),
        )))
    }

    fn remove(&mut self, game: &GameDescriptor) -> Result<(), String> {
        if !self.holds(game) {
            return Err("Only a game added to the app can be removed.".to_owned());
        }
        let removed = if game.source_path.is_dir() {
            std::fs::remove_dir_all(&game.source_path)
        } else {
            std::fs::remove_file(&game.source_path)
        };
        removed.map_err(|error| format!("{} could not be removed: {error}", game.title))?;
        // The game's patches go with it; its saves stay.
        if let Some(store) = &self.patches {
            store.remove_game(&game.slug).map_err(|error| {
                format!(
                    "{} was removed, but its patches could not be: {error}",
                    game.title
                )
            })?;
        }
        Ok(())
    }

    fn delete_archive_file(&mut self, path: &Path) -> Result<(), String> {
        let is_archive = path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("7z") || extension.eq_ignore_ascii_case("rar")
        });
        if !is_archive || !path.is_file() || !self.holds_path(path) {
            return Err(
                "Only a .7z or .rar archive in the games folder can be deleted.".to_owned(),
            );
        }
        std::fs::remove_file(path)
            .map_err(|error| format!("The archive could not be deleted: {error}"))?;
        log::info!("Deleted original archive after import: {}", path.display());
        Ok(())
    }

    fn controls_cache(&self) -> Option<ControlsCache> {
        Some(ControlsCache::new(controls_dir(self.saves_root.as_ref()?)))
    }

    fn scan_files(&self, game: &GameDescriptor) -> Option<Rc<dyn GameFiles>> {
        if game.is_archive {
            return open_zip_game(&game.source_path, &self.registry)
                .ok()
                .map(|zip| zip.files);
        }
        let found = locate_game_dir(&game.source_path)?;
        Some(wolf_host::open_dir_files_with(
            &found.data_dir,
            &self.registry,
        ))
    }

    fn settings_file(&self, game: &GameDescriptor) -> Option<PathBuf> {
        let root = self.saves_root.as_ref()?;
        Some(game_settings_dir(root).join(format!("{}.ini", game.slug)))
    }

    fn patches(&self) -> Option<&PatchStore> {
        self.patches.as_ref()
    }

    fn saves(&self) -> Option<SaveStore> {
        let root = self.saves_root.as_ref()?;
        Some(SaveStore::new(saves_dir(root), saves_backup_dir(root)))
    }

    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String> {
        let save_folder = self.save_folder(game);
        let soundfonts = self.soundfont_plan();
        if game.is_archive {
            // Served from the zip file: only its directory stays in memory.
            let ZipGame { files, fonts, .. } = open_zip_game(&game.source_path, &self.registry)
                .map_err(|error| error.to_string())?;
            let files = self.patched(game, files);
            return start_session(
                Some(files),
                None,
                fonts,
                save_folder.as_deref(),
                self.with_audio,
                self.key_file.as_deref(),
                &soundfonts,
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
        let files = wolf_host::open_dir_files_with(&found.data_dir, &self.registry);
        start_session(
            Some(self.patched(game, files)),
            Some(&found.data_dir),
            fonts,
            save_folder.as_deref(),
            self.with_audio,
            self.key_file.as_deref(),
            &soundfonts,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::AppFolders;
    use crate::location::test_support::FixedDirs;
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
        assert_eq!(games.len(), 3);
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
        temp.write("Games/魔女の家.7z", b"7z");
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
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        library.saves_root = None;
        assert_eq!(library.save_folder(&games[0]), None);
    }

    #[test]
    fn a_picked_game_starts_with_its_own_title_and_save_folder() {
        let temp = library();
        let mut library = DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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

    /// A library whose games look for a SoundFont as the app does: the settings file and the
    /// folder of copies are in `internal`, and the APK carries one.
    fn library_with_soundfonts(temp: &TempDir) -> (DiskLibrary, crate::midi::AppAsset) {
        let asset = crate::midi::tests::app_asset(vec![("soundfont.sf2", b"sf2".to_vec())]);
        let library = DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan {
                settings_file: Some(temp.0.join("internal/settings.ini")),
                soundfonts_dir: Some(temp.0.join("Soundfonts")),
                env: None,
                app_asset: Some(asset.clone()),
                extra_dirs: Vec::new(),
            },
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
        assert_eq!(session.soundfont, Some(SoundFontSource::App(asset)));
    }

    #[test]
    fn the_players_choice_is_read_when_a_game_starts_and_not_before() {
        let temp = library();
        let (mut library, asset) = library_with_soundfonts(&temp);
        let game = first_game(&mut library);
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        // Chosen after the library was made: the next game start sees it.
        temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")))
        );
        // Back to the built-in one.
        temp.write("internal/settings.ini", b"soundfont=builtin\n");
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
        temp.write("internal/settings.ini", b"soundfont=file:Gone.sf2\n");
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
        temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
        assert_eq!(
            library.start(&game).unwrap().soundfont,
            Some(SoundFontSource::File(temp.0.join("Soundfonts/Piano.sf2")))
        );
    }

    #[test]
    fn a_library_with_no_asset_and_no_choice_starts_games_in_silence() {
        let temp = library();
        let mut plain = DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
            patches: None,
        };
        let game = first_game(&mut plain);
        assert_eq!(plain.start(&game).unwrap().soundfont, None);
    }

    #[test]
    fn a_game_that_vanished_is_an_error_for_the_player() {
        let temp = library();
        let mut library = DiskLibrary {
            location: Box::new(AppFolders::new(None)),
            legacy: None,
            key_file: None,
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        assert_eq!(library.scan().len(), 1);
    }

    fn disk_library(temp: &TempDir) -> DiskLibrary {
        DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
            patches: None,
        }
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
        assert_eq!(library.scan().len(), 3, "the games are all still listed");
    }

    #[test]
    fn only_a_7z_or_rar_file_in_the_library_folder_is_deleted_as_an_archive() {
        let temp = library();
        let mut library = disk_library(&temp);
        let elsewhere = temp.write("Elsewhere/Mine.7z", b"7z");
        let notes = temp.0.join("Games/notes.txt");
        let zip = temp.0.join("Games/Sample.zip");
        let folder = temp.0.join("Games/Fixture Game");
        let missing = temp.0.join("Games/missing.7z");
        let nested = temp.write("Games/Fixture Game/inner.7z", b"7z");
        let escaping = temp.0.join("Games/../Elsewhere/Mine.7z");
        for refused in [
            &elsewhere, &notes, &zip, &folder, &missing, &nested, &escaping,
        ] {
            assert!(library.delete_archive_file(refused).is_err(), "{refused:?}");
        }
        assert!(elsewhere.is_file() && notes.is_file() && zip.is_file() && nested.is_file());
        assert!(folder.is_dir());
    }

    #[test]
    fn a_background_removal_deletes_the_same_files_and_refuses_the_same_games() {
        let temp = library();
        temp.write("internal/Saves/fixture-game/Save/SaveData01.sav", b"save");
        let mut scanning = DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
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
        let store = MetadataStore::new(metadata_dir(&temp.0.join("internal")));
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
        library.saves_root = None;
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
            saves_root: None,
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
            patches: None,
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

    /// The library of [`library`] with a store of patches in `Patches`.
    fn patched_library(temp: &TempDir) -> DiskLibrary {
        DiskLibrary {
            location: Box::new(AppFolders::new(Some(temp.0.clone()))),
            legacy: None,
            key_file: None,
            saves_root: Some(temp.0.join("internal")),
            with_audio: false,
            registry: Rc::default(),
            soundfonts: SoundFontPlan::default(),
            patches: Some(PatchStore::new(temp.0.join("Patches"))),
        }
    }

    /// Adds a patch to game `slug`, as an import of these files would.
    fn add_patch(library: &DiskLibrary, slug: &str, name: &str, files: &[(&str, &[u8])]) {
        use std::sync::atomic::AtomicBool;
        use wolf_host::import::ImportOptions;
        use wolf_host::import::test_support::MemorySource;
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
                .any(|(path, bytes)| path == "MapData/a.mps"
                    && bytes.as_deref() == Some(b"base map"))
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
        assert_eq!(store.summary(&game.slug).files, 2);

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
            saves_root: None,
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

    /// The library over the storage build's location, with the access a test flips.
    #[cfg(feature = "all-files")]
    mod shared_folder {
        use super::*;
        use crate::location::test_support::FakeAccess;
        use crate::location::{AppFolders, SharedFolder};
        use pretty_assertions::assert_eq;
        use std::cell::Cell;

        /// Games in `temp/app/Games` (the app's folder) and the shared root `temp/sd/EasyWolf`.
        fn shared_library(
            temp: &TempDir,
            sdk: i32,
            granted: bool,
        ) -> (DiskLibrary, Rc<Cell<bool>>) {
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
                saves_root: Some(temp.0.join("internal")),
                with_audio: false,
                registry: Rc::default(),
                soundfonts: SoundFontPlan::default(),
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
            library.soundfonts = SoundFontPlan {
                settings_file: Some(temp.0.join("internal/settings.ini")),
                soundfonts_dir: Some(temp.0.join("app/Soundfonts")),
                env: None,
                app_asset: Some(asset.clone()),
                extra_dirs: Vec::new(),
            };
            let font_of = |library: &mut DiskLibrary| {
                let game = first_game(library);
                library.start(&game).unwrap().soundfont
            };
            // Access off: the app's own SoundFont.
            temp.write("sd/EasyWolf/soundfont.sf2", b"sf2");
            assert_eq!(
                font_of(&mut library),
                Some(SoundFontSource::App(asset.clone()))
            );

            access.set(true);
            assert_eq!(
                font_of(&mut library),
                Some(SoundFontSource::File(
                    temp.0.join("sd/EasyWolf/soundfont.sf2")
                ))
            );
            // The folder of SoundFonts is searched first, by name.
            temp.write("sd/EasyWolf/Soundfonts/b.sf2", b"sf2");
            temp.write("sd/EasyWolf/Soundfonts/a.sf2", b"sf2");
            assert_eq!(
                font_of(&mut library),
                Some(SoundFontSource::File(
                    temp.0.join("sd/EasyWolf/Soundfonts/a.sf2")
                ))
            );
            // A SoundFont of the game itself keeps its priority.
            temp.write("app/Games/Fixture Game/own.sf2", b"sf2");
            assert_eq!(
                font_of(&mut library),
                Some(SoundFontSource::File(
                    temp.0.join("app/Games/Fixture Game/own.sf2")
                ))
            );
            std::fs::remove_file(temp.0.join("app/Games/Fixture Game/own.sf2")).unwrap();
            // The player's choice beats them all.
            temp.write("internal/settings.ini", b"soundfont=file:Piano.sf2\n");
            temp.write("app/Soundfonts/Piano.sf2", b"sf2");
            assert_eq!(
                font_of(&mut library),
                Some(SoundFontSource::File(
                    temp.0.join("app/Soundfonts/Piano.sf2")
                ))
            );
        }
    }
}
