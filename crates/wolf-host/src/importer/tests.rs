use super::*;
use crate::library::scan_dirs;
use crate::picker::fake::FakePicker;
use crate::sideload::test_support::zip;
use pretty_assertions::assert_eq;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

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
    use crate::archive_fixtures::{rar5, sevenz};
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
fn an_unpacked_7z_or_rar_with_only_the_pro_executable_shows_its_icon() {
    use crate::archive_fixtures::{rar5, sevenz};
    let exe = wolf_parsers::pe_icon::fixture::synthetic_pe(b"pro", 32, 32);
    let other = wolf_parsers::pe_icon::fixture::synthetic_pe(b"config", 32, 32);
    let files = vec![
        ("Fixture Game/Data/BasicData/Game.dat", game_dat()),
        ("Fixture Game/Config.exe", other),
        ("Fixture Game/GamePro.exe", exe.clone()),
    ];
    for (name, bytes) in [
        ("Fixture Game.7z", sevenz(&files, true)),
        ("Fixture Game.rar", rar5(&files, false)),
    ] {
        let temp = TempDir::new();
        let picker = Arc::new(FakePicker {
            free: Some(u64::MAX),
            ..FakePicker::answering_zip(zip_pick(name), &bytes)
        });
        let picked = zip_pick(name);
        let plan = plan_for(&picked, &temp.0).unwrap();
        let mut job = ImportJob::start(picker, picked, temp.0.clone(), plan);
        wait(&mut job).unwrap_or_else(|error| panic!("{name}: {error}"));
        let games = scan_dirs(std::slice::from_ref(&temp.0), &[]);
        assert_eq!(games[0].icon, wolf_parsers::extract_pe_icon(&exe), "{name}");
    }
}

#[test]
fn a_7z_or_rar_put_in_the_folder_by_hand_counts_as_added() {
    use crate::archive_fixtures::sevenz;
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
        let error = wait(&mut ImportJob::start(picker, picked, temp.0.clone(), plan)).unwrap_err();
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
    use crate::archive_fixtures::{rar5, sevenz};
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
    let archive = crate::sideload::test_support::zip_files(&[
        crate::sideload::test_support::ZipFile::new(name, b"sjis map", true),
        crate::sideload::test_support::ZipFile::new(b"readme.txt", b"hi", true),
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

/// The shipped game with a `DataBase.dat` of `database` bytes: the same title as
/// [`zipped_game`], another build when `database` differs.
fn zipped_build(database: usize) -> Vec<u8> {
    let dat = game_dat();
    let database = vec![7u8; database];
    zip(&[
        (b"Fixture Game/Data/BasicData/Game.dat", &dat, true),
        (
            b"Fixture Game/Data/BasicData/DataBase.dat",
            &database,
            false,
        ),
        (b"Fixture Game/Data/MapData/a.mps", b"map", false),
    ])
}

/// The games of `dir`, as an import is told of them.
fn library_of(dir: &Path) -> Vec<ExistingGame> {
    scan_dirs(&[dir.to_path_buf()], &[])
        .iter()
        .map(ExistingGame::from_descriptor)
        .collect()
}

/// Imports the `.zip` pick `name` holding `archive` into `dir`, with the games of `dir` known.
fn import_zip_into(
    dir: &Path,
    name: &str,
    archive: &[u8],
    choice: DuplicateChoice,
) -> Result<PathBuf, ImportError> {
    let picker = Arc::new(FakePicker {
        free: Some(u64::MAX),
        ..FakePicker::answering_zip(zip_pick(name), archive)
    });
    let picked = zip_pick(name);
    let plan = plan_for(&picked, dir).unwrap();
    let placement = Placement {
        existing: library_of(dir),
        choice,
        ..Placement::default()
    };
    wait(&mut ImportJob::start_placed(
        picker,
        picked,
        dir.to_path_buf(),
        plan,
        placement,
    ))
}

fn duplicate_of(outcome: Result<PathBuf, ImportError>) -> DuplicateMatch {
    match outcome {
        Err(ImportError::Duplicate(found)) => *found,
        other => panic!("expected a duplicate, got {other:?}"),
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn print(title_slug: &str, hash: u64) -> GameFingerprint {
    GameFingerprint {
        title_slug: title_slug.into(),
        raw_title: title_slug.into(),
        content_hash: hash,
        core_bytes: 10,
    }
}

fn existing(slug: &str) -> ExistingGame {
    ExistingGame {
        slug: slug.into(),
        title: slug.into(),
        source_path: PathBuf::from(format!("/games/{slug}")),
        is_archive: false,
        is_installable: false,
    }
}

#[test]
fn the_same_data_is_an_exact_duplicate_whatever_its_name() {
    let known = [
        (existing("a"), Some(print("a", 1))),
        (existing("b"), Some(print("b", 2))),
    ];
    let found = classify_duplicate(Some(&print("zzz", 2)), "zzz", &known).unwrap();
    assert_eq!(
        (found.0, found.1.slug.as_str()),
        (DuplicateKind::Exact, "b")
    );
}

#[test]
fn the_same_title_with_other_data_is_a_newer_version() {
    let known = [(existing("a"), Some(print("hero", 1)))];
    let found = classify_duplicate(Some(&print("hero", 9)), "other", &known).unwrap();
    assert_eq!(
        (found.0, found.1.slug.as_str()),
        (DuplicateKind::SameTitle, "a")
    );
    let by_name = classify_duplicate(None, "a", &known).unwrap();
    assert_eq!(
        by_name.0,
        DuplicateKind::SameTitle,
        "the same folder name counts too"
    );
}

#[test]
fn another_game_is_no_duplicate() {
    let known = [
        (existing("a"), Some(print("hero", 1))),
        (existing("c"), None),
    ];
    assert!(classify_duplicate(Some(&print("villain", 9)), "villain", &known).is_none());
    assert!(
        classify_duplicate(Some(&print("", 9)), "villain", &known).is_none(),
        "a title with no letters names no game"
    );
}

#[test]
fn a_renamed_copy_of_a_folder_game_is_an_exact_duplicate_and_writes_nothing() {
    let temp = TempDir::new();
    import_zip_into(
        &temp.0,
        "Fixture Game.zip",
        &zipped_game(),
        DuplicateChoice::Ask,
    )
    .unwrap();
    let found = duplicate_of(import_zip_into(
        &temp.0,
        "Totally Renamed.zip",
        &zipped_game(),
        DuplicateChoice::Ask,
    ));
    assert_eq!(found.kind, DuplicateKind::Exact);
    assert_eq!(found.existing_slug, "fixture-game");
    assert_eq!(found.existing_label, "Folder");
    assert!(found.can_replace);
    assert_eq!(names_in(&temp.0), ["fixture-game"], "nothing was written");
}

#[test]
fn a_renamed_copy_of_a_zip_game_is_an_exact_duplicate() {
    let temp = TempDir::new();
    std::fs::write(temp.0.join("old-name.zip"), zipped_game()).unwrap();
    let found = duplicate_of(import_zip_into(
        &temp.0,
        "Brand New Name.zip",
        &zipped_game(),
        DuplicateChoice::Ask,
    ));
    assert_eq!(found.kind, DuplicateKind::Exact);
    assert_eq!(found.existing_slug, "old-name");
    assert_eq!(found.existing_label, "ZIP");
    assert_eq!(names_in(&temp.0), ["old-name.zip"]);
}

#[test]
fn another_build_of_the_same_title_is_asked_about_and_can_be_kept_beside() {
    let temp = TempDir::new();
    import_zip_into(
        &temp.0,
        "Fixture Game.zip",
        &zipped_build(5),
        DuplicateChoice::Ask,
    )
    .unwrap();
    let found = duplicate_of(import_zip_into(
        &temp.0,
        "Fixture Game v2.zip",
        &zipped_build(9),
        DuplicateChoice::Ask,
    ));
    assert_eq!(found.kind, DuplicateKind::SameTitle);
    assert_eq!(found.existing_slug, "fixture-game");

    let kept = import_zip_into(
        &temp.0,
        "Fixture Game v2.zip",
        &zipped_build(9),
        DuplicateChoice::KeepBoth,
    )
    .unwrap();
    assert_eq!(kept, temp.0.join("fixture-game-v2"));
    assert_eq!(names_in(&temp.0), ["fixture-game", "fixture-game-v2"]);
}

#[test]
fn replacing_a_game_keeps_its_saves_and_patches_and_leaves_no_staging_folder() {
    let root = TempDir::new();
    let games = root.0.join("Games");
    std::fs::create_dir_all(&games).unwrap();
    import_zip_into(
        &games,
        "Fixture Game.zip",
        &zipped_build(5),
        DuplicateChoice::Ask,
    )
    .unwrap();
    for kept in ["Saves", "Patches"] {
        let dir = root.0.join(kept).join("fixture-game");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep.dat"), b"mine").unwrap();
    }

    let replaced = import_zip_into(
        &games,
        "Fixture Game v2.zip",
        &zipped_build(9),
        DuplicateChoice::Replace("fixture-game".into()),
    )
    .unwrap();

    assert_eq!(replaced, games.join("fixture-game"));
    assert_eq!(
        names_in(&games),
        ["fixture-game"],
        "no .replaced-* or .importing-*"
    );
    let database = std::fs::metadata(replaced.join("Data/BasicData/DataBase.dat")).unwrap();
    assert_eq!(database.len(), 9, "the new build is in place");
    for kept in ["Saves", "Patches"] {
        assert_eq!(
            std::fs::read(root.0.join(kept).join("fixture-game/keep.dat")).unwrap(),
            b"mine",
            "{kept} stay"
        );
    }
}

#[test]
fn a_game_with_a_non_latin_name_is_named_for_its_title() {
    let temp = TempDir::new();
    let target =
        import_zip_into(&temp.0, "冒険記.zip", &zipped_game(), DuplicateChoice::Ask).unwrap();
    assert_eq!(target, temp.0.join("easywolf-blank-project"));
    assert!(!temp.0.join("game").exists());
    // A second one with another name does not take the first one's place.
    let other = import_zip_into(
        &temp.0,
        "冒険記.zip",
        &zipped_build(3),
        DuplicateChoice::KeepBoth,
    )
    .unwrap();
    assert_eq!(other, temp.0.join("easywolf-blank-project-2"));
}

#[test]
fn an_archive_is_no_archive_by_hand_for_its_own_unpacking() {
    let temp = TempDir::new();
    let (zip_path, sevenz) = (temp.0.join("my-game.zip"), temp.0.join("my-game.7z"));
    assert!(!archive_by_hand(&temp.0, "my-game", None));
    std::fs::write(&zip_path, b"zip").unwrap();
    assert!(archive_by_hand(&temp.0, "my-game", None));
    assert!(!archive_by_hand(&temp.0, "my-game", Some(&zip_path)));
    std::fs::write(&sevenz, b"7z").unwrap();
    assert!(
        archive_by_hand(&temp.0, "my-game", Some(&zip_path)),
        "another archive still counts"
    );
    assert!(
        archive_by_hand(&temp.0, "my-game", Some(&sevenz)),
        "the zip counts against the 7z"
    );
}

#[test]
fn a_zip_in_the_library_is_unpacked_into_its_own_name() {
    let temp = TempDir::new();
    let archive = temp.0.join("my-game.zip");
    std::fs::write(&archive, zipped_game()).unwrap();
    let picker = Arc::new(FakePicker {
        free: Some(u64::MAX),
        ..FakePicker::answering_zip(zip_pick("my-game.zip"), &zipped_game())
    });
    let picked = zip_pick("my-game.zip");
    let plan = plan_for(&picked, &temp.0).unwrap();
    let placement = Placement {
        source_archive: Some(archive),
        ..Placement::default()
    };
    let target = wait(&mut ImportJob::start_placed(
        picker,
        picked,
        temp.0.clone(),
        plan,
        placement,
    ))
    .unwrap();
    assert_eq!(target, temp.0.join("my-game"));
    assert!(target.join("Data/BasicData/Game.dat").is_file());
}
