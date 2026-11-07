// crates/wolf-host/src/archive_fixtures.rs
//! `.7z` and `.rar` archives built for the tests of the archive sources, the sideloader, the
//! containers and the importers. Behind the `test-support` feature for the front ends' tests.

use rars::{ArchiveVersion, Builder};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, SourceReader};

/// `len` bytes that compress a little and are not all alike.
pub fn patterned(seed: u32, len: usize) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|i| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if i % 3 == 0 {
                u8::try_from(state >> 24).unwrap()
            } else {
                b'a' + u8::try_from(i % 7).unwrap()
            }
        })
        .collect()
}

/// A `.7z` of `files`; `solid` packs them in one block, else each has its own.
pub fn sevenz<N: AsRef<str>, B: AsRef<[u8]>>(files: &[(N, B)], solid: bool) -> Vec<u8> {
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
    if solid {
        let entries = files
            .iter()
            .map(|(name, _)| ArchiveEntry::new_file(name.as_ref()))
            .collect();
        let readers = files
            .iter()
            .map(|(_, bytes)| SourceReader::new(bytes.as_ref()))
            .collect();
        writer.push_archive_entries(entries, readers).unwrap();
    } else {
        for (name, bytes) in files {
            writer
                .push_archive_entry(ArchiveEntry::new_file(name.as_ref()), Some(bytes.as_ref()))
                .unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

/// A `.rar` of `files` in `version`, solid or not.
pub fn rar<N: AsRef<str>, B: AsRef<[u8]>>(
    files: &[(N, B)],
    version: ArchiveVersion,
    solid: bool,
) -> Vec<u8> {
    let mut builder = Builder::new(version).solid(solid);
    for (name, bytes) in files {
        builder
            .add_bytes(
                name.as_ref().as_bytes().to_vec(),
                bytes.as_ref().to_vec(),
                None,
                None,
            )
            .unwrap();
    }
    builder.to_bytes().unwrap()
}

/// A RAR 5 archive, the format current `WinRAR` writes.
pub fn rar5<N: AsRef<str>, B: AsRef<[u8]>>(files: &[(N, B)], solid: bool) -> Vec<u8> {
    rar(files, ArchiveVersion::Rar50, solid)
}
