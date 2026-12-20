//! How the version of a game's `Game.exe` reaches the engine from every way a game is opened:
//! a folder, a zip or a drop, and a copy that keeps only the record of it. All synthetic.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use pretty_assertions::assert_eq;
use wolf_parsers::pe_icon::fixture::synthetic_pe;
use wolf_parsers::pe_version::EXE_VERSION_RECORD;
use wolf_parsers::pe_version::fixture::synthetic_version_pe;

use crate::import::test_support::MemorySource;
use crate::import::{ImportError, ImportOptions, import_game};
use crate::sideload::load_zip;
use crate::sideload::test_support::zip;
use crate::{AssetLoader, ContainerRegistry, EngineHost, GameFiles, MemoryFiles, open_dir_files};

/// A fresh directory under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-exe-version-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn import(source: &MemorySource, library: &Path, slug: &str) -> Result<PathBuf, ImportError> {
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: &|_| Some(u64::MAX),
    };
    import_game(source, library, slug, &options, &|_| {})
}

fn magic_of(files: Arc<dyn GameFiles>) -> Option<u16> {
    AssetLoader::load_from(Some(files))
        .system_info
        .executable_save_magic
}

fn magic_in(data_dir: &Path) -> Option<u16> {
    magic_of(open_dir_files(data_dir))
}

#[test]
fn the_record_among_the_data_files_sets_the_executables_magic() {
    let mut files = MemoryFiles::new();
    assert_eq!(magic_of(Arc::new(files.clone())), None);
    files.insert(EXE_VERSION_RECORD, b"3.346\n".to_vec());
    assert_eq!(magic_of(Arc::new(files)), Some(0x91));
}

#[test]
fn the_engine_writes_saves_with_the_magic_the_game_was_loaded_with() {
    let mut files = MemoryFiles::new();
    files.insert(EXE_VERSION_RECORD, b"3.303\n".to_vec());
    let host = EngineHost::new(AssetLoader::load_from(Some(Arc::new(files))));
    assert_eq!(host.events.world.saves.executable_magic(), Some(0x8F));
}

fn recorded_version(data_dir: &Path) -> Option<Vec<u8>> {
    open_dir_files(data_dir).read(EXE_VERSION_RECORD)
}

#[test]
fn renamed_game_exe_version_is_detected_when_game_exe_absent() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Other.dat", b"x");
    temp.write("Game/Config.exe", &synthetic_version_pe(3, 170));
    temp.write("Game/ゲームスタート.exe", &synthetic_version_pe(3, 175));
    let data = temp.0.join("Game/Data");
    assert_eq!(recorded_version(&data), Some(b"3.175\n".to_vec()));
}

#[test]
fn game_exe_takes_precedence_over_renamed_exe() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Other.dat", b"x");
    temp.write("Game/ゲームスタート.exe", &synthetic_version_pe(3, 175));
    temp.write("Game/Game.exe", &synthetic_version_pe(3, 691));
    let data = temp.0.join("Game/Data");
    assert_eq!(recorded_version(&data), Some(b"3.691\n".to_vec()));
}

#[test]
fn config_and_editor_exes_are_ignored() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Other.dat", b"x");
    temp.write("Game/Config.exe", &synthetic_version_pe(3, 170));
    temp.write("Game/Editor 2.24Z.exe", &synthetic_version_pe(2, 24));
    let data = temp.0.join("Game/Data");
    assert_eq!(recorded_version(&data), None);
}

#[test]
fn a_game_folder_gives_the_version_of_its_game_exe_else_its_gamepro_exe() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Other.dat", b"x");
    let data = temp.0.join("Game/Data");
    assert_eq!(magic_in(&data), None);
    // Names are matched in any case.
    temp.write("Game/gamepro.EXE", &synthetic_version_pe(3, 599));
    assert_eq!(magic_in(&data), Some(0x99));
    temp.write("Game/Game.exe", &synthetic_version_pe(3, 346));
    assert_eq!(magic_in(&data), Some(0x91));
    // An executable that names no v3 build (the engine's own, beside a packaged game) is
    // passed over.
    temp.write("Game/Game.exe", &synthetic_version_pe(0, 2));
    assert_eq!(magic_in(&data), Some(0x99));
    // The record of a copy or a package wins over any executable beside it.
    temp.write(&format!("Game/Data/{EXE_VERSION_RECORD}"), b"3.311\n");
    assert_eq!(magic_in(&data), Some(0x90));
}

/// The v2.02a and v2.10 `Game.exe` name the file version `1.0`: it sets no save magic (their
/// saves follow `Game.dat`) but turns on their system variable gate, and a copy records it.
#[test]
fn a_pre_v220_game_exe_is_recorded_and_sets_its_system_variable_gate() {
    let gate = |data: &Path| {
        AssetLoader::load_from(Some(open_dir_files(data)))
            .system_info
            .compat
            .pre_v220_system_variables
    };
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Other.dat", b"x");
    let data = temp.0.join("Game/Data");
    assert!(!gate(&data), "no executable");
    temp.write("Game/Game.exe", &synthetic_version_pe(2, 24));
    assert!(!gate(&data), "a v2.24 executable");
    temp.write("Game/Game.exe", &synthetic_version_pe(1, 0));
    assert!(gate(&data));
    assert_eq!(magic_in(&data), None);
    assert_eq!(
        open_dir_files(&data).read(EXE_VERSION_RECORD).as_deref(),
        Some(&b"1.0\n"[..])
    );
}

#[test]
fn a_game_packed_in_archives_gives_the_version_of_the_game_exe_beside_them() {
    let temp = TempDir::new();
    temp.write("Game/Data.wolf", b"not an archive");
    temp.write("Game/Game.exe", &synthetic_version_pe(3, 396));
    assert_eq!(magic_in(&temp.0.join("Game")), Some(0x92));
}

#[test]
fn a_data_wolf_given_as_the_data_gives_the_version_recorded_or_found_beside_it() {
    let temp = TempDir::new();
    let archive = temp.0.join("Data.wolf");
    let open = || {
        magic_of(crate::files::beside_data_archive(
            Arc::new(MemoryFiles::new()),
            &archive,
            &temp.0,
            &ContainerRegistry::builtin(),
        ))
    };
    assert_eq!(open(), None);
    temp.write("Game.exe", &synthetic_version_pe(3, 382));
    assert_eq!(open(), Some(0x92));
    temp.write(EXE_VERSION_RECORD, b"3.623\n");
    assert_eq!(open(), Some(0x9B));
}

#[test]
fn a_zip_or_a_drop_records_the_version_of_its_executable() {
    for name in ["G/Game.exe", "G/GamePro.exe"] {
        let exe = synthetic_version_pe(3, 202);
        let archive = zip(&[
            (name.as_bytes(), &exe, true),
            (b"G/Data/BasicData/Game.dat", b"dat", true),
        ]);
        let loaded = load_zip(&archive).unwrap();
        assert_eq!(
            loaded.files.read(EXE_VERSION_RECORD),
            Some(b"3.202\n".to_vec()),
            "{name}"
        );
    }
    // Any other executable, and one without a version, records nothing.
    let other = synthetic_version_pe(3, 202);
    let icon_only = synthetic_pe(b"icon", 4, 4);
    let archive = zip(&[
        (b"G/Editor.exe", &other, true),
        (b"G/Game.exe", &icon_only, true),
        (b"G/Data/BasicData/Game.dat", b"dat", true),
    ]);
    assert_eq!(
        load_zip(&archive).unwrap().files.read(EXE_VERSION_RECORD),
        None
    );
}

#[test]
fn a_zip_served_from_disk_gives_the_version_too() {
    let temp = TempDir::new();
    let exe = synthetic_version_pe(3, 691);
    temp.write(
        "game.zip",
        &zip(&[
            (b"G/Game.exe", &exe, true),
            (b"G/Data/BasicData/Game.dat", b"dat", true),
        ]),
    );
    let game =
        crate::zip_files::open_zip_game(&temp.0.join("game.zip"), &ContainerRegistry::builtin())
            .unwrap();
    assert_eq!(magic_of(game.files), Some(0x9E));
}

#[test]
fn an_import_keeps_the_version_of_the_executable_it_does_not_copy() {
    let exe = synthetic_version_pe(3, 714);
    // Unpacked data, and data packed in a `Data.wolf`.
    for (data_file, data_folder) in [("G/Data/BasicData/Game.dat", "Data"), ("G/Data.wolf", "")] {
        let temp = TempDir::new();
        let source = MemorySource::new(&[("G/Game.exe", &exe), (data_file, b"dat")]);
        let target = import(&source, &temp.0, "game").unwrap();
        assert!(!target.join("Game.exe").exists(), "{data_file}");
        let data = target.join(data_folder);
        assert_eq!(
            std::fs::read(data.join(EXE_VERSION_RECORD)).ok(),
            Some(b"3.714\n".to_vec()),
            "{data_file}"
        );
        assert_eq!(magic_in(&data), Some(0x9F), "{data_file}");
        // Importing the copy again, which has no executable left, keeps the record.
        let record = std::fs::read(data.join(EXE_VERSION_RECORD)).unwrap();
        let record_path = if data_folder.is_empty() {
            format!("G/{EXE_VERSION_RECORD}")
        } else {
            format!("G/Data/{EXE_VERSION_RECORD}")
        };
        let copy = MemorySource::new(&[(data_file, b"dat"), (&record_path, &record)]);
        let again = import(&copy, &temp.0, "again").unwrap();
        assert_eq!(
            magic_in(&again.join(data_folder)),
            Some(0x9F),
            "{data_file}"
        );
    }
}
