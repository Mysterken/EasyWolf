//! A registry that reads more archive names than `.wolf`: the name-only checks (finding the
//! `Data` folder, refusing a protection's renamed archives, planning an import) ask it, so its
//! games are found and not refused. With the built-in names nothing changes.

use super::test_support::{registry_reading, zip};
use super::*;
use crate::containers::{ArchiveNames, ContainerRegistry};
use pretty_assertions::assert_eq;

fn reads_data() -> ContainerRegistry {
    registry_reading("data")
}

/// A game whose `Data` folder holds `.data` archives beside a `GamePro.exe`.
const GAME: [&str; 5] = [
    "Game/GamePro.exe",
    "Game/Data/BasicData.data",
    "Game/Data/MapData.data",
    "Game/Data/SE.data",
    "Game/Data/Game.data",
];

fn paths() -> Vec<String> {
    GAME.iter().map(|path| (*path).to_owned()).collect()
}

#[test]
fn the_names_a_registry_reads_are_its_in_game_archives() {
    let registry = reads_data();
    let names = ArchiveNames::of(&registry);
    assert!(names.reads("Data/BasicData.data"));
    assert!(names.reads("Data.wolf"));
    assert!(
        !names.reads("Game.zip"),
        "a package of a whole game is no in-game archive"
    );
    assert!(!ArchiveNames::BUILTIN.reads("Data/BasicData.data"));
    assert!(ArchiveNames::BUILTIN.reads("BasicData.WOLF"));
    let builtin = ContainerRegistry::builtin();
    assert!(!ArchiveNames::of(&builtin).reads("Data/BasicData.data"));
}

#[test]
fn a_data_folder_of_archives_a_registry_reads_is_the_data_root() {
    let registry = reads_data();
    assert_eq!(
        find_data_root_reading(GAME, ArchiveNames::of(&registry)),
        DataRoot {
            prefix: "Game/Data/".to_owned(),
            kind: RootKind::Archive,
        }
    );
    assert_eq!(find_data_root(GAME).kind, RootKind::Unknown);
}

#[test]
fn renamed_archives_a_registry_reads_are_not_refused() {
    let registry = reads_data();
    assert_eq!(
        refusal_for_paths_reading(&paths(), ArchiveNames::of(&registry)),
        None
    );
    assert_eq!(refusal_for_paths(&paths()), Some(Refusal::Protected));
    // A single renamed `Data.<ext>` beside `GamePro.exe`, the other packaging.
    let single = vec!["G/GamePro.exe".to_owned(), "G/Data.data".to_owned()];
    assert_eq!(
        refusal_for_paths_reading(&single, ArchiveNames::of(&registry)),
        None
    );
    assert_eq!(refusal_for_paths(&single), Some(Refusal::Protected));
    // What the registry does not read is still refused.
    let other = vec![
        "G/GamePro.exe".to_owned(),
        "G/Data/BasicData.bin".to_owned(),
    ];
    assert_eq!(
        refusal_for_paths_reading(&other, ArchiveNames::of(&registry)),
        Some(Refusal::Protected)
    );
}

#[test]
fn the_import_plan_copies_the_archives_a_registry_reads() {
    let registry = reads_data();
    let plan = import_plan_reading(&paths(), ArchiveNames::of(&registry)).expect("a game");
    let mut copied: Vec<&str> = plan.copies.iter().map(|(_, to)| to.as_str()).collect();
    copied.sort_unstable();
    assert_eq!(
        copied,
        ["BasicData.data", "Game.data", "MapData.data", "SE.data"]
    );
    assert_eq!(import_plan(&paths()), None);
}

#[test]
fn a_zip_of_archives_a_registry_reads_is_ingested() {
    let entries: Vec<(&[u8], &[u8], bool)> = GAME
        .iter()
        .map(|path| (path.as_bytes(), &b"x"[..], false))
        .collect();
    let bytes = zip(&entries);
    let registry = reads_data();
    let loaded = load_zip_reading(&bytes, ArchiveNames::of(&registry)).expect("the game");
    let mut names = loaded.files.list("");
    names.sort();
    assert_eq!(
        names,
        ["BasicData.data", "Game.data", "MapData.data", "SE.data"]
    );
    assert_eq!(
        load_zip(&bytes).map(|_| ()),
        Err(SideloadError::new(Refusal::Protected.to_string()))
    );
}

#[test]
fn a_folder_of_archives_a_registry_reads_is_found_on_disk() {
    let root = std::env::temp_dir().join(format!("easywolf-archive-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for path in GAME {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"x").unwrap();
    }
    let registry = reads_data();
    let names = ArchiveNames::of(&registry);
    let game = locate_game_dir_reading(&root, names).expect("the game");
    assert_eq!(game.data_dir, root.join("Game/Data"));
    assert_eq!(game.kind, RootKind::Archive);
    assert_eq!(disk_refusal_reading(&root, names), None);
    assert_eq!(locate_game_dir(&root).map(|game| game.data_dir), None);
    assert_eq!(disk_refusal(&root), Some(Refusal::Protected));
    // The library lists it as one of its games.
    let listed = crate::library::scan_dirs_reading(std::slice::from_ref(&root), &[], names);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].source_path, root.join("Game"));
    assert!(crate::library::scan_dirs(std::slice::from_ref(&root), &[]).is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}
