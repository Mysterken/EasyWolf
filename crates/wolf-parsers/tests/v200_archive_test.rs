//! The v2 game v2.08 `Data.wolf` (`.targets/mad_father`, `DXArchive` v3, not
//! checked in): the archive opens and its files extract. Skipped when absent.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{WolfArchive, WolfArchiveError, WolfGameDat};

fn archive_bytes() -> Option<Vec<u8>> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mad_father/Data.wolf");
    if path.is_file() {
        Some(std::fs::read(path).expect("read Data.wolf"))
    } else {
        eprintln!("skipped: {} not found", path.display());
        None
    }
}

#[test]
fn data_wolf_lists_every_directory() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    assert_eq!(archive.entries().len(), 877);
    for dir in ["BasicData/", "BGM/", "MapData/", "Picture/"] {
        assert!(
            archive.entries().iter().any(|e| e.name.starts_with(dir)),
            "no entry under {dir}"
        );
    }
}

#[test]
fn game_dat_extracts_and_parses() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    let game_dat = archive
        .extract(&bytes, "BasicData/Game.dat")
        .expect("extract Game.dat");
    assert_eq!(game_dat.len(), 29163);
    WolfGameDat::from_bytes(&game_dat).expect("parse extracted Game.dat");
}

#[test]
fn lz_compressed_entry_extracts_to_its_recorded_size() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    let entry = archive
        .entry("BasicData/CDataBase.dat")
        .expect("CDataBase.dat entry");
    assert!(entry.press_data_size.is_some());
    let data = archive
        .extract(&bytes, "BasicData/CDataBase.dat")
        .expect("extract CDataBase.dat");
    assert_eq!(data.len() as u64, entry.data_size);
}

#[test]
fn ogg_music_extracts_with_its_container_magic() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    let ogg = archive
        .extract(&bytes, "BGM/[HMIX]思い出.ogg")
        .expect("extract the BGM");
    assert_eq!(ogg.len(), 1_810_960);
    assert_eq!(&ogg[..4], b"OggS");
}

#[test]
fn a_wrong_key_does_not_open_the_archive() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let key = wolf_parsers::wolf_archive::derive_dxa_key(None);
    assert!(matches!(
        WolfArchive::open_v3(&bytes, &key),
        Err(WolfArchiveError::InvalidMagic(_))
    ));
}

#[test]
fn every_entry_extracts_to_its_recorded_size() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    for entry in archive.entries() {
        let data = archive
            .extract(&bytes, &entry.name)
            .unwrap_or_else(|e| panic!("extract {}: {e}", entry.name));
        assert_eq!(data.len() as u64, entry.data_size, "{}", entry.name);
    }
}
