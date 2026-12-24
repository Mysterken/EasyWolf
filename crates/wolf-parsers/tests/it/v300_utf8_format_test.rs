//! The UTF-8 3.x format: every data file of the committed `blank_project`
//! fixture parses, and an archive of audio entries reads back byte for byte (the archive is a
//! synthetic one; the archive formats are covered in `archive_key_config_test`).

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    WolfArchive, WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfMap,
    WolfTileSetData,
};

use crate::archive_key_config_test::{PLACEHOLDER, v3_archive};

fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/blank_project/Data"))
}

fn basic(name: &str) -> Option<Vec<u8>> {
    let dir = data_dir()?;
    Some(std::fs::read(dir.join("BasicData").join(name)).expect("read BasicData file"))
}

#[test]
fn game_dat_utf8_parses() {
    let Some(bytes) = basic("Game.dat") else {
        return;
    };
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");
    assert!(game.is_utf8);
    assert_eq!(game.footer_byte, 0xC4);
    assert_eq!(game.title.as_str(), "EasyWolf Blank Project");
    // An unprotected project carries no data-encryption key.
    assert!(
        game.decrypt_key.is_empty(),
        "decrypt key {:?}",
        game.decrypt_key
    );
}

#[test]
fn common_events_parse() {
    let Some(bytes) = basic("CommonEvent.dat") else {
        return;
    };
    let data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");
    assert!(data.is_utf8);
    assert_eq!(data.events.len(), 10);
    assert_eq!(data.footer_byte, 0x92);
}

#[test]
fn tileset_data_parses() {
    let Some(bytes) = basic("TileSetData.dat") else {
        return;
    };
    let tilesets = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");
    assert!(tilesets.is_utf8);
    assert_eq!(tilesets.version, 0xD3);
    assert_eq!(tilesets.tilesets.len(), 3);
}

#[test]
fn databases_parse_and_merge() {
    for name in ["SysDatabase", "DataBase", "CDataBase"] {
        let Some(dat) = basic(&format!("{name}.dat")) else {
            return;
        };
        let project = basic(&format!("{name}.project")).expect("project");
        let parsed =
            WolfDatabaseDat::from_bytes(&dat).unwrap_or_else(|e| panic!("{name}.dat: {e}"));
        assert!(parsed.is_utf8, "{name}.dat");
        assert!(
            matches!(parsed.version, 0xC3 | 0xC4),
            "{name}.dat footer {:#04X}",
            parsed.version
        );
        let merged =
            WolfDatabase::from_bytes(&project, &dat).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(merged.types.len(), parsed.types.len(), "{name}");
    }
}

#[test]
fn every_map_parses() {
    let Some(dir) = data_dir() else {
        return;
    };
    let mut count = 0;
    for entry in std::fs::read_dir(dir.join("MapData")).expect("MapData") {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "mps") {
            let bytes = std::fs::read(&path).expect("read map");
            WolfMap::from_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            count += 1;
        }
    }
    assert_eq!(count, 1);
}

#[test]
fn an_archive_reads_its_audio_entries_by_name() {
    let ogg = [b"OggS".as_slice(), &[0x00, 0x02, 0x10, 0x20]].concat();
    let wav = [b"RIFF".as_slice(), &[0x24, 0x00, 0x00, 0x00], b"WAVE"].concat();
    let bytes = v3_archive(
        &PLACEHOLDER,
        &[("BGS_Outside.ogg", &ogg), ("SFX_box.wav", &wav)],
    );
    let archive = WolfArchive::open_with(&bytes, Some(&PLACEHOLDER)).expect("open the archive");
    assert_eq!(archive.names().count(), 2);

    let read = archive.read(&bytes, "BGS_Outside.ogg").expect("read ogg");
    assert_eq!(read, ogg);
    assert_eq!(&read[..4], b"OggS");
    let read = archive.read(&bytes, "sfx_box.WAV").expect("read wav");
    assert_eq!(read, wav);
    assert_eq!(&read[..4], b"RIFF");
    assert!(archive.read(&bytes, "missing.ogg").is_err());
}
