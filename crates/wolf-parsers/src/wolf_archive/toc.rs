//! The table of contents: the DXA v3 / v6 headers, the directory walk, the file records
//! and the name tables.

use super::*;

/// Reads `len` bytes at `offset` of `src`. A range that is not wholly inside
/// the source is an error before any memory is claimed for it, so a size field
/// that lies cannot ask for more than the source holds.
pub(super) fn read_range(
    src: &dyn ByteSource,
    offset: u64,
    len: u64,
    what: &'static str,
) -> Result<Vec<u8>, WolfArchiveError> {
    let end = offset
        .checked_add(len)
        .ok_or(WolfArchiveError::OutOfRange(what))?;
    if end > src.len() {
        return Err(WolfArchiveError::OutOfRange(what));
    }
    let len = to_usize(len, what)?;
    let mut buf = Vec::new();
    reserve(&mut buf, len, what)?;
    buf.resize(len, 0);
    src.read_at(offset, &mut buf)?;
    Ok(buf)
}

/// Parses a `DXArchive` v6: a 48-byte header, then payloads and an
/// uncompressed TOC, all XOR-ed with `key`. The header and the TOC start the
/// key stream at 0. `raw_header` is the first 24 bytes as stored; the rest of
/// the header is read here once `key` has opened the magic. Names follow the
/// header's code page.
pub(super) fn read_dxa_v6(
    src: &dyn ByteSource,
    raw_header: &[u8; HEADER_LEN_V3],
    key: &[u8; DXA_KEY_LEN],
) -> Result<WolfArchive, WolfArchiveError> {
    let mut magic = [raw_header[0], raw_header[1], raw_header[2], raw_header[3]];
    dxa_xor(key, &mut magic, 0);
    if magic != MAGIC_V6 {
        return Err(WolfArchiveError::InvalidMagic(magic));
    }
    if src.len() < to_u64(HEADER_LEN_V6) {
        return Err(WolfArchiveError::OutOfRange("header"));
    }
    let mut header = [0u8; HEADER_LEN_V6];
    header[..HEADER_LEN_V3].copy_from_slice(raw_header);
    src.read_at(to_u64(HEADER_LEN_V3), &mut header[HEADER_LEN_V3..])?;
    dxa_xor(key, &mut header, 0);

    const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
    let head_size = u64::from(read_u32(&header, 4).ok_or(HEADER)?);
    let data_start = read_u64(&header, 8).ok_or(HEADER)?;
    let name_table_at = read_u64(&header, 16).ok_or(HEADER)?;
    let file_table_at = read_u64(&header, 24).ok_or(HEADER)?;
    let dir_table_at = read_u64(&header, 32).ok_or(HEADER)?;
    let code_page = u32::try_from(read_u64(&header, 40).ok_or(HEADER)?).unwrap_or_default();
    if head_size == 0 {
        return Err(WolfArchiveError::OutOfRange("table of contents"));
    }

    let mut head = read_range(src, name_table_at, head_size, "table of contents")?;
    dxa_xor(key, &mut head, 0);
    let entries = read_directory_entries(
        &head,
        TocLayout::V6,
        to_usize(file_table_at, "file table")?,
        to_usize(dir_table_at, "directory table")?,
        code_page,
    )?;
    Ok(WolfArchive {
        entries,
        data_start,
        cipher: Cipher::V6 { key: *key },
    })
}

/// Parses a classic `DXArchive` v3: a 24-byte header, then payloads and an
/// uncompressed TOC, all XOR-ed with `key` at their absolute file offsets.
/// `raw_header` is the header as stored. Names are Shift-JIS.
pub(super) fn read_dxa_v3(
    src: &dyn ByteSource,
    raw_header: &[u8; HEADER_LEN_V3],
    key: &[u8; DXA_KEY_LEN],
) -> Result<WolfArchive, WolfArchiveError> {
    let mut header = *raw_header;
    dxa_xor(key, &mut header, 0);
    let magic = [header[0], header[1], header[2], header[3]];
    if magic != MAGIC_V3 {
        return Err(WolfArchiveError::InvalidMagic(magic));
    }
    let field = |at: usize| u64::from(read_u32(&header, at).unwrap_or_default());
    let head_size = field(4);
    let (data_start, name_table_at, file_table_at, dir_table_at) =
        (field(8), field(12), field(16), field(20));

    if head_size == 0 {
        return Err(WolfArchiveError::OutOfRange("table of contents"));
    }
    let mut head = read_range(src, name_table_at, head_size, "table of contents")?;
    dxa_xor(key, &mut head, name_table_at);

    let entries = read_directory_entries(
        &head,
        TocLayout::V3,
        to_usize(file_table_at, "file table")?,
        to_usize(dir_table_at, "directory table")?,
        CODE_PAGE_SHIFT_JIS,
    )?;
    Ok(WolfArchive {
        entries,
        data_start,
        cipher: Cipher::V3 { key: *key },
    })
}

/// Directories nest this deep at most; real archives stay in single digits.
pub(super) const MAX_DIRECTORY_DEPTH: usize = 64;

/// Reads the files of every directory from the decoded TOC, depth first in
/// record order. Each name is the `/`-separated path from the archive root.
pub(super) fn read_directory_entries(
    head: &[u8],
    layout: TocLayout,
    file_table: usize,
    dir_table: usize,
    char_code: u32,
) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
    read_directory_entries_keyed(head, layout, file_table, dir_table, char_code, None)
}

/// Like [`read_directory_entries`]; with a master `key_seed`, every file also
/// gets the key made from the seed and its upper-case path.
pub(super) fn read_directory_entries_keyed(
    head: &[u8],
    layout: TocLayout,
    file_table: usize,
    dir_table: usize,
    char_code: u32,
    key_seed: Option<&[u8]>,
) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
    let tables = Tables {
        head,
        layout,
        file_table,
        dir_table,
        char_code,
        key_seed,
    };
    let mut entries = Vec::new();
    // The root is offset 0; a link back to it is a cycle like any other.
    let mut visited = HashSet::from([0]);
    // The upper-case names of the directories above the one being read, root
    // excluded, outermost first.
    let mut dirs = Vec::new();
    tables.read_directory(0, "", 0, &mut visited, &mut dirs, &mut entries)?;
    Ok(entries)
}

/// The record layout of a TOC: v8 and v6 have 64-bit fields (v6 without the
/// Huffman size), v3 32-bit ones.
#[derive(Debug, Clone, Copy)]
pub(super) enum TocLayout {
    V8,
    V6,
    V3,
}

/// One file record, whatever the layout.
pub(super) struct FileRecord {
    pub(super) name_address: u64,
    pub(super) attributes: u64,
    pub(super) data_address: u64,
    pub(super) data_size: u64,
    pub(super) press_data_size: Option<u64>,
    pub(super) huff_press_data_size: Option<u64>,
}

impl TocLayout {
    pub(super) fn directory_len(self) -> usize {
        match self {
            Self::V8 | Self::V6 => DARC_DIRECTORY_LEN,
            Self::V3 => DARC_DIRECTORY_LEN_V3,
        }
    }

    pub(super) fn filehead_len(self) -> usize {
        match self {
            Self::V8 => DARC_FILEHEAD_LEN,
            Self::V6 => DARC_FILEHEAD_LEN_V6,
            Self::V3 => DARC_FILEHEAD_LEN_V3,
        }
    }

    /// The `(file count, first file record offset)` of a directory record.
    pub(super) fn directory(self, rec: &[u8]) -> Option<(u64, u64)> {
        match self {
            Self::V8 | Self::V6 => Some((read_u64(rec, 16)?, read_u64(rec, 24)?)),
            Self::V3 => Some((read_u32(rec, 8)?.into(), read_u32(rec, 12)?.into())),
        }
    }

    pub(super) fn filehead(self, rec: &[u8]) -> Option<FileRecord> {
        let unpressed = |v: u64, none: u64| (v != none).then_some(v);
        Some(match self {
            Self::V8 => FileRecord {
                name_address: read_u64(rec, 0)?,
                attributes: read_u64(rec, 8)?,
                data_address: read_u64(rec, 40)?,
                data_size: read_u64(rec, 48)?,
                press_data_size: unpressed(read_u64(rec, 56)?, u64::MAX),
                huff_press_data_size: unpressed(read_u64(rec, 64)?, u64::MAX),
            },
            // The v8 record without its last field.
            Self::V6 => FileRecord {
                name_address: read_u64(rec, 0)?,
                attributes: read_u64(rec, 8)?,
                data_address: read_u64(rec, 40)?,
                data_size: read_u64(rec, 48)?,
                press_data_size: unpressed(read_u64(rec, 56)?, u64::MAX),
                huff_press_data_size: None,
            },
            // name, attributes, three 8-byte times, then address, size, press size.
            Self::V3 => FileRecord {
                name_address: read_u32(rec, 0)?.into(),
                attributes: read_u32(rec, 4)?.into(),
                data_address: read_u32(rec, 32)?.into(),
                data_size: read_u32(rec, 36)?.into(),
                press_data_size: unpressed(read_u32(rec, 40)?.into(), u32::MAX.into()),
                huff_press_data_size: None,
            },
        })
    }
}

/// The decoded TOC with the addresses of its tables.
pub(super) struct Tables<'a> {
    pub(super) head: &'a [u8],
    pub(super) layout: TocLayout,
    pub(super) file_table: usize,
    pub(super) dir_table: usize,
    pub(super) char_code: u32,
    /// The master seed of the per-file keys, in the archives that have them.
    pub(super) key_seed: Option<&'a [u8]>,
}

impl<'a> Tables<'a> {
    /// Appends the files under the directory at `dir_offset` (in the
    /// directory table), whose own path is `parent`.
    pub(super) fn read_directory(
        &self,
        dir_offset: usize,
        parent: &str,
        depth: usize,
        visited: &mut HashSet<usize>,
        dirs: &mut Vec<&'a [u8]>,
        entries: &mut Vec<WolfArchiveEntry>,
    ) -> Result<(), WolfArchiveError> {
        const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("table of contents");
        if depth > MAX_DIRECTORY_DEPTH {
            return Err(TOC);
        }
        let start = self.dir_table.checked_add(dir_offset).ok_or(TOC)?;
        let dir = self
            .head
            .get(start..start.saturating_add(self.layout.directory_len()))
            .ok_or(TOC)?;
        let (count, first) = self.layout.directory(dir).ok_or(TOC)?;
        let count = to_usize(count, "file count")?;
        let first = to_usize(first, "file records")?;
        // Records have a fixed size, so the count is bounded by the TOC size.
        let record_len = self.layout.filehead_len();
        if count > self.head.len().checked_div(record_len).ok_or(TOC)? {
            return Err(TOC);
        }

        let first_record = self.file_table.checked_add(first);
        for n in 0..count {
            let at = first_record
                .and_then(|p| p.checked_add(n.checked_mul(record_len)?))
                .ok_or(TOC)?;
            let rec = self
                .head
                .get(at..at.saturating_add(record_len))
                .ok_or(TOC)?;
            let rec = self.layout.filehead(rec).ok_or(TOC)?;
            let name_address = to_usize(rec.name_address, "name address")?;
            let name = read_name(self.head, name_address, self.char_code)?;
            if name == "." || name == ".." {
                continue;
            }
            let path = if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            };
            if rec.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                // A directory's `data_address` is its offset in the directory table.
                let child = to_usize(rec.data_address, "child directory")?;
                if visited.insert(child) {
                    dirs.push(upper_name(self.head, name_address)?);
                    let read = self.read_directory(
                        child,
                        &path,
                        depth.saturating_add(1),
                        visited,
                        dirs,
                        entries,
                    );
                    dirs.pop();
                    read?;
                }
                continue;
            }
            let file_key = match self.key_seed {
                Some(seed) => {
                    let nearest_first: Vec<&[u8]> = dirs.iter().rev().copied().collect();
                    Some(file_key(
                        seed,
                        upper_name(self.head, name_address)?,
                        &nearest_first,
                    ))
                }
                None => None,
            };
            entries.push(WolfArchiveEntry {
                name: path,
                attributes: rec.attributes,
                data_address: rec.data_address,
                data_size: rec.data_size,
                press_data_size: rec.press_data_size,
                huff_press_data_size: rec.huff_press_data_size,
                file_key,
            });
        }
        Ok(())
    }
}

/// The upper-case ASCII copy of the name at `at` in the name table, without
/// its padding: the part the per-file keys are made from.
pub(super) fn upper_name(head: &[u8], at: usize) -> Result<&[u8], WolfArchiveError> {
    const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("name table");
    let start = at.checked_add(4).ok_or(TOC)?;
    let tail = head.get(start..).ok_or(TOC)?;
    nul_terminated(tail).ok_or(TOC)
}

/// The bytes before the first NUL of `bytes`; `None` without a NUL.
pub(super) fn nul_terminated(bytes: &[u8]) -> Option<&[u8]> {
    let len = bytes.iter().position(|&b| b == 0)?;
    bytes.get(..len)
}

/// The part of `buf`, which holds archive bytes from file offset `offset` on,
/// that covers the file positions `from..to`; `None` when they are not
/// inside it.
pub(super) fn region_mut(buf: &mut [u8], offset: u64, from: u64, to: u64) -> Option<&mut [u8]> {
    let start = usize::try_from(from.checked_sub(offset)?).ok()?;
    let end = usize::try_from(to.checked_sub(offset)?).ok()?;
    buf.get_mut(start..end)
}

/// Reads the original-case name that follows the upper-case copy in the name
/// table. The `parity` checksum is informational and not validated.
pub(super) fn read_name(
    head: &[u8],
    at: usize,
    char_code: u32,
) -> Result<String, WolfArchiveError> {
    const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("name table");
    // The upper-case copy is a count of 4-byte units, after a 4-byte prefix.
    let upper_len = usize::from(read_u16(head, at).ok_or(TOC)?).saturating_mul(4);
    let start = at
        .checked_add(4)
        .and_then(|name| name.checked_add(upper_len))
        .ok_or(TOC)?;
    let tail = head.get(start..).ok_or(TOC)?;
    let name = nul_terminated(tail).ok_or(TOC)?;
    let encoding = if char_code == CODE_PAGE_UTF8 {
        UTF_8
    } else {
        SHIFT_JIS
    };
    Ok(encoding.decode_without_bom_handling(name).0.into_owned())
}
