//! The UTF-8 3.x format: every data file of the committed `blank_project`
//! fixture parses. The `SE.wolf` archive check runs only beside a local game
//! that ships one; the archive reader itself is covered by synthetic archives
//! in `wolf_archive`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    WolfArchive, WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfMap,
    WolfTileSetData,
};

fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/blank_project/Data"))
}

/// A local game that ships `Data/SE.wolf` (`.targets`, not checked in).
fn archive_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mayoroba/Data");
    if dir.is_dir() {
        Some(dir)
    } else {
        eprintln!("skipped: {} not found", dir.display());
        None
    }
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
    assert_eq!(game.title.as_str(), "New Game");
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
fn v300_utf8_se_wolf_archive_extracts_sfx() {
    let Some(dir) = archive_dir() else {
        return;
    };
    let path = dir.join("SE.wolf");
    if !path.is_file() {
        eprintln!("skipped: {} not found", path.display());
        return;
    }
    let bytes = std::fs::read(&path).expect("read SE.wolf");
    let archive = WolfArchive::open(&bytes).expect("open SE.wolf");
    assert_eq!(archive.entries().len(), 70);

    let ogg = archive
        .extract(&bytes, "BGS_Amusementpark_Outside.ogg")
        .expect("extract ogg");
    assert_eq!(ogg.len(), 885_234);
    assert_eq!(&ogg[..4], b"OggS");

    let wav = archive
        .extract(&bytes, "FCSFX_box.wav")
        .expect("extract wav");
    assert_eq!(wav.len(), 33_228);
    assert_eq!(&wav[..4], b"RIFF");

    // Every record decodes to its declared size.
    for entry in archive.entries() {
        let data = archive
            .extract(&bytes, &entry.name)
            .unwrap_or_else(|e| panic!("extract {}: {e}", entry.name));
        assert_eq!(data.len() as u64, entry.data_size, "{}", entry.name);
    }
}
