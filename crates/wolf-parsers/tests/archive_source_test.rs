// crates/wolf-parsers/tests/archive_source_test.rs
//! The ranged reader against the real archives under `.targets` (not checked
//! in): read from a file by position it gives the entries, names and bytes the
//! whole-slice reader gives. Archives that are absent are skipped.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pretty_assertions::assert_eq;
use wolf_parsers::{ByteSource, WolfArchive};

/// A file read by position, a few bytes at a time held in memory.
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

/// Archives longer than this have every seventh file read.
const SAMPLED_ABOVE: usize = 64 << 20;

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

/// Every `.wolf` file of the games under `.targets`, two folders deep.
fn archives() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![(targets(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() && depth < 3 {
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

/// A cheap fingerprint of a file's bytes.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    }) ^ bytes.len() as u64
}

#[test]
fn a_real_archive_read_from_a_file_equals_the_archive_read_from_memory() {
    let found = archives();
    if found.is_empty() {
        eprintln!("skipped: no .wolf under {}", targets().display());
        return;
    }
    let mut opened = 0;
    for path in &found {
        let bytes = std::fs::read(path).expect("read the archive");
        let source = FileSource::open(path).expect("open the archive");
        let whole = WolfArchive::open(&bytes);
        let ranged = WolfArchive::open_source(&source, None);
        let (whole, ranged) = match (whole, ranged) {
            (Ok(whole), Ok(ranged)) => (whole, ranged),
            (Err(a), Err(b)) => {
                assert_eq!(a.to_string(), b.to_string(), "{}", path.display());
                continue;
            }
            (a, b) => panic!("{}: memory {a:?}, file {b:?}", path.display()),
        };
        opened += 1;
        let names: Vec<_> = whole.names().collect();
        assert_eq!(
            names,
            ranged.names().collect::<Vec<_>>(),
            "{}",
            path.display()
        );
        // The big archives are sampled to keep the run short; the others are
        // read whole.
        let step = if bytes.len() > SAMPLED_ABOVE { 7 } else { 1 };
        for name in names.into_iter().step_by(step) {
            let a = whole.read(&bytes, name);
            let b = ranged.read_source(&source, name);
            match (a, b) {
                (Ok(a), Ok(b)) => assert_eq!(digest(&a), digest(&b), "{}: {name}", path.display()),
                (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
                (a, b) => panic!("{}: {name}: memory {a:?}, file {b:?}", path.display()),
            }
        }
    }
    eprintln!("{opened} of {} archives opened", found.len());
}
