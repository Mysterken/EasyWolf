//! A game whose data is split into `Data/*.wolf` archives boots to its title screen. Its start
//! map (map 13) checks the executable version against the game's database (`Sys[115]`), reads the
//! twelve `Data/<Archive>/Version.txt` files that live inside the archives, and switches off two
//! function keys (command 126, device mode); a failed check shows "Client version is not
//! correct" and never leaves. Runs on the split-archive game kept in the frozen `corpus`
//! that starts on map 13 with version 330; skipped without it.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// The map of the title screen (the start map transfers there when every check passes).
const TITLE_MAP: u32 = 9;
/// The map the game starts on.
const START_MAP: u32 = 13;
/// The version the game and its database both report.
const VERSION: i32 = 330;
/// More than a boot takes.
const BOOT_TICKS: u32 = 1200;

/// The split-archive game whose start state matches the constants above, if one is kept locally.
fn split_archive_game() -> Option<EngineHost> {
    let targets = crate::fixtures::root().join("corpus");
    let Ok(entries) = std::fs::read_dir(&targets) else {
        eprintln!("skipped: the corpus is not frozen (tools/freeze_fixtures.py makes it)");
        return None;
    };
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path().join("Data"))
        .filter(|data| data.join("BasicData.wolf").is_file())
        .collect();
    candidates.sort();
    for data in candidates {
        crate::fixtures::verify(&data);
        let files = open_dir_files(&data);
        let host = EngineHost::new(AssetLoader::load_from(Some(Rc::clone(&files))));
        let version = host.events.world.variables.system.get(&115).copied();
        if host.events.map_id == START_MAP && version == Some(VERSION) {
            return Some(host);
        }
    }
    eprintln!("skipped: no split-archive game starts on map {START_MAP}");
    None
}

#[test]
fn the_version_checks_pass_and_the_game_reaches_its_title_screen() {
    let Some(mut host) = split_archive_game() else {
        return;
    };
    assert_eq!(
        host.events.map_id, START_MAP,
        "the game starts on its start map"
    );
    // The two values its first check compares: the game's own version, and the
    // database's `EXEVersion`.
    let system = &host.events.world.variables.system;
    assert_eq!(system.get(&114), Some(&VERSION), "adjusted version");
    assert_eq!(
        system.get(&115),
        Some(&VERSION),
        "the version Game.exe reports"
    );
    let mut reached = false;
    for _ in 0..BOOT_TICKS {
        host.step();
        if host.events.map_id == TITLE_MAP {
            reached = true;
            break;
        }
    }
    let skipped: Vec<String> = host
        .skipped
        .iter()
        .map(|command| host.describe(command))
        .collect();
    assert!(
        reached,
        "the title screen was not reached; skipped {skipped:?}"
    );
    assert_eq!(skipped, Vec::<String>::new(), "unsupported commands");
    assert_eq!(host.faults.len(), 0, "faults: {:?}", host.faults);
    // Command 126 switched off F7 and F9 (DirectInput 65 and 67).
    let keys = host.events.world.key_permissions.key_input;
    assert!(!keys.dik[65] && !keys.dik[67], "F7 and F9 are off");
}
