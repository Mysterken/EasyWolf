//! The library of games on the device: the folders and `.zip` archives in the
//! `Games` folders, described without loading them ([`scan_dirs`]), and the
//! engine started for the one the player picks ([`DiskLibrary::start`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use wolf_text::tr;

use wolf_core::AudioEngine;

use crate::game_controls::ControlsCache;
use crate::game_metadata::{GameMetadata, MetadataStore};
use crate::importer::RemoveJob;
#[cfg(not(target_arch = "wasm32"))]
use crate::own_saves::{OwnSaves, find_own_saves};
use crate::save_history::SaveHistory;
use crate::saves::SaveStore;
use crate::sideload::{GameDescriptor, ZipIcons, locate_game_dir_reading};
use crate::zip_files::{ZipGame, open_zip_game};
use crate::{AssetLoader, ContainerRegistry, DiskGameFolder, EngineHost, GameFiles, PatchStore};

mod identities;
mod links;
mod location;
mod paths;
mod remembered;
mod start;
mod state;

pub use identities::copy_tree;
use identities::{Entry, Identities};
pub use links::{LinkedGame, LinkedGames, describe_source, not_found_label};
#[cfg(any(test, feature = "test-support"))]
pub use location::test_support;
pub use location::{AppFolders, GAMES_DIR, LibraryLocation, SharedFolderState};
pub use paths::{
    LibraryPaths, NOMEDIA_NAME, NoMedia, ensure_nomedia_file, font_files_in, game_folder,
    hide_from_media_scanner, load_game_fonts,
};
pub use remembered::{CardCounts, CheckJob, CheckState, Checked, Shelved};
pub use start::{PreparedStart, StartJob};
pub use state::LibraryState;

#[cfg(test)]
mod tests;

/// What the details sheet does to the icon of the game.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IconEdit {
    /// Leaves it as it is.
    #[default]
    Keep,
    /// Shows this image (the bytes of a PNG, JPEG or ICO file) instead.
    Replace(Vec<u8>),
    /// Takes the picked image away: the game's own icon again.
    Reset,
}

/// What the details sheet holds: the title and the version label as typed (empty: the game's own
/// are shown), and what to do to the icon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailsForm {
    /// The title as typed; empty for the game's own.
    pub title: String,
    /// The version label as typed; empty for the game's own.
    pub version: String,
    /// What to do to the icon.
    pub icon: IconEdit,
}

/// What pauses and resumes the sound of a running game: the activity going to the background must
/// not keep the speaker busy.
pub trait AudioHandle {
    /// Silences the output, keeping what plays.
    fn pause(&self);

    /// Plays on; where the output stream was lost meanwhile, asks for a new one at once.
    fn resume(&self);

    /// What the output stream reports of its timing and health, for the developer HUD; `None`
    /// where it reports none.
    fn telemetry(&self) -> Option<wolf_render::AudioTelemetry> {
        None
    }
}

/// The handle of a game that plays no sound.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAudioHandle;

impl AudioHandle for NoAudioHandle {
    fn pause(&self) {}
    fn resume(&self) {}
}

/// What a platform is asked to make the sound of a game with.
pub struct AudioRequest<'a> {
    /// The game's files, which hold its sounds; `None` for a game that has none.
    pub files: Option<Arc<dyn GameFiles>>,
    /// The game's `Data` folder on disk, if that is where its files are.
    pub data_dir: Option<&'a Path>,
    /// Folders to look for a SoundFont in, besides the game's own ([`LibraryLocation::soundfont_dirs`]).
    pub extra_soundfont_dirs: Vec<PathBuf>,
    /// Whether the game plays sound at all (off in tests: no output device).
    pub with_audio: bool,
}

/// The sound a platform made for a game.
pub struct GameAudio {
    /// What plays the game's sounds; `None` leaves the host's silent default.
    pub engine: Option<Box<dyn AudioEngine>>,
    /// The handle that pauses it with the activity.
    pub handle: Box<dyn AudioHandle>,
    /// The SoundFont the game's MIDI music plays through, as a line for the log; `None` when none
    /// was found.
    pub soundfont: Option<String>,
}

impl GameAudio {
    /// No sound.
    pub fn silent() -> Self {
        Self {
            engine: None,
            handle: Box::new(NoAudioHandle),
            soundfont: None,
        }
    }
}

/// What differs between the platforms in starting a game: the sound, and how much memory the
/// textures may take.
pub trait SessionPlatform {
    /// The sound of the game `request` describes.
    fn audio(&self, request: AudioRequest<'_>) -> GameAudio;

    /// The bytes the game's textures may take; `None` for no limit.
    fn texture_budget(&self) -> Option<usize> {
        None
    }

    /// The language of the system ([`EngineHost::set_system_language`]).
    fn system_language(&self) -> wolf_core::SystemLanguage {
        wolf_core::SystemLanguage::default()
    }

    /// How far the local time is from UTC now, in seconds east: where the days of the kept
    /// copies of the saves begin.
    fn utc_offset_seconds(&self) -> i32 {
        0
    }
}

/// A platform with no sound and no limit on the textures.
#[derive(Debug, Clone, Copy, Default)]
pub struct SilentPlatform;

impl SessionPlatform for SilentPlatform {
    fn audio(&self, _request: AudioRequest<'_>) -> GameAudio {
        GameAudio::silent()
    }
}

/// A running game: its engine, its tick rate and the handle that pauses its
/// audio with the activity.
pub struct Session {
    /// The engine of the game.
    pub host: EngineHost,
    /// Ticks per second.
    pub fps: u32,
    /// The handle that pauses the game's audio.
    pub audio: Box<dyn AudioHandle>,
    /// The SoundFont the game's MIDI music plays through, if any was found, as the log names it.
    pub soundfont: Option<String>,
    /// Where the game's saves go; `None` keeps none.
    pub saves: Option<PathBuf>,
}

/// What the launcher lists and starts.
pub trait GameLibrary {
    /// The games now in the library, by title.
    fn scan(&mut self) -> Vec<GameDescriptor>;

    /// The list as it was last kept ([`GameLibrary::remember`]), without the games that are
    /// gone, found without opening any game: what the screen shows while
    /// [`GameLibrary::begin_check`] reads them again. `None` when there is none to go by, and
    /// the library is listed with [`GameLibrary::scan`].
    fn remembered(&mut self) -> Option<Shelved> {
        None
    }

    /// Keeps `list`, the list now shown, for [`GameLibrary::remembered`].
    fn remember(&mut self, _list: &Shelved) {}

    /// Brings a shown `list` up to date as far as that takes no reading of the games: those
    /// gone are taken out, and which are new and when each was last played is read again.
    fn update_known(&mut self, _list: &mut Shelved) {}

    /// Starts listing the games on a worker thread; `None` when the library cannot, and the app
    /// falls back to [`GameLibrary::scan`].
    fn begin_check(&mut self) -> Option<CheckJob> {
        None
    }

    /// The list a finished check found, on the thread that owns the library.
    fn finish_check(&mut self, _checked: Checked) -> Shelved {
        Shelved::default()
    }

    /// The engine for `game`, saves isolated from the other games'.
    ///
    /// # Errors
    ///
    /// The game cannot be read; the message is for the player.
    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String>;

    /// Starts reading `game` on a worker thread, with what [`GameLibrary::start`] reads, so that
    /// the screen shows that the game is starting instead of waiting for it. When the player
    /// has no scan of the controls the game reads yet, `needs_scan_files` asks for the files of
    /// the game to come back with the session ([`GameLibrary::finish_start`]) instead of being
    /// opened apart by [`GameLibrary::scan_files`]. `None` when the library cannot start in the
    /// background, and the app falls back to [`GameLibrary::start`].
    ///
    /// # Errors
    ///
    /// The game cannot be started at all; the message is for the player.
    fn prepare_start(
        &mut self,
        _game: &GameDescriptor,
        _needs_scan_files: bool,
    ) -> Option<Result<StartJob, String>> {
        None
    }

    /// Puts together, on the thread that plays, the game [`GameLibrary::prepare_start`] read: its
    /// session, and the files for the scan of its controls when that was asked for.
    ///
    /// # Errors
    ///
    /// The game cannot be started; the message is for the player.
    fn finish_start(
        &mut self,
        _game: &GameDescriptor,
        _prepared: PreparedStart,
    ) -> Result<(Session, Option<Arc<dyn GameFiles>>), String> {
        Err(tr::messages_this_game_cannot_be_started().to_owned())
    }

    /// The registry the library reads its games with, as a seed for the thread that adds one
    /// ([`crate::importer::Placement::registry`]); `None` reads the built-in archives.
    fn registry_seed(&self) -> Option<crate::RegistrySeed> {
        None
    }

    /// The folder an added game is copied into; `None` when the library takes no new game.
    fn import_dir(&self) -> Option<PathBuf> {
        None
    }

    /// Keeps the library's files out of the system's media scanner, whenever that is needed: at
    /// start-up and after an import, which can find the marker gone (the app's data cleared by a
    /// file manager). Never fails; the default does nothing.
    fn hide_from_media_scanner(&self) {}

    /// Deletes the `.zip`, `.7z` or `.rar` file `path`, the original of a game that was unpacked
    /// into the library. Only such a file directly in a games folder is deleted; the unpacked game
    /// is not touched.
    ///
    /// # Errors
    ///
    /// `path` is not a `.zip`, `.7z` or `.rar` file in a games folder, or cannot be deleted; the
    /// message is for the player.
    fn delete_archive_file(&mut self, _path: &Path) -> Result<(), String> {
        Err(tr::messages_this_archive_cannot_be_deleted().to_owned())
    }

    /// Deletes the files of `game` from the library. Its saves are kept: adding the game again
    /// finds them.
    ///
    /// # Errors
    ///
    /// The game is not one the library holds, or its files cannot be deleted; the message is for
    /// the player.
    fn remove(&mut self, _game: &GameDescriptor) -> Result<(), String> {
        Err(tr::messages_this_game_cannot_be_removed().to_owned())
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
    fn scan_files(&self, _game: &GameDescriptor) -> Option<Arc<dyn GameFiles>> {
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
        Err(tr::messages_details_fixed().to_owned())
    }

    /// Where the patches of the games are kept; `None` when the library takes none, and the app
    /// shows nothing about patches.
    fn patches(&self) -> Option<&PatchStore> {
        None
    }

    /// Where the library remembers which games are new and when each was last played; `None`
    /// when it remembers nothing (no card is new, and "Recent" has nothing to order by).
    fn state(&self) -> Option<LibraryState> {
        None
    }

    /// The games that shared one name and were since given their own, as `(shared, own)`: what
    /// the app keeps by name (the favorite mark) is carried over, then told to
    /// [`GameLibrary::split_games_carried`].
    fn split_games(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The marks of `carried` are stored: they are not listed again.
    fn split_games_carried(&mut self, _carried: &[(String, String)]) {}

    /// The saves `game` came with that the player is to be asked about: only when nothing is
    /// kept for it yet and the player has not declined before.
    #[cfg(not(target_arch = "wasm32"))]
    fn own_saves(&self, _game: &GameDescriptor) -> Option<OwnSaves> {
        None
    }

    /// Remembers that the player declined the saves `game` came with.
    fn decline_own_saves(&self, game: &GameDescriptor) {
        if let Some(state) = self.state() {
            state.decline_own_saves(&game.slug);
        }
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

/// What [`identities`] knows a game by: the name of its folder or file, so that moving the games
/// folder keeps it, or the whole path of a game used where it is.
fn identity_name(path: &Path, linked: bool) -> String {
    if linked {
        path.display().to_string()
    } else {
        path.file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }
}

/// The folder of the pictures recorded for zipped games, in that of the library's state.
const ZIP_ICONS_DIR: &str = "ZipIcons";

/// Where the games of a [`DiskLibrary`] are.
struct Sources {
    dirs: Vec<PathBuf>,
    legacy: Option<PathBuf>,
    links: Vec<LinkedGame>,
    /// The record of the pictures of zipped games, where the library keeps one.
    icons: Option<ZipIcons>,
}

impl Sources {
    /// The games there, as their folders and archives describe them.
    fn read(&self, names: crate::ArchiveNames<'_>) -> Vec<GameDescriptor> {
        let icons = self.icons.as_ref();
        let mut games = scan_dirs_keeping(&self.dirs, self.legacy.as_slice(), names, icons);
        if !self.links.is_empty() {
            games.extend(
                self.links
                    .iter()
                    .map(|linked| linked.describe(names, icons)),
            );
            games.sort_by_cached_key(|game| (game.title.to_lowercase(), game.source_path.clone()));
        }
        games
    }
}

/// Gives each game that can be played its identity ([`identities`]); `keep` writes down what
/// was decided, which only the thread that owns the library does.
fn tell_games_apart(
    identities: &Identities,
    games: &mut [GameDescriptor],
    links: &[LinkedGame],
    keep: bool,
) {
    let mut played: Vec<&mut GameDescriptor> = games
        .iter_mut()
        .filter(|game| !game.is_installable)
        .collect();
    played.sort_by(|a, b| a.source_path.cmp(&b.source_path));
    let entries: Vec<Entry> = played
        .iter()
        .map(|game| {
            let linked = links.iter().find(|link| link.path == game.source_path);
            Entry {
                name: identity_name(&game.source_path, linked.is_some()),
                base: linked.map_or_else(|| game.slug.clone(), |link| link.slug.clone()),
                title: game.title.clone(),
                dir: match linked {
                    Some(_) => None,
                    None => game.source_path.parent().map(Path::to_path_buf),
                },
            }
        })
        .collect();
    let names = if keep {
        identities.assign(&entries)
    } else {
        identities.preview(&entries)
    };
    for (game, identity) in played.into_iter().zip(names) {
        game.slug = identity;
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
    scan_dirs_reading(dirs, singles, crate::ArchiveNames::BUILTIN)
}

/// [`scan_dirs`] for a library whose registry reads the archive names `names`: the games whose
/// archives it reads are listed too ([`GameDescriptor::from_dir_reading`]).
pub fn scan_dirs_reading(
    dirs: &[PathBuf],
    singles: &[PathBuf],
    names: crate::ArchiveNames<'_>,
) -> Vec<GameDescriptor> {
    scan_dirs_keeping(dirs, singles, names, None)
}

/// [`scan_dirs_reading`] with the record of the pictures of zipped games.
fn scan_dirs_keeping(
    dirs: &[PathBuf],
    singles: &[PathBuf],
    names: crate::ArchiveNames<'_>,
    icons: Option<&ZipIcons>,
) -> Vec<GameDescriptor> {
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
            GameDescriptor::from_dir_reading(&source, names)
        } else if source.is_file() && is_zip_name(&source) {
            GameDescriptor::from_zip_keeping(&source, names, icons)
        } else {
            None
        };
        if let Some(game) = game {
            seen.push(canonical);
            games.push(game);
        }
    }
    drop_extracted_archives(&mut games);
    games.extend(unextracted_archives(dirs, &games));
    games.sort_by_cached_key(|game| (game.title.to_lowercase(), game.source_path.clone()));
    games
}

/// Whether `dirs` hold at least one game [`scan_dirs`] would list; stops at the first.
pub fn holds_a_game(dirs: &[PathBuf]) -> bool {
    dirs.iter()
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                GameDescriptor::from_dir(&path).is_some()
            } else if is_zip_name(&path) {
                // No picture is needed to know there is a game.
                GameDescriptor::from_zip_keeping(
                    &path,
                    crate::ArchiveNames::BUILTIN,
                    Some(&ZipIcons::none()),
                )
                .is_some()
            } else {
                GameDescriptor::from_unextracted_archive(&path).is_some()
            }
        })
}

/// Takes out of `games` each `.zip` game whose folder is next to it: after "Keep Archive" the
/// unpacked game and the archive it came from are one game, not two cards. The folder is the
/// one named like the archive, or the one with its slug (which a name with no Latin letters
/// takes from the game's title). When the folder is gone, the archive is listed again.
fn drop_extracted_archives(games: &mut Vec<GameDescriptor>) {
    let folders: Vec<(Option<&Path>, String, &str)> = games
        .iter()
        .filter(|game| !game.is_archive)
        .map(|game| {
            let name = game
                .source_path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            (game.source_path.parent(), name, game.slug.as_str())
        })
        .collect();
    let extracted = |game: &GameDescriptor| {
        let stem = game
            .source_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        folders.iter().any(|(parent, name, slug)| {
            *parent == game.source_path.parent()
                && (*name == stem || (game.slug != GENERIC_SLUG && *slug == game.slug))
        })
    };
    let hidden: Vec<bool> = games
        .iter()
        .map(|game| game.is_archive && extracted(game))
        .collect();
    let mut at = 0;
    games.retain(|_| {
        at += 1;
        !hidden[at - 1]
    });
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
                crate::patches::strip_archive_extension(&name)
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

/// What [`start_session`] starts a game from.
pub struct SessionSetup<'a> {
    /// The game's files; `None` starts the synthetic game.
    pub files: Option<Arc<dyn GameFiles>>,
    /// The sideloaded `Data` folder, if that is where the files are.
    pub data_dir: Option<&'a Path>,
    /// The font files shipped beside the `Data` folder.
    pub fonts: Vec<Vec<u8>>,
    /// Where the game's saves go; `None` keeps none.
    pub save_folder: Option<&'a Path>,
    /// Whether the game plays sound.
    pub with_audio: bool,
    /// Where the player leaves the game passphrase of a game its creator locked ([`refusal_message`]).
    pub key_file: Option<&'a Path>,
    /// Folders a SoundFont is looked for in besides the game's own.
    pub extra_soundfont_dirs: Vec<PathBuf>,
}

/// The engine for a game whose files are read as `setup` says, with the sound and the memory limit
/// of `platform`.
///
/// # Errors
///
/// The game is refused (locked, unreadable); the message is for the player.
pub fn start_session(
    setup: SessionSetup<'_>,
    platform: &dyn SessionPlatform,
) -> Result<Session, String> {
    let SessionSetup {
        files,
        data_dir,
        fonts,
        save_folder,
        with_audio,
        key_file,
        extra_soundfont_dirs,
    } = setup;
    let audio = platform.audio(AudioRequest {
        files: files.clone(),
        data_dir,
        extra_soundfont_dirs,
        with_audio,
    });
    let loaded = AssetLoader::load_from(files);
    if let Some(refusal) = loaded.refusal {
        return Err(refusal_message(refusal, key_file));
    }
    let fps = loaded.fps;
    let mut host = EngineHost::new(loaded);
    equip_host(&mut host, platform, audio.engine, save_folder);
    host.add_fonts_of_game_and_system(fonts);
    seed_random(&mut host);
    Ok(Session {
        saves: save_folder.map(Path::to_path_buf),
        host,
        fps,
        audio: audio.handle,
        soundfont: audio.soundfont,
    })
}

/// Gives `host` what the platform and the library decide: a clock, the texture budget, the sound,
/// and the folder of the saves.
fn equip_host(
    host: &mut EngineHost,
    platform: &dyn SessionPlatform,
    audio: Option<Box<dyn AudioEngine>>,
    save_folder: Option<&Path>,
) {
    host.set_clock(Rc::new(crate::InstantClock::new()));
    host.set_texture_budget(platform.texture_budget());
    host.set_system_language(platform.system_language());
    host.set_async_video(true);
    if let Some(engine) = audio {
        host.set_audio(engine);
    }
    if let Some(dir) = save_folder {
        let history =
            SaveHistory::of_saves_folder(dir).at_utc_offset(platform.utc_offset_seconds());
        host.set_game_folder(Rc::new(
            DiskGameFolder::with_data(dir, host.files.clone()).keeping_history(history),
        ));
    }
}

/// A new run rolls new numbers; tests keep the default seed.
fn seed_random(host: &mut EngineHost) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events
        .world
        .set_random(wolf_core::SeededRandom::new(seed));
}

/// What a player is told when `refusal` stops a game. A game passphrase can lift some refusals: it is left
/// in `key_file` (a file in the app's own folder).
pub fn refusal_message(refusal: crate::Refusal, key_file: Option<&Path>) -> String {
    match key_file {
        Some(file) if refusal.wants_key() => tr::messages_passphrase_file(refusal, file.display()),
        _ => refusal.to_string(),
    }
}

/// The library on the device's storage.
pub struct DiskLibrary {
    /// Where the library lives, asked each time it scans, imports, hides its files from the media
    /// scanner, removes a game or starts one ([`LibraryLocation`]).
    pub location: Box<dyn LibraryLocation>,
    /// Where the player leaves the game passphrase of a game its creator locked, for the message that asks for
    /// it.
    pub key_file: Option<PathBuf>,
    /// The legacy single `Data` folder, listed too when games are installed.
    pub legacy: Option<PathBuf>,
    /// Where the library keeps what is not the games (saves, details, settings); `None` for a
    /// library that keeps none of it. Each game's saves go to `<saves_dir>/<slug>`.
    pub paths: Option<LibraryPaths>,
    /// Whether the games play sound (off in tests: no output device).
    pub with_audio: bool,
    /// The container formats the games' files are read from.
    pub registry: Rc<ContainerRegistry>,
    /// What differs between the platforms in starting a game: its sound and its memory limit.
    pub platform: Rc<dyn SessionPlatform>,
    /// The patches laid over the games ([`LibraryPaths::patches_dir`]); `None` for a library
    /// that takes none.
    pub patches: Option<PatchStore>,
}

impl DiskLibrary {
    /// Where the saves of `game` live: `<saves_dir>/<slug>`.
    pub fn save_folder(&self, game: &GameDescriptor) -> Option<PathBuf> {
        Some(self.paths.as_ref()?.saves_dir.join(&game.slug))
    }

    /// Whether the game at `path` is one used where it is.
    pub fn is_linked(&self, path: &Path) -> bool {
        self.location
            .linked_games()
            .is_some_and(|links| links.list().iter().any(|game| game.path == path))
    }

    /// Adds the game at `path` (a folder, a `.zip`, `.7z`, `.rar` or `Data.wolf`) to the library
    /// where it is, without a copy, and gives the folder or file it is listed as.
    ///
    /// # Errors
    ///
    /// A message for the player: there is no game there, it is in the library already, or the
    /// library keeps no such list.
    pub fn link_game(&mut self, path: &Path) -> Result<PathBuf, String> {
        let links = self
            .location
            .linked_games()
            .ok_or_else(|| tr::messages_this_library_takes_no_games().to_owned())?;
        // A lone `Data.wolf` is the game of the folder it is in.
        let is_data_wolf = path.is_file()
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Data.wolf"));
        let path = match path.parent() {
            Some(parent) if is_data_wolf => parent,
            _ => path,
        };
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let names = crate::ArchiveNames::of(&self.registry);
        let game = describe_source(&path, names).ok_or_else(|| tr::messages_not_a_game(name))?;
        let listed = self.scan();
        let canonical = |path: &Path| std::fs::canonicalize(path).ok();
        let same = canonical(&path);
        if let Some(there) = listed
            .iter()
            .find(|there| there.source_path == path || canonical(&there.source_path) == same)
        {
            return Err(tr::messages_in_library(&there.title));
        }
        let mut taken: HashSet<String> = listed.iter().map(|game| game.slug.clone()).collect();
        if let Some(identities) = self.identities() {
            taken.extend(identities.taken_by_others(&identity_name(&path, true)));
        }
        let slug = std::iter::once(game.slug.clone())
            .chain((2..).map(|n| format!("{}-{n}", game.slug)))
            .find(|slug| !taken.contains(slug))
            .unwrap_or_else(|| game.slug.clone());
        links.add(LinkedGame {
            slug,
            title: game.title,
            path: path.clone(),
        })?;
        Ok(path)
    }

    /// What the games are read from, apart from the registry.
    fn sources(&self) -> Sources {
        Sources {
            dirs: self.location.game_dirs(),
            legacy: self.legacy.clone(),
            links: self
                .location
                .linked_games()
                .map(|links| links.list())
                .unwrap_or_default(),
            icons: self
                .paths
                .as_ref()
                .map(|paths| ZipIcons::new(paths.state_dir.join(ZIP_ICONS_DIR))),
        }
    }

    /// What [`GameLibrary::scan`] lists.
    fn listed(&self) -> Vec<GameDescriptor> {
        let sources = self.sources();
        let mut games = sources.read(crate::ArchiveNames::of(&self.registry));
        // Before the player's own titles are applied: the game's own tells it apart.
        if let Some(identities) = self.identities() {
            tell_games_apart(&identities, &mut games, &sources.links, true);
        }
        if let Some(store) = self.metadata_store() {
            store.apply_all(&mut games);
        }
        if let Some(state) = self.state() {
            state.apply(&mut games);
        }
        games
    }

    fn identities(&self) -> Option<Identities> {
        let paths = self.paths.as_ref()?;
        let mut data_dirs = vec![
            paths.saves_dir.clone(),
            paths.saves_backup_dir.clone(),
            paths.metadata_dir.clone(),
            paths.settings_dir.clone(),
            paths.controls_dir.clone(),
            paths.patches_dir.clone(),
        ];
        if let Some(store) = &self.patches
            && store.root() != paths.patches_dir
        {
            data_dirs.push(store.root().to_path_buf());
        }
        Some(Identities {
            state_dir: paths.state_dir.clone(),
            data_dirs,
        })
    }

    /// Whether others than `game` keep files under its identity: a `.zip` and its folder, or
    /// games that shared one name.
    fn shares_identity(&self, game: &GameDescriptor) -> bool {
        if self
            .identities()
            .is_some_and(|identities| identities.is_shared(&game.slug))
        {
            return true;
        }
        self.listed()
            .iter()
            .any(|other| other.slug == game.slug && other.source_path != game.source_path)
    }

    fn forget_identity(&self, game: &GameDescriptor, linked: bool) {
        if let Some(identities) = self.identities() {
            identities.removed(&identity_name(&game.source_path, linked));
        }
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
        Some(MetadataStore::new(
            self.paths.as_ref()?.metadata_dir.clone(),
        ))
    }

    /// `files`, the files of `game`, with the patches of the game that are on laid over them:
    /// `files` itself when there are none. Read when the game starts, so a change made later
    /// shows at the next start.
    fn patched(&self, game: &GameDescriptor, files: Arc<dyn GameFiles>) -> Arc<dyn GameFiles> {
        match &self.patches {
            Some(store) => store.with_patches(&game.slug, files),
            None => files,
        }
    }
}

impl DiskLibrary {
    /// Whether the player is still to be asked about saves `game` may have come with: none are
    /// kept for it, and none were declined.
    fn may_ask_own_saves(&self, game: &GameDescriptor) -> bool {
        let (Some(saves), Some(state)) = (self.saves(), self.state()) else {
            return false;
        };
        !saves.has_save_files(&game.slug) && !state.declined_own_saves().contains(&game.slug)
    }
}

impl GameLibrary for DiskLibrary {
    fn registry_seed(&self) -> Option<crate::RegistrySeed> {
        Some(self.registry.seed())
    }

    fn scan(&mut self) -> Vec<GameDescriptor> {
        self.listed()
    }

    fn remembered(&mut self) -> Option<Shelved> {
        self.remembered_list()
    }

    fn remember(&mut self, list: &Shelved) {
        self.remember_list(list);
    }

    fn update_known(&mut self, list: &mut Shelved) {
        self.update_list(list);
    }

    fn begin_check(&mut self) -> Option<CheckJob> {
        self.start_check()
    }

    fn finish_check(&mut self, checked: Checked) -> Shelved {
        self.finish_list(checked)
    }

    fn save_details(&mut self, game: &GameDescriptor, form: &DetailsForm) -> Result<(), String> {
        let store = self
            .metadata_store()
            .ok_or_else(|| tr::messages_details_fixed().to_owned())?;
        let edited = edited_metadata(&store.load(&game.slug), game, form);
        store
            .save(&game.slug, edited)
            .map_err(tr::messages_details_not_saved)
    }

    fn import_dir(&self) -> Option<PathBuf> {
        self.location.game_dirs().into_iter().next()
    }

    fn hide_from_media_scanner(&self) {
        // The root holding `Games` (and `Soundfonts`).
        hide_from_media_scanner(self.location.media_marker_root().as_deref());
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

    #[cfg(not(target_arch = "wasm32"))]
    fn own_saves(&self, game: &GameDescriptor) -> Option<OwnSaves> {
        if !self.may_ask_own_saves(game) {
            return None;
        }
        find_own_saves(game, crate::ArchiveNames::of(&self.registry))
    }

    fn split_games(&self) -> Vec<(String, String)> {
        self.identities()
            .map(|identities| identities.splits())
            .unwrap_or_default()
    }

    fn split_games_carried(&mut self, carried: &[(String, String)]) {
        if let Some(identities) = self.identities() {
            identities.splits_carried(carried);
        }
    }

    fn removal(&self, game: &GameDescriptor) -> Option<Result<RemoveJob, String>> {
        // A game used where it is is only forgotten: there is nothing to delete.
        if self.is_linked(&game.source_path) {
            return None;
        }
        if !self.holds(game) {
            return Some(Err(tr::messages_only_a_game_added_to().to_owned()));
        }
        let patches = self
            .patches
            .as_ref()
            .filter(|_| !self.shares_identity(game))
            .map(|store| store.root().to_path_buf());
        self.forget_identity(game, false);
        Some(Ok(RemoveJob::start(
            game.title.clone(),
            game.source_path.clone(),
            patches,
            game.slug.clone(),
        )))
    }

    fn remove(&mut self, game: &GameDescriptor) -> Result<(), String> {
        // Looked at first: a game used where it is is only taken off the list, wherever it lies.
        // Its files, its saves and its patches stay.
        if let Some(links) = self.location.linked_games()
            && links.forget(&game.source_path)?
        {
            self.forget_identity(game, true);
            return Ok(());
        }
        if !self.holds(game) {
            return Err(tr::messages_only_a_game_added_to().to_owned());
        }
        let shared = self.shares_identity(game);
        let removed = if game.source_path.is_dir() {
            std::fs::remove_dir_all(&game.source_path)
        } else {
            std::fs::remove_file(&game.source_path)
        };
        removed.map_err(|error| tr::messages_not_removed(&game.title, error))?;
        self.forget_identity(game, false);
        // The game's patches go with it; its saves stay.
        if let Some(store) = self.patches.as_ref().filter(|_| !shared) {
            store
                .remove_game(&game.slug)
                .map_err(|error| tr::messages_patches_not_removed(&game.title, error))?;
        }
        Ok(())
    }

    fn delete_archive_file(&mut self, path: &Path) -> Result<(), String> {
        if self.is_linked(path) {
            return Err(tr::messages_only_an_archive_copied_into().to_owned());
        }
        let is_archive = path.extension().is_some_and(|extension| {
            ["zip", "7z", "rar"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        if !is_archive || !path.is_file() || !self.holds_path(path) {
            return Err(tr::messages_only_a_zip_7z_or().to_owned());
        }
        std::fs::remove_file(path).map_err(tr::messages_archive_not_deleted)?;
        log::info!("Deleted original archive after import: {}", path.display());
        Ok(())
    }

    fn controls_cache(&self) -> Option<ControlsCache> {
        Some(ControlsCache::new(
            self.paths.as_ref()?.controls_dir.clone(),
        ))
    }

    fn scan_files(&self, game: &GameDescriptor) -> Option<Arc<dyn GameFiles>> {
        if game.is_archive {
            return open_zip_game(&game.source_path, &self.registry)
                .ok()
                .map(|zip| zip.files);
        }
        let found =
            locate_game_dir_reading(&game.source_path, crate::ArchiveNames::of(&self.registry))?;
        Some(crate::open_dir_files_with(&found.data_dir, &self.registry))
    }

    fn settings_file(&self, game: &GameDescriptor) -> Option<PathBuf> {
        let paths = self.paths.as_ref()?;
        Some(paths.settings_dir.join(format!("{}.ini", game.slug)))
    }

    fn patches(&self) -> Option<&PatchStore> {
        self.patches.as_ref()
    }

    fn state(&self) -> Option<LibraryState> {
        Some(LibraryState::new(self.paths.as_ref()?.state_dir.clone()))
    }

    fn saves(&self) -> Option<SaveStore> {
        let paths = self.paths.as_ref()?;
        Some(SaveStore::new(
            paths.saves_dir.clone(),
            paths.saves_backup_dir.clone(),
        ))
    }

    fn prepare_start(
        &mut self,
        game: &GameDescriptor,
        needs_scan_files: bool,
    ) -> Option<Result<StartJob, String>> {
        Some(Ok(self.begin_start(game, needs_scan_files)))
    }

    fn finish_start(
        &mut self,
        game: &GameDescriptor,
        prepared: PreparedStart,
    ) -> Result<(Session, Option<Arc<dyn GameFiles>>), String> {
        self.finish_prepared(game, prepared)
    }

    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String> {
        let save_folder = self.save_folder(game);
        let extra_soundfont_dirs = self.location.soundfont_dirs();
        if game.is_archive {
            // Served from the zip file: only its directory stays in memory.
            let ZipGame { files, fonts, .. } = open_zip_game(&game.source_path, &self.registry)
                .map_err(|error| error.to_string())?;
            let files = self.patched(game, files);
            return start_session(
                SessionSetup {
                    files: Some(files),
                    data_dir: None,
                    fonts,
                    save_folder: save_folder.as_deref(),
                    with_audio: self.with_audio,
                    key_file: self.key_file.as_deref(),
                    extra_soundfont_dirs,
                },
                self.platform.as_ref(),
            );
        }
        let names = crate::ArchiveNames::of(&self.registry);
        let found = locate_game_dir_reading(&game.source_path, names).ok_or_else(|| {
            crate::sideload::disk_refusal_reading(&game.source_path, names).map_or_else(
                || tr::messages_holds_no_game(game.source_path.display()),
                |refusal| refusal.to_string(),
            )
        })?;
        let fonts = found
            .game_dirs
            .first()
            .map(|dir| font_files_in(dir))
            .unwrap_or_default();
        let files = crate::open_dir_files_with(&found.data_dir, &self.registry);
        start_session(
            SessionSetup {
                files: Some(self.patched(game, files)),
                data_dir: Some(&found.data_dir),
                fonts,
                save_folder: save_folder.as_deref(),
                with_audio: self.with_audio,
                key_file: self.key_file.as_deref(),
                extra_soundfont_dirs,
            },
            self.platform.as_ref(),
        )
    }
}
