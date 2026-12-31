//! Starting a game without making the screen wait: [`StartJob`] does what is slow in
//! [`DiskLibrary::start`](super::DiskLibrary) on a worker thread of its own (the font scan, the
//! archive indexes, the decoding of `Game.dat`, the databases, the map and its images, the window
//! skin, the fonts and the shadows), and [`PreparedStart`], what it hands over, is finished into a
//! [`Session`] on the thread that plays.
//!
//! The engine and the container registry are `Rc`- and `RefCell`-based and stay on the thread
//! that plays: the worker opens its own copy of the files to read from, and hands over plain data (the decoded game,
//! [`EnginePrep`], and for a `.zip` the opened directory, for a folder the tables of its `.wolf`
//! archives). The playing thread mounts the files again over those (a folder, the archive files
//! opened once more), which reads no asset and no archive table a second time.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use wolf_text::tr;

use super::{DiskLibrary, Session, equip_host, font_files_in, refusal_message, seed_random};
use crate::containers::{ArchiveNames, RegistrySeed};
use crate::files::DirLayers;
use crate::own_saves::{OwnSaves, find_own_saves};
use crate::sideload::{GameDescriptor, locate_game_dir_reading};
use crate::zip_files::{ZipFiles, layer_zip, open_zip_parts};
use crate::{AssetLoader, EngineHost, EnginePrep, GameFiles, LoadedGame, PatchStore};

/// What the worker needs to know to prepare a start; plain data, so that it can move to the worker.
pub(super) struct StartRequest {
    /// The title of the game, for the messages.
    pub title: String,
    /// The slug of the game, which names its patches.
    pub slug: String,
    /// The game's folder or archive file.
    pub source_path: PathBuf,
    /// Whether `source_path` is a `.zip` file.
    pub is_archive: bool,
    /// How the worker builds its container registry.
    pub registry: RegistrySeed,
    /// Where the patches of the games are, if the library takes any.
    pub patches: Option<PatchStore>,
    /// The file that tells the player where to leave a game passphrase.
    pub key_file: Option<PathBuf>,
    /// Whether the caller wants the game's files back for a scan of its controls.
    pub needs_scan_files: bool,
    /// The game, when the saves it came with are still to be looked for.
    pub own_saves_of: Option<GameDescriptor>,
}

/// Where the files of a prepared game are read from, to open them again on the playing thread.
enum StartSource {
    /// A folder: the `Data` folder of the game, with the tables of its archives read.
    Dir(DirLayers),
    /// The opened directory of a `.zip` file.
    Zip(ZipFiles),
}

/// A game read on a worker thread and waiting to be put together on the thread that plays
/// ([`GameLibrary::finish_start`](super::GameLibrary::finish_start)). It is plain data, `Send`.
pub struct PreparedStart {
    source: StartSource,
    loaded: LoadedGame<()>,
    prep: EnginePrep,
    needs_scan_files: bool,
    own_saves: Option<OwnSaves>,
}

impl PreparedStart {
    /// The saves the game came with, when it is to ask about them before it starts.
    pub fn take_own_saves(&mut self) -> Option<OwnSaves> {
        self.own_saves.take()
    }

    /// Ticks per second the prepared game runs at.
    pub fn fps(&self) -> u32 {
        self.loaded.fps
    }
}

/// Where a [`StartJob`] stands.
enum Worker {
    /// The worker runs, or ended and waits to be joined.
    Running(JoinHandle<Result<PreparedStart, String>>),
    /// The worker could not be spawned; the message waits to be handed over.
    Failed(String),
    /// The outcome was handed over.
    Done,
}

/// A game being read on a worker thread of its own, so that the render loop never waits on the
/// disk, the archives or the decoders; the screen shows that it is starting. It cannot be
/// cancelled: a game that is read is dropped when nobody asks for it.
pub struct StartJob {
    title: String,
    worker: Worker,
}

impl StartJob {
    /// Starts reading the game `request` names. When the thread cannot be spawned, the job ends
    /// at once with that error.
    pub(super) fn start(request: StartRequest) -> Self {
        let title = request.title.clone();
        let spawned = std::thread::Builder::new()
            .name("game-start".to_owned())
            .spawn(move || prepare(request));
        let worker = match spawned {
            Ok(handle) => Worker::Running(handle),
            Err(error) => Worker::Failed(tr::messages_the_game_could_not_start(&error)),
        };
        Self { title, worker }
    }

    /// A job that has ended already, with `message` as its error.
    #[cfg(test)]
    pub(super) fn failed(title: &str, message: &str) -> Self {
        Self {
            title: title.to_owned(),
            worker: Worker::Failed(message.to_owned()),
        }
    }

    /// The title of the game being started.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The outcome, once the worker has ended; `None` while it runs. Asked again after that it
    /// gives `None`. The error is a message for the player.
    pub fn finished(&mut self) -> Option<Result<PreparedStart, String>> {
        if let Worker::Running(handle) = &self.worker
            && !handle.is_finished()
        {
            return None;
        }
        self.take_outcome()
    }

    /// Waits for the worker to end and gives its outcome; for tests and callers with nothing to
    /// draw meanwhile. Gives `None` when the outcome was taken already.
    pub fn wait(&mut self) -> Option<Result<PreparedStart, String>> {
        self.take_outcome()
    }

    /// Takes the outcome, joining the worker if it runs.
    fn take_outcome(&mut self) -> Option<Result<PreparedStart, String>> {
        match std::mem::replace(&mut self.worker, Worker::Done) {
            Worker::Running(handle) => Some(
                handle
                    .join()
                    .unwrap_or_else(|_| Err(tr::messages_the_game_stopped_while_it().to_owned())),
            ),
            Worker::Failed(message) => Some(Err(message)),
            Worker::Done => None,
        }
    }
}

/// The error for a folder that holds no game.
fn no_game(source_path: &std::path::Path, names: ArchiveNames<'_>) -> String {
    crate::sideload::disk_refusal_reading(source_path, names).map_or_else(
        || tr::messages_holds_no_game(source_path.display()),
        |refusal| refusal.to_string(),
    )
}

/// Reads everything slow of the game `request` names; runs on the worker.
fn prepare(request: StartRequest) -> Result<PreparedStart, String> {
    // The host's fonts are indexed once per process: do it here, off the playing thread.
    #[cfg(not(target_arch = "wasm32"))]
    let _ = crate::FontLibrary::system();
    let registry = request.registry.registry();
    // Looked for here: it reads the game's archive, which is not for the thread that draws.
    let own_saves = request
        .own_saves_of
        .as_ref()
        .and_then(|game| find_own_saves(game, ArchiveNames::of(&registry)));
    let (source, files, fonts) = if request.is_archive {
        let (zip, fonts) = open_zip_parts(&request.source_path, ArchiveNames::of(&registry))
            .map_err(|error| error.to_string())?;
        let files = layer_zip(zip.clone(), &registry);
        (StartSource::Zip(zip), files, fonts)
    } else {
        let names = ArchiveNames::of(&registry);
        let found = locate_game_dir_reading(&request.source_path, names)
            .ok_or_else(|| no_game(&request.source_path, names))?;
        let fonts = found
            .game_dirs
            .first()
            .map(|dir| font_files_in(dir))
            .unwrap_or_default();
        // The tables of the archives are read here, once; the playing thread mounts them.
        let layers = DirLayers::open(&found.data_dir, &registry);
        let files = layers.files(&registry);
        (StartSource::Dir(layers), files, fonts)
    };
    let files = patched_with(request.patches.as_ref(), &request.slug, files);
    let loaded = AssetLoader::load_from(Some(files));
    if let Some(refusal) = loaded.refusal {
        return Err(refusal_message(refusal, request.key_file.as_deref()));
    }
    // The fonts are matched to the families the game names once, with all they come from.
    let prep = EnginePrep::new_with_fonts(&loaded, fonts);
    // The files stay with the worker; the playing thread opens its own.
    let (loaded, _files) = loaded.detach_files();
    log::debug!("{}: prepared", request.title);
    Ok(PreparedStart {
        source,
        loaded,
        prep,
        needs_scan_files: request.needs_scan_files,
        own_saves,
    })
}

/// `files` with the patches of `slug` laid over them, if the library has a patch store.
fn patched_with(
    store: Option<&PatchStore>,
    slug: &str,
    files: Arc<dyn GameFiles>,
) -> Arc<dyn GameFiles> {
    match store {
        Some(store) => store.with_patches(slug, files),
        None => files,
    }
}

impl DiskLibrary {
    /// Starts reading `game` on a worker thread ([`GameLibrary::prepare_start`](super::GameLibrary::prepare_start)),
    /// with the providers and resolvers of the library's registry ([`ContainerRegistry::seed`](crate::ContainerRegistry::seed)).
    pub(super) fn begin_start(&self, game: &GameDescriptor, needs_scan_files: bool) -> StartJob {
        let registry = self.registry.seed();
        StartJob::start(StartRequest {
            title: game.title.clone(),
            slug: game.slug.clone(),
            source_path: game.source_path.clone(),
            is_archive: game.is_archive,
            registry,
            patches: self.patches.clone(),
            key_file: self.key_file.clone(),
            needs_scan_files,
            own_saves_of: self.may_ask_own_saves(game).then(|| game.clone()),
        })
    }

    /// Puts the game `prepared` together on this thread ([`GameLibrary::finish_start`](super::GameLibrary::finish_start)).
    pub(super) fn finish_prepared(
        &self,
        game: &GameDescriptor,
        prepared: PreparedStart,
    ) -> Result<(Session, Option<Arc<dyn GameFiles>>), String> {
        let PreparedStart {
            source,
            loaded,
            prep,
            needs_scan_files,
            own_saves: _,
        } = prepared;
        let (files, data_dir) = match source {
            StartSource::Zip(zip) => (layer_zip(zip, &self.registry), None),
            StartSource::Dir(layers) => (
                layers.files(&self.registry),
                Some(layers.data_dir().to_path_buf()),
            ),
        };
        let scan_files = needs_scan_files.then(|| Arc::clone(&files));
        let files = self.patched(game, files);
        let loaded = loaded.attach_files(Some(Arc::clone(&files)));
        let fps = loaded.fps;
        let audio = self.platform.audio(super::AudioRequest {
            files: Some(files),
            data_dir: data_dir.as_deref(),
            extra_soundfont_dirs: self.location.soundfont_dirs(),
            with_audio: self.with_audio,
        });
        let mut host = EngineHost::from_prepared(loaded, prep);
        let save_folder = self.save_folder(game);
        equip_host(
            &mut host,
            self.platform.as_ref(),
            audio.engine,
            save_folder.as_deref(),
        );
        seed_random(&mut host);
        Ok((
            Session {
                saves: save_folder,
                host,
                fps,
                audio: audio.handle,
                soundfont: audio.soundfont,
            },
            scan_files,
        ))
    }
}
