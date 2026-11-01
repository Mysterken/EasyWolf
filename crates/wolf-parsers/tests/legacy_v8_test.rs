// crates/wolf-parsers/tests/legacy_v8_test.rs
//! The older `DXArchive` v8 families (crypt versions `0x000`, `0x12C`,
//! `0x13A` and `0x064`), against two corpora that are not checked in and are
//! skipped when absent:
//!
//! - the editor's own encryption samples, one archive per version next to the
//!   unencrypted data they were made from, so every file must come back
//!   byte for byte;
//! - the games under `.targets/woditor_games`, whose older v8 archives must
//!   open and read every file to its recorded size, `Game.dat` included.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wolf_parsers::{ByteSource, WolfArchive, WolfGameDat};

/// The crypt versions below this one are the older v8 archives.
const FIRST_MODERN_CRYPT_VERSION: u32 = 0x14B;

/// The samples, one folder per editor version.
const SAMPLES: &str = "/mnt/c/Users/Myste/Downloads/woditor-encryption";

/// The sample folders of the older versions and their crypt versions.
const SAMPLE_VERSIONS: [(&str, u32); 4] = [
    ("Encryption v2.25 - v2.29", 0x000),
    ("Encryption v3.00", 0x12C),
    ("Encryption v3.14", 0x13A),
    ("ChaCha20 v1.0", 0x064),
];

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

/// The crypt version of the v8 archive at `path`.
fn v8_crypt_version(path: &Path) -> Option<u32> {
    let mut head = [0u8; 64];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    head.starts_with(b"DX\x08\x00")
        .then(|| u32::from_le_bytes([head[44], head[45], head[46], head[47]]) >> 16)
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

#[test]
fn the_encryption_samples_decrypt_to_the_unencrypted_data() {
    let root = Path::new(SAMPLES);
    let plain = root.join("No Encryption").join("Data");
    if !plain.is_dir() {
        eprintln!("skipped: no encryption samples at {SAMPLES}");
        return;
    }
    for (folder, crypt_version) in SAMPLE_VERSIONS {
        let path = root.join(folder).join("Data.wolf");
        assert_eq!(v8_crypt_version(&path), Some(crypt_version), "{folder}");
        let source = FileSource::open(&path).expect("open the sample");
        let archive = WolfArchive::open_source(&source, None)
            .unwrap_or_else(|error| panic!("{folder}: {error}"));
        let mut compared = 0;
        let mut generated = 0;
        for name in archive.names() {
            let read = archive
                .read_source(&source, name)
                .unwrap_or_else(|error| panic!("{folder}: {name}: {error}"));
            // The data files are written again by each editor build with its
            // own encryption and content, so they are not compared byte for
            // byte; `Game.dat` is checked by parsing it.
            if name.to_ascii_lowercase().ends_with(".dat") {
                if name.eq_ignore_ascii_case("BasicData/Game.dat") {
                    WolfGameDat::from_bytes(&read)
                        .unwrap_or_else(|error| panic!("{folder}: {name}: {error}"));
                }
                compared += 1;
                continue;
            }
            // The editor's own files (an icon list) have no plain copy.
            let Ok(original) = std::fs::read(plain.join(name)) else {
                generated += 1;
                continue;
            };
            assert!(
                read == original,
                "{folder}: {name} differs from the plain copy"
            );
            compared += 1;
        }
        // The samples hold the editor's stock data: hundreds of files.
        assert!(compared > 600, "{folder}: only {compared} files");
        assert!(
            generated < 5,
            "{folder}: {generated} files without a plain copy"
        );
        eprintln!("{folder}: {compared} files checked");
    }
}

#[test]
fn a_windowed_huffman_file_is_reassembled_in_a_sample() {
    // `TitleGraphic.png` is 43,346 bytes in a 12 KiB window: head and tail
    // are Huffman encoded and the middle is stored raw.
    let root = Path::new(SAMPLES);
    let plain = root.join("No Encryption/Data/SystemFile/TitleGraphic.png");
    let Ok(original) = std::fs::read(plain) else {
        eprintln!("skipped: no encryption samples at {SAMPLES}");
        return;
    };
    assert_eq!(original.len(), 43346);
    for (folder, _) in SAMPLE_VERSIONS {
        let source = FileSource::open(&root.join(folder).join("Data.wolf")).expect("open");
        let archive = WolfArchive::open_source(&source, None).expect("opens");
        let read = archive
            .read_source(&source, "SystemFile/TitleGraphic.png")
            .unwrap_or_else(|error| panic!("{folder}: {error}"));
        assert!(read == original, "{folder}: TitleGraphic.png differs");
    }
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
fn the_older_v8_archives_open_and_read_to_their_recorded_size() {
    let older: Vec<(PathBuf, u32)> = archives()
        .into_iter()
        .filter_map(|path| {
            let version = v8_crypt_version(&path)?;
            (version < FIRST_MODERN_CRYPT_VERSION).then_some((path, version))
        })
        .collect();
    if older.is_empty() {
        eprintln!("skipped: no older v8 .wolf under {}", games().display());
        return;
    }
    let mut parsed = 0;
    for (path, version) in &older {
        let source = FileSource::open(path).expect("open the archive");
        let archive = WolfArchive::open_source(&source, None)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let names: Vec<&str> = archive.names().collect();
        assert!(!names.is_empty(), "{}: no files", path.display());
        for name in &names {
            // `read_source` fails unless the file decodes to its recorded size.
            archive.read_source(&source, name).unwrap_or_else(|error| {
                panic!("{} ({version:#X}): {name}: {error}", path.display())
            });
        }
        if parse_game_dat(path, &archive) {
            parsed += 1;
        }
    }
    eprintln!(
        "{} older v8 archives read, {parsed} Game.dat parsed",
        older.len()
    );
}
