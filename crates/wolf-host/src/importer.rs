//! An import running on a worker thread, so that the render loop never waits for the picker's
//! files: [`ImportJob`] copies what the player picked into the library folder with
//! [`crate::import`], and shows how far it is. A folder, a `.zip`, `.7z` or `.rar` and a `Data.wolf` all end as
//! a game folder in the library: what the game needs is copied, or inflated out of the archive,
//! once, and the game is read from disk from then on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::import::{ImportError, ImportOptions, Progress, import_game};
use crate::sideload::{ArchiveKind, GameDescriptor};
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

/// Whether an archive of the game `slug` was put in `dest_root` by hand.
fn archive_by_hand(dest_root: &Path, slug: &str) -> bool {
    ARCHIVE_EXTENSIONS
        .iter()
        .any(|extension| dest_root.join(format!("{slug}.{extension}")).exists())
}

/// What `picked` becomes below `dest_root`, or why it cannot: a folder, a `.zip`, `.7z` or `.rar`
/// archive, or a `Data.wolf` is a game folder named for the pick (the slug of the library). A name with no Latin letters or
/// digits gives the slug `game`, which is made unique instead of refused, as every such game would
/// otherwise be "already added".
///
/// # Errors
///
/// The pick is not a folder or a file the player chose.
pub fn plan_for(picked: &Picked, dest_root: &Path) -> Result<Plan, String> {
    let name = Path::new(&picked.name);
    match picked.kind {
        PickedKind::Folder => Ok(Plan::Game(unique_if_unnamed(
            GameDescriptor::slug_for(name, false, None),
            dest_root,
        ))),
        PickedKind::File if is_archive_pick(picked) => Ok(Plan::Game(unique_if_unnamed(
            GameDescriptor::slug_for(name, true, None),
            dest_root,
        ))),
        // A `Data.wolf` says nothing of its game: it is "game", then "game-2"...
        PickedKind::File => Ok(Plan::Game(unique_if_unnamed("game".to_owned(), dest_root))),
        PickedKind::Rejected => {
            Err("Pick a .zip / .7z / .rar file or a Data.wolf file.".to_owned())
        }
        PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
        PickedKind::Cancelled => Err("Nothing was picked.".to_owned()),
    }
}

fn unique_if_unnamed(slug: String, dest_root: &Path) -> String {
    if slug != "game" {
        return slug;
    }
    // An archive put in the folder by hand is a game of that name too.
    let taken = |slug: &str| dest_root.join(slug).exists() || archive_by_hand(dest_root, slug);
    (1..)
        .map(|n| {
            if n == 1 {
                "game".to_owned()
            } else {
                format!("game-{n}")
            }
        })
        .find(|slug| !taken(slug))
        .unwrap_or(slug)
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
        let shared = Arc::new(Shared::default());
        let name = if picked.name.is_empty() {
            UNNAMED.to_owned()
        } else {
            picked.name.clone()
        };
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || run(&*picker, &picked, &dest_root, &plan, &shared))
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
    let Plan::Game(slug) = plan;
    // A game put in the folder as an archive by hand is a game of this name already.
    if archive_by_hand(dest_root, slug) {
        return Err(ImportError::AlreadyAdded(slug.clone()));
    }
    import_game(&*source, dest_root, slug, &options, &progress)
}

#[cfg(test)]
mod tests;
