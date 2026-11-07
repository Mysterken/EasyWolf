// crates/wolf-android/src/importer.rs
//! An import running on a worker thread, so that the render loop never waits for the picker's
//! files: [`ImportJob`] copies what the player picked into the library folder with
//! [`wolf_host::import`], and shows how far it is. A folder, a `.zip`, `.7z` or `.rar` and a `Data.wolf` all end as
//! a game folder in the library: what the game needs is copied, or inflated out of the archive,
//! once, and the game is read from disk from then on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use wolf_host::import::{ImportError, ImportOptions, Progress, import_game};
use wolf_host::sideload::{ArchiveKind, GameDescriptor};
use wolf_host::{ImportedPatch, PatchError, PatchStore, display_name_for};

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
mod tests {
    use super::*;
    use crate::library::scan_dirs;
    use crate::picker::fake::FakePicker;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};
    use wolf_host::sideload::test_support::zip;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-importer-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn game_dat() -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap()
    }

    fn folder(name: &str) -> Picked {
        Picked {
            kind: PickedKind::Folder,
            uri: "tree".into(),
            name: name.into(),
        }
    }

    fn game_files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("Fixture Game/Data/BasicData/Game.dat".into(), game_dat()),
            ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Fixture Game/Game.exe".into(), b"MZ".to_vec()),
        ]
    }

    fn wait(job: &mut ImportJob) -> Result<PathBuf, ImportError> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(outcome) = job.finished() {
                return outcome;
            }
            assert!(Instant::now() < until, "the import never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_folder_pick_is_a_game_named_for_the_folder() {
        let temp = TempDir::new();
        assert_eq!(
            plan_for(&folder("Fixture Game"), &temp.0),
            Ok(Plan::Game("fixture-game".into()))
        );
    }

    #[test]
    fn a_zip_pick_is_a_game_folder_named_for_the_zip() {
        let temp = TempDir::new();
        let zip = Picked {
            kind: PickedKind::File,
            uri: "doc".into(),
            name: "My Game.ZIP".into(),
        };
        assert_eq!(plan_for(&zip, &temp.0), Ok(Plan::Game("my-game".into())));
    }

    #[test]
    fn a_7z_or_rar_pick_is_a_game_folder_named_for_the_archive() {
        let temp = TempDir::new();
        for (name, slug) in [
            ("My Game.7z", "my-game"),
            ("My Game.7Z", "my-game"),
            ("My Game.rar", "my-game"),
            ("My Game.RaR", "my-game"),
            // Only the last extension goes: it is the archive's.
            ("Game v1.2.7z", "game-v1-2"),
        ] {
            assert_eq!(
                plan_for(&zip_pick(name), &temp.0),
                Ok(Plan::Game(slug.into())),
                "{name}"
            );
        }
        // An archive with no name of its own is "game", made unique.
        assert_eq!(
            plan_for(&zip_pick("日本語.7z"), &temp.0),
            Ok(Plan::Game("game".into()))
        );
    }

    #[test]
    fn a_pick_names_the_archive_formats_it_takes() {
        let temp = TempDir::new();
        let why = plan_for(&zip_pick_of(PickedKind::Rejected), &temp.0).unwrap_err();
        for text in [".zip", ".7z", ".rar", "Data.wolf"] {
            assert!(why.contains(text), "{why}");
        }
        let why = patch_name_for(&zip_pick_of(PickedKind::Rejected)).unwrap_err();
        for text in [".zip", ".7z", ".rar"] {
            assert!(why.contains(text), "{why}");
        }
        let why = patch_name_for(&zip_pick("Data.wolf")).unwrap_err();
        assert!(
            why.contains(".zip") && why.contains(".7z") && why.contains(".rar"),
            "{why}"
        );
    }

    fn zip_pick_of(kind: PickedKind) -> Picked {
        Picked {
            kind,
            uri: String::new(),
            name: String::new(),
        }
    }

    #[test]
    fn a_7z_or_rar_pick_is_a_patch() {
        for (name, shown) in [
            ("English Patch.7z", "English Patch"),
            ("English Patch.RAR", "English Patch"),
        ] {
            assert_eq!(patch_name_for(&zip_pick(name)), Ok(shown.into()), "{name}");
        }
    }

    #[test]
    fn archives_are_unpacked_by_one_worker_and_the_rest_by_several() {
        assert_eq!(workers_for(&zip_pick("a.7z")), 1);
        assert_eq!(workers_for(&zip_pick("a.RAR")), 1);
        assert_eq!(workers_for(&zip_pick("a.zip")), IMPORT_WORKERS);
        assert_eq!(workers_for(&folder("Game")), IMPORT_WORKERS);
        assert_eq!(workers_for(&zip_pick("Data.wolf")), IMPORT_WORKERS);
    }

    /// The shipped game of `zipped_game`, as the files an archiver is given.
    fn game_files_to_pack() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("Fixture Game/Data/BasicData/Game.dat", game_dat()),
            ("Fixture Game/Data/MapData/a.mps", b"map".to_vec()),
            ("Fixture Game/Data/MapData/b.mps", b"map b".repeat(2000)),
            ("Fixture Game/icon.png", ICON.to_vec()),
            ("Fixture Game/Game.exe", b"MZ".to_vec()),
            ("Fixture Game/readme.txt", b"read me".to_vec()),
        ]
    }

    #[test]
    fn a_picked_7z_or_rar_is_unpacked_to_a_game_folder_the_catalog_lists_with_its_icon() {
        use wolf_host::archive_fixtures::{rar5, sevenz};
        let files = game_files_to_pack();
        for (name, bytes) in [
            ("Fixture Game.7z", sevenz(&files, true)),
            ("Fixture Game.rar", rar5(&files, true)),
            ("Fixture Game.7z", sevenz(&files, false)),
            ("Fixture Game.rar", rar5(&files, false)),
        ] {
            let temp = TempDir::new();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering_zip(zip_pick(name), &bytes)
            });
            let picked = zip_pick(name);
            let plan = plan_for(&picked, &temp.0).unwrap();
            let mut job = ImportJob::start(picker.clone(), picked, temp.0.clone(), plan);
            let target = wait(&mut job).unwrap_or_else(|error| panic!("{name}: {error}"));

            assert_eq!(target, temp.0.join("fixture-game"), "{name}");
            assert_eq!(
                std::fs::read(target.join("Data/MapData/b.mps")).unwrap(),
                b"map b".repeat(2000),
                "{name}"
            );
            assert!(!target.join("readme.txt").exists(), "{name}");
            assert_eq!(
                picker.opened.load(Ordering::Relaxed),
                1,
                "{name}: the document is opened once for the whole import"
            );
            let progress = job.progress();
            assert_eq!(
                (progress.files_done, progress.files_total),
                (3, 3),
                "{name}"
            );
            let games = scan_dirs(std::slice::from_ref(&temp.0), &[]);
            assert_eq!(games.len(), 1, "{name}");
            assert_eq!(games[0].icon.as_deref(), Some(ICON), "{name}");
        }
    }

    #[test]
    fn a_7z_or_rar_put_in_the_folder_by_hand_counts_as_added() {
        use wolf_host::archive_fixtures::sevenz;
        let files = game_files_to_pack();
        for hand_made in ["fixture-game.7z", "fixture-game.rar"] {
            let temp = TempDir::new();
            std::fs::write(temp.0.join(hand_made), b"archive").unwrap();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering_zip(zip_pick("Fixture Game.7z"), &sevenz(&files, true))
            });
            let picked = zip_pick("Fixture Game.7z");
            let plan = plan_for(&picked, &temp.0).unwrap();
            let error =
                wait(&mut ImportJob::start(picker, picked, temp.0.clone(), plan)).unwrap_err();
            assert_eq!(
                error,
                ImportError::AlreadyAdded("fixture-game".into()),
                "{hand_made}"
            );
            assert_eq!(
                std::fs::read_dir(&temp.0).unwrap().count(),
                1,
                "{hand_made}"
            );
        }
        // And the names that are "game" count them too.
        let temp = TempDir::new();
        std::fs::write(temp.0.join("game.7z"), b"a").unwrap();
        std::fs::write(temp.0.join("game-2.rar"), b"a").unwrap();
        assert_eq!(
            plan_for(&zip_pick("日本語.rar"), &temp.0),
            Ok(Plan::Game("game-3".into()))
        );
    }

    #[test]
    fn a_picked_7z_or_rar_patch_is_copied_into_the_patch_store() {
        use wolf_host::archive_fixtures::{rar5, sevenz};
        let files = [
            ("Data/MapData/マップ.mps", b"map".to_vec()),
            ("Data/Pictures/a.png", b"png".repeat(3000)),
            ("readme.txt", b"hi".to_vec()),
        ];
        for (name, bytes) in [
            ("Jp Fix.7z", sevenz(&files, true)),
            ("Jp Fix.rar", rar5(&files, true)),
        ] {
            let temp = TempDir::new();
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering_zip(zip_pick(name), &bytes)
            });
            let mut job = PatchJob::start(
                picker.clone(),
                zip_pick(name),
                patch_store(&temp),
                "game".into(),
                "Jp Fix".into(),
            );
            let done = wait_patch(&mut job).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(done.files, 2, "{name}");
            assert_eq!(
                std::fs::read(temp.0.join("Patches/game/jp-fix/MapData/マップ.mps")).unwrap(),
                b"map",
                "{name}"
            );
            assert_eq!(picker.opened.load(Ordering::Relaxed), 1, "{name}");
        }
    }

    fn zip_pick(name: &str) -> Picked {
        Picked {
            kind: PickedKind::File,
            uri: "doc".into(),
            name: name.into(),
        }
    }

    const ICON: &[u8] = b"\x89PNG icon as shipped";

    /// A shipped game as an archive: stored and deflated entries, and clutter around it.
    fn zipped_game() -> Vec<u8> {
        let dat = game_dat();
        zip(&[
            (b"Fixture Game/Data/BasicData/Game.dat", &dat, true),
            (b"Fixture Game/Data/MapData/a.mps", b"map", false),
            (b"Fixture Game/icon.png", ICON, true),
            (b"Fixture Game/Game.exe", b"MZ", true),
            (b"Fixture Game/readme.txt", b"read me", false),
        ])
    }

    #[test]
    fn a_picked_zip_is_unpacked_to_a_game_folder_the_catalog_lists_with_its_icon() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick("Fixture Game.zip"), &zipped_game())
        });
        let picked = zip_pick("Fixture Game.zip");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let mut job = ImportJob::start(picker.clone(), picked, temp.0.clone(), plan);
        let target = wait(&mut job).unwrap();

        assert_eq!(target, temp.0.join("fixture-game"));
        assert!(target.is_dir(), "a folder, not a copy of the archive");
        let mut names: Vec<String> = std::fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["fixture-game"], "no .zip file next to it");
        assert_eq!(
            std::fs::read(target.join("Data/MapData/a.mps")).unwrap(),
            b"map"
        );
        assert!(!target.join("readme.txt").exists());
        assert!(!target.join("Game.exe").exists());
        assert_eq!(
            picker.opened.load(Ordering::Relaxed),
            1,
            "the document is opened once for the whole import"
        );
        let progress = job.progress();
        assert_eq!((progress.files_done, progress.files_total), (2, 2));
        assert_eq!(progress.bytes_done, progress.bytes_total);

        let games = scan_dirs(std::slice::from_ref(&temp.0), &[]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].slug, "fixture-game");
        assert!(!games[0].is_archive);
        assert_eq!(games[0].source_path, target);
        assert_eq!(games[0].icon.as_deref(), Some(ICON));
    }

    #[test]
    fn a_second_pick_of_the_same_zip_is_already_added() {
        let temp = TempDir::new();
        let pick = |temp: &TempDir| {
            let picker = Arc::new(FakePicker {
                free: Some(u64::MAX),
                ..FakePicker::answering_zip(zip_pick("Fixture Game.zip"), &zipped_game())
            });
            let picked = zip_pick("Fixture Game.zip");
            let plan = plan_for(&picked, &temp.0).unwrap();
            wait(&mut ImportJob::start(picker, picked, temp.0.clone(), plan))
        };
        pick(&temp).unwrap();
        let error = pick(&temp).unwrap_err();
        assert_eq!(error, ImportError::AlreadyAdded("fixture-game".into()));
        assert_eq!(
            error.to_string(),
            "\"fixture-game\" is already added. Remove it first."
        );
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 1);
    }

    #[test]
    fn a_zip_put_in_the_folder_by_hand_counts_as_added() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("fixture-game.zip"), zipped_game()).unwrap();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick("Fixture Game.zip"), &zipped_game())
        });
        let picked = zip_pick("Fixture Game.zip");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let error = wait(&mut ImportJob::start(picker, picked, temp.0.clone(), plan)).unwrap_err();
        assert_eq!(error, ImportError::AlreadyAdded("fixture-game".into()));
        assert_eq!(
            std::fs::read_dir(&temp.0).unwrap().count(),
            1,
            "nothing was added"
        );
    }

    #[test]
    fn a_zip_with_no_game_is_an_error_and_leaves_nothing() {
        let temp = TempDir::new();
        let archive = zip(&[(b"notes/readme.txt", b"hi", true)]);
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick("notes.zip"), &archive)
        });
        let picked = zip_pick("notes.zip");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let error = wait(&mut ImportJob::start(picker, picked, temp.0.clone(), plan)).unwrap_err();
        assert_eq!(error, ImportError::NoGame);
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
    }

    #[test]
    fn a_bare_data_wolf_and_unnamed_folders_get_a_unique_slug() {
        let temp = TempDir::new();
        let wolf = Picked {
            kind: PickedKind::File,
            uri: "doc".into(),
            name: "Data.wolf".into(),
        };
        assert_eq!(plan_for(&wolf, &temp.0), Ok(Plan::Game("game".into())));
        std::fs::create_dir(temp.0.join("game")).unwrap();
        assert_eq!(plan_for(&wolf, &temp.0), Ok(Plan::Game("game-2".into())));
        std::fs::write(temp.0.join("game-2.zip"), b"z").unwrap();
        assert_eq!(
            plan_for(&folder("日本語のゲーム"), &temp.0),
            Ok(Plan::Game("game-3".into()))
        );
        // A named game that is there already is not renamed: it is refused when imported.
        std::fs::create_dir(temp.0.join("fixture-game")).unwrap();
        assert_eq!(
            plan_for(&folder("Fixture Game"), &temp.0),
            Ok(Plan::Game("fixture-game".into()))
        );
    }

    #[test]
    fn a_pick_that_is_no_game_container_says_so() {
        let temp = TempDir::new();
        for (kind, text) in [
            (PickedKind::Rejected, ".zip"),
            (PickedKind::Error, "could not be opened"),
        ] {
            let picked = Picked {
                kind,
                uri: String::new(),
                name: String::new(),
            };
            let why = plan_for(&picked, &temp.0).unwrap_err();
            assert!(why.contains(text), "{why}");
        }
    }

    #[test]
    fn a_job_copies_the_game_on_its_own_thread_and_reports_progress() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            files: game_files(),
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let picked = folder("Fixture Game");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let mut job = ImportJob::start(picker, picked, temp.0.clone(), plan);
        assert_eq!(job.name(), "Fixture Game");
        let target = wait(&mut job).unwrap();
        assert_eq!(target, temp.0.join("fixture-game"));
        assert!(target.join("Data/MapData/a.mps").is_file());
        assert!(!target.join("Game.exe").exists());
        let progress = job.progress();
        assert_eq!((progress.files_done, progress.files_total), (2, 2));
        assert_eq!(progress.bytes_done, progress.bytes_total);
        // The outcome is given once.
        assert!(job.finished().is_none());
    }

    #[test]
    fn a_job_that_is_cancelled_leaves_nothing() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            files: game_files(),
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let picked = folder("Fixture Game");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let mut job = ImportJob::start(picker, picked, temp.0.clone(), plan);
        job.cancel();
        // The copy may have ended before the flag was seen; it never leaves a half game.
        match wait(&mut job) {
            Err(ImportError::Cancelled) => {
                assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
            }
            Ok(target) => assert!(target.join("Data/BasicData/Game.dat").is_file()),
            Err(other) => panic!("{other}"),
        }
        assert!(!temp.0.join(".importing-fixture-game").exists());
    }

    #[test]
    fn a_job_with_too_little_room_ends_with_the_error() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            files: game_files(),
            free: Some(3),
            ..FakePicker::default()
        });
        let picked = folder("Fixture Game");
        let plan = plan_for(&picked, &temp.0).unwrap();
        let mut job = ImportJob::start(picker, picked, temp.0.clone(), plan);
        let error = wait(&mut job).unwrap_err();
        assert!(matches!(error, ImportError::NoSpace { free: 3, .. }));
    }

    fn patch_store(temp: &TempDir) -> PatchStore {
        PatchStore::new(temp.0.join("Patches"))
    }

    fn wait_patch(job: &mut PatchJob) -> Result<ImportedPatch, PatchError> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(outcome) = job.finished() {
                return outcome;
            }
            assert!(Instant::now() < until, "the import never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn patch_files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("Fix/Data/MapData/a.mps".into(), b"patched".to_vec()),
            ("Fix/Data/SE/b.ogg".into(), b"sound".to_vec()),
            ("Fix/Game.exe".into(), b"MZ".to_vec()),
        ]
    }

    #[test]
    fn a_folder_or_a_zip_pick_is_a_patch_and_a_wolf_file_is_not() {
        assert_eq!(
            patch_name_for(&folder("English Patch")),
            Ok("English Patch".into())
        );
        assert_eq!(
            patch_name_for(&zip_pick("English Patch.ZIP")),
            Ok("English Patch".into())
        );
        let why = patch_name_for(&zip_pick("Data.wolf")).unwrap_err();
        assert!(why.contains(".wolf"), "{why}");
        for (kind, text) in [
            (PickedKind::Rejected, "folder or a .zip"),
            (PickedKind::Error, "could not be opened"),
            (PickedKind::Cancelled, "Nothing"),
        ] {
            let picked = Picked {
                kind,
                uri: String::new(),
                name: String::new(),
            };
            let why = patch_name_for(&picked).unwrap_err();
            assert!(why.contains(text), "{why}");
        }
    }

    #[test]
    fn a_job_copies_a_picked_folder_as_a_patch_and_reports_progress() {
        let temp = TempDir::new();
        let store = patch_store(&temp);
        let picker = Arc::new(FakePicker {
            files: patch_files(),
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let mut job = PatchJob::start(
            picker,
            folder("Fix"),
            store.clone(),
            "game".into(),
            "Fix".into(),
        );
        assert_eq!(job.name(), "Fix");
        let done = wait_patch(&mut job).unwrap();
        assert_eq!(
            (done.entry.id.as_str(), done.files, done.ignored_outside),
            ("fix", 2, 1)
        );
        assert_eq!(
            std::fs::read(temp.0.join("Patches/game/fix/MapData/a.mps")).unwrap(),
            b"patched"
        );
        let progress = job.progress();
        assert_eq!((progress.files_done, progress.files_total), (2, 2));
        assert!(job.finished().is_none(), "the outcome is given once");
        assert_eq!(store.list("game").len(), 1);
    }

    #[test]
    fn a_picked_zip_with_shift_jis_names_is_a_patch() {
        // `Data/MapData/マップ.mps` in Shift-JIS, without the UTF-8 flag.
        let name: &[u8] = b"Data/MapData/\x83}\x83b\x83v.mps";
        let archive = wolf_host::sideload::test_support::zip_files(&[
            wolf_host::sideload::test_support::ZipFile::new(name, b"sjis map", true),
            wolf_host::sideload::test_support::ZipFile::new(b"readme.txt", b"hi", true),
        ]);
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick("Jp Fix.zip"), &archive)
        });
        let mut job = PatchJob::start(
            picker.clone(),
            zip_pick("Jp Fix.zip"),
            patch_store(&temp),
            "game".into(),
            "Jp Fix".into(),
        );
        let done = wait_patch(&mut job).unwrap();
        assert_eq!(done.files, 1);
        assert_eq!(
            std::fs::read(temp.0.join("Patches/game/jp-fix/MapData/マップ.mps")).unwrap(),
            b"sjis map"
        );
        assert_eq!(picker.opened.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_zip_slip_zip_is_refused_and_leaves_nothing() {
        let archive = zip(&[
            (b"Data/MapData/a.mps", b"a", true),
            (b"Data/../../evil.txt", b"evil", true),
        ]);
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick("Slip.zip"), &archive)
        });
        let mut job = PatchJob::start(
            picker,
            zip_pick("Slip.zip"),
            patch_store(&temp),
            "game".into(),
            "Slip".into(),
        );
        let error = wait_patch(&mut job).unwrap_err();
        assert!(matches!(error, PatchError::UnsafeName(_)), "{error}");
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
    }

    #[test]
    fn a_pick_with_no_data_file_is_refused_and_leaves_nothing() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            files: vec![("Notes/readme.txt".into(), b"hi".to_vec())],
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let mut job = PatchJob::start(
            picker,
            folder("Notes"),
            patch_store(&temp),
            "game".into(),
            "Notes".into(),
        );
        let error = wait_patch(&mut job).unwrap_err();
        assert!(matches!(error, PatchError::NotAPatch { .. }));
        assert!(
            error.to_string().contains("does not look like a patch"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
    }

    #[test]
    fn a_cancelled_job_leaves_no_folder_and_no_entry() {
        let temp = TempDir::new();
        let store = patch_store(&temp);
        let picker = Arc::new(FakePicker {
            files: patch_files(),
            free: Some(u64::MAX),
            ..FakePicker::default()
        });
        let mut job = PatchJob::start(
            picker,
            folder("Fix"),
            store.clone(),
            "game".into(),
            "Fix".into(),
        );
        job.cancel();
        // The copy may have ended before the flag was seen; it never leaves half a patch.
        match wait_patch(&mut job) {
            Err(PatchError::Cancelled) => {
                assert!(store.list("game").is_empty());
                let left: Vec<_> = std::fs::read_dir(temp.0.join("Patches/game"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .collect();
                assert!(left.is_empty(), "{left:?}");
            }
            Ok(done) => assert_eq!(store.list("game")[0].id, done.entry.id),
            Err(other) => panic!("{other}"),
        }
    }

    #[test]
    fn a_patch_job_with_too_little_room_ends_with_the_error() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            files: patch_files(),
            free: Some(3),
            ..FakePicker::default()
        });
        let mut job = PatchJob::start(
            picker,
            folder("Fix"),
            patch_store(&temp),
            "game".into(),
            "Fix".into(),
        );
        assert!(matches!(
            wait_patch(&mut job).unwrap_err(),
            PatchError::NoSpace { free: 3, .. }
        ));
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 0);
    }

    // ----- removing a game -----

    /// A game folder of `files` nested files, `bytes` each, and a patch folder for its slug.
    fn game_to_remove(temp: &TempDir) -> (PathBuf, PathBuf) {
        let game = temp.0.join("Games/Fixture Game");
        for (at, name) in [
            "Game.exe",
            "Data/BasicData/Game.dat",
            "Data/MapData/a.mps",
            "Data/MapData/b.mps",
        ]
        .into_iter()
        .enumerate()
        {
            let file = game.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, vec![7u8; 10 * (at + 1)]).unwrap();
        }
        std::fs::create_dir_all(game.join("Data/Empty")).unwrap();
        let patches = temp.0.join("Patches");
        std::fs::create_dir_all(patches.join("fixture-game/english")).unwrap();
        std::fs::write(patches.join("fixture-game/english/a.mps"), b"p").unwrap();
        std::fs::write(patches.join("fixture-game/patches.ini"), b"x").unwrap();
        (game, patches)
    }

    fn wait_removed(job: &mut RemoveJob) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(outcome) = job.finished() {
                return outcome;
            }
            assert!(Instant::now() < until, "the removal never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_removal_deletes_the_game_and_its_patches_and_counts_what_it_deleted() {
        let temp = TempDir::new();
        let (game, patches) = game_to_remove(&temp);
        let mut job = RemoveJob::start(
            "Fixture Game".to_owned(),
            game.clone(),
            Some(patches.clone()),
            "fixture-game".to_owned(),
        );
        assert_eq!(job.name(), "Fixture Game");
        assert_eq!(wait_removed(&mut job), Ok(()));
        assert!(!game.exists(), "the game and its empty folders are gone");
        assert!(!patches.join("fixture-game").exists(), "and its patches");
        assert!(temp.0.join("Games").exists(), "the library folder stays");
        // Four files of 10, 20, 30 and 40 bytes were counted and deleted.
        assert_eq!(
            job.progress(),
            Progress {
                files_done: 4,
                files_total: 4,
                bytes_done: 100,
                bytes_total: 100,
            }
        );
        assert_eq!(job.finished(), None, "asked again, nothing");
    }

    #[test]
    fn a_zip_game_is_removed_as_one_file_and_other_games_patches_stay() {
        let temp = TempDir::new();
        let zip_game = temp.0.join("Games/Zipped.zip");
        std::fs::create_dir_all(zip_game.parent().unwrap()).unwrap();
        std::fs::write(&zip_game, vec![1u8; 64]).unwrap();
        let patches = temp.0.join("Patches");
        std::fs::create_dir_all(patches.join("other-game")).unwrap();
        let mut job = RemoveJob::start(
            "Zipped".to_owned(),
            zip_game.clone(),
            Some(patches.clone()),
            "zipped".to_owned(),
        );
        assert_eq!(wait_removed(&mut job), Ok(()));
        assert!(!zip_game.exists());
        assert!(patches.join("other-game").exists());
        assert_eq!(job.progress().files_total, 1);
        assert_eq!(job.progress().bytes_done, 64);
    }

    #[test]
    fn a_game_already_gone_is_removed_without_complaint_and_a_library_without_patches_works() {
        let temp = TempDir::new();
        let mut job = RemoveJob::start(
            "Gone".to_owned(),
            temp.0.join("Games/Gone"),
            None,
            "gone".to_owned(),
        );
        assert_eq!(wait_removed(&mut job), Ok(()));
        assert_eq!(job.progress(), Progress::default());
    }

    #[cfg(unix)]
    #[test]
    fn a_removal_that_cannot_delete_says_which_game_and_why() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new();
        let (game, _) = game_to_remove(&temp);
        let locked = game.join("Data/MapData");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // A superuser deletes through the lock: then there is nothing to see.
        if std::fs::File::create(locked.join("probe")).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let mut job = RemoveJob::start(
            "Fixture Game".to_owned(),
            game,
            None,
            "fixture-game".to_owned(),
        );
        let outcome = wait_removed(&mut job);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let why = outcome.unwrap_err();
        assert!(
            why.starts_with("Fixture Game could not be removed"),
            "{why}"
        );
    }
}
