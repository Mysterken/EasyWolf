// crates/wolf-host/src/sevenz_source.rs
//! A `.7z` archive as a [`GameSource`]: the import copies a game out of it like out of a folder.
//!
//! The archive is listed from its headers alone. A file is read by decoding its compression block
//! (a solid block holds many files in one stream), through the window cache of
//! [`crate::archive_window`]: the files of one block that an import opens one after the other are
//! decoded in one pass. The archive is read by position ([`ReadAt`]), so several sources over one
//! file do not share a seek offset.
//!
//! An encrypted entry fails when it is opened, not when the archive is listed. The codecs are the
//! pure-Rust ones of `sevenz-rust2` (`Copy`, `LZMA`, `LZMA2`, `BZip2`, `Deflate` and the `BCJ` filters).
//! Every entry is checked against its declared size and CRC-32 as it is decoded.

use std::fs::File;
use std::io::{self, Read};
use std::sync::Arc;

use sevenz_rust2::{Archive, BlockDecoder, Password};

use crate::archive_window::{DEFAULT_WINDOW_BUDGET, Window, WindowCache, invalid, listed_path};
use crate::game_source::{GameSource, SourceEntry};
use crate::zip_source::{Cursor, ReadAt};

/// The files of a `.7z` archive. Folders are left out.
pub struct SevenZSource<R: ReadAt + 'static> {
    source: Arc<R>,
    len: u64,
    archive: Archive,
    /// Each listed file's place in `archive.files`.
    files: Vec<usize>,
    listing: Vec<SourceEntry>,
    cache: WindowCache,
}

impl SevenZSource<File> {
    /// The archive in `file`, which is read by position and so needs no seek offset of its own.
    ///
    /// # Errors
    ///
    /// As [`SevenZSource::new`], and a file whose length is unknown.
    pub fn from_file(file: File) -> Result<Self, String> {
        let len = file
            .metadata()
            .map_err(|error| format!("cannot read the archive: {error}"))?
            .len();
        Self::new(Arc::new(file), len)
    }
}

impl<R: ReadAt + 'static> SevenZSource<R> {
    /// The archive of `len` bytes in `source`; only its headers are read.
    ///
    /// # Errors
    ///
    /// `source` is no 7z archive, is cut short, has encrypted headers or cannot be read; the
    /// message is for the player.
    pub fn new(source: Arc<R>, len: u64) -> Result<Self, String> {
        let mut cursor = Cursor::new(source.clone(), len);
        let archive = Archive::read(&mut cursor, &Password::empty())
            .map_err(|error| format!("this is not a readable 7z archive: {error}"))?;
        let mut files = Vec::new();
        let mut listing = Vec::new();
        for (at, entry) in archive.files.iter().enumerate() {
            if entry.is_directory() || entry.is_anti_item() {
                continue;
            }
            let Some(path) = listed_path(entry.name()) else {
                continue;
            };
            files.push(at);
            listing.push(SourceEntry {
                path,
                size: entry.size(),
            });
        }
        Ok(Self {
            source,
            len,
            archive,
            files,
            listing,
            cache: WindowCache::new(DEFAULT_WINDOW_BUDGET),
        })
    }

    /// The source keeping at most `bytes` of decoded files besides the one asked for per pass.
    #[must_use]
    pub fn with_window_budget(mut self, bytes: u64) -> Self {
        self.cache.set_budget(bytes);
        self
    }

    /// How many times a compression block was decoded from its start.
    pub fn decode_passes(&self) -> usize {
        self.cache.passes()
    }

    /// Decodes the block of file `target` from its start; keeps `target` and the files after it in
    /// the block while they fit `budget`.
    fn decode_window(&self, target: usize, budget: u64) -> io::Result<Window> {
        let block = self
            .archive
            .stream_map
            .file_block_index
            .get(target)
            .copied()
            .flatten()
            .ok_or_else(|| invalid("the entry has no data in the archive"))?;
        let first = self.archive.stream_map.block_first_file_index[block];
        let password = Password::empty();
        let mut cursor = Cursor::new(self.source.clone(), self.len);
        let decoder = BlockDecoder::new(1, block, &self.archive, &password, &mut cursor);
        let mut window = Window::new();
        let (mut at, mut kept) = (first, 0u64);
        decoder
            .for_each_entries(&mut |entry, reader| {
                let this = at;
                at += 1;
                // Before the target: the decoder drains it to keep the stream going.
                if this < target || !entry.has_stream() {
                    return Ok(true);
                }
                if this > target && kept.saturating_add(entry.size()) > budget {
                    return Ok(false);
                }
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes)?;
                kept += bytes.len() as u64;
                window.insert(this, bytes);
                Ok(true)
            })
            .map_err(invalid)?;
        Ok(window)
    }
}

impl<R: ReadAt + 'static> GameSource for SevenZSource<R> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        Ok(self.listing.clone())
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        let file = *self
            .files
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
        // An empty file has nothing to decode, with a stream of no bytes or without one.
        let entry = &self.archive.files[file];
        if !entry.has_stream() || entry.size() == 0 {
            return Ok(Box::new(io::empty()));
        }
        if self.archive.is_file_encrypted(file) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "encrypted entries are not supported",
            ));
        }
        let bytes = self
            .cache
            .take(file, |budget| self.decode_window(file, budget))?;
        Ok(Box::new(io::Cursor::new(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_fixtures::{patterned, sevenz};
    use pretty_assertions::assert_eq;
    use std::io::Read;
    use std::sync::Arc;

    use crate::game_source::{GameSource, SourceEntry};

    fn source_of(bytes: Vec<u8>) -> SevenZSource<Vec<u8>> {
        let len = bytes.len() as u64;
        SevenZSource::new(Arc::new(bytes), len).unwrap()
    }

    fn read_all(source: &SevenZSource<Vec<u8>>, index: usize) -> Vec<u8> {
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

    #[test]
    fn the_listing_has_the_files_with_slashes_and_sizes_and_leaves_the_naming_to_the_importers() {
        let files = [
            ("Game/Data/a.bin", patterned(1, 5000)),
            (r"Game\Data\b.bin", b"six".to_vec()),
            ("__MACOSX/Game/._a.bin", b"shadow".to_vec()),
        ];
        let source = source_of(sevenz(&files, false));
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
            ]
        );
    }

    #[test]
    fn every_entry_of_a_solid_archive_reads_back_in_one_decoding_pass() {
        let files = twenty();
        let source = source_of(sevenz(&files, true));
        assert_eq!(source.list().unwrap().len(), 20);
        for (index, (_, bytes)) in files.iter().enumerate() {
            assert_eq!(&read_all(&source, index), bytes, "entry {index}");
        }
        assert_eq!(source.decode_passes(), 1, "the block was decoded once");
    }

    #[test]
    fn a_small_window_decodes_the_block_a_few_times_not_once_per_entry() {
        let files = twenty();
        let source = source_of(sevenz(&files, true)).with_window_budget(20_000);
        for (index, (_, bytes)) in files.iter().enumerate() {
            assert_eq!(&read_all(&source, index), bytes, "entry {index}");
        }
        let passes = source.decode_passes();
        assert!((2..20).contains(&passes), "{passes} passes");
    }

    #[test]
    fn entries_open_out_of_order_and_twice() {
        let files = twenty();
        let source = source_of(sevenz(&files, true));
        for index in [19, 0, 7, 7, 19, 3] {
            assert_eq!(read_all(&source, index), files[index].1, "entry {index}");
        }
    }

    #[test]
    fn a_non_solid_archive_reads_each_entry_from_its_own_block() {
        let files = twenty();
        let source = source_of(sevenz(&files, false));
        for index in [5, 0, 19, 12] {
            assert_eq!(read_all(&source, index), files[index].1, "entry {index}");
        }
    }

    #[test]
    fn an_empty_file_reads_as_nothing_without_decoding() {
        let files = [("a.bin", patterned(2, 100)), ("empty.txt", Vec::new())];
        let source = source_of(sevenz(&files, false));
        let listing = source.list().unwrap();
        let empty = listing.iter().position(|e| e.path == "empty.txt").unwrap();
        assert_eq!(read_all(&source, empty), Vec::<u8>::new());
        assert_eq!(source.decode_passes(), 0);
    }

    #[test]
    fn a_damaged_block_is_an_error_when_read() {
        let files = [("a.bin", patterned(3, 4000)), ("b.bin", patterned(4, 4000))];
        let mut bytes = sevenz(&files, true);
        bytes[40] ^= 0xff; // inside the packed stream, after the 32-byte signature header
        let source = source_of(bytes);
        let mut got = Vec::new();
        assert!(
            source
                .open(0)
                .and_then(|mut r| r.read_to_end(&mut got))
                .is_err()
        );
    }

    #[test]
    fn what_is_no_archive_is_an_error_for_the_player() {
        for bytes in [Vec::new(), b"not a 7z at all".to_vec(), vec![0; 5000]] {
            let len = bytes.len() as u64;
            assert!(
                !SevenZSource::new(Arc::new(bytes), len)
                    .err()
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn an_index_past_the_listing_is_not_found() {
        let source = source_of(sevenz(&[("a", b"x".to_vec())], false));
        assert_eq!(
            source.open(9).err().unwrap().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_name_that_leaves_the_folder_stays_listed_for_the_importers_to_refuse() {
        let files = [
            ("Data/MapData/Town.mps", b"town".to_vec()),
            ("Data/../../evil.txt", b"evil".to_vec()),
        ];
        let source = source_of(sevenz(&files, false));
        let paths: Vec<String> = source.list().unwrap().into_iter().map(|e| e.path).collect();
        assert!(
            paths.contains(&"Data/../../evil.txt".to_owned()),
            "{paths:?}"
        );
    }
}
