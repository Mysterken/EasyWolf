// crates/wolf-parsers/tests/dxa_v6_test.rs
//! The archives of `DXArchive` v6 under `.targets/woditor_games` (not checked
//! in): each opens, every file read decodes to the size its record names, and
//! the game's `Game.dat` parses. The archives are found by their headers,
//! never by the title of their game. Archives that are absent are skipped.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wolf_parsers::{ByteSource, WolfArchive, WolfGameDat};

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

/// Every `.wolf` file one or two folders below the games.
fn archives() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![(games(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() && depth < 2 {
                stack.push((path, depth + 1));
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wolf"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The first 64 bytes of the file at `path`.
fn head(path: &Path) -> Option<[u8; 64]> {
    let mut head = [0u8; 64];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    Some(head)
}

/// Opens `path` and reads its files (every seventh in a big archive) to
/// their recorded sizes. Returns the archive and how many files it holds.
fn read_all(path: &Path) -> (WolfArchive, usize) {
    let source = FileSource::open(path).expect("open the archive");
    let archive = WolfArchive::open_source(&source, None)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let names: Vec<&str> = archive.names().collect();
    let count = names.len();
    let step = if source.len() > SAMPLED_ABOVE { 7 } else { 1 };
    for name in names.into_iter().step_by(step) {
        // `read_source` fails unless the file decodes to its recorded size.
        archive
            .read_source(&source, name)
            .unwrap_or_else(|error| panic!("{}: {name}: {error}", path.display()));
    }
    (archive, count)
}

/// Parses the archive's `Game.dat`, if it holds one.
fn parse_game_dat(path: &Path, archive: &WolfArchive) -> bool {
    let source = FileSource::open(path).expect("open the archive");
    let name = archive.names().find(|name| {
        name.rsplit('/')
            .next()
            .is_some_and(|last| last.eq_ignore_ascii_case("Game.dat"))
    });
    let Some(name) = name else { return false };
    let bytes = archive
        .read_source(&source, name)
        .unwrap_or_else(|error| panic!("{}: {name}: {error}", path.display()));
    WolfGameDat::from_bytes(&bytes)
        .unwrap_or_else(|error| panic!("{}: {name}: {error}", path.display()));
    true
}

#[test]
fn the_v6_archives_open_and_read_to_their_recorded_size() {
    // A v6 archive hides its magic like a v3 one, so what the defaults open
    // here and is not v8 is the v3 and v6 families together; the v6 ones are
    // told by their file counts.
    let candidates: Vec<PathBuf> = archives()
        .into_iter()
        .filter(|path| head(path).is_some_and(|head| !head.starts_with(b"DX\x08\x00")))
        .collect();
    if candidates.is_empty() {
        eprintln!("skipped: no v3 or v6 .wolf under {}", games().display());
        return;
    }
    let mut counts = Vec::new();
    let mut parsed = 0;
    for path in &candidates {
        let source = FileSource::open(path).expect("open the archive");
        match WolfArchive::open_source(&source, None) {
            Ok(_) => {}
            // A creator's own password: not read without it.
            Err(wolf_parsers::WolfArchiveError::NeedsKey) => continue,
            Err(error) => panic!("{}: {error}", path.display()),
        }
        let (archive, count) = read_all(path);
        counts.push(count);
        if parse_game_dat(path, &archive) {
            parsed += 1;
        }
    }
    eprintln!(
        "{} v3 or v6 archives read, {parsed} Game.dat parsed",
        counts.len()
    );
    // The two v6 archives hold 220 and 2,728 files (230 and 2,754 records,
    // directories included).
    for expected in [220, 2728] {
        assert!(counts.contains(&expected), "no archive of {expected} files");
    }
}
