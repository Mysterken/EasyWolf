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

/// The placeholder password [`v3_archive`] frames its archives with, for the game passphrase a
/// test hands to the registry. Not a key of any game.
pub const V3_PLACEHOLDER_PASSWORD: [u8; 6] = [0x11, 0x12, 0x13, 0x14, 0x15, 0x16];

/// The 12-byte stream key of a `DXArchive` v3 made from `password`.
fn v3_stream_key(password: &[u8]) -> [u8; 12] {
    let mut k = [0xAA; 12];
    for (byte, &p) in k.iter_mut().zip(password.iter().cycle()) {
        *byte = p;
    }
    k[2] ^= 0x8A;
    k[5] ^= 0xAC;
    k[9] ^= 0x7F;
    k[11] ^= 0xCC;
    k[0] = !k[0];
    k[1] = k[1].rotate_left(4);
    k[3] = !k[3].rotate_left(4);
    k[4] = !k[4];
    k[6] = !k[6];
    k[7] = !k[7].rotate_right(3);
    k[8] = k[8].rotate_left(3);
    k[10] = k[10].rotate_left(4) ^ 0xD6;
    k
}

/// A `.wolf` (`DXArchive` v3) with `files` as entries of its root directory (an entry's name may
/// hold `/`), framed with the key of `password`: mounts with a registry that was given
/// `password` as the game passphrase.
pub fn v3_archive(password: &[u8], files: &[(&str, &[u8])]) -> Vec<u8> {
    let le32 = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
    let mut payloads = Vec::new();
    let mut names = Vec::new();
    let mut placed = Vec::new();
    for (name, data) in files {
        placed.push((names.len(), payloads.len(), data.len()));
        payloads.extend_from_slice(data);
        // An empty upper-case copy, then the name.
        names.extend_from_slice(&[0; 4]);
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let data_start = 24;
    let name_table_at = data_start + payloads.len();
    let file_table_at = names.len();
    let dir_table_at = file_table_at + 44 * files.len();

    let mut head = names;
    for (name_at, offset, len) in placed {
        let mut record = [0u8; 44];
        record[0..4].copy_from_slice(&le32(name_at));
        record[32..36].copy_from_slice(&le32(offset));
        record[36..40].copy_from_slice(&le32(len));
        record[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        head.extend_from_slice(&record);
    }
    let mut directory = [0u8; 16];
    directory[8..12].copy_from_slice(&le32(files.len()));
    head.extend_from_slice(&directory);

    let mut bytes = b"DX\x03\x00".to_vec();
    for field in [
        head.len(),
        data_start,
        name_table_at,
        file_table_at,
        dir_table_at,
    ] {
        bytes.extend_from_slice(&le32(field));
    }
    bytes.extend_from_slice(&payloads);
    bytes.extend_from_slice(&head);
    let key = v3_stream_key(password);
    for (byte, k) in bytes.iter_mut().zip(key.iter().cycle()) {
        *byte ^= k;
    }
    bytes
}
