// crates/wolf-host/src/zip_source.rs
//! A `.zip` archive as a [`GameSource`]: the import copies a game out of it like out of a folder.
//!
//! The archive is listed from its central directory alone, and each file entry is a stream: the
//! entry's bytes are read from the archive on demand and, for a deflated entry, inflated as they
//! go, so an entry of any size costs a few tens of kilobytes. The archive is read by position
//! ([`ReadAt`]), never through a seek offset that the entries would share, so several workers
//! open entries of the one file at the same time.
//!
//! An entry that is encrypted, or packed by a method other than stored or deflate, fails when it
//! is opened, so an entry the game does not need never blocks an import. The bytes an entry
//! yields are checked against its declared size and CRC-32 when it ends.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

use crate::game_source::{GameSource, SourceEntry};
use crate::sideload::{LOCAL_HEADER_LEN, ZipEntry, local_data_start, read_zip_directory_from};

/// How much of an entry's packed data is fetched at a time.
const PACKED_CHUNK: usize = 32 * 1024;

/// Something read by position: many threads read it at once, each at its own offset.
pub trait ReadAt: Send + Sync {
    /// Reads into `buf` from byte `offset` and returns how many bytes it read; 0 at the end.
    ///
    /// # Errors
    ///
    /// The bytes cannot be read.
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize>;
}

impl ReadAt for File {
    #[cfg(unix)]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(self, buf, offset)
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl ReadAt for Vec<u8> {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let Some(rest) = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.get(offset..))
        else {
            return Ok(0);
        };
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

/// Fills `buf` from `offset`, or fails with `UnexpectedEof`.
fn read_exact_at(
    source: &(impl ReadAt + ?Sized),
    mut buf: &mut [u8],
    mut offset: u64,
) -> io::Result<()> {
    while !buf.is_empty() {
        match source.read_at(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// A cursor of its own over a [`ReadAt`] of `len` bytes: `Read + Seek`, with the position kept
/// here and not in the file.
pub(crate) struct Cursor<R: ReadAt + ?Sized> {
    source: Arc<R>,
    position: u64,
    len: u64,
}

impl<R: ReadAt + ?Sized> Cursor<R> {
    /// A cursor at the start of the `len` bytes of `source`.
    pub(crate) fn new(source: Arc<R>, len: u64) -> Self {
        Self {
            source,
            position: 0,
            len,
        }
    }
}

impl<R: ReadAt + ?Sized> Read for Cursor<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.position);
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        let read = self.source.read_at(&mut buf[..want], self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

impl<R: ReadAt + ?Sized> Seek for Cursor<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let (base, offset) = match to {
            SeekFrom::Start(at) => (0, i128::from(at)),
            SeekFrom::End(by) => (self.len, i128::from(by)),
            SeekFrom::Current(by) => (self.position, i128::from(by)),
        };
        let at = u64::try_from(i128::from(base) + offset)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.position = at;
        Ok(at)
    }
}

/// The files of a `.zip` archive. Folder entries are not files and are left out.
pub struct ZipSource<R: ReadAt + 'static> {
    source: Arc<R>,
    entries: Vec<ZipEntry>,
    listing: Vec<SourceEntry>,
}

impl ZipSource<File> {
    /// The archive in `file`, which is read by position and so needs no seek offset of its own.
    ///
    /// # Errors
    ///
    /// As [`ZipSource::new`], and a file whose length is unknown.
    pub fn from_file(file: File) -> Result<Self, String> {
        let len = file
            .metadata()
            .map_err(|error| format!("cannot read the archive: {error}"))?
            .len();
        Self::new(Arc::new(file), len)
    }
}

impl<R: ReadAt + 'static> ZipSource<R> {
    /// The archive of `len` bytes in `source`; only its central directory is read.
    ///
    /// # Errors
    ///
    /// `source` is no ZIP archive, is cut short, is a ZIP64 one or cannot be read; the message is
    /// for the player.
    pub fn new(source: Arc<R>, len: u64) -> Result<Self, String> {
        let mut cursor = Cursor {
            source: source.clone(),
            position: 0,
            len,
        };
        let entries: Vec<ZipEntry> = read_zip_directory_from(&mut cursor)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|entry| !entry.name.ends_with(['/', '\\']))
            .collect();
        let listing = entries
            .iter()
            .map(|entry| SourceEntry {
                path: entry.name.replace('\\', "/"),
                size: entry.size(),
            })
            .collect();
        Ok(Self {
            source,
            entries,
            listing,
        })
    }
}

impl<R: ReadAt + 'static> GameSource for ZipSource<R> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        Ok(self.listing.clone())
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
        let refuse = |why: &str| io::Error::new(io::ErrorKind::Unsupported, why.to_owned());
        if entry.is_encrypted() {
            return Err(refuse("encrypted entries are not supported"));
        }
        let body = if entry.is_stored() {
            Body::Stored
        } else if entry.is_deflated() {
            Body::Deflated {
                state: InflateState::new_boxed(DataFormat::Raw),
                packed: vec![0; PACKED_CHUNK].into_boxed_slice(),
                start: 0,
                end: 0,
            }
        } else {
            return Err(refuse("unsupported compression method"));
        };
        let mut header = [0; LOCAL_HEADER_LEN];
        read_exact_at(&*self.source, &mut header, entry.offset())
            .map_err(|error| corrupt(&format!("local header: {error}")))?;
        let data = local_data_start(&header).ok_or_else(|| corrupt("bad local header"))?;
        Ok(Box::new(EntryReader {
            source: self.source.clone(),
            body,
            next: entry.offset() + data,
            left: entry.compressed_size(),
            size: entry.size(),
            produced: 0,
            crc: 0,
            expected_crc: entry.crc32(),
            ended: false,
            verified: false,
        }))
    }
}

/// The entry's name is not in the messages: the import puts the path in front of them.
fn corrupt(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// How an entry's data is turned into its content.
enum Body {
    Stored,
    Deflated {
        state: Box<InflateState>,
        /// Packed bytes fetched and not inflated yet: `packed[start..end]`.
        packed: Box<[u8]>,
        start: usize,
        end: usize,
    },
}

/// The content of one entry, produced as it is read.
struct EntryReader<R: ReadAt + 'static> {
    source: Arc<R>,
    body: Body,
    /// Where the next packed byte is in the archive, and how many packed bytes the entry has left
    /// there.
    next: u64,
    left: u64,
    /// The declared size, and what has been produced so far.
    size: u64,
    produced: u64,
    /// The CRC-32 of what has been produced, and the one the directory declares.
    crc: u32,
    expected_crc: u32,
    /// The data is all consumed; the size and the CRC are checked once.
    ended: bool,
    verified: bool,
}

impl<R: ReadAt + 'static> EntryReader<R> {
    fn cut_short() -> io::Error {
        io::Error::new(io::ErrorKind::UnexpectedEof, "the archive is cut short")
    }

    /// Counts and checks `bytes`, which have just been produced.
    fn account(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.produced += bytes.len() as u64;
        if self.produced > self.size {
            return Err(corrupt("longer than the directory says"));
        }
        self.crc = crc32_update(self.crc, bytes);
        Ok(())
    }

    /// The end of the data: it must be as long as declared, and sum to the declared CRC-32.
    fn verify(&mut self) -> io::Result<()> {
        if !self.verified {
            if self.produced != self.size {
                return Err(corrupt("shorter than the directory says"));
            }
            if self.crc != self.expected_crc {
                return Err(corrupt("its checksum differs from the directory's"));
            }
            self.verified = true;
        }
        Ok(())
    }

    fn read_stored(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let want = usize::try_from(self.left).map_or(out.len(), |left| left.min(out.len()));
        if want == 0 {
            self.ended = true;
            return Ok(0);
        }
        let read = loop {
            match self.source.read_at(&mut out[..want], self.next) {
                Ok(0) => return Err(Self::cut_short()),
                Ok(read) => break read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        };
        self.next += read as u64;
        self.left -= read as u64;
        self.account(&out[..read])?;
        Ok(read)
    }

    fn read_deflated(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let Body::Deflated {
            state,
            packed,
            start,
            end,
        } = &mut self.body
        else {
            return Ok(0);
        };
        if *start == *end && self.left > 0 {
            let want =
                usize::try_from(self.left).map_or(packed.len(), |left| left.min(packed.len()));
            let read = loop {
                match self.source.read_at(&mut packed[..want], self.next) {
                    Ok(read) => break read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            };
            if read == 0 {
                return Err(Self::cut_short());
            }
            (*start, *end) = (0, read);
            self.next += read as u64;
            self.left -= read as u64;
        }
        // `Finish` is never asked for: on a first call it demands the whole output in one buffer.
        let step = inflate(state, &packed[*start..*end], out, MZFlush::None);
        *start += step.bytes_consumed;
        let written = step.bytes_written;
        match step.status {
            Ok(MZStatus::StreamEnd) => self.ended = true,
            Ok(_) => {}
            // No more input to give and the stream is not over (the data written, if any, is
            // good; the next call finds nothing to work with).
            Err(MZError::Buf) if written > 0 => {}
            Err(MZError::Buf) => return Err(Self::cut_short()),
            Err(_) => return Err(corrupt("does not inflate")),
        }
        if written == 0 && step.bytes_consumed == 0 && !self.ended {
            return Err(if *start == *end && self.left == 0 {
                Self::cut_short()
            } else {
                corrupt("does not inflate")
            });
        }
        // `out` is a new borrow of the caller's: the bytes written are its prefix.
        let produced = &out[..written];
        self.produced += written as u64;
        if self.produced > self.size {
            return Err(corrupt("longer than the directory says"));
        }
        self.crc = crc32_update(self.crc, produced);
        Ok(written)
    }
}

impl<R: ReadAt + 'static> Read for EntryReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if self.ended {
                self.verify()?;
                return Ok(0);
            }
            let read = match self.body {
                Body::Stored => self.read_stored(out)?,
                Body::Deflated { .. } => self.read_deflated(out)?,
            };
            // No bytes yet: the stream consumed input, or ended.
            if read > 0 {
                return Ok(read);
            }
        }
    }
}

/// The table of the CRC-32 that ZIP archives use (polynomial `0xedb88320`, reflected).
const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut n = 0u32;
    while n < 256 {
        let mut c = n;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[n as usize] = c;
        n += 1;
    }
    table
};

/// `crc` (0 to start) extended over `bytes`.
pub(crate) fn crc32_update(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    for &byte in bytes {
        c = CRC_TABLE[((c ^ u32::from(byte)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sideload::test_support::{ZipFile, crc32, zip_files};
    use pretty_assertions::assert_eq;

    fn patterned(len: usize) -> Vec<u8> {
        let mut state = 7u32;
        (0..len)
            .map(|i| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if i % 4 == 0 {
                    u8::try_from(state >> 24).unwrap()
                } else {
                    b'a' + u8::try_from(i % 5).unwrap()
                }
            })
            .collect()
    }

    fn source_of(entries: &[ZipFile]) -> ZipSource<Vec<u8>> {
        let archive = zip_files(entries);
        let len = archive.len() as u64;
        ZipSource::new(Arc::new(archive), len).unwrap()
    }

    #[test]
    fn the_listing_is_the_files_with_slashes_and_inflated_sizes() {
        let content = patterned(5000);
        let source = source_of(&[
            ZipFile::new(b"Game/", b"", false),
            ZipFile::new(b"Game/Data/a.bin", &content, true),
            ZipFile::new(br"Game\Data\b.bin", b"stored", false),
            ZipFile::new(br"Game\Data\", b"", false),
        ]);
        let listing = source.list().unwrap();
        assert_eq!(
            listing,
            vec![
                SourceEntry {
                    path: "Game/Data/a.bin".into(),
                    size: 5000
                },
                SourceEntry {
                    path: "Game/Data/b.bin".into(),
                    size: 6
                },
            ]
        );
    }

    #[test]
    fn an_entry_reads_the_same_through_any_buffer_size() {
        let content = patterned(100_000);
        let source = source_of(&[
            ZipFile::new(b"packed", &content, true),
            ZipFile::new(b"plain", &content, false),
        ]);
        for index in 0..2 {
            for size in [1, 7, 4096, 1 << 20] {
                let mut reader = source.open(index).unwrap();
                let mut got = Vec::new();
                let mut buf = vec![0; size];
                loop {
                    let n = reader.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                    if size == 1 && got.len() > 2000 {
                        got.clear(); // a one-byte buffer over 100 kB is slow enough
                        break;
                    }
                }
                if !got.is_empty() {
                    assert_eq!(got, content, "entry {index}, buffer {size}");
                }
            }
        }
    }

    #[test]
    fn a_reader_keeps_answering_end_of_data_once_it_ended() {
        let source = source_of(&[ZipFile::new(b"a", b"abc", true)]);
        let mut reader = source.open(0).unwrap();
        let mut got = Vec::new();
        reader.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"abc");
        assert_eq!(reader.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn entries_open_at_once_do_not_share_a_position() {
        let (one, two) = (patterned(70_000), patterned(90_000));
        let source = source_of(&[
            ZipFile::new(b"one", &one, true),
            ZipFile::new(b"two", &two, false),
        ]);
        let mut first = source.open(0).unwrap();
        let mut second = source.open(1).unwrap();
        let (mut got_one, mut got_two) = (Vec::new(), Vec::new());
        let mut buf = [0; 1000];
        loop {
            let (a, b) = (first.read(&mut buf).unwrap(), 0);
            got_one.extend_from_slice(&buf[..a]);
            let b = if b == 0 {
                second.read(&mut buf).unwrap()
            } else {
                b
            };
            got_two.extend_from_slice(&buf[..b]);
            if a == 0 && b == 0 {
                break;
            }
        }
        assert_eq!(got_one, one);
        assert_eq!(got_two, two);
    }

    #[test]
    fn a_file_is_read_by_position_from_many_threads() {
        let files: Vec<Vec<u8>> = (0..64).map(|i| patterned(500 + i * 211)).collect();
        let names: Vec<String> = (0..64).map(|i| format!("f{i}")).collect();
        let entries: Vec<ZipFile> = files
            .iter()
            .zip(&names)
            .enumerate()
            .map(|(i, (bytes, name))| ZipFile::new(name.as_bytes(), bytes, i % 2 == 0))
            .collect();
        let path = std::env::temp_dir().join(format!("wolf-zip-source-{}.zip", std::process::id()));
        std::fs::write(&path, zip_files(&entries)).unwrap();
        let source = ZipSource::from_file(File::open(&path).unwrap()).unwrap();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let (source, files) = (&source, &files);
                scope.spawn(move || {
                    for round in 0..3 {
                        for index in (worker..files.len()).step_by(3) {
                            let mut got = Vec::new();
                            source.open(index).unwrap().read_to_end(&mut got).unwrap();
                            assert_eq!(got, files[index], "worker {worker} round {round}");
                        }
                    }
                });
            }
        });
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_wrong_size_or_checksum_is_an_error_at_the_end_of_the_entry() {
        let content = patterned(3000);
        let source = source_of(&[
            ZipFile::new(b"crc", &content, true).with_crc(crc32(&content) ^ 1),
            ZipFile::new(b"stored crc", &content, false).with_crc(0),
        ]);
        for index in 0..2 {
            let mut got = Vec::new();
            let error = source
                .open(index)
                .unwrap()
                .read_to_end(&mut got)
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("checksum"), "{error}");
        }
    }

    #[test]
    fn data_that_is_no_deflate_stream_is_an_error() {
        // Stored bytes that the directory calls deflated.
        let source = source_of(&[ZipFile::new(b"x", &[0xff; 200], false).with_method(8)]);
        let mut got = Vec::new();
        let error = source.open(0).unwrap().read_to_end(&mut got).unwrap_err();
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ),
            "{error}"
        );
    }

    #[test]
    fn an_unusable_entry_fails_when_opened_and_not_when_listed() {
        let source = source_of(&[
            ZipFile::new(b"ok", b"fine", true),
            ZipFile::new(b"locked", b"x", false).encrypted(),
            ZipFile::new(b"odd", b"x", false).with_method(14),
        ]);
        assert_eq!(source.list().unwrap().len(), 3);
        assert!(source.open(0).is_ok());
        for index in [1, 2] {
            let error = source.open(index).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        }
        assert_eq!(
            source.open(9).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn what_is_no_archive_is_an_error_for_the_player() {
        for bytes in [Vec::new(), b"not a zip at all".to_vec(), vec![0; 5000]] {
            let len = bytes.len() as u64;
            let error = ZipSource::new(Arc::new(bytes), len).err().unwrap();
            assert!(!error.is_empty());
        }
    }

    #[test]
    fn the_table_driven_checksum_matches_the_bitwise_one() {
        for len in [0, 1, 2, 255, 1000] {
            let bytes = patterned(len);
            assert_eq!(crc32_update(0, &bytes), crc32(&bytes), "{len}");
        }
        // Chained over pieces.
        let bytes = patterned(999);
        let (head, tail) = bytes.split_at(333);
        assert_eq!(crc32_update(crc32_update(0, head), tail), crc32(&bytes));
        // The well-known check value.
        assert_eq!(crc32_update(0, b"123456789"), 0xcbf4_3926);
    }
}
