//! The protect targets (`Game.dat`, `CommonEvent.dat`, `TileSetData.dat`, the
//! databases, `MapTree.dat`) read when plain, with or without the notice the
//! editor writes before an archive's data files, and are refused as protected
//! when their indicator is one the free editor never writes. The files are
//! the synthetic blank project of the editor.

use std::path::PathBuf;

use wolf_parsers::protection::{PROTECTED_MESSAGE, dat_is_protected};
use wolf_parsers::{
    MapTree, ParserError, WolfCommonEventData, WolfDatabaseDat, WolfGameDat, WolfTileSetData,
};

const NOTICE: &[u8] = b"Extracting data from encrypted files violates the guidelines.\0";

fn read(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/blank_project/Data/BasicData")
        .join(name);
    std::fs::read(path).expect("fixture")
}

/// Each protect target: its file, and whether its bytes parse.
fn parses(name: &str, bytes: &[u8]) -> Result<(), ParserError> {
    match name {
        "Game.dat" => WolfGameDat::from_bytes(bytes).map(drop),
        "CommonEvent.dat" => WolfCommonEventData::from_bytes(bytes).map(drop),
        "TileSetData.dat" => WolfTileSetData::from_bytes(bytes).map(drop),
        "DataBase.dat" => WolfDatabaseDat::from_bytes(bytes).map(drop),
        "MapTree.dat" => MapTree::from_bytes(bytes).map(drop),
        other => panic!("{other}"),
    }
}

const TARGETS: [&str; 5] = [
    "Game.dat",
    "CommonEvent.dat",
    "TileSetData.dat",
    "DataBase.dat",
    "MapTree.dat",
];

#[test]
fn plain_files_read_with_or_without_the_notice() {
    for name in TARGETS {
        let plain = read(name);
        parses(name, &plain).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut noticed = NOTICE.to_vec();
        noticed.extend_from_slice(&plain);
        parses(name, &noticed).unwrap_or_else(|e| panic!("{name} with notice: {e}"));
        assert!(!dat_is_protected(&plain), "{name}");
    }
}

#[test]
fn an_unknown_indicator_is_refused_as_protected() {
    for name in TARGETS {
        let mut flagged = read(name);
        flagged[0] = 0x01;
        assert!(
            dat_is_protected(&flagged) || name == "MapTree.dat",
            "{name}"
        );
        let error = parses(name, &flagged).expect_err(name);
        assert!(error.is_protected(), "{name}: {error}");
        assert_eq!(error.to_string(), PROTECTED_MESSAGE, "{name}");

        // After the notice the indicator is looked for just the same.
        let mut noticed = NOTICE.to_vec();
        noticed.extend_from_slice(&flagged);
        let error = parses(name, &noticed).expect_err(name);
        assert!(error.is_protected(), "{name} with notice: {error}");
    }
}

#[test]
fn a_zero_indicator_with_a_bad_magic_is_corrupt_not_protected() {
    let mut bytes = read("Game.dat");
    bytes[1] = b'X';
    let error = WolfGameDat::from_bytes(&bytes).unwrap_err();
    assert!(!error.is_protected(), "{error}");
}
