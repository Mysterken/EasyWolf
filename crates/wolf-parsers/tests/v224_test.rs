//! WRPGE English 2.24Z Sample Game (`.targets/wolf_game_v224`, classic 2.2x
//! uncompressed format, not checked in): every data file parses. Skipped when
//! absent.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfMap, WolfTileSetData,
};

fn data_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v224/Data");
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
fn game_dat_v2_parses() {
    let Some(bytes) = basic("Game.dat") else {
        return;
    };
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");
    assert!(!game.is_utf8);
    assert_eq!(game.footer_byte, 0xC2);
    // The brief named "WOLF RPG Editor"; the file's title string is the Sample Game's.
    assert_eq!(game.title.as_str(), "Wolfarl's Sample Game");
    assert_eq!(game.tile_size, 16);
}

#[test]
fn common_events_parse() {
    let Some(bytes) = basic("CommonEvent.dat") else {
        return;
    };
    let data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");
    assert!(!data.is_utf8);
    assert_eq!(data.events.len(), 220);
    assert!(
        matches!(data.footer_byte, 0x8F | 0x90),
        "unexpected footer {:#04X}",
        data.footer_byte
    );
}

#[test]
fn tileset_data_parses() {
    let Some(bytes) = basic("TileSetData.dat") else {
        return;
    };
    let tilesets = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");
    assert!(!tilesets.is_utf8);
    assert_eq!(tilesets.version, 0xD1);
    assert_eq!(tilesets.tilesets.len(), 6);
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
        assert!(!parsed.is_utf8, "{name}.dat");
        let merged =
            WolfDatabase::from_bytes(&project, &dat).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(merged.types.len(), parsed.types.len(), "{name}");
    }
}

#[test]
fn every_map_parses_without_trailing_bytes() {
    let Some(dir) = data_dir() else {
        return;
    };
    // `WolfMap::from_bytes` rejects any bytes left after the footer, so a
    // successful parse means zero trailing bytes.
    for name in ["Dungeon", "SampleMapA", "SampleMapB", "TitleMap"] {
        let path = dir.join("MapData").join(format!("{name}.mps"));
        let bytes = std::fs::read(&path).expect("read map");
        WolfMap::from_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
}
