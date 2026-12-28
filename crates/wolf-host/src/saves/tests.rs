use super::*;
use crate::import::test_support::MemorySource;
use crate::sideload::test_support::{ZipFile, zip_files};
use crate::zip_source::ZipSource;
use pretty_assertions::assert_eq;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicU32;
use std::time::{Duration, SystemTime};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-saves-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self) -> SaveStore {
        SaveStore::new(self.0.join("Saves"), self.0.join("SavesBackup"))
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file below `root` with its bytes.
fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    walk(root)
        .unwrap()
        .into_iter()
        .map(|file| (file.relative, fs::read(file.path).unwrap()))
        .collect()
}

fn files(spec: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    spec.iter()
        .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
        .collect()
}

fn options(cancel: &AtomicBool) -> ImportOptions<'_> {
    ImportOptions {
        workers: 2,
        cancel,
        free_bytes: &|_| Some(u64::MAX),
    }
}

fn import(store: &SaveStore, source: &dyn GameSource) -> Result<ImportedSaves, SaveError> {
    let cancel = AtomicBool::new(false);
    store.import(source, "game", &options(&cancel), &|_| {})
}

fn export_bytes(store: &SaveStore) -> Vec<u8> {
    let mut out = Vec::new();
    store
        .export(
            &ExportInfo {
                slug: "game",
                title: "My Game",
                date: "2026-10-31",
                engine: "0.1.0",
                now: 1_793_470_807,
            },
            &mut out,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
    out
}

fn zip_source(bytes: Vec<u8>) -> ZipSource<Vec<u8>> {
    let len = bytes.len() as u64;
    ZipSource::new(Arc::new(bytes), len).unwrap()
}

/// A staging, merge or undo folder left in the roots.
fn leftovers(temp: &TempDir) -> Vec<String> {
    let mut left = Vec::new();
    for root in ["Saves", "SavesBackup"] {
        if let Ok(entries) = fs::read_dir(temp.0.join(root)) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    left.push(format!("{root}/{name}"));
                }
            }
        }
    }
    left
}

// ----- export and import -----

#[test]
fn exported_saves_import_into_an_empty_folder_byte_for_byte() {
    let from = TempDir::new();
    from.write("Saves/game/Save/SaveData01.sav", b"slot one");
    from.write("Saves/game/Save/AutoSave.sav", &[0u8; 3000]);
    from.write(
        "Saves/game/Save/System.sav",
        &(0..=255).collect::<Vec<u8>>(),
    );
    from.write("Saves/game/Save/セーブ.sav", b"japanese name");
    from.write("Saves/game/memo/メモ.txt", b"written by a command 122");
    let zip = export_bytes(&from.store());

    let to = TempDir::new();
    let imported = import(&to.store(), &zip_source(zip)).unwrap();
    assert_eq!(imported.files, 5);
    assert!(imported.marked);
    assert_eq!(
        snapshot(&to.0.join("Saves/game")),
        snapshot(&from.0.join("Saves/game")),
        "the same files, names and bytes"
    );
    assert!(
        !to.0.join("Saves/game").join(MARKER_FILE).exists(),
        "the marker is not a save"
    );
    assert_eq!(leftovers(&to), Vec::<String>::new());
}

#[test]
fn the_marker_is_the_first_entry_and_says_whose_saves_they_are() {
    let temp = TempDir::new();
    temp.write("Saves/game/Save/SaveData01.sav", b"a");
    // A file of that name in the folder is not exported twice.
    temp.write("Saves/game/easywolf-saves.txt", b"not the marker");
    let zip = export_bytes(&temp.store());
    let entries = crate::sideload::read_zip_directory(&zip).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, [MARKER_FILE, "Save/SaveData01.sav"]);
    let text = crate::sideload::read_zip_entry(&zip, &entries[0]).unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "format=1\nslug=game\ntitle=My Game\ndate=2026-10-31\nengine=0.1.0\n"
    );
    let marker = SaveMarker::parse(
        "format=1\nslug=game\ntitle=My Game\ndate=2026-10-31\nengine=0.1.0\nfuture=yes\nnonsense\n",
    );
    assert_eq!(marker.slug, "game");
    assert_eq!(marker.date, "2026-10-31");
    assert_eq!(SaveMarker::parse(&marker.to_text()), marker);
}

#[test]
fn a_game_without_saves_exports_nothing() {
    let temp = TempDir::new();
    let mut out = Vec::new();
    let info = ExportInfo {
        slug: "game",
        title: "t",
        date: "d",
        engine: "e",
        now: 0,
    };
    let cancel = AtomicBool::new(false);
    assert_eq!(
        temp.store().export(&info, &mut out, &cancel, &|_| {}),
        Err(SaveError::NothingToExport)
    );
    assert!(out.is_empty());
    // An empty folder is the same.
    fs::create_dir_all(temp.0.join("Saves/game/Save")).unwrap();
    assert_eq!(
        temp.store().export(&info, &mut out, &cancel, &|_| {}),
        Err(SaveError::NothingToExport)
    );
}

#[test]
fn a_failing_writer_or_a_cancel_ends_the_export_with_an_error() {
    struct Full(usize);
    impl Write for Full {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 < buf.len() {
                return Err(io::Error::other("no space left on the device"));
            }
            self.0 -= buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let temp = TempDir::new();
    temp.write("Saves/game/Save/SaveData01.sav", &vec![5u8; 50_000]);
    temp.write("Saves/game/Save/SaveData02.sav", &vec![6u8; 50_000]);
    let info = ExportInfo {
        slug: "game",
        title: "t",
        date: "d",
        engine: "e",
        now: 0,
    };
    let error = temp
        .store()
        .export(&info, &mut Full(150), &AtomicBool::new(false), &|_| {})
        .unwrap_err();
    let SaveError::ExportFailed(why) = &error else {
        panic!("{error:?}");
    };
    assert!(why.contains("no space left"), "{why}");
    assert!(
        error
            .to_string()
            .starts_with("The saves could not be exported")
    );

    let cancelled = temp
        .store()
        .export(&info, &mut Vec::new(), &AtomicBool::new(true), &|_| {});
    assert_eq!(cancelled, Err(SaveError::Cancelled));
}

#[test]
fn an_export_reports_its_progress() {
    let temp = TempDir::new();
    temp.write("Saves/game/Save/a.sav", b"12345");
    temp.write("Saves/game/Save/b.sav", b"123");
    let seen = std::sync::Mutex::new(Vec::new());
    temp.store()
        .export(
            &ExportInfo {
                slug: "game",
                title: "t",
                date: "d",
                engine: "e",
                now: 0,
            },
            &mut Vec::new(),
            &AtomicBool::new(false),
            &|now| seen.lock().unwrap().push(now),
        )
        .unwrap();
    let seen = seen.into_inner().unwrap();
    let last = seen.last().unwrap();
    assert_eq!((last.files_done, last.files_total), (2, 2));
    assert_eq!((last.bytes_done, last.bytes_total), (8, 8));
}

// ----- what an import takes -----

#[test]
fn a_windows_game_zip_gives_its_save_files_and_nothing_else() {
    let temp = TempDir::new();
    let zip = zip_files(&[
        ZipFile::new(b"Game/Game.exe", b"MZ", true),
        ZipFile::new(b"Game/Data/BasicData/Game.dat", b"dat", true),
        ZipFile::new(b"Game/Data/MapData/a.mps", b"map", true),
        ZipFile::new(b"Game/Save/SaveData01.sav", b"slot 1", true),
        ZipFile::new(b"Game/Save/System.sav", b"system", false),
        ZipFile::new(b"Game/readme.txt", b"read me", true),
    ]);
    let imported = import(&temp.store(), &zip_source(zip)).unwrap();
    assert!(!imported.marked);
    assert_eq!(imported.files, 2);
    assert_eq!(imported.ignored, 4);
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[
            ("Save/SaveData01.sav", b"slot 1"),
            ("Save/System.sav", b"system")
        ])
    );
}

#[test]
fn a_save_folder_in_any_case_and_up_to_three_deep_is_found() {
    let temp = TempDir::new();
    for (path, found) in [
        ("SAVE/a.sav", true),
        ("Game/save/a.sav", true),
        ("Pack/Game/Save/a.sav", true),
        ("Pack/Game/Save/Nested/b.dat", true),
        ("A/B/C/Save/a.sav", false),
    ] {
        let source = MemorySource::new(&[(path, b"x")]);
        let plan = plan_import(&source).map(|(_, plan)| plan);
        assert_eq!(plan.is_ok(), found, "{path}: {plan:?}");
    }
    // The destination is `Save/` whatever the pick called it, below it as the pick has it.
    let source = MemorySource::new(&[
        ("Pack/Game/sAvE/a.sav", b"1"),
        ("Pack/Game/sAvE/Nested/b.dat", b"2"),
    ]);
    import(&temp.store(), &source).unwrap();
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[("Save/Nested/b.dat", b"2"), ("Save/a.sav", b"1")])
    );
}

#[test]
fn a_bare_pile_of_sav_files_goes_to_the_save_folder() {
    let temp = TempDir::new();
    let source = MemorySource::new(&[
        ("SaveData01.sav", b"one"),
        ("AutoSave.SAV", b"auto"),
        ("notes.txt", b"not a save"),
    ]);
    let imported = import(&temp.store(), &source).unwrap();
    assert_eq!((imported.files, imported.ignored), (2, 1));
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[
            ("Save/AutoSave.SAV", b"auto"),
            ("Save/SaveData01.sav", b"one")
        ])
    );
    // A pile inside a wrapper folder is found too.
    let temp = TempDir::new();
    let wrapped = MemorySource::new(&[("Backup/SaveData01.sav", b"one")]);
    import(&temp.store(), &wrapped).unwrap();
    assert!(temp.0.join("Saves/game/Save/SaveData01.sav").is_file());
}

#[test]
fn a_pick_with_the_marker_restores_every_file() {
    let temp = TempDir::new();
    let zip = zip_files(&[
        ZipFile::new(
            b"easywolf-saves.txt",
            b"format=1\nslug=game\ntitle=Game\ndate=2026-10-31\nengine=0.1.0\n",
            false,
        ),
        ZipFile::new(b"Save/SaveData01.sav", b"one", true),
        ZipFile::new(b"memo/notes.txt", b"from command 122", true),
        ZipFile::new(
            b"Data/not-a-windows-game.dat",
            b"kept: marked picks are whole",
            true,
        ),
    ]);
    let imported = import(&temp.store(), &zip_source(zip)).unwrap();
    assert!(imported.marked);
    assert_eq!(imported.files, 3);
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[
            (
                "Data/not-a-windows-game.dat",
                b"kept: marked picks are whole"
            ),
            ("Save/SaveData01.sav", b"one"),
            ("memo/notes.txt", b"from command 122"),
        ])
    );
}

#[test]
fn an_exported_folder_picked_as_a_folder_restores_too() {
    // A folder pick lists the files with the marker among them, as a zip does.
    let temp = TempDir::new();
    let source = MemorySource::new(&[
        ("easywolf-saves.txt", b"format=1\n"),
        ("Save/SaveData01.sav", b"one"),
        ("System.sav", b"system at the root"),
    ]);
    let imported = import(&temp.store(), &source).unwrap();
    assert_eq!(imported.files, 2);
    assert!(temp.0.join("Saves/game/System.sav").is_file());
}

#[test]
fn two_save_folders_as_deep_are_refused_but_a_shallower_one_wins() {
    let source = MemorySource::new(&[("One/Save/a.sav", b"1"), ("Two/Save/a.sav", b"2")]);
    assert_eq!(plan_import(&source).err(), Some(SaveError::ManySaveFolders));
    let source = MemorySource::new(&[("Save/a.sav", b"1"), ("Two/Save/a.sav", b"2")]);
    let (_, plan) = plan_import(&source).unwrap();
    assert_eq!(plan.copies.len(), 1);
    assert_eq!(plan.copies[0].1, "Save/a.sav");
    // Two piles of `.sav` files are as ambiguous.
    let source = MemorySource::new(&[("One/a.sav", b"1"), ("Two/b.sav", b"2")]);
    assert_eq!(plan_import(&source).err(), Some(SaveError::ManySaveFolders));
}

#[test]
fn names_that_differ_only_by_case_are_one_file() {
    let source = MemorySource::new(&[
        ("Save/SaveData01.sav", b"first"),
        ("save/SAVEDATA01.SAV", b"second"),
    ]);
    let (_, plan) = plan_import(&source).unwrap();
    // The folders differ by case too: shallowest ties on one folder (lowercased).
    assert_eq!(plan.copies.len(), 1);
    assert_eq!(plan.ignored_duplicates, 1);
}

#[test]
fn a_marker_of_a_newer_format_is_refused() {
    let source = MemorySource::new(&[("easywolf-saves.txt", b"format=2\n"), ("Save/a.sav", b"1")]);
    let error = plan_import(&source).err().unwrap();
    assert_eq!(error, SaveError::NewerFormat(2));
    assert!(error.to_string().contains("newer version"));
    // A marker with no readable format is the first format.
    let source = MemorySource::new(&[("easywolf-saves.txt", b"???"), ("Save/a.sav", b"1")]);
    assert!(plan_import(&source).is_ok());
}

// ----- refusals leave nothing behind -----

/// A source that lists `sizes` and holds `data` for each entry.
struct Listed {
    entries: Vec<(String, u64)>,
    data: Vec<u8>,
}

impl GameSource for Listed {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        Ok(self
            .entries
            .iter()
            .map(|(path, size)| SourceEntry {
                path: path.clone(),
                size: *size,
            })
            .collect())
    }

    fn open(&self, _: usize) -> io::Result<Box<dyn Read>> {
        Ok(Box::new(io::Cursor::new(self.data.clone())))
    }
}

fn saves_with_content(temp: &TempDir) -> Vec<(String, Vec<u8>)> {
    temp.write("Saves/game/Save/SaveData01.sav", b"mine");
    temp.write("Saves/game/Save/AutoSave.sav", b"auto");
    snapshot(&temp.0.join("Saves/game"))
}

#[test]
fn unsafe_names_are_refused_and_nothing_changes() {
    for bad in [
        "../x.sav",
        "/etc/x.sav",
        "C:\\x.sav",
        "Save/../../x.sav",
        "D:/Save/a.sav",
    ] {
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        let source = MemorySource::new(&[("Save/ok.sav", b"fine"), (bad, b"evil")]);
        let error = import(&temp.store(), &source).unwrap_err();
        assert!(
            matches!(error, SaveError::UnsafeName(_)),
            "{bad}: {error:?}"
        );
        assert!(error.to_string().contains("Nothing was changed"));
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before, "{bad}");
        assert_eq!(leftovers(&temp), Vec::<String>::new(), "{bad}");
        assert!(!temp.store().has_backup("game"), "{bad}");
    }
    // The same in a zip, spelled with backslashes.
    let temp = TempDir::new();
    let before = saves_with_content(&temp);
    let zip = zip_files(&[
        ZipFile::new(b"Save/ok.sav", b"fine", true),
        ZipFile::new(b"..\\..\\evil.sav", b"evil", true),
    ]);
    assert!(matches!(
        import(&temp.store(), &zip_source(zip)),
        Err(SaveError::UnsafeName(_))
    ));
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
}

#[test]
fn too_many_files_or_too_many_bytes_are_refused_and_nothing_changes() {
    let temp = TempDir::new();
    let before = saves_with_content(&temp);
    let many = Listed {
        entries: (0..=MAX_RESTORE_FILES)
            .map(|n| (format!("Save/s{n}.sav"), 1))
            .collect(),
        data: b"x".to_vec(),
    };
    let error = import(&temp.store(), &many).unwrap_err();
    assert_eq!(
        error,
        SaveError::TooManyFiles {
            found: MAX_RESTORE_FILES + 1,
            limit: MAX_RESTORE_FILES
        }
    );
    assert!(error.to_string().contains("2000"));
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());

    let huge = Listed {
        entries: vec![
            ("Save/a.sav".into(), MAX_RESTORE_BYTES / 2 + 1),
            ("Save/b.sav".into(), MAX_RESTORE_BYTES / 2),
        ],
        data: b"x".to_vec(),
    };
    let error = import(&temp.store(), &huge).unwrap_err();
    assert_eq!(error, SaveError::TooLarge);
    assert!(error.to_string().contains("256 MiB"), "{error}");
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());

    // The cap is on what is restored: a game archive of thousands of entries is fine when
    // few of them are saves.
    let mut entries: Vec<(String, u64)> = (0..5000)
        .map(|n| (format!("Game/Data/MapData/m{n}.mps"), 1))
        .collect();
    entries.push(("Game/Save/SaveData01.sav".into(), 1));
    let game = Listed {
        entries,
        data: b"x".to_vec(),
    };
    let imported = import(&temp.store(), &game).unwrap();
    assert_eq!(imported.files, 1);
    assert_eq!(imported.ignored, 5000);
}

#[test]
fn a_listing_that_lies_about_sizes_is_stopped_when_it_reads() {
    // The cap is also on the bytes read, not only on the listed sizes.
    let temp = TempDir::new();
    let before = saves_with_content(&temp);
    struct Endless;
    impl GameSource for Endless {
        fn list(&self) -> Result<Vec<SourceEntry>, String> {
            Ok(vec![SourceEntry {
                path: "Save/a.sav".into(),
                size: 0,
            }])
        }
        fn open(&self, _: usize) -> io::Result<Box<dyn Read>> {
            Ok(Box::new(io::repeat(7)))
        }
    }
    let capped = temp.store().with_byte_cap(100_000);
    let cancel = AtomicBool::new(false);
    let error = capped
        .import(&Endless, "game", &options(&cancel), &|_| {})
        .unwrap_err();
    assert!(matches!(error, SaveError::Failed(_)), "{error:?}");
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

#[test]
fn a_pick_with_no_saves_is_refused_and_nothing_changes() {
    let temp = TempDir::new();
    let before = saves_with_content(&temp);
    for source in [
        MemorySource::new(&[("Game/Game.exe", b"MZ"), ("Game/Data/a.mps", b"map")]),
        MemorySource::new(&[("Game/Save/", b"")]),
        MemorySource::new(&[("easywolf-saves.txt", b"format=1\n")]),
        MemorySource::new(&[]),
    ] {
        let error = import(&temp.store(), &source).unwrap_err();
        assert_eq!(error, SaveError::NoSaves);
        assert_eq!(error.to_string(), "There are no saves in it.");
    }
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());
    assert!(!temp.store().has_backup("game"));
}

#[test]
fn a_cancelled_or_failed_import_leaves_the_saves_and_the_backup_alone() {
    let temp = TempDir::new();
    let store = temp.store();
    // A first import makes a backup.
    import(
        &store,
        &MemorySource::new(&[("Save/SaveData01.sav", b"v1")]),
    )
    .unwrap();
    let (saves, backup) = (
        snapshot(&temp.0.join("Saves/game")),
        snapshot(&temp.0.join("SavesBackup/game")),
    );

    let cancel = AtomicBool::new(false);
    let mut source = MemorySource::new(&[("Save/a.sav", b"1"), ("Save/b.sav", b"2")]);
    // The cancel arrives while the files are read.
    let flag = Arc::new(AtomicBool::new(false));
    let raise = flag.clone();
    source.on_open = Some(Box::new(move |_| raise.store(true, Ordering::Relaxed)));
    let error = store
        .import(
            &source,
            "game",
            &ImportOptions {
                workers: 1,
                cancel: &flag,
                free_bytes: &|_| Some(u64::MAX),
            },
            &|_| {},
        )
        .unwrap_err();
    assert_eq!(error, SaveError::Cancelled);

    let mut broken = MemorySource::new(&[("Save/a.sav", b"1"), ("Save/b.sav", b"2")]);
    broken.fail_on = Some("Save/b.sav".into());
    let error = store
        .import(&broken, "game", &options(&cancel), &|_| {})
        .unwrap_err();
    assert!(matches!(error, SaveError::Failed(_)), "{error:?}");
    assert!(error.to_string().contains("b.sav"));

    assert_eq!(snapshot(&temp.0.join("Saves/game")), saves);
    assert_eq!(snapshot(&temp.0.join("SavesBackup/game")), backup);
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

#[test]
fn an_import_that_does_not_fit_is_refused_before_anything_is_written() {
    let temp = TempDir::new();
    let before = saves_with_content(&temp);
    let source = MemorySource::new(&[("Save/big.sav", &[1u8; 5000])]);
    let cancel = AtomicBool::new(false);
    let error = temp
        .store()
        .import(
            &source,
            "game",
            &ImportOptions {
                workers: 1,
                cancel: &cancel,
                free_bytes: &|_| Some(1000),
            },
            &|_| {},
        )
        .unwrap_err();
    assert!(
        matches!(error, SaveError::NoSpace { free: 1000, .. }),
        "{error:?}"
    );
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

// ----- merge, backup, undo -----

#[test]
fn a_file_only_in_the_folder_stays_and_a_file_in_both_takes_the_picks_bytes() {
    let temp = TempDir::new();
    temp.write("Saves/game/Save/SaveData01.sav", b"old one");
    temp.write("Saves/game/Save/SaveData02.sav", b"only mine");
    temp.write("Saves/game/memo/note.txt", b"mine too");
    let source = MemorySource::new(&[
        ("Save/SaveData01.sav", b"new one"),
        ("Save/SaveData03.sav", b"new three"),
    ]);
    import(&temp.store(), &source).unwrap();
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[
            ("Save/SaveData01.sav", b"new one"),
            ("Save/SaveData02.sav", b"only mine"),
            ("Save/SaveData03.sav", b"new three"),
            ("memo/note.txt", b"mine too"),
        ])
    );
}

#[test]
fn a_file_with_another_case_is_replaced_not_doubled() {
    let temp = TempDir::new();
    temp.write("Saves/game/Save/savedata01.SAV", b"old");
    import(
        &temp.store(),
        &MemorySource::new(&[("Save/SaveData01.sav", b"new")]),
    )
    .unwrap();
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[("Save/SaveData01.sav", b"new")])
    );
    // A folder takes the spelling that is there.
    let temp = TempDir::new();
    temp.write("Saves/game/save/a.sav", b"a");
    import(&temp.store(), &MemorySource::new(&[("Save/b.sav", b"b")])).unwrap();
    assert_eq!(
        snapshot(&temp.0.join("Saves/game")),
        files(&[("save/a.sav", b"a"), ("save/b.sav", b"b")])
    );
}

#[test]
fn an_import_backs_up_the_folder_and_the_next_one_replaces_the_backup() {
    let temp = TempDir::new();
    let store = temp.store();
    temp.write("Saves/game/Save/SaveData01.sav", b"original");
    temp.write("Saves/game/Save/SaveData02.sav", b"second slot");
    assert!(!store.has_backup("game"));

    import(
        &store,
        &MemorySource::new(&[("Save/SaveData01.sav", b"import 1")]),
    )
    .unwrap();
    assert!(store.has_backup("game"));
    assert_eq!(
        snapshot(&temp.0.join("SavesBackup/game")),
        files(&[
            ("Save/SaveData01.sav", b"original"),
            ("Save/SaveData02.sav", b"second slot")
        ])
    );

    import(
        &store,
        &MemorySource::new(&[("Save/SaveData03.sav", b"import 2")]),
    )
    .unwrap();
    assert_eq!(
        snapshot(&temp.0.join("SavesBackup/game")),
        files(&[
            ("Save/SaveData01.sav", b"import 1"),
            ("Save/SaveData02.sav", b"second slot")
        ]),
        "the backup is the folder before the last import"
    );
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

#[test]
fn undo_brings_back_replaced_files_removes_added_ones_and_drops_the_backup() {
    let temp = TempDir::new();
    let store = temp.store();
    temp.write("Saves/game/Save/SaveData01.sav", b"original");
    temp.write("Saves/game/Save/SaveData02.sav", b"untouched");
    let before = snapshot(&temp.0.join("Saves/game"));
    import(
        &store,
        &MemorySource::new(&[
            ("Save/SaveData01.sav", b"replaced"),
            ("Save/SaveData09.sav", b"added"),
        ]),
    )
    .unwrap();
    // Saves made after the import go too: the folder is as it was before the import.
    temp.write("Saves/game/Save/SaveData05.sav", b"played later");

    assert_eq!(store.undo("game"), Ok(2));
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert!(!store.has_backup("game"));
    assert!(!temp.0.join("SavesBackup/game").exists());
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

#[test]
fn undoing_the_first_import_of_a_game_with_no_saves_leaves_none() {
    let temp = TempDir::new();
    let store = temp.store();
    import(&store, &MemorySource::new(&[("Save/a.sav", b"1")])).unwrap();
    assert!(store.has_backup("game"));
    assert_eq!(store.undo("game"), Ok(0));
    assert_eq!(store.summary("game"), SaveSummary::default());
    assert!(!store.has_backup("game"));
}

#[test]
fn undo_with_no_backup_does_nothing() {
    let temp = TempDir::new();
    temp.write("Saves/game/Save/a.sav", b"mine");
    let before = snapshot(&temp.0.join("Saves/game"));
    let error = temp.store().undo("game").unwrap_err();
    assert_eq!(error, SaveError::NoBackup);
    assert_eq!(error.to_string(), "There is no import to undo.");
    assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    assert_eq!(leftovers(&temp), Vec::<String>::new());
}

#[test]
fn saves_keep_their_dates_through_an_import_and_an_undo() {
    let temp = TempDir::new();
    let store = temp.store();
    temp.write("Saves/game/Save/old.sav", b"old");
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::File::options()
        .write(true)
        .open(temp.0.join("Saves/game/Save/old.sav"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    import(&store, &MemorySource::new(&[("Save/new.sav", b"new")])).unwrap();
    let time = |relative: &str| {
        fs::metadata(temp.0.join("Saves/game").join(relative))
            .unwrap()
            .modified()
            .unwrap()
    };
    assert_eq!(time("Save/old.sav"), long_ago, "kept through the merge");
    store.undo("game").unwrap();
    assert_eq!(time("Save/old.sav"), long_ago, "kept through the undo");
}

#[test]
fn a_slug_that_is_no_folder_name_is_refused() {
    let temp = TempDir::new();
    let store = temp.store();
    assert_eq!(store.save_dir("../x"), None);
    assert_eq!(store.backup_dir("a/b"), None);
    assert!(!store.has_backup(".."));
    assert_eq!(store.summary("../x"), SaveSummary::default());
    let cancel = AtomicBool::new(false);
    assert!(
        store
            .import(
                &MemorySource::new(&[("Save/a.sav", b"1")]),
                "../x",
                &options(&cancel),
                &|_| {}
            )
            .is_err()
    );
    assert!(store.undo("..").is_err());
}

// ----- the summary -----

#[test]
fn the_summary_counts_sav_files_and_names_the_newest() {
    let temp = TempDir::new();
    let store = temp.store();
    assert_eq!(store.summary("game").text(0), "No saves yet");
    temp.write("Saves/game/Save/SaveData01.sav", b"1");
    temp.write("Saves/game/Save/SaveData02.SAV", b"2");
    temp.write("Saves/game/memo/note.txt", b"not a save");
    let stamp = |relative: &str, unix: u64| {
        fs::File::options()
            .write(true)
            .open(temp.0.join("Saves/game").join(relative))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(unix))
            .unwrap();
    };
    stamp("Save/SaveData01.sav", 1_793_470_807 - 86_400);
    stamp("Save/SaveData02.SAV", 1_793_470_807);
    stamp("memo/note.txt", 1_793_470_807 + 999_999);
    let summary = store.summary("game");
    assert_eq!(summary.files, 2);
    assert_eq!(summary.text(0), "2 saves, newest 2026-10-31 18:20");
    assert_eq!(summary.text(9 * 3600), "2 saves, newest 2026-11-01 03:20");
    temp.write("Saves/game/Save/SaveData02.SAV", b"2");
    fs::remove_file(temp.0.join("Saves/game/Save/SaveData01.sav")).unwrap();
    assert!(store.summary("game").text(0).starts_with("1 save, newest "));
    assert_eq!(
        SaveSummary {
            files: 3,
            newest: None
        }
        .text(0),
        "3 saves"
    );
}

#[test]
fn the_system_file_is_not_counted_as_a_save_but_is_exported() {
    let temp = TempDir::new();
    let store = temp.store();
    temp.write("Saves/game/Save/SYSTEM.Sav", b"system");
    assert_eq!(store.summary("game"), SaveSummary::default());
    temp.write("Saves/game/Save/SaveData01.sav", b"1");
    assert_eq!(store.summary("game").files, 1);
    fs::remove_file(temp.0.join("Saves/game/Save/SaveData01.sav")).unwrap();
    assert!(store.has_save_files("game"));
    assert!(!store.has_save_files("other"));
}

// ----- a Windows save folder -----

#[test]
fn a_windows_save_folder_imports_byte_for_byte_and_is_not_marked() {
    // Binary files of save size, as a folder pick lists them below its own name.
    let saves = ["AutoSave.sav", "SaveData01.sav", "System.sav"];
    let dir = TempDir::new();
    for (seed, name) in (1..).zip(saves) {
        dir.write(
            &format!("picked/{name}"),
            &crate::archive_fixtures::patterned(seed, 5_000),
        );
    }
    let picked = walk(&dir.0.join("picked")).unwrap();
    let spec: Vec<(String, Vec<u8>)> = picked
        .iter()
        .map(|file| {
            (
                format!("windows_saves/{}", file.relative),
                fs::read(&file.path).unwrap(),
            )
        })
        .collect();
    let borrowed: Vec<(&str, &[u8])> = spec
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    let temp = TempDir::new();
    let imported = import(&temp.store(), &MemorySource::new(&borrowed)).unwrap();
    assert!(!imported.marked);
    for name in saves {
        assert_eq!(
            fs::read(temp.0.join("Saves/game/Save").join(name)).unwrap(),
            fs::read(dir.0.join("picked").join(name)).unwrap(),
            "{name} is byte-identical"
        );
    }
    assert_eq!(snapshot(&temp.0.join("Saves/game")).len(), 3);
}

#[test]
fn a_temporary_file_a_crash_left_is_no_save() {
    let temp = TempDir::new();
    let store = temp.store();
    let folder = store.save_dir("game").unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(".SaveData01.sav.ew-tmp"), b"half").unwrap();
    assert_eq!(store.summary("game").files, 0);
}

// ----- a power cut during an import -----

thread_local! {
    static STEPS: RefCell<Vec<(String, PathBuf)>> = const { RefCell::new(Vec::new()) };
    static CUT_BEFORE: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// Records an operation of an import, or ends it there as a power cut would: nothing is undone.
pub(super) fn step(operation: &str, path: &Path) {
    STEPS.with_borrow_mut(|steps| {
        assert!(steps.len() != CUT_BEFORE.get(), "the power is cut");
        steps.push((operation.to_owned(), path.to_path_buf()));
    });
}

/// Imports with the power cut before step `cut`; true when the import got that far.
fn import_cut_before(store: &SaveStore, source: &dyn GameSource, cut: usize) -> bool {
    STEPS.with_borrow_mut(Vec::clear);
    CUT_BEFORE.set(cut);
    let outcome = catch_unwind(AssertUnwindSafe(|| import(store, source)));
    CUT_BEFORE.set(usize::MAX);
    match outcome {
        Ok(done) => {
            done.unwrap();
            false
        }
        Err(_) => true,
    }
}

fn restored_pick() -> MemorySource {
    MemorySource::new(&[
        ("Save/SaveData01.sav", b"new one"),
        ("Save/SaveData03.sav", b"new three"),
    ])
}

const OLD_SAVES: &[(&str, &[u8])] = &[
    ("Save/SaveData01.sav", b"old one"),
    ("Save/SaveData02.sav", b"old two"),
];
const NEW_SAVES: &[(&str, &[u8])] = &[
    ("Save/SaveData01.sav", b"new one"),
    ("Save/SaveData02.sav", b"old two"),
    ("Save/SaveData03.sav", b"new three"),
];

/// A game with the old saves and the backup of an earlier import.
fn saves_and_an_earlier_backup() -> TempDir {
    let temp = TempDir::new();
    for (name, bytes) in OLD_SAVES {
        temp.write(&format!("Saves/game/{name}"), bytes);
    }
    temp.write("SavesBackup/game/Save/SaveData01.sav", b"older");
    temp
}

#[test]
fn a_power_cut_at_any_step_leaves_the_old_saves_or_the_new_ones() {
    for cut in 0.. {
        let temp = saves_and_an_earlier_backup();
        let store = temp.store();
        if !import_cut_before(&store, &restored_pick(), cut) {
            assert!(cut > 10, "the import has steps to cut at: {cut}");
            break;
        }
        let saves = temp.0.join("Saves/game");
        let backup = temp.0.join("SavesBackup/game");
        let restored = saves.is_dir() && snapshot(&saves) == files(NEW_SAVES);
        if saves.is_dir() {
            assert!(
                restored || snapshot(&saves) == files(OLD_SAVES),
                "cut {cut}: {:?}",
                snapshot(&saves)
            );
        } else {
            assert_eq!(snapshot(&backup), files(OLD_SAVES), "cut {cut}");
        }

        // Importing again neither loses the old saves nor trips over what the cut left.
        import(&store, &restored_pick()).unwrap();
        assert_eq!(snapshot(&saves), files(NEW_SAVES), "cut {cut}");
        let kept = if restored { NEW_SAVES } else { OLD_SAVES };
        assert_eq!(snapshot(&backup), files(kept), "cut {cut}");
        assert_eq!(leftovers(&temp), Vec::<String>::new(), "cut {cut}");
    }
}

#[test]
fn a_power_cut_during_a_first_import_leaves_no_saves_or_the_new_ones() {
    let new = &[NEW_SAVES[0], NEW_SAVES[2]];
    for cut in 0.. {
        let temp = TempDir::new();
        let store = temp.store();
        if !import_cut_before(&store, &restored_pick(), cut) {
            break;
        }
        let saves = temp.0.join("Saves/game");
        if saves.is_dir() {
            let found = snapshot(&saves);
            assert!(found.is_empty() || found == files(new), "cut {cut}");
        }
        import(&store, &restored_pick()).unwrap();
        assert_eq!(snapshot(&saves), files(new), "cut {cut}");
    }
}

#[test]
fn a_failed_import_after_a_power_cut_finds_the_saves_put_back() {
    let temp = saves_and_an_earlier_backup();
    let store = temp.store();
    // Cut between the two renames of the swap: no save folder is there.
    assert!(!import_cut_before(&store, &restored_pick(), usize::MAX));
    let into_place = STEPS.with_borrow(|steps| {
        steps
            .iter()
            .position(|(operation, path)| {
                operation == "rename" && *path == temp.0.join("Saves/game")
            })
            .unwrap()
    });

    let temp = saves_and_an_earlier_backup();
    let store_cut = temp.store();
    assert!(import_cut_before(&store_cut, &restored_pick(), into_place));
    assert!(!temp.0.join("Saves/game").exists());
    let cancel = AtomicBool::new(true);
    let cancelled = store_cut.import(&restored_pick(), "game", &options(&cancel), &|_| {});
    assert_eq!(cancelled, Err(SaveError::Cancelled));
    assert_eq!(snapshot(&temp.0.join("Saves/game")), files(OLD_SAVES));
}

#[test]
fn everything_that_is_swapped_is_on_disk_before_the_swap() {
    let temp = saves_and_an_earlier_backup();
    assert!(!import_cut_before(
        &temp.store(),
        &restored_pick(),
        usize::MAX
    ));
    let steps = STEPS.with_borrow(Clone::clone);
    let at = |operation: &str, path: PathBuf, from: usize| {
        steps
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, (done, on))| done == operation && *on == path)
            .map(|(index, _)| index)
            .unwrap_or_else(|| panic!("no {operation} of {} after step {from}", path.display()))
    };
    let (saves_root, backup_root) = (temp.0.join("Saves"), temp.0.join("SavesBackup"));
    let merged = saves_root.join(".merged-game");
    let aside = at("rename", backup_root.join(".replaced-game"), 0);
    let to_backup = at("rename", backup_root.join("game"), aside);
    let into_place = at("rename", saves_root.join("game"), to_backup);

    for (name, _) in NEW_SAVES {
        assert!(at("sync", merged.join(name), 0) < aside, "{name}");
    }
    for (name, _) in OLD_SAVES {
        assert!(at("sync", saves_root.join("game").join(name), 0) < aside);
    }
    assert!(at("sync", merged.join("Save"), 0) < aside);
    assert!(at("sync", merged.clone(), 0) < aside);
    // The backup's name is on disk before the new folder takes the old one's place, and that one
    // before the older backup goes.
    assert!(at("sync", backup_root.clone(), to_backup) < into_place);
    assert!(at("sync", saves_root.clone(), to_backup) < into_place);
    let removed = at("remove", backup_root.join(".replaced-game"), into_place);
    assert!(at("sync", saves_root.clone(), into_place) < removed);
}

#[test]
fn a_store_of_a_save_folder_touches_nothing_else_of_the_game() {
    let temp = TempDir::new();
    temp.write("mine/Data.wolf", b"game");
    temp.write("mine/Save/SaveData01.sav", b"old");
    let game = temp.0.join("mine");
    let save = game.join("Save");
    let store = SaveStore::for_save_folder(&save, game.join("Save.backup"));
    assert_eq!(store.summary("game").files, 1);
    let exported = export_bytes(&store);
    let source = MemorySource::new(&[("Save/SaveData01.sav", b"new")]);
    import(&store, &source).unwrap();
    assert_eq!(fs::read(save.join("SaveData01.sav")).unwrap(), b"new");
    assert_eq!(fs::read(game.join("Data.wolf")).unwrap(), b"game");
    store.undo("game").unwrap();
    assert_eq!(fs::read(save.join("SaveData01.sav")).unwrap(), b"old");
    let names: Vec<_> = fs::read_dir(&game)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let name = b"Save/SaveData01.sav";
    assert!(exported.windows(name.len()).any(|bytes| bytes == name));
}

#[test]
fn a_store_of_a_folder_holding_save_keeps_the_layout() {
    let temp = TempDir::new();
    temp.write("x.saves/Save/SaveData01.sav", b"old");
    let saves = temp.0.join("x.saves");
    let store = SaveStore::for_folder(&saves, temp.0.join("x.saves.backup"));
    let source = MemorySource::new(&[("Save/SaveData01.sav", b"new")]);
    import(&store, &source).unwrap();
    assert_eq!(fs::read(saves.join("Save/SaveData01.sav")).unwrap(), b"new");
}
