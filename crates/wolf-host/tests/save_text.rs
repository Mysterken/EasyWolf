//! The text of a Game.exe save is in the game's text encoding, the one `Game.dat` selects: the
//! slot list of a loaded game reads the names, classes and sprites of a save as they were
//! written.
//! Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::DEFAULT_SAVE_PATH;
use wolf_core::{MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// A host for `target`, its save slot 1 the file `save`; `None` when either is absent.
fn host_with_save(target: &str, save: &str) -> Option<EngineHost> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let data = root.join(target).join("Data");
    let file = std::fs::read(root.join(target).join(save)).ok()?;
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    let saves = MemorySaves::new();
    saves.write("Save/SaveData01.sav", &file);
    host.set_save_files(Rc::new(saves));
    Some(host)
}

/// What the slot list of the Sample draws for slot 1: the name, class and sprite of the first
/// character (CDB type 0, row 0, fields 0 to 2) and their level.
fn preview(host: &EngineHost) -> (String, String, String, i32) {
    let saves = &host.events.world.saves;
    let cell = |field: i32| 1_100_000_000 + field;
    (
        saves.string(1, DEFAULT_SAVE_PATH, cell(0)),
        saves.string(1, DEFAULT_SAVE_PATH, cell(1)),
        saves.string(1, DEFAULT_SAVE_PATH, cell(2)),
        saves.int(1, DEFAULT_SAVE_PATH, cell(4)),
    )
}

fn hero(name: &str, class: &str) -> (String, String, String, i32) {
    (
        name.to_owned(),
        class.to_owned(),
        "CharaChip/Chara_Hero3_USM.png".to_owned(),
        1,
    )
}

#[test]
fn the_slot_list_of_v3_and_v300_utf8_shows_japanese_text() {
    for target in ["wolf_game_v3", "mayoroba"] {
        let Some(host) = host_with_save(target, "goldens/Save/SaveData01.sav") else {
            continue;
        };
        assert_eq!(
            preview(&host),
            hero("ヒーローさん", "勇者"),
            "{target}: the slot list preview"
        );
    }
}

#[test]
fn the_slot_list_of_the_sample_is_english() {
    let Some(host) = host_with_save("wolf_game", "goldens/Save/SaveData01.sav") else {
        return;
    };
    assert_eq!(preview(&host), hero("The Hero", "Hero"));
}

#[test]
fn a_shift_jis_game_reads_its_saves_as_shift_jis() {
    let Some(host) = host_with_save("mad_father", "Save/SaveData01.sav") else {
        return;
    };
    let saves = &host.events.world.saves;
    assert_eq!(
        saves.string(1, DEFAULT_SAVE_PATH, 3_000_002),
        "2F:East Hall"
    );
    assert_eq!(saves.encoding(), wolf_parsers::WolfEncoding::ShiftJis);
}
