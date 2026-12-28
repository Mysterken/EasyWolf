//! The work of the Saves screen, on threads of their own so that the render loop never waits for a
//! picker's files or a provider's document: reading what the player picked to count the saves in
//! it ([`SavesPlanJob`]), restoring them ([`SavesImportJob`], [`SaveStore::import`]) and writing
//! them out ([`SavesExportJob`], [`SaveStore::export`]). Each follows the shape of the patch job
//! ([`crate::importer::PatchJob`]): a name for the progress dialog, a progress to draw, a cancel,
//! and the outcome once the thread has ended.

use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;

use crate::game_source::GameSource;
use crate::import::{ImportOptions, Progress};
use crate::saves::{ExportInfo, ExportedSaves, ImportedSaves, SaveError, SaveStore, plan_import};

use crate::importer::{IMPORT_WORKERS, Shared};
use crate::picker::{Picked, PickedKind, Picker};

/// What the player is told for a pick that cannot be saves.
const NOT_SAVES_PICK: &str = "Pick the folder or the .zip file that holds the saves.";

/// "1 file", "3 files".
#[must_use]
pub fn files_text(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

/// The name suggested for an export of game `slug` made on the day `compact_date` (`YYYYMMDD`):
/// `<slug>-saves-YYYYMMDD.zip`.
pub fn export_file_name(slug: &str, compact_date: &str) -> String {
    format!("{slug}-saves-{compact_date}.zip")
}

/// The name `picked` shows as, when it can be a set of saves: a folder, or a `.zip` file.
///
/// # Errors
///
/// The pick is no folder or `.zip` the player chose; the message is for the player.
pub fn saves_pick_name(picked: &Picked) -> Result<String, String> {
    let name = if picked.name.is_empty() {
        "the pick".to_owned()
    } else {
        picked.name.clone()
    };
    match picked.kind {
        PickedKind::Folder => Ok(name),
        PickedKind::File if picked.name.to_ascii_lowercase().ends_with(".zip") => Ok(name),
        PickedKind::File | PickedKind::Rejected => Err(NOT_SAVES_PICK.to_owned()),
        PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
        PickedKind::Cancelled => Err("Nothing was picked.".to_owned()),
    }
}

/// A piece of work on a thread of its own.
struct Task<T> {
    name: String,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<T, SaveError>>>,
}

impl<T: Send + 'static> Task<T> {
    fn spawn(
        name: String,
        run: impl FnOnce(&Shared) -> Result<T, SaveError> + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || run(&shared))
        };
        Self {
            name,
            shared,
            worker: Some(worker),
        }
    }

    fn progress(&self) -> Progress {
        *self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }

    fn finished(&mut self) -> Option<Result<T, SaveError>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let outcome = self.worker.take()?.join();
        Some(
            outcome
                .unwrap_or_else(|_| Err(SaveError::Failed("it stopped unexpectedly".to_owned()))),
        )
    }
}

macro_rules! task_methods {
    ($job:ty, $outcome:ty) => {
        impl $job {
            /// What the progress dialog calls the job.
            pub fn name(&self) -> &str {
                &self.0.name
            }

            /// Returns how far the work is.
            pub fn progress(&self) -> Progress {
                self.0.progress()
            }

            /// Asks the work to stop; it ends with [`SaveError::Cancelled`].
            pub fn cancel(&self) {
                self.0.cancel();
            }

            /// The outcome, once the thread has ended; `None` while it runs. Asked again after
            /// that it gives `None`.
            pub fn finished(&mut self) -> Option<Result<$outcome, SaveError>> {
                self.0.finished()
            }
        }
    };
}

/// Reading what was picked, to say how many files of saves are in it before anything is
/// replaced. Nothing is written.
pub struct SavesPlanJob(Task<usize>);

impl SavesPlanJob {
    /// Starts reading `picked`, shown as `name`.
    pub fn start(picker: Arc<dyn Picker>, picked: Picked, name: String) -> Self {
        Self(Task::spawn(name, move |_| {
            let source = picker.open_source(&picked).map_err(SaveError::Failed)?;
            let (_, plan) = plan_import(&*source)?;
            Ok(plan.copies.len())
        }))
    }
}

task_methods!(SavesPlanJob, usize);

/// Where [`SavesImportJob`] reads the saves.
enum Origin {
    Pick(Picked),
    Source(Box<dyn GameSource + Send>),
}

/// Restoring the saves of a pick into a game's save folder.
pub struct SavesImportJob(Task<ImportedSaves>);

impl SavesImportJob {
    /// Starts restoring `picked`, shown as `name`, into the saves of game `slug`.
    pub fn start(
        picker: Arc<dyn Picker>,
        picked: Picked,
        store: SaveStore,
        slug: String,
        name: String,
    ) -> Self {
        Self::restore(picker, Origin::Pick(picked), store, slug, name)
    }

    /// Starts restoring what `source` holds, shown as `name`, into the saves of game `slug`.
    pub fn start_from(
        picker: Arc<dyn Picker>,
        source: Box<dyn GameSource + Send>,
        store: SaveStore,
        slug: String,
        name: String,
    ) -> Self {
        Self::restore(picker, Origin::Source(source), store, slug, name)
    }

    fn restore(
        picker: Arc<dyn Picker>,
        origin: Origin,
        store: SaveStore,
        slug: String,
        name: String,
    ) -> Self {
        Self(Task::spawn(name, move |shared| {
            let source: Box<dyn GameSource + '_> = match origin {
                Origin::Pick(picked) => picker.open_source(&picked).map_err(SaveError::Failed)?,
                Origin::Source(source) => source,
            };
            let free_bytes = |dir: &Path| picker.free_bytes(dir);
            let options = ImportOptions {
                workers: IMPORT_WORKERS,
                cancel: &shared.cancel,
                free_bytes: &free_bytes,
            };
            let progress = |now: Progress| {
                *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = now;
            };
            store.import(&*source, &slug, &options, &progress)
        }))
    }
}

task_methods!(SavesImportJob, ImportedSaves);

/// What an export says of itself, owned so that it can go to a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDetails {
    /// The game's folder name.
    pub slug: String,
    /// The game's title.
    pub title: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The engine version that exported.
    pub engine: String,
    /// Unix seconds.
    pub now: i64,
}

/// Writing a game's saves to the document the player made.
pub struct SavesExportJob(Task<ExportedSaves>);

impl SavesExportJob {
    /// Starts writing the saves of the game `details` names into the document `document` (the
    /// save-to dialog's answer), shown as `name`.
    pub fn start(
        picker: Arc<dyn Picker>,
        document: Picked,
        store: SaveStore,
        details: ExportDetails,
        name: String,
    ) -> Self {
        Self(Task::spawn(name, move |shared| {
            // Nothing to write is told before the document is touched.
            if !store.has_save_files(&details.slug) {
                return Err(SaveError::NothingToExport);
            }
            let file = picker
                .open_output_document(&document.uri)
                .map_err(|error| {
                    SaveError::ExportFailed(format!("the file could not be opened: {error}"))
                })?;
            let mut out = BufWriter::new(file);
            let progress = |now: Progress| {
                *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = now;
            };
            let info = ExportInfo {
                slug: &details.slug,
                title: &details.title,
                date: &details.date,
                engine: &details.engine,
                now: details.now,
            };
            let exported = store.export(&info, &mut out, &shared.cancel, &progress)?;
            let finish = |error: std::io::Error| SaveError::ExportFailed(error.to_string());
            out.flush().map_err(finish)?;
            let file = out
                .into_inner()
                .map_err(|error| finish(error.into_error()))?;
            // A provider's descriptor may not support a sync; the data is written either way.
            if let Err(error) = file.sync_all() {
                log::debug!("the exported file was not synced: {error}");
            }
            Ok(exported)
        }))
    }
}

task_methods!(SavesExportJob, ExportedSaves);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picker::fake::FakePicker;
    use crate::sideload::read_zip_directory;
    use crate::sideload::test_support::zip;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-saves-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn store(&self) -> SaveStore {
            SaveStore::new(self.0.join("Saves"), self.0.join("SavesBackup"))
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Picked {
        Picked::parse(&format!("folder\ttree\t{name}")).unwrap()
    }

    fn zip_pick(name: &str) -> Picked {
        Picked::parse(&format!("file\tdoc\t{name}")).unwrap()
    }

    macro_rules! wait {
        ($job:expr) => {{
            let start = Instant::now();
            loop {
                if let Some(outcome) = $job.finished() {
                    break outcome;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "the job hangs");
                std::thread::sleep(Duration::from_millis(2));
            }
        }};
    }

    fn details() -> ExportDetails {
        ExportDetails {
            slug: "game".into(),
            title: "My Game".into(),
            date: "2026-10-31".into(),
            engine: "0.1.0".into(),
            now: 1_793_470_807,
        }
    }

    #[test]
    fn the_suggested_name_is_the_slug_and_the_day() {
        assert_eq!(
            export_file_name("fixture-game", "20261031"),
            "fixture-game-saves-20261031.zip"
        );
    }

    #[test]
    fn only_a_folder_or_a_zip_can_be_saves() {
        assert_eq!(saves_pick_name(&folder("Backup")), Ok("Backup".into()));
        assert_eq!(
            saves_pick_name(&zip_pick("saves.ZIP")),
            Ok("saves.ZIP".into())
        );
        assert_eq!(saves_pick_name(&folder("")), Ok("the pick".into()));
        for bad in [
            zip_pick("Data.wolf"),
            Picked::parse("rejected\t\t").unwrap(),
        ] {
            assert_eq!(
                saves_pick_name(&bad),
                Err("Pick the folder or the .zip file that holds the saves.".to_owned())
            );
        }
        assert!(saves_pick_name(&Picked::parse("cancelled\t\t").unwrap()).is_err());
        assert!(saves_pick_name(&Picked::parse("error\t\t").unwrap()).is_err());
    }

    #[test]
    fn reading_a_pick_counts_the_files_that_would_come_in_and_writes_nothing() {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker::answering(
            folder("Game"),
            vec![
                ("Game/Save/SaveData01.sav".into(), b"1".to_vec()),
                ("Game/Save/AutoSave.sav".into(), b"2".to_vec()),
                ("Game/Game.exe".into(), b"MZ".to_vec()),
            ],
        ));
        let mut job = SavesPlanJob::start(picker, folder("Game"), "Game".into());
        assert_eq!(job.name(), "Game");
        assert_eq!(wait!(job), Ok(2));
        assert!(!temp.0.join("Saves").exists());
    }

    #[test]
    fn reading_a_pick_with_nothing_to_restore_says_so() {
        let picker = Arc::new(FakePicker::answering(
            folder("Game"),
            vec![("Game/Game.exe".into(), b"MZ".to_vec())],
        ));
        let mut job = SavesPlanJob::start(picker, folder("Game"), "Game".into());
        assert_eq!(wait!(job), Err(SaveError::NoSaves));
    }

    #[test]
    fn a_job_restores_a_picked_folder_and_reports_its_progress() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData02.sav", b"mine");
        let picker = Arc::new(FakePicker::answering(
            folder("Windows Game"),
            vec![
                ("Windows Game/Save/SaveData01.sav".into(), vec![1u8; 3000]),
                (
                    "Windows Game/Data/BasicData/Game.dat".into(),
                    b"dat".to_vec(),
                ),
            ],
        ));
        let mut job = SavesImportJob::start(
            picker,
            folder("Windows Game"),
            temp.store(),
            "game".into(),
            "Windows Game".into(),
        );
        let done = wait!(job).unwrap();
        assert_eq!((done.files, done.ignored, done.marked), (1, 1, false));
        let progress = job.progress();
        assert_eq!((progress.files_done, progress.files_total), (1, 1));
        assert_eq!(
            std::fs::read(temp.0.join("Saves/game/Save/SaveData01.sav")).unwrap(),
            vec![1u8; 3000]
        );
        assert_eq!(
            std::fs::read(temp.0.join("Saves/game/Save/SaveData02.sav")).unwrap(),
            b"mine"
        );
        assert!(temp.store().has_backup("game"));
    }

    #[test]
    fn a_picked_zip_with_shift_jis_names_is_restored() {
        let temp = TempDir::new();
        // "セーブ" in Shift-JIS, no UTF-8 flag: the archivers of Japanese Windows.
        let name: &[u8] = b"Game/Save/\x83Z\x81[\x83u.sav";
        let archive = zip(&[(name, b"slot", true)]);
        let picker = Arc::new(FakePicker::answering_zip(zip_pick("saves.zip"), &archive));
        let mut job = SavesImportJob::start(
            picker,
            zip_pick("saves.zip"),
            temp.store(),
            "game".into(),
            "saves.zip".into(),
        );
        assert_eq!(wait!(job).unwrap().files, 1);
        assert_eq!(
            std::fs::read(temp.0.join("Saves/game/Save/セーブ.sav")).unwrap(),
            b"slot"
        );
    }

    #[test]
    fn a_zip_slip_zip_is_refused_and_writes_nothing() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/a.sav", b"mine");
        let archive = zip(&[
            (b"Save/ok.sav", b"fine", true),
            (b"../../evil.sav", b"x", true),
        ]);
        let picker = Arc::new(FakePicker::answering_zip(zip_pick("evil.zip"), &archive));
        let mut job = SavesImportJob::start(
            picker,
            zip_pick("evil.zip"),
            temp.store(),
            "game".into(),
            "evil.zip".into(),
        );
        assert!(matches!(wait!(job), Err(SaveError::UnsafeName(_))));
        assert_eq!(
            std::fs::read(temp.0.join("Saves/game/Save/a.sav")).unwrap(),
            b"mine"
        );
        assert!(!temp.0.join("Saves/game/Save/ok.sav").exists());
        assert!(!temp.0.join("SavesBackup").exists());
    }

    #[test]
    fn a_cancelled_job_leaves_the_saves_alone() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/a.sav", b"mine");
        let mut picker = FakePicker::answering(
            folder("Game"),
            vec![("Game/Save/b.sav".into(), b"theirs".to_vec())],
        );
        picker
            .hold
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let hold = picker.hold.clone();
        picker.free = Some(u64::MAX);
        let mut job = SavesImportJob::start(
            Arc::new(picker),
            folder("Game"),
            temp.store(),
            "game".into(),
            "Game".into(),
        );
        job.cancel();
        hold.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(wait!(job), Err(SaveError::Cancelled));
        assert_eq!(
            std::fs::read(temp.0.join("Saves/game/Save/a.sav")).unwrap(),
            b"mine"
        );
        assert!(!temp.0.join("Saves/game/Save/b.sav").exists());
        assert!(!temp.0.join("Saves/.importing-game").exists());
    }

    #[test]
    fn an_export_writes_a_zip_the_zip_reader_reads() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData01.sav", b"slot one");
        temp.write("Saves/game/Save/セーブ.sav", b"japanese");
        let out = temp.0.join("exported.zip");
        let picker = FakePicker {
            output: std::sync::Mutex::new(Some(out.clone())),
            ..FakePicker::default()
        };
        let mut job = SavesExportJob::start(
            Arc::new(picker),
            Picked::parse("file\tcontent://made/1\tgame-saves-20261031.zip").unwrap(),
            temp.store(),
            details(),
            "game-saves-20261031.zip".into(),
        );
        let exported = wait!(job).unwrap();
        assert_eq!(exported.files, 2);
        let bytes = std::fs::read(&out).unwrap();
        let names: Vec<String> = read_zip_directory(&bytes)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(
            names,
            [
                "easywolf-saves.txt",
                "Save/SaveData01.sav",
                "Save/セーブ.sav"
            ]
        );
        assert_eq!(
            (job.progress().files_done, job.progress().files_total),
            (2, 2)
        );
    }

    #[test]
    fn an_export_that_cannot_open_its_document_says_so_and_a_game_without_saves_exports_nothing() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/a.sav", b"mine");
        let picker = FakePicker::default();
        picker
            .output_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut job = SavesExportJob::start(
            Arc::new(picker),
            Picked::parse("file\tmade\tx.zip").unwrap(),
            temp.store(),
            details(),
            "x.zip".into(),
        );
        let error = wait!(job).unwrap_err();
        assert!(matches!(error, SaveError::ExportFailed(_)), "{error:?}");
        assert!(error.to_string().contains("could not be opened"), "{error}");

        // The document is not even opened for a game with no saves.
        let empty = TempDir::new();
        let out = empty.0.join("never.zip");
        let picker = FakePicker {
            output: std::sync::Mutex::new(Some(out.clone())),
            ..FakePicker::default()
        };
        let mut job = SavesExportJob::start(
            Arc::new(picker),
            Picked::parse("file\tmade\tx.zip").unwrap(),
            empty.store(),
            details(),
            "x.zip".into(),
        );
        assert_eq!(wait!(job), Err(SaveError::NothingToExport));
        assert!(!out.exists());

        // The system file is no save of the player's, yet it is exported.
        empty.write("Saves/game/Save/System.sav", b"system");
        let picker = FakePicker {
            output: std::sync::Mutex::new(Some(out.clone())),
            ..FakePicker::default()
        };
        let mut job = SavesExportJob::start(
            Arc::new(picker),
            Picked::parse("file\tmade\tx.zip").unwrap(),
            empty.store(),
            details(),
            "x.zip".into(),
        );
        assert_eq!(wait!(job).unwrap().files, 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_write_that_fails_midway_is_an_error_not_a_success() {
        // `/dev/full` accepts the open and refuses every write.
        if !Path::new("/dev/full").exists() {
            return;
        }
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData01.sav", &vec![7u8; 100_000]);
        let picker = FakePicker {
            output: std::sync::Mutex::new(Some(PathBuf::from("/dev/full"))),
            ..FakePicker::default()
        };
        let mut job = SavesExportJob::start(
            Arc::new(picker),
            Picked::parse("file\tmade\tx.zip").unwrap(),
            temp.store(),
            details(),
            "x.zip".into(),
        );
        let error = wait!(job).unwrap_err();
        assert!(matches!(error, SaveError::ExportFailed(_)), "{error:?}");
        assert!(
            error
                .to_string()
                .starts_with("The saves could not be exported")
        );
    }
}
