// crates/wolf-parsers/tests/v350_archive_test.rs
//! The archives of Editor v3.50 (`DXArchive` v8, crypt version `0x15E`) under
//! `.targets/woditor_games` (not checked in): each opens, every file read
//! decodes to the size its record names, and the data files inside parse.
//! The archives are found by the crypt version in their header, never by the
//! title of their game. Archives that are absent are skipped.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wolf_parsers::protection::strip_notice;
use wolf_parsers::{
    ByteSource, WolfArchive, WolfCommonEventData, WolfDatabaseDat, WolfGameDat, WolfTileSetData,
};

/// The crypt version of Editor v3.50, in the high half of header bytes `44..48`.
const CRYPT_VERSION_V35: u32 = 0x15E;

/// Where the version byte of a `CommonEvent.dat` sits once the notice is
/// stripped: the indicator, then the 9-byte magic.
const COMMON_EVENT_VERSION_AT: usize = 10;

/// The newest `CommonEvent.dat` version the parser reads. The data files of
/// the Pro editor's builds carry a newer one, whose layout is not specified.
const COMMON_EVENT_NEWEST_READ: u8 = 0x93;

/// Archives longer than this have every seventh file read.
const SAMPLED_ABOVE: u64 = 64 << 20;

/// A file read by position.
struct FileSource {
    file: Mutex<File>,
    len: u64,
}

impl FileSource {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            file: Mutex::new(file),
            len,
        })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut file = self.file.lock().expect("not poisoned");
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }
}

fn games() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/woditor_games")
}

/// The crypt version named by the header of the archive at `path`, if it is
/// a v8 archive.
fn crypt_version(path: &Path) -> Option<u32> {
    let mut head = [0u8; 64];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    head.starts_with(b"DX\x08\x00")
        .then(|| u32::from_le_bytes([head[44], head[45], head[46], head[47]]) >> 16)
}

/// Every `.wolf` file of crypt version `0x15E`, one folder below the games.
fn v350_archives() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(folders) = std::fs::read_dir(games()) else {
        return found;
    };
    for folder in folders.flatten() {
        let Ok(files) = std::fs::read_dir(folder.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let is_archive = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wolf"));
            if is_archive && crypt_version(&path) == Some(CRYPT_VERSION_V35) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The archive's file whose name ends in `file_name`, ASCII case aside.
fn find<'a>(archive: &'a WolfArchive, file_name: &str) -> Option<&'a str> {
    archive.names().find(|name| {
        name.rsplit('/')
            .next()
            .is_some_and(|last| last.eq_ignore_ascii_case(file_name))
    })
}

#[test]
fn every_v350_archive_opens_and_its_files_read_to_their_recorded_size() {
    let found = v350_archives();
    if found.is_empty() {
        eprintln!("skipped: no v3.50 .wolf under {}", games().display());
        return;
    }
    for path in &found {
        let source = FileSource::open(path).expect("open the archive");
        let archive = WolfArchive::open_source(&source, None)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let names: Vec<&str> = archive.names().collect();
        assert!(!names.is_empty(), "{}: no files", path.display());
        // `read_source` fails unless a file decodes to the size its record
        // names, so a wrong key or window shows in the first file read.
        let step = if source.len() > SAMPLED_ABOVE { 7 } else { 1 };
        for name in names.into_iter().step_by(step) {
            archive
                .read_source(&source, name)
                .unwrap_or_else(|error| panic!("{}: {name}: {error}", path.display()));
        }
    }
    eprintln!("{} v3.50 archives read", found.len());
}

#[test]
fn the_data_files_of_a_v350_archive_parse() {
    let found = v350_archives();
    if found.is_empty() {
        eprintln!("skipped: no v3.50 .wolf under {}", games().display());
        return;
    }
    let mut parsed = 0;
    let mut newer_common_events = 0;
    for path in &found {
        let source = FileSource::open(path).expect("open the archive");
        let archive = WolfArchive::open_source(&source, None)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let read = |file_name: &str| {
            find(&archive, file_name).map(|name| {
                archive
                    .read_source(&source, name)
                    .unwrap_or_else(|error| panic!("{}: {name}: {error}", path.display()))
            })
        };
        if let Some(bytes) = read("Game.dat") {
            WolfGameDat::from_bytes(&bytes)
                .unwrap_or_else(|error| panic!("{}: Game.dat: {error}", path.display()));
            parsed += 1;
        }
        if let Some(bytes) = read("CommonEvent.dat") {
            let version = strip_notice(&bytes).get(COMMON_EVENT_VERSION_AT).copied();
            if version.is_some_and(|version| version > COMMON_EVENT_NEWEST_READ) {
                newer_common_events += 1;
            } else {
                WolfCommonEventData::from_bytes(&bytes)
                    .unwrap_or_else(|error| panic!("{}: CommonEvent.dat: {error}", path.display()));
                parsed += 1;
            }
        }
        if let Some(bytes) = read("DataBase.dat") {
            WolfDatabaseDat::from_bytes(&bytes)
                .unwrap_or_else(|error| panic!("{}: DataBase.dat: {error}", path.display()));
            parsed += 1;
        }
        if let Some(bytes) = read("TileSetData.dat") {
            WolfTileSetData::from_bytes(&bytes)
                .unwrap_or_else(|error| panic!("{}: TileSetData.dat: {error}", path.display()));
            parsed += 1;
        }
    }
    eprintln!(
        "{parsed} data files parsed from {} archives; {newer_common_events} CommonEvent.dat \
         of a newer version than {COMMON_EVENT_NEWEST_READ:#04X} not read",
        found.len()
    );
}
