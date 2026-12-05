//! An import running on a worker thread, so that the render loop never waits for the picker's
//! files: [`ImportJob`] copies what the player picked into the library folder with
//! [`crate::import`], and shows how far it is. A folder, a `.zip`, `.7z` or `.rar` and a `Data.wolf` all end as
//! a game folder in the library: what the game needs is copied, or inflated out of the archive,
//! once, and the game is read from disk from then on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::containers::{ArchiveNames, RegistrySeed};
use crate::import::{
    ImportError, ImportOptions, Progress, import_game_reading, import_game_replacing_reading,
};
use crate::sideload::{
    ArchiveKind, GameDescriptor, GameFingerprint, probe_disk_identity, probe_game_identity,
    probe_zip_identity,
};
use crate::{ImportedPatch, PatchError, PatchStore, display_name_for};

use crate::picker::{Picked, PickedKind, Picker};

/// How many files an import copies at once. The provider answers each open with a delay of its
/// own (about 25 ms), so a game of thousands of files is bound by latency, not by the disk, and
/// more workers than one help. Measured on the phone.
pub const IMPORT_WORKERS: usize = 4;

/// What the player is shown for a pick that has no name.
const UNNAMED: &str = "game";

/// Where an import goes and what it is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// A game put file by file into the folder `slug`.
    Game(String),
}

/// The extensions of the archives that can be picked as a game or a patch, in the order the
/// player is told them.
const ARCHIVE_EXTENSIONS: [&str; 3] = ["zip", "7z", "rar"];

/// Whether `picked` is a file named like a `.zip`, `.7z` or `.rar` archive (any case).
fn is_archive_pick(picked: &Picked) -> bool {
    picked.kind == PickedKind::File && ArchiveKind::from_name(&picked.name).is_some()
}

/// How many files of `picked` are copied at once: one for a `.7z` or `.rar`, whose files share
/// solid streams that are decoded forward once and so gain nothing from readers that would each
/// ask for a different place; the usual number otherwise (a `.zip` is read by position).
pub fn workers_for(picked: &Picked) -> usize {
    match ArchiveKind::from_name(&picked.name) {
        Some(ArchiveKind::SevenZ | ArchiveKind::Rar) if picked.kind == PickedKind::File => 1,
        _ => IMPORT_WORKERS,
    }
}

/// Whether an archive of the game `slug` was put in `dest_root` by hand. The archive being
/// unpacked (`exclude`) is no such archive: a `my-game.7z` or `my-game.zip` lying in the library
/// is unpacked into `my-game` without being refused for its own sake.
fn archive_by_hand(dest_root: &Path, slug: &str, exclude: Option<&Path>) -> bool {
    let exclude = exclude.map(|path| std::fs::canonicalize(path).unwrap_or_else(|_| path.into()));
    ARCHIVE_EXTENSIONS.iter().any(|extension| {
        let archive = dest_root.join(format!("{slug}.{extension}"));
        archive.exists()
            && exclude.as_ref().is_none_or(|excluded| {
                std::fs::canonicalize(&archive).unwrap_or(archive) != *excluded
            })
    })
}

/// The slug a pick is named by (the one of the library for its name): `game` for a name with no
/// Latin letters or digits, and for a `Data.wolf`.
fn name_slug(picked: &Picked) -> String {
    let name = Path::new(&picked.name);
    match picked.kind {
        PickedKind::Folder => GameDescriptor::slug_for(name, false, None),
        PickedKind::File if is_archive_pick(picked) => GameDescriptor::slug_for(name, true, None),
        _ => UNNAMED.to_owned(),
    }
}

/// What `picked` becomes below `dest_root`, or why it cannot: a folder, a `.zip`, `.7z` or `.rar`
/// archive, or a `Data.wolf` is a game folder named for the pick (the slug of the library). A name with no Latin letters or
/// digits gives the slug `game`, which is made unique instead of refused, as every such game would
/// otherwise be "already added". (The worker names such a game after the title in its `Game.dat`
/// when it has one: see [`Placement`].)
///
/// # Errors
///
/// The pick is not a folder or a file the player chose.
pub fn plan_for(picked: &Picked, dest_root: &Path) -> Result<Plan, String> {
    match picked.kind {
        PickedKind::Folder | PickedKind::File => {
            Ok(Plan::Game(unique_if_unnamed(name_slug(picked), dest_root)))
        }
        PickedKind::Rejected => {
            Err("Pick a .zip / .7z / .rar file or a Data.wolf file.".to_owned())
        }
        PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
        PickedKind::Cancelled => Err("Nothing was picked.".to_owned()),
    }
}

fn unique_if_unnamed(slug: String, dest_root: &Path) -> String {
    if slug != UNNAMED {
        return slug;
    }
    unique_slug(UNNAMED, dest_root, None)
}

/// `base`, else `base-2`, `base-3`...: the first name no folder or hand-placed archive of
/// `dest_root` holds (but `exclude`, the archive being unpacked).
fn unique_slug(base: &str, dest_root: &Path, exclude: Option<&Path>) -> String {
    let taken =
        |slug: &str| dest_root.join(slug).exists() || archive_by_hand(dest_root, slug, exclude);
    (1..)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|slug| !taken(slug))
        .unwrap_or_else(|| base.to_owned())
}

/// A game already in the library, as far as an import needs to know it to tell whether the game
/// being added is that one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingGame {
    /// The slug the game's saves and patches are kept under.
    pub slug: String,
    /// The title the library shows.
    pub title: String,
    /// The folder or `.zip` file of the game.
    pub source_path: PathBuf,
    /// Whether it is a `.zip` file.
    pub is_archive: bool,
    /// Whether it is a `.7z` or `.rar` file that was not unpacked yet.
    pub is_installable: bool,
}

impl ExistingGame {
    /// The game `game` of a library scan.
    pub fn from_descriptor(game: &GameDescriptor) -> Self {
        Self {
            slug: game.slug.clone(),
            title: game.title.clone(),
            source_path: game.source_path.clone(),
            is_archive: game.is_archive,
            is_installable: game.is_installable,
        }
    }

    /// What the game is, as the question shows it: `ZIP` or `Folder`.
    fn label(&self) -> &'static str {
        if self.is_archive { "ZIP" } else { "Folder" }
    }

    /// The fingerprint of the game, read from its files; `None` for a game not unpacked or one that
    /// cannot be read.
    fn fingerprint(&self) -> Option<GameFingerprint> {
        if self.is_installable {
            None
        } else if self.is_archive {
            probe_zip_identity(&self.source_path)
        } else {
            probe_disk_identity(&self.source_path)
        }
    }
}

/// How alike a game being added is to one of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateKind {
    /// The same build: the same data, whatever the archive is called.
    Exact,
    /// The same title (or the same name) with other data: a newer or an older version.
    SameTitle,
}

/// The game of the library a game being added is a copy or another version of: what the player
/// is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateMatch {
    /// How alike they are.
    pub kind: DuplicateKind,
    /// The title of the game being added, else the name of the pick.
    pub incoming_title: String,
    /// The title of the game in the library.
    pub existing_title: String,
    /// The slug of the game in the library: its saves and patches stay with it.
    pub existing_slug: String,
    /// `Folder` or `ZIP`.
    pub existing_label: &'static str,
    /// Whether the game in the library may be replaced: a folder (or a `.zip`) kept in the
    /// folder games are added to.
    pub can_replace: bool,
}

/// What the player answered a [`DuplicateMatch`] with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DuplicateChoice {
    /// Not asked yet: a duplicate stops the import with [`ImportError::Duplicate`].
    #[default]
    Ask,
    /// Keep both: the game is added under a name of its own (`slug-2`).
    KeepBoth,
    /// Replace the game of this slug with the one being added; its saves, patches, favorite
    /// mark and details stay, as they are kept apart from the game's folder.
    Replace(String),
}

/// The game of `existing` that `incoming` (the fingerprint of the game being added, `candidate`
/// the slug it would be named) is a copy or another version of. The same data wins over the same
/// title or name.
pub fn classify_duplicate<'a>(
    incoming: Option<&GameFingerprint>,
    candidate: &str,
    existing: &'a [(ExistingGame, Option<GameFingerprint>)],
) -> Option<(DuplicateKind, &'a ExistingGame)> {
    if let Some(incoming) = incoming
        && let Some((game, _)) = existing.iter().find(|(_, print)| {
            print.as_ref().is_some_and(|print| {
                print.content_hash == incoming.content_hash
                    && print.core_bytes == incoming.core_bytes
            })
        })
    {
        return Some((DuplicateKind::Exact, game));
    }
    existing
        .iter()
        .find(|(game, print)| {
            game.slug == candidate
                || incoming.is_some_and(|incoming| {
                    !incoming.title_slug.is_empty()
                        && print
                            .as_ref()
                            .is_some_and(|print| print.title_slug == incoming.title_slug)
                })
        })
        .map(|(game, _)| (DuplicateKind::SameTitle, game))
}

/// Where an import is placed and what it is compared with: the parts of a plan that the pick's
/// name alone cannot tell.
#[derive(Debug, Clone, Default)]
pub struct Placement {
    /// The archive being unpacked when it lies in the library already (`install_game`,
    /// `extract_game`): it is not a copy of the game it holds.
    pub source_archive: Option<PathBuf>,
    /// Name the game's folder this, whatever the pick is called: an extraction keeps the slug of
    /// its `.zip`, so that the saves and patches follow. No duplicate is looked for then.
    pub target_slug_override: Option<String>,
    /// The games of the library, to tell whether the one being added is among them; empty looks
    /// for none.
    pub existing: Vec<ExistingGame>,
    /// What the player decided when asked.
    pub choice: DuplicateChoice,
    /// The registry the game is read with, as a seed (the copy runs on a thread of its own):
    /// the archives it reads are found and copied ([`crate::import::import_game_reading`]).
    /// `None` reads the built-in ones.
    pub registry: Option<RegistrySeed>,
}

/// What the worker found to do with a pick.
enum Target {
    /// A folder `slug` that is not there yet.
    New(String),
    /// The folder `name` that is there and is replaced.
    Replace(String),
}

/// Decides the folder `picked` goes to, or that the player is to be asked first.
fn decide_target(
    source: &dyn crate::import::GameSource,
    picked: &Picked,
    dest_root: &Path,
    planned: &str,
    placement: &Placement,
) -> Result<Target, ImportError> {
    if let Some(slug) = &placement.target_slug_override {
        return Ok(Target::New(slug.clone()));
    }
    if let DuplicateChoice::Replace(slug) = &placement.choice {
        let existing = placement.existing.iter().find(|game| game.slug == *slug);
        let folder = existing
            .filter(|game| !game.is_archive)
            .and_then(|game| game.source_path.file_name())
            .map_or_else(|| slug.clone(), |name| name.to_string_lossy().into_owned());
        return Ok(Target::Replace(folder));
    }
    let generic = name_slug(picked) == UNNAMED;
    let checking = !placement.existing.is_empty() && placement.choice == DuplicateChoice::Ask;
    let probe = (generic || checking)
        .then(|| probe_game_identity(source))
        .flatten();
    // A name that says nothing is replaced by the title of the game, if it has one.
    let candidate = match &probe {
        Some(print) if generic && !print.title_slug.is_empty() => print.title_slug.clone(),
        _ => planned.to_owned(),
    };
    if checking {
        let existing: Vec<(ExistingGame, Option<GameFingerprint>)> = placement
            .existing
            .iter()
            .filter(|game| placement.source_archive.as_deref() != Some(game.source_path.as_path()))
            .map(|game| {
                (
                    game.clone(),
                    probe.is_some().then(|| game.fingerprint()).flatten(),
                )
            })
            .collect();
        if let Some((kind, game)) = classify_duplicate(probe.as_ref(), &candidate, &existing) {
            let incoming_title = probe
                .as_ref()
                .map(|print| print.raw_title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| crate::display_name_for(&picked.name));
            return Err(ImportError::Duplicate(Box::new(DuplicateMatch {
                kind,
                incoming_title,
                existing_title: game.title.clone(),
                existing_slug: game.slug.clone(),
                existing_label: game.label(),
                can_replace: !game.is_installable && game.source_path.parent() == Some(dest_root),
            })));
        }
    }
    let exclude = placement.source_archive.as_deref();
    Ok(Target::New(
        if generic || placement.choice == DuplicateChoice::KeepBoth {
            unique_slug(&candidate, dest_root, exclude)
        } else {
            candidate
        },
    ))
}

/// What the worker and the screen share.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) progress: Mutex<Progress>,
    pub(crate) cancel: AtomicBool,
}

/// An import in progress.
pub struct ImportJob {
    name: String,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<PathBuf, ImportError>>>,
}

impl ImportJob {
    /// Starts copying `picked` into `dest_root` on a thread of its own.
    pub fn start(picker: Arc<dyn Picker>, picked: Picked, dest_root: PathBuf, plan: Plan) -> Self {
        Self::start_placed(picker, picked, dest_root, plan, Placement::default())
    }

    /// [`ImportJob::start`] with a [`Placement`]: the archive that is being unpacked in place,
    /// the name to keep, and the games to tell a duplicate from.
    pub fn start_placed(
        picker: Arc<dyn Picker>,
        picked: Picked,
        dest_root: PathBuf,
        plan: Plan,
        placement: Placement,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let name = if picked.name.is_empty() {
            UNNAMED.to_owned()
        } else {
            picked.name.clone()
        };
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                run(&*picker, &picked, &dest_root, &plan, &placement, &shared)
            })
        };
        Self {
            name,
            shared,
            worker: Some(worker),
        }
    }

    /// The name the player picked it by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns how far the import is.
    pub fn progress(&self) -> Progress {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the copy to stop; it deletes what it wrote and ends with
    /// [`ImportError::Cancelled`].
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }

    /// The outcome, once the worker has ended; `None` while it runs. Asked again after that it
    /// gives `None`.
    pub fn finished(&mut self) -> Option<Result<PathBuf, ImportError>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let outcome = self.worker.take()?.join();
        Some(outcome.unwrap_or_else(|_| {
            Err(ImportError::Failed(
                "the import stopped unexpectedly".to_owned(),
            ))
        }))
    }
}

/// What the player is told for a pick that cannot be a patch.
const NOT_A_PATCH_PICK: &str = "Pick a patch folder or a .zip / .7z / .rar file.";

/// The name `picked` shows as, when it is a patch: a folder, or a `.zip`, `.7z` or `.rar` file. A
/// `Data.wolf` or any other file cannot be one (a patch is loose files).
///
/// # Errors
///
/// The pick is no folder or archive the player chose; the message is for the player.
pub fn patch_name_for(picked: &Picked) -> Result<String, String> {
    match picked.kind {
        PickedKind::Folder => Ok(display_name_for(&picked.name)),
        PickedKind::File if is_archive_pick(picked) => Ok(display_name_for(&picked.name)),
        PickedKind::File => Err(
            "A .wolf file cannot be a patch. Pick a patch folder or a .zip / .7z / .rar file."
                .to_owned(),
        ),
        PickedKind::Rejected => Err(NOT_A_PATCH_PICK.to_owned()),
        PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
        PickedKind::Cancelled => Err("Nothing was picked.".to_owned()),
    }
}

/// A patch being copied into the store, on a thread of its own: the same worker as an
/// [`ImportJob`], with the patch store's rules ([`PatchStore::import`]).
pub struct PatchJob {
    name: String,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<ImportedPatch, PatchError>>>,
}

impl PatchJob {
    /// Starts copying `picked` as a patch of game `slug`, shown as `name`.
    pub fn start(
        picker: Arc<dyn Picker>,
        picked: Picked,
        store: PatchStore,
        slug: String,
        name: String,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let shown = name.clone();
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let source = picker.open_source(&picked).map_err(PatchError::Failed)?;
                let free_bytes = |dir: &Path| picker.free_bytes(dir);
                let options = ImportOptions {
                    workers: workers_for(&picked),
                    cancel: &shared.cancel,
                    free_bytes: &free_bytes,
                };
                let progress = |now: Progress| {
                    *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = now;
                };
                store.import(&*source, &slug, &name, &options, &progress)
            })
        };
        Self {
            name: shown,
            shared,
            worker: Some(worker),
        }
    }

    /// The name the patch is shown by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns how far the import is.
    pub fn progress(&self) -> Progress {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the copy to stop; it deletes what it wrote and ends with [`PatchError::Cancelled`].
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }

    /// The outcome, once the worker has ended; `None` while it runs. Asked again after that it
    /// gives `None`.
    pub fn finished(&mut self) -> Option<Result<ImportedPatch, PatchError>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let outcome = self.worker.take()?.join();
        Some(outcome.unwrap_or_else(|_| {
            Err(PatchError::Failed(
                "the import stopped unexpectedly".to_owned(),
            ))
        }))
    }
}

/// A game being deleted from the library on a worker thread of its own, so that the render loop
/// never waits on a folder of thousands of files; it shows how far it is. Unlike an import it
/// cannot be cancelled: a half-deleted game is no game.
pub struct RemoveJob {
    name: String,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl RemoveJob {
    /// Starts deleting `source_path` (a game folder, or a `.zip` file) of the game called `title`,
    /// then its patches: the folder of `slug` in the patch store at `patches_dir`, when there is
    /// one. The game's saves are not touched.
    pub fn start(
        title: String,
        source_path: PathBuf,
        patches_dir: Option<PathBuf>,
        slug: String,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let name = title.clone();
        let worker = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("wolf-remove".to_owned())
                .spawn(move || remove_game_files(&title, &source_path, patches_dir, &slug, &shared))
                .ok()
        };
        Self {
            name,
            shared,
            worker,
        }
    }

    /// The title of the game being removed.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How many files and bytes were found and how many are deleted.
    pub fn progress(&self) -> Progress {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The outcome, once the worker has ended; `None` while it runs. Asked again after that it
    /// gives `None`. The error is a message for the player.
    pub fn finished(&mut self) -> Option<Result<(), String>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let outcome = self.worker.take()?.join();
        Some(outcome.unwrap_or_else(|_| Err("The removal stopped unexpectedly.".to_owned())))
    }
}

/// What [`survey`] finds: the files with their sizes, and the folders.
type Survey = (Vec<(PathBuf, u64)>, Vec<PathBuf>);

/// The files (with their sizes) and folders under `root`, `root` itself last in neither list: a
/// folder is listed before the folders in it, so the reverse order empties them from the bottom.
/// A link is a file of its own and is not followed. A `root` that is not there lists nothing.
fn survey(root: &Path) -> std::io::Result<Survey> {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
            dirs.push(path);
        } else {
            files.push((path, meta.len()));
        }
    }
    Ok((files, dirs))
}

fn remove_game_files(
    title: &str,
    source_path: &Path,
    patches_dir: Option<PathBuf>,
    slug: &str,
    shared: &Shared,
) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{title} could not be removed: {error}");
    let publish = |now: Progress| {
        *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = now;
    };
    let (files, dirs) = survey(source_path).map_err(failed)?;
    let mut progress = Progress {
        files_done: 0,
        files_total: files.len(),
        bytes_done: 0,
        bytes_total: files.iter().map(|(_, size)| size).sum(),
    };
    publish(progress);
    for (file, size) in files {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(error));
            }
            _ => {}
        }
        progress.files_done += 1;
        progress.bytes_done += size;
        publish(progress);
    }
    // The folders, the deepest first, then the game's own.
    for dir in dirs.iter().rev() {
        match std::fs::remove_dir(dir) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(error));
            }
            _ => {}
        }
    }
    // The game's patches go with it; its saves stay.
    if let Some(root) = patches_dir {
        PatchStore::new(root).remove_game(slug).map_err(|error| {
            format!("{title} was removed, but its patches could not be: {error}")
        })?;
    }
    Ok(())
}

fn run(
    picker: &dyn Picker,
    picked: &Picked,
    dest_root: &Path,
    plan: &Plan,
    placement: &Placement,
    shared: &Shared,
) -> Result<PathBuf, ImportError> {
    let source = picker.open_source(picked).map_err(ImportError::Failed)?;
    let free_bytes = |dir: &Path| picker.free_bytes(dir);
    let options = ImportOptions {
        workers: workers_for(picked),
        cancel: &shared.cancel,
        free_bytes: &free_bytes,
    };
    let progress = |now: Progress| {
        *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = now;
    };
    let registry = placement.registry.as_ref().map(RegistrySeed::registry);
    let names = registry
        .as_ref()
        .map_or(ArchiveNames::BUILTIN, ArchiveNames::of);
    let Plan::Game(planned) = plan;
    match decide_target(&*source, picked, dest_root, planned, placement)? {
        Target::New(slug) => {
            // A game put in the folder as an archive by hand is a game of this name already
            // (unless that archive is the one being unpacked).
            if archive_by_hand(dest_root, &slug, placement.source_archive.as_deref()) {
                return Err(ImportError::AlreadyAdded(slug));
            }
            import_game_reading(&*source, dest_root, &slug, &options, names, &progress)
        }
        Target::Replace(folder) => {
            import_game_replacing_reading(&*source, dest_root, &folder, &options, names, &progress)
        }
    }
}

#[cfg(test)]
mod tests;
