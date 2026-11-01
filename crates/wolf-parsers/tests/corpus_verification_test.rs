// crates/wolf-parsers/tests/corpus_verification_test.rs
//! The acceptance gate for every archive generation: the `.wolf` files of the
//! reference games under `.targets/woditor_games` (not checked in, skipped
//! when absent).
//!
//! - Each archive opens with the default keys, except one whose creator set
//!   a password of their own, which must be refused with
//!   [`WolfArchiveError::NeedsKey`] and never bypassed.
//! - Every file read (every seventh in an archive over 64 MiB) decodes to the
//!   size its record names.
//! - The core data files inside parse: `Game.dat`, `DataBase.dat`,
//!   `TileSetData.dat` and `CommonEvent.dat`.
//!
//! The archives are found by their headers, never by the title of their
//! game; the one refused is the one that answers `NeedsKey`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wolf_parsers::{
    ByteSource, WolfArchive, WolfArchiveError, WolfCommonEventData, WolfDatabaseDat, WolfGameDat,
    WolfTileSetData,
};

/// Archives longer than this have every seventh file read.
const SAMPLED_ABOVE: u64 = 64 << 20;

/// How deep below the games folder an archive is looked for: `<game>/Data.wolf`
/// and `<game>/Data/<name>.wolf`.
const MAX_DEPTH: usize = 2;

/// The `.wolf` files of the whole reference corpus.
const CORPUS_ARCHIVES: usize = 83;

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

/// Every `.wolf` file in the games folder and up to [`MAX_DEPTH`] folders
/// below it, in path order.
fn archives() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![(games(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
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

/// The generation an archive's header names. A v3 or v6 `DXArchive` hides its
/// magic, so what is not a v8 header is told apart by the reader itself.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Generation {
    /// `DXArchive` v8 with this crypt version (`0x15E`, `0x14B`, ...).
    V8(u32),
    /// A v3 or v6 `DXArchive`, whose header is hidden.
    Hidden,
}

fn generation(path: &Path) -> Generation {
    let mut head = [0u8; 64];
    let read = File::open(path).and_then(|mut file| file.read_exact(&mut head));
    if read.is_ok() && head.starts_with(b"DX\x08\x00") {
        Generation::V8(u32::from_le_bytes([head[44], head[45], head[46], head[47]]) >> 16)
    } else {
        Generation::Hidden
    }
}

/// The archive's file whose name ends in `file_name`, ASCII case aside.
fn find<'a>(archive: &'a WolfArchive, file_name: &str) -> Option<&'a str> {
    archive.names().find(|name| {
        name.rsplit('/')
            .next()
            .is_some_and(|last| last.eq_ignore_ascii_case(file_name))
    })
}

/// What was done with one archive that opened.
#[derive(Default)]
struct Checked {
    /// Files the archive holds.
    files: usize,
    /// Files read to their recorded size.
    read: usize,
    /// Core data files parsed, by file name.
    parsed: Vec<&'static str>,
    /// What failed, one line each, so a run reports every fault at once.
    failures: Vec<String>,
}

/// Reads the files of the opened archive and parses its core data files.
fn check(path: &Path, source: &FileSource, archive: &WolfArchive) -> Checked {
    let names: Vec<&str> = archive.names().collect();
    let mut checked = Checked {
        files: names.len(),
        ..Checked::default()
    };
    if names.is_empty() {
        checked
            .failures
            .push(format!("{}: no files", path.display()));
        return checked;
    }

    // `read_source` fails unless a file decodes to the size its record
    // names, so a wrong key or window shows in the first file read.
    let step = if source.len() > SAMPLED_ABOVE { 7 } else { 1 };
    for name in names.into_iter().step_by(step) {
        match archive.read_source(source, name) {
            Ok(_) => checked.read += 1,
            Err(error) => checked
                .failures
                .push(format!("{}: {name}: {error}", path.display())),
        }
    }

    for (file_name, parse) in PARSERS {
        let Some(name) = find(archive, file_name) else {
            continue;
        };
        let outcome = archive
            .read_source(source, name)
            .map_err(|error| error.to_string())
            .and_then(|bytes| parse(&bytes));
        match outcome {
            Ok(()) => checked.parsed.push(file_name),
            Err(error) => checked
                .failures
                .push(format!("{}: {file_name}: {error}", path.display())),
        }
    }
    checked
}

/// Parses one data file, keeping only whether it parsed.
type Parse = fn(&[u8]) -> Result<(), String>;

/// The core data files and the parser of each.
const PARSERS: [(&str, Parse); 4] = [
    ("Game.dat", |bytes| {
        WolfGameDat::from_bytes(bytes)
            .map(drop)
            .map_err(|error| error.to_string())
    }),
    ("DataBase.dat", |bytes| {
        WolfDatabaseDat::from_bytes(bytes)
            .map(drop)
            .map_err(|error| error.to_string())
    }),
    ("TileSetData.dat", |bytes| {
        WolfTileSetData::from_bytes(bytes)
            .map(drop)
            .map_err(|error| error.to_string())
    }),
    ("CommonEvent.dat", |bytes| {
        WolfCommonEventData::from_bytes(bytes)
            .map(drop)
            .map_err(|error| error.to_string())
    }),
];

#[test]
fn every_archive_of_the_corpus_opens_reads_and_parses() {
    let found = archives();
    if found.is_empty() {
        eprintln!("skipped: no .wolf under {}", games().display());
        return;
    }

    let mut census: BTreeMap<Generation, usize> = BTreeMap::new();
    let mut refused = Vec::new();
    let mut opened = 0;
    let mut files = 0;
    let mut read = 0;
    let mut parsed: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures = Vec::new();

    for path in &found {
        let kind = generation(path);
        let source = FileSource::open(path).expect("open the archive");
        match WolfArchive::open_source(&source, None) {
            Ok(archive) => {
                *census.entry(kind).or_default() += 1;
                opened += 1;
                let checked = check(path, &source, &archive);
                files += checked.files;
                read += checked.read;
                failures.extend(checked.failures);
                for name in checked.parsed {
                    *parsed.entry(name).or_default() += 1;
                }
            }
            // A creator's own password: never bypassed without the key.
            Err(WolfArchiveError::NeedsKey) => {
                *census.entry(kind).or_default() += 1;
                refused.push(path.clone());
            }
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
    }

    eprintln!(
        "{} archives: {opened} opened, {} refused; {read} of {files} files read",
        found.len(),
        refused.len()
    );
    for (kind, count) in &census {
        eprintln!("  {kind:?}: {count}");
    }
    for (name, count) in &parsed {
        eprintln!("  {name}: {count} parsed");
    }

    assert!(
        failures.is_empty(),
        "{} faults:\n{}",
        failures.len(),
        failures.join("\n")
    );

    // The whole corpus: 82 archives open and the creator-keyed one is refused.
    if found.len() == CORPUS_ARCHIVES {
        assert_eq!(opened, CORPUS_ARCHIVES - 1, "archives opened");
        assert_eq!(refused.len(), 1, "archives refused: {refused:?}");
    } else {
        assert!(refused.len() <= 1, "archives refused: {refused:?}");
    }
    assert!(
        parsed.get("Game.dat").is_some_and(|&count| count > 0),
        "no Game.dat was parsed"
    );
}
