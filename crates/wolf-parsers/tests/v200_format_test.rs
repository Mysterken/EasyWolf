//! The v2 game v2.08 (`.targets/mad_father`, WOLF RPG Editor v2.0x, not checked
//! in): every data file parses. Skipped when absent.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfMap, WolfTileSetData,
};

fn data_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mad_father/Data");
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
fn tileset_data_decrypts_with_the_lcg_cipher() {
    let Some(bytes) = basic("TileSetData.dat") else {
        return;
    };
    assert_ne!(bytes[0], 0, "the v2 game's TileSetData.dat is obfuscated");
    let tilesets = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");
    assert_eq!(tilesets.version, 0xD1);
    assert!(!tilesets.is_utf8);
    assert_eq!(tilesets.tilesets.len(), 8);
    assert_eq!(tilesets.tilesets[0].name.as_str(), "内装");
    assert_eq!(
        tilesets.tilesets[0].base_tileset_file.as_str(),
        "MapChip/[メイン]内装.png"
    );
}

#[test]
fn common_events_v8f_parse() {
    let Some(bytes) = basic("CommonEvent.dat") else {
        return;
    };
    let data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");
    assert_eq!(data.events.len(), 91);
    assert_eq!(data.footer_byte, 0x8F);
    assert_eq!(
        data.get_event(33).map(|e| e.name.as_str()),
        Some("オープニング")
    );
}

#[test]
fn game_dat_v2_derives_tile_size_and_resolution() {
    let Some(bytes) = basic("Game.dat") else {
        return;
    };
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");
    assert_eq!(game.footer_byte, 0xC2);
    assert_eq!(game.tile_size, 32);
    assert_eq!((game.resolution_width, game.resolution_height), (640, 480));
    assert!(!game.title.as_str().is_empty());
}

#[test]
fn databases_parse() {
    for name in ["SysDatabase", "DataBase", "CDataBase"] {
        let Some(dat) = basic(&format!("{name}.dat")) else {
            return;
        };
        let project = basic(&format!("{name}.project")).expect("project");
        WolfDatabaseDat::from_bytes(&dat).unwrap_or_else(|e| panic!("{name}.dat: {e}"));
        WolfDatabase::from_bytes(&project, &dat).unwrap_or_else(|e| panic!("{name}: {e}"));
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
    assert!(count > 0);
}
