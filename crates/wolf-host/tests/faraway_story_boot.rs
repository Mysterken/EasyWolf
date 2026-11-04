//! `FarawayStory07606` boots to its title screen. Its `StartMap` (map 13) checks the executable
//! version against the game's database (`Sys[115]`), reads the twelve `Data/<Archive>/Version.txt`
//! files that live inside the split `Data/*.wolf` archives, and switches off two function keys
//! (command 126, device mode); a failed check shows "Client version is not correct" and never
//! leaves. Runs on `.targets/woditor_games/farawaystory`; skipped without it.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// The map of the title screen (`StartMap` transfers there when every check passes).
const TITLE_MAP: u32 = 9;
/// The map the game starts on.
const START_MAP: u32 = 13;
/// More than a boot takes.
const BOOT_TICKS: u32 = 1200;

fn farawaystory() -> Option<EngineHost> {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/woditor_games/farawaystory/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let files = open_dir_files(&data);
    Some(EngineHost::new(AssetLoader::load_from(Some(Rc::clone(
        &files,
    )))))
}

#[test]
fn the_version_checks_pass_and_the_game_reaches_its_title_screen() {
    let Some(mut host) = farawaystory() else {
        return;
    };
    assert_eq!(host.events.map_id, START_MAP, "the game starts on StartMap");
    // The two values its first check compares: the game's own version, and the
    // database's `EXEVersion`.
    let system = &host.events.world.variables.system;
    assert_eq!(system.get(&114), Some(&330), "adjusted version");
    assert_eq!(system.get(&115), Some(&330), "the version Game.exe reports");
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
