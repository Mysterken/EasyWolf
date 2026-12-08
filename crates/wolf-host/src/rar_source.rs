//! A `.rar` archive (RAR 1.3 to 7) as a [`GameSource`]: the import copies a game out of it like out
//! of a folder.
//!
//! The archive is listed from its headers alone. A file is read through the window cache of
//! `crate::archive_window`: a pass decodes the archive from its start in one go and keeps the
//! asked-for file and the ones after it, so the files an import opens one after the other do not
//! each decode everything before them again. In a solid archive the files before the target are
//! decoded and dropped; in another they are skipped unread.
//!
//! The archive is read by position ([`ReadAt`]) through a cursor of its own. An encrypted entry,
//! or one that continues in another volume, fails when it is opened, not when the archive is
//! listed. Every entry is checked against its stored checksum as it is decoded.

use std::fs::File;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};

use rars::{Archive, ArchiveReadOptions, ArchiveReader, ExtractionDecision};

use crate::archive_window::{DEFAULT_WINDOW_BUDGET, Window, WindowCache, invalid, listed_path};
use crate::game_source::{GameSource, SourceEntry};
use crate::zip_source::{Cursor, ReadAt};

/// What a listed file is: its place among the members of the archive, and what stops it opening.
struct Member {
    /// The position among all members (folders and links too), in archive order.
    at: usize,
    encrypted: bool,
    split: bool,
}

/// The files of a `.rar` archive. Folders and links are left out.
pub struct RarSource<R: ReadAt + 'static> {
    archive: Archive,
    solid: bool,
    members: Vec<Member>,
    listing: Vec<SourceEntry>,
    cache: WindowCache,
    _source: std::marker::PhantomData<fn() -> R>,
}

impl RarSource<File> {
    /// The archive in `file`, which is read by position and so needs no seek offset of its own.
    ///
    /// # Errors
    ///
    /// As [`RarSource::new`], and a file whose length is unknown.
    pub fn from_file(file: File) -> Result<Self, String> {
        let len = file
            .metadata()
            .map_err(|error| format!("cannot read the archive: {error}"))?
            .len();
        Self::new(Arc::new(file), len)
    }
}

/// An entry name as text: UTF-8 when the archive says so or the bytes are, else Shift-JIS, which
/// is what Japanese archivers leave in the names of old archives.
fn name_text(bytes: &[u8], unicode: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) if unicode => String::from_utf8_lossy(bytes).into_owned(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
    }
}

impl<R: ReadAt + 'static> RarSource<R> {
    /// The archive of `len` bytes in `source`; only its headers are read.
    ///
    /// # Errors
    ///
    /// `source` is no RAR archive, is cut short where a file can be lost, has encrypted headers or
    /// cannot be read; the message is for the player. A cut that can only have lost what follows
    /// the files, such as part of the end-of-archive block, is accepted. A RAR 4 or older archive
    /// cut exactly between two blocks reads like one written without an end-of-archive block, so
    /// it is accepted with the files before the cut.
    pub fn new(source: Arc<R>, len: u64) -> Result<Self, String> {
        let archive = ArchiveReader::read_reader(Cursor::new(source, len))
            .map_err(|error| format!("this is not a readable RAR archive: {error}"))?;
        if let Some(cut) = archive.truncation().filter(|cut| !cut.members_complete) {
            return Err(format!("this RAR archive is incomplete: {cut}"));
        }
        let mut members = Vec::new();
        let mut listing = Vec::new();
        for (at, member) in archive.member_refs().enumerate() {
            if member.is_directory() || member.is_redirection() {
                continue;
            }
            let name = member.decoded_name(None).map_or_else(
                |_| member.name_bytes().to_vec(),
                std::borrow::Cow::into_owned,
            );
            let Some(path) = listed_path(&name_text(&name, member.name_is_unicode())) else {
                continue;
            };
            let meta = member.to_owned().meta;
            members.push(Member {
                at,
                encrypted: meta.is_encrypted,
                split: meta.is_split_before || meta.is_split_after,
            });
            listing.push(SourceEntry {
                path,
                size: meta.unpacked_size,
            });
        }
        Ok(Self {
            solid: archive.is_solid(),
            archive,
            members,
            listing,
            cache: WindowCache::new(DEFAULT_WINDOW_BUDGET),
            _source: std::marker::PhantomData,
        })
    }

    /// The source keeping at most `bytes` of decoded files besides the one asked for per pass.
    #[must_use]
    pub fn with_window_budget(mut self, bytes: u64) -> Self {
        self.cache.set_budget(bytes);
        self
    }

    /// How many times the archive was decoded from its start.
    pub fn decode_passes(&self) -> usize {
        self.cache.passes()
    }

    /// Decodes the archive from its start; keeps member `target` and the files after it while they
    /// fit `budget`.
    fn decode_window(&self, target: usize, budget: u64) -> io::Result<Window> {
        let mut slots: Vec<(usize, Arc<Mutex<Vec<u8>>>)> = Vec::new();
        let (mut at, mut kept) = (0usize, 0u64);
        self.archive
            .extract_with_control(ArchiveReadOptions::new(), |member| {
                let this = at;
                at += 1;
                let is_file = !member.meta.is_directory && !member.meta.is_redirection;
                if this < target {
                    // A solid archive cannot skip a file: its bytes are the history of the next.
                    return Ok(if self.solid && is_file {
                        ExtractionDecision::Extract(Box::new(io::sink()))
                    } else {
                        ExtractionDecision::Skip
                    });
                }
                if !is_file {
                    return Ok(ExtractionDecision::Skip);
                }
                let size = member.meta.unpacked_size;
                if this > target && kept.saturating_add(size) > budget {
                    return Ok(ExtractionDecision::Stop);
                }
                kept = kept.saturating_add(size);
                let slot = Arc::new(Mutex::new(Vec::new()));
                slots.push((this, slot.clone()));
                Ok(ExtractionDecision::Extract(Box::new(Capture(slot))))
            })
            .map_err(invalid)?;
        Ok(slots
            .into_iter()
            .map(|(at, slot)| {
                (
                    at,
                    std::mem::take(&mut *slot.lock().unwrap_or_else(PoisonError::into_inner)),
                )
            })
            .collect())
    }
}

/// A destination that appends to a buffer the pass reads back.
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<R: ReadAt + 'static> GameSource for RarSource<R> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        Ok(self.listing.clone())
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        let member = self
            .members
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
        let unsupported = |why: &str| io::Error::new(io::ErrorKind::Unsupported, why.to_owned());
        if member.encrypted {
            return Err(unsupported("encrypted entries are not supported"));
        }
        if member.split {
            return Err(unsupported("entries split over volumes are not supported"));
        }
        // An empty file has nothing to decode.
        if self.listing[index].size == 0 {
            return Ok(Box::new(io::empty()));
        }
        let bytes = self
            .cache
            .take(member.at, |budget| self.decode_window(member.at, budget))?;
        Ok(Box::new(io::Cursor::new(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_fixtures::{patterned, rar};
    use pretty_assertions::assert_eq;
    use rars::ArchiveVersion;
    use std::io::Read;
    use std::sync::Arc;

    use crate::game_source::{GameSource, SourceEntry};

    fn source_of(bytes: Vec<u8>) -> RarSource<Vec<u8>> {
        let len = bytes.len() as u64;
        RarSource::new(Arc::new(bytes), len).unwrap()
    }

    fn read_all(source: &RarSource<Vec<u8>>, index: usize) -> Vec<u8> {
        let mut got = Vec::new();
        source.open(index).unwrap().read_to_end(&mut got).unwrap();
        got
    }

    fn twenty() -> Vec<(String, Vec<u8>)> {
        (0..20)
            .map(|i| {
                (
                    format!("Game/Data/f{i:02}.bin"),
                    patterned(i, 3000 + 700 * i as usize),
                )
            })
            .collect()
    }

    const VERSIONS: [ArchiveVersion; 2] = [ArchiveVersion::Rar50, ArchiveVersion::Rar29];

    #[test]
    fn the_listing_has_the_files_with_slashes_and_sizes_and_leaves_the_naming_to_the_importers() {
        for version in VERSIONS {
            let files = [
                ("Game/Data/a.bin", patterned(1, 5000)),
                (r"Game\Data\b.bin", b"six".to_vec()),
                ("__MACOSX/Game/._a.bin", b"shadow".to_vec()),
            ];
            let source = source_of(rar(&files, version, false));
            assert_eq!(
                source.list().unwrap(),
                vec![
                    SourceEntry {
                        path: "Game/Data/a.bin".into(),
                        size: 5000
                    },
                    SourceEntry {
                        path: "Game/Data/b.bin".into(),
                        size: 3
                    },
                    // Skipped by the importers, which normalize names themselves.
                    SourceEntry {
                        path: "__MACOSX/Game/._a.bin".into(),
                        size: 6
                    },
                ],
                "{version:?}"
            );
        }
    }

    #[test]
    fn every_entry_of_a_solid_archive_reads_back_in_one_decoding_pass() {
        for version in VERSIONS {
            let files = twenty();
            let source = source_of(rar(&files, version, true));
            assert_eq!(source.list().unwrap().len(), 20);
            for (index, (_, bytes)) in files.iter().enumerate() {
                assert_eq!(
                    &read_all(&source, index),
                    bytes,
                    "{version:?} entry {index}"
                );
            }
            assert_eq!(source.decode_passes(), 1, "{version:?}: decoded once");
        }
    }

    #[test]
    fn a_small_window_decodes_the_archive_a_few_times_not_once_per_entry() {
        for version in VERSIONS {
            let files = twenty();
            let source = source_of(rar(&files, version, true)).with_window_budget(20_000);
            for (index, (_, bytes)) in files.iter().enumerate() {
                assert_eq!(
                    &read_all(&source, index),
                    bytes,
                    "{version:?} entry {index}"
                );
            }
            let passes = source.decode_passes();
            assert!((2..20).contains(&passes), "{version:?}: {passes} passes");
        }
    }

    #[test]
    fn entries_open_out_of_order_and_twice() {
        for version in VERSIONS {
            for solid in [true, false] {
                let files = twenty();
                let source = source_of(rar(&files, version, solid));
                for index in [19, 0, 7, 7, 19, 3] {
                    assert_eq!(
                        read_all(&source, index),
                        files[index].1,
                        "{version:?} solid {solid} entry {index}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_empty_file_reads_as_nothing_without_decoding() {
        let files = [("a.bin", patterned(2, 100)), ("empty.txt", Vec::new())];
        let source = source_of(rar(&files, ArchiveVersion::Rar50, true));
        let listing = source.list().unwrap();
        let empty = listing.iter().position(|e| e.path == "empty.txt").unwrap();
        assert_eq!(read_all(&source, empty), Vec::<u8>::new());
        assert_eq!(source.decode_passes(), 0);
    }

    #[test]
    fn a_damaged_archive_is_an_error_when_read() {
        let files = [("a.bin", patterned(3, 4000)), ("b.bin", patterned(4, 4000))];
        let mut bytes = rar(&files, ArchiveVersion::Rar50, true);
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        let len = bytes.len() as u64;
        // Either the headers or a payload are hit; whichever it is, no wrong bytes come out.
        let Ok(source) = RarSource::new(Arc::new(bytes), len) else {
            return;
        };
        for (index, (_, wanted)) in files.iter().enumerate().take(source.list().unwrap().len()) {
            let mut got = Vec::new();
            let read = source.open(index).and_then(|mut r| r.read_to_end(&mut got));
            assert!(read.is_err() || &got == wanted, "entry {index}");
        }
    }

    #[test]
    fn what_is_no_archive_is_an_error_for_the_player() {
        for bytes in [Vec::new(), b"not a rar at all".to_vec(), vec![0; 5000]] {
            let len = bytes.len() as u64;
            assert!(
                !RarSource::new(Arc::new(bytes), len)
                    .err()
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn an_index_past_the_listing_is_not_found() {
        let source = source_of(rar(&[("a", b"x".to_vec())], ArchiveVersion::Rar50, false));
        assert_eq!(
            source.open(9).err().unwrap().kind(),
            std::io::ErrorKind::NotFound
        );
    }
}
