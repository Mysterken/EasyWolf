//! The v2 game v2.08 `Data.wolf` (`.targets/mad_father`, `DXArchive` v3, not
//! checked in): the archive opens and its files read by path. Skipped when absent.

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
    assert_eq!(archive.names().count(), 877);
    for dir in ["BasicData/", "BGM/", "MapData/", "Picture/"] {
        assert!(
            archive.names().any(|name| name.starts_with(dir)),
            "no entry under {dir}"
        );
    }
}

#[test]
fn game_dat_reads_and_parses() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    let game_dat = archive
        .read(&bytes, "BasicData/Game.dat")
        .expect("read Game.dat");
    assert_eq!(game_dat.len(), 29163);
    WolfGameDat::from_bytes(&game_dat).expect("parse Game.dat");
}

#[test]
fn ogg_music_reads_with_its_container_magic() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    let archive = WolfArchive::open(&bytes).expect("open Data.wolf");
    let ogg = archive
        .read(&bytes, "BGM/[HMIX]思い出.ogg")
        .expect("read the BGM");
    assert_eq!(ogg.len(), 1_810_960);
    assert_eq!(&ogg[..4], b"OggS");
}

#[test]
fn a_wrong_password_does_not_open_the_archive() {
    let Some(bytes) = archive_bytes() else {
        return;
    };
    assert!(matches!(
        WolfArchive::open_with_password(&bytes, b"not the password"),
        Err(WolfArchiveError::InvalidMagic(_))
    ));
}
