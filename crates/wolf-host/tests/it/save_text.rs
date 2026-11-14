//! The text of a Game.exe save is in the game's text encoding, the one `Game.dat` selects: the
//! slot list of a loaded game reads the names, classes and sprites of a save as they were
//! written. The official samples write a save through the game's own save command and a fresh
//! host reads it back (UTF-8, Japanese and English); a synthetic Shift-JIS game covers the 2.x
//! encoding. The samples are skipped when not installed (`just setup-samples`).

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::save::DEFAULT_SAVE_PATH;
use wolf_core::{MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, MemoryFiles, open_dir_files};
use wolf_parsers::WolfEncoding;

use crate::support;

const SAVE_FILE: &str = "Save/SaveData01.sav";

/// The bytes of a slot 1 save the sample `sample` writes itself right after it starts.
fn written_by(sample: &str) -> Option<Vec<u8>> {
    let data = crate::fixtures::path(&format!("{sample}/Data"))?;
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    let saves = Rc::new(MemorySaves::new());
    host.set_save_files(saves.clone());
    host.step();
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    Some(saves.read(SAVE_FILE).expect("the save was written"))
}

/// A fresh host of `sample` whose save slot 1 holds `file`.
fn host_with_save(sample: &str, file: &[u8]) -> EngineHost {
    let data = crate::fixtures::at(&format!("{sample}/Data"));
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    let saves = MemorySaves::new();
    saves.write(SAVE_FILE, file);
    host.set_save_files(Rc::new(saves));
    host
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
fn the_slot_list_of_the_ja_sample_shows_japanese_text() {
    let Some(file) = written_by("sample_ja") else {
        return;
    };
    let host = host_with_save("sample_ja", &file);
    assert_eq!(preview(&host), hero("ヒーローさん", "勇者"));
    assert_eq!(host.events.world.saves.encoding(), WolfEncoding::Utf8);
}

#[test]
fn the_slot_list_of_the_en_sample_is_english() {
    let Some(file) = written_by("sample_en") else {
        return;
    };
    let host = host_with_save("sample_en", &file);
    assert_eq!(preview(&host), hero("The Hero", "Hero"));
}

#[test]
fn a_shift_jis_game_reads_its_saves_as_shift_jis() {
    const NAME: &str = "2F:東の広間";
    const VARIABLE: i32 = 3_000_002;
    let game_in = |encoding: WolfEncoding| {
        support::native_host_with(MemoryFiles::new(), 0x7D, |game| {
            game.system_info.text_encoding = encoding;
        })
    };

    let (mut host, saves) = game_in(WolfEncoding::ShiftJis);
    host.step();
    assert!(host.events.world.variables.set_string(VARIABLE, NAME));
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    let slots = &host.events.world.saves;
    assert_eq!(slots.string(1, DEFAULT_SAVE_PATH, VARIABLE), NAME);
    assert_eq!(slots.encoding(), WolfEncoding::ShiftJis);

    // The same file read as UTF-8 is not the name: the text is stored in the game's encoding.
    let (mut utf8_host, _) = game_in(WolfEncoding::Utf8);
    utf8_host.set_save_files(saves);
    let slots = &utf8_host.events.world.saves;
    assert_eq!(slots.encoding(), WolfEncoding::Utf8);
    assert_ne!(slots.string(1, DEFAULT_SAVE_PATH, VARIABLE), NAME);
}
