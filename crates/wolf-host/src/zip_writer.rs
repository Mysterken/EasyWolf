// crates/wolf-host/src/zip_writer.rs
//! A `.zip` archive written to anything that takes bytes, one file after the other, so that an
//! archive is never held in memory whole: [`ZipWriter`] puts each file's local header and data on
//! the writer as it is added, and the central directory at the end ([`ZipWriter::finish`]).
//!
//! The format is the plain one the readers of every platform know: names are UTF-8 (the language
//! flag is set), a small file is deflated when that makes it smaller and stored otherwise, and a
//! file too big to hold ([`DEFLATE_LIMIT`]) is stored as it streams past, its size and CRC-32
//! following it in a data descriptor. There is no ZIP64: an archive of more than 65534 files, or
//! of 4 GiB, is refused. [`crate::sideload::read_zip_directory`] reads what this writes.

use std::io::{self, Read, Write};

use crate::calendar::Civil;
use crate::zip_source::crc32_update;

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;
const DESCRIPTOR_SIGNATURE: u32 = 0x0807_4b50;
const FLAG_DESCRIPTOR: u16 = 1 << 3;
const FLAG_UTF8: u16 = 1 << 11;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
/// "Version needed to extract": 2.0, deflate and folders.
const VERSION: u16 = 20;
/// The most a file may hold to be deflated in memory; a bigger one is stored as it streams.
pub const DEFLATE_LIMIT: u64 = 16 * 1024 * 1024;
/// The streaming copy's buffer.
const CHUNK: usize = 64 * 1024;
/// The most entries an archive without ZIP64 holds.
const MAX_ENTRIES: usize = 65_534;

/// What the central directory records of a file.
struct Entry {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}

/// A ZIP archive being written to `W`.
pub struct ZipWriter<W: Write> {
    out: W,
    written: u64,
    entries: Vec<Entry>,
    deflate_limit: u64,
}

fn too_big(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{what} is too big for a ZIP archive"),
    )
}

/// The DOS time and date a ZIP entry records for `unix` (UTC); 1980-01-01 for a time before it.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn dos_stamp(unix: i64) -> (u16, u16) {
    let civil = Civil::from_unix(unix, 0);
    if civil.year < 1980 {
        return (0, (1 << 5) | 1);
    }
    let year = (civil.year - 1980).min(127) as u16;
    let time = ((civil.hour << 11) | (civil.minute << 5) | (civil.second / 2)) as u16;
    let date = (year << 9) | (((civil.month << 5) | civil.day) as u16);
    (time, date)
}

impl<W: Write> ZipWriter<W> {
    /// An archive written to `out`, which starts empty.
    pub fn new(out: W) -> Self {
        Self {
            out,
            written: 0,
            entries: Vec::new(),
            deflate_limit: DEFLATE_LIMIT,
        }
    }

    /// Sets the size above which a file is stored as it streams instead of being deflated in
    /// memory.
    #[must_use]
    pub fn with_deflate_limit(mut self, limit: u64) -> Self {
        self.deflate_limit = limit;
        self
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    /// Adds the file `name` (`/` separated, relative) with the content `content` yields,
    /// stamped `modified` (Unix seconds).
    ///
    /// # Errors
    ///
    /// `content` or the writer fails, or the archive would pass what ZIP without ZIP64 holds.
    pub fn add_file(
        &mut self,
        name: &str,
        modified: i64,
        content: &mut dyn Read,
    ) -> io::Result<()> {
        if name.is_empty() || name.len() > usize::from(u16::MAX) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a file name of no use in a ZIP archive",
            ));
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(too_big("a set of this many files"));
        }
        let offset = u32::try_from(self.written).map_err(|_| too_big("the archive"))?;
        let (time, date) = dos_stamp(modified);

        // Up to the limit (and one byte more, to know there is more) is read into memory.
        let mut head = Vec::new();
        (&mut *content)
            .take(self.deflate_limit.saturating_add(1))
            .read_to_end(&mut head)?;
        let entry = if head.len() as u64 <= self.deflate_limit {
            let crc = crc32_update(0, &head);
            let size = u32::try_from(head.len()).map_err(|_| too_big(name))?;
            let packed = miniz_oxide::deflate::compress_to_vec(&head, 6);
            let (method, data) = if packed.len() < head.len() {
                (METHOD_DEFLATED, packed.as_slice())
            } else {
                (METHOD_STORED, head.as_slice())
            };
            let entry = Entry {
                name: name.as_bytes().to_vec(),
                flags: FLAG_UTF8,
                method,
                time,
                date,
                crc,
                packed: u32::try_from(data.len()).map_err(|_| too_big(name))?,
                size,
                offset,
            };
            self.put_local_header(&entry, true)?;
            self.put(data)?;
            entry
        } else {
            let mut entry = Entry {
                name: name.as_bytes().to_vec(),
                flags: FLAG_UTF8 | FLAG_DESCRIPTOR,
                method: METHOD_STORED,
                time,
                date,
                crc: 0,
                packed: 0,
                size: 0,
                offset,
            };
            self.put_local_header(&entry, false)?;
            let mut crc = crc32_update(0, &head);
            let mut total = head.len() as u64;
            self.put(&head)?;
            drop(head);
            let mut buffer = vec![0; CHUNK];
            loop {
                let read = content.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                crc = crc32_update(crc, &buffer[..read]);
                total += read as u64;
                if total > u64::from(u32::MAX) {
                    return Err(too_big(name));
                }
                self.put(&buffer[..read])?;
            }
            let size = u32::try_from(total).map_err(|_| too_big(name))?;
            entry.crc = crc;
            entry.packed = size;
            entry.size = size;
            let mut descriptor = Vec::with_capacity(16);
            descriptor.extend_from_slice(&DESCRIPTOR_SIGNATURE.to_le_bytes());
            descriptor.extend_from_slice(&crc.to_le_bytes());
            descriptor.extend_from_slice(&size.to_le_bytes());
            descriptor.extend_from_slice(&size.to_le_bytes());
            self.put(&descriptor)?;
            entry
        };
        self.entries.push(entry);
        Ok(())
    }

    /// The local header of `entry`; its CRC and sizes are in it when `known`, else zero (they
    /// follow the data).
    fn put_local_header(&mut self, entry: &Entry, known: bool) -> io::Result<()> {
        let mut header = Vec::with_capacity(30 + entry.name.len());
        header.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        header.extend_from_slice(&VERSION.to_le_bytes());
        header.extend_from_slice(&entry.flags.to_le_bytes());
        header.extend_from_slice(&entry.method.to_le_bytes());
        header.extend_from_slice(&entry.time.to_le_bytes());
        header.extend_from_slice(&entry.date.to_le_bytes());
        let (crc, packed, size) = if known {
            (entry.crc, entry.packed, entry.size)
        } else {
            (0, 0, 0)
        };
        header.extend_from_slice(&crc.to_le_bytes());
        header.extend_from_slice(&packed.to_le_bytes());
        header.extend_from_slice(&size.to_le_bytes());
        #[allow(clippy::cast_possible_truncation)] // checked against u16::MAX by `add_file`
        header.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        header.extend_from_slice(&0u16.to_le_bytes());
        header.extend_from_slice(&entry.name);
        self.put(&header)
    }

    /// Writes the central directory and the end record, and gives the writer back.
    ///
    /// # Errors
    ///
    /// The writer fails, or the archive passes what ZIP without ZIP64 holds.
    pub fn finish(mut self) -> io::Result<W> {
        let start = u32::try_from(self.written).map_err(|_| too_big("the archive"))?;
        let mut directory = Vec::new();
        for entry in &self.entries {
            directory.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            directory.extend_from_slice(&VERSION.to_le_bytes());
            directory.extend_from_slice(&VERSION.to_le_bytes());
            directory.extend_from_slice(&entry.flags.to_le_bytes());
            directory.extend_from_slice(&entry.method.to_le_bytes());
            directory.extend_from_slice(&entry.time.to_le_bytes());
            directory.extend_from_slice(&entry.date.to_le_bytes());
            directory.extend_from_slice(&entry.crc.to_le_bytes());
            directory.extend_from_slice(&entry.packed.to_le_bytes());
            directory.extend_from_slice(&entry.size.to_le_bytes());
            #[allow(clippy::cast_possible_truncation)] // checked against u16::MAX by `add_file`
            directory.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            // Extra field, comment, disk number, internal and external attributes.
            directory.extend_from_slice(&[0; 2 + 2 + 2 + 2 + 4]);
            directory.extend_from_slice(&entry.offset.to_le_bytes());
            directory.extend_from_slice(&entry.name);
        }
        let size = u32::try_from(directory.len()).map_err(|_| too_big("the directory"))?;
        let count = u16::try_from(self.entries.len()).map_err(|_| too_big("the archive"))?;
        self.put(&directory)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&END_SIGNATURE.to_le_bytes());
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&size.to_le_bytes());
        end.extend_from_slice(&start.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        self.put(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{GameSource, SourceEntry};
    use crate::sideload::{read_zip_directory, read_zip_entry};
    use crate::zip_source::ZipSource;
    use pretty_assertions::assert_eq;
    use std::io::Cursor;
    use std::sync::Arc;

    fn archive(files: &[(&str, &[u8])], limit: u64) -> Vec<u8> {
        let mut zip = ZipWriter::new(Vec::new()).with_deflate_limit(limit);
        for (name, content) in files {
            zip.add_file(name, 1_793_470_807, &mut Cursor::new(content))
                .unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn what_is_written_reads_back_through_the_directory_reader() {
        let big = vec![7u8; 5000];
        let bytes = archive(
            &[
                ("Save/SaveData01.sav", &big),
                ("easywolf-saves.txt", b"format=1\n"),
                ("empty", b""),
            ],
            DEFLATE_LIMIT,
        );
        let entries = read_zip_directory(&bytes).unwrap();
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            ["Save/SaveData01.sav", "easywolf-saves.txt", "empty"]
        );
        assert!(entries[0].is_deflated(), "a compressible file is deflated");
        assert!(
            entries[1].is_stored(),
            "a file deflate cannot shrink is stored"
        );
        assert_eq!(read_zip_entry(&bytes, &entries[0]).unwrap(), big);
        assert_eq!(read_zip_entry(&bytes, &entries[1]).unwrap(), b"format=1\n");
        assert_eq!(read_zip_entry(&bytes, &entries[2]).unwrap(), b"");
    }

    #[test]
    fn japanese_names_survive_with_the_utf8_flag() {
        let bytes = archive(
            &[("Save/セーブ１.sav", b"data"), ("日本語/メモ.txt", b"memo")],
            DEFLATE_LIMIT,
        );
        let entries = read_zip_directory(&bytes).unwrap();
        assert_eq!(entries[0].name, "Save/セーブ１.sav");
        assert_eq!(entries[1].name, "日本語/メモ.txt");
        let source = ZipSource::new(Arc::new(bytes.clone()), bytes.len() as u64).unwrap();
        let listing = source.list().unwrap();
        assert_eq!(
            listing,
            vec![
                SourceEntry {
                    path: "Save/セーブ１.sav".into(),
                    size: 4
                },
                SourceEntry {
                    path: "日本語/メモ.txt".into(),
                    size: 4
                },
            ]
        );
    }

    #[test]
    fn a_file_past_the_limit_streams_stored_and_the_zip_source_checks_its_crc() {
        let content: Vec<u8> = (0..70_000u32).map(|n| (n % 251) as u8).collect();
        let bytes = archive(
            &[("small", b"abc"), ("big.bin", &content), ("after", b"zzz")],
            100,
        );
        let entries = read_zip_directory(&bytes).unwrap();
        assert!(entries[1].is_stored());
        assert_eq!(entries[1].size(), 70_000);
        assert_eq!(entries[1].compressed_size(), 70_000);
        assert_eq!(
            entries[1].crc32(),
            crate::sideload::test_support::crc32(&content)
        );
        let source = ZipSource::new(Arc::new(bytes.clone()), bytes.len() as u64).unwrap();
        for (index, expected) in [&b"abc"[..], &content, b"zzz"].into_iter().enumerate() {
            let mut read = Vec::new();
            source.open(index).unwrap().read_to_end(&mut read).unwrap();
            assert_eq!(read, expected, "entry {index}");
        }
    }

    #[test]
    fn an_empty_archive_and_bad_names_are_handled() {
        let empty = ZipWriter::new(Vec::new()).finish().unwrap();
        assert_eq!(read_zip_directory(&empty).unwrap(), vec![]);
        let mut zip = ZipWriter::new(Vec::new());
        assert!(zip.add_file("", 0, &mut Cursor::new(b"x")).is_err());
    }

    #[test]
    fn a_failing_writer_or_source_is_an_error() {
        struct Failing(usize);
        impl Write for Failing {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.0 < buf.len() {
                    return Err(io::Error::other("the disk is full"));
                }
                self.0 -= buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut zip = ZipWriter::new(Failing(40));
        let error = zip
            .add_file("a.sav", 0, &mut Cursor::new(vec![1u8; 100]))
            .unwrap_err();
        assert_eq!(error.to_string(), "the disk is full");

        struct BrokenRead;
        impl Read for BrokenRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("the provider gave up"))
            }
        }
        let mut zip = ZipWriter::new(Vec::new());
        assert!(zip.add_file("a.sav", 0, &mut BrokenRead).is_err());
    }

    #[test]
    fn entry_times_are_dos_times() {
        // 2026-10-31 18:20:06 -> year 46, month 10, day 31; 18:20:03 (two-second steps).
        let (time, date) = dos_stamp(1_793_470_806);
        assert_eq!(date, (46 << 9) | (10 << 5) | 31);
        assert_eq!(time, (18 << 11) | (20 << 5) | 3);
        assert_eq!(dos_stamp(0), (0, (1 << 5) | 1), "before 1980 is 1980-01-01");
    }
}
