//! The archive readers: the ZIP central directory and entries (stored or deflated), and
//! the 7z and RAR loaders.

use super::*;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};

/// One entry of a ZIP central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// The entry's path in the archive.
    pub name: String,
    pub(super) flags: u16,
    pub(super) method: u16,
    pub(super) compressed_size: u32,
    pub(super) size: u32,
    pub(super) crc32: u32,
    pub(super) header_offset: u32,
}

impl ZipEntry {
    /// Where the entry's local header starts in the archive.
    pub fn offset(&self) -> u64 {
        u64::from(self.header_offset)
    }

    /// The length of the entry's data as the archive holds it.
    pub fn compressed_size(&self) -> u64 {
        u64::from(self.compressed_size)
    }

    /// The length of the entry's content, unpacked.
    pub fn size(&self) -> u64 {
        u64::from(self.size)
    }

    /// The CRC-32 of the entry's unpacked content, as the directory records it.
    pub fn crc32(&self) -> u32 {
        self.crc32
    }

    /// Whether the entry is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.flags & FLAG_ENCRYPTED != 0
    }

    /// Whether the entry's data is stored as it is.
    pub fn is_stored(&self) -> bool {
        self.method == METHOD_STORED
    }

    /// Whether the entry's data is deflated.
    pub fn is_deflated(&self) -> bool {
        self.method == METHOD_DEFLATED
    }
}

/// The length of an entry's local header before its name.
pub(crate) const LOCAL_HEADER_LEN: usize = 30;

/// Where an entry's data starts, relative to the start of its local header,
/// from the first [`LOCAL_HEADER_LEN`] bytes of that header; `None` when they
/// are no local header.
pub(crate) fn local_data_start(header: &[u8]) -> Option<u64> {
    if le32(header, 0) != Some(LOCAL_SIGNATURE) {
        return None;
    }
    Some(LOCAL_HEADER_LEN as u64 + u64::from(le16(header, 26)?) + u64::from(le16(header, 28)?))
}

pub(super) const EOCD_SIGNATURE: u32 = 0x0605_4b50;

pub(super) const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;

pub(super) const LOCAL_SIGNATURE: u32 = 0x0403_4b50;

pub(super) const EOCD_LEN: usize = 22;

/// The longest comment an end-of-directory record can carry.
pub(super) const MAX_COMMENT: usize = 0xffff;

pub(super) const FLAG_ENCRYPTED: u16 = 1;

pub(super) const FLAG_UTF8: u16 = 1 << 11;

pub(super) const METHOD_STORED: u16 = 0;

pub(super) const METHOD_DEFLATED: u16 = 8;

pub(super) fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

pub(super) fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A name from the archive: UTF-8 when the archive says so or it is valid
/// UTF-8, else Shift-JIS, which Japanese Windows archivers write.
pub(super) fn decode_name(raw: &[u8], flags: u16) -> String {
    if flags & FLAG_UTF8 != 0 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    match std::str::from_utf8(raw) {
        Ok(name) => name.to_owned(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(raw).0.into_owned(),
    }
}

/// Where the central directory is: the entry count, and its offset and size
/// in the file.
pub(super) struct EndRecord {
    pub(super) count: u16,
    pub(super) directory: u32,
    pub(super) size: u32,
}

/// The end-of-directory record in `tail`, the last bytes of an archive (at
/// most [`EOCD_LEN`] + [`MAX_COMMENT`] of them).
pub(super) fn read_end_record(tail: &[u8]) -> Result<EndRecord, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let eocd = (0..=tail.len().saturating_sub(EOCD_LEN))
        .rev()
        .find(|&at| le32(tail, at) == Some(EOCD_SIGNATURE))
        .ok_or_else(|| SideloadError::new("this is not a ZIP archive"))?;
    let count = le16(tail, eocd + 10).ok_or_else(broken)?;
    let size = le32(tail, eocd + 12).ok_or_else(broken)?;
    let directory = le32(tail, eocd + 16).ok_or_else(broken)?;
    if count == u16::MAX || directory == u32::MAX {
        return Err(SideloadError::new("ZIP64 archives are not supported"));
    }
    Ok(EndRecord {
        count,
        directory,
        size,
    })
}

/// The `count` entries of the central directory `directory`, which starts at
/// the first entry.
pub(super) fn parse_central_directory(
    directory: &[u8],
    count: u16,
) -> Result<Vec<ZipEntry>, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let mut at = 0;
    let mut entries = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        if le32(directory, at) != Some(CENTRAL_SIGNATURE) {
            return Err(broken());
        }
        let field16 = |offset: usize| le16(directory, at + offset).ok_or_else(broken);
        let field32 = |offset: usize| le32(directory, at + offset).ok_or_else(broken);
        let flags = field16(8)?;
        let name_len = usize::from(field16(28)?);
        let extra_len = usize::from(field16(30)?);
        let comment_len = usize::from(field16(32)?);
        let raw_name = directory
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(broken)?;
        entries.push(ZipEntry {
            name: decode_name(raw_name, flags),
            flags,
            method: field16(10)?,
            compressed_size: field32(20)?,
            size: field32(24)?,
            crc32: field32(16)?,
            header_offset: field32(42)?,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// The entries of the ZIP archive `bytes`, read from its central directory.
///
/// # Errors
///
/// `bytes` is not a ZIP archive, is cut short, or is a ZIP64 archive.
pub fn read_zip_directory(bytes: &[u8]) -> Result<Vec<ZipEntry>, SideloadError> {
    let earliest = bytes.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
    let end = read_end_record(&bytes[earliest..])?;
    let start = usize::try_from(end.directory)
        .map_err(|_| SideloadError::new("the ZIP archive is damaged or incomplete"))?;
    let directory = bytes
        .get(start..)
        .ok_or_else(|| SideloadError::new("the ZIP archive is damaged or incomplete"))?;
    parse_central_directory(directory, end.count)
}

/// Where the central directory of a ZIP archive is, as its end record says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryLocation {
    /// The directory's offset in the archive.
    pub offset: u64,
    /// The directory's length.
    pub size: u64,
    /// The number of entries.
    pub count: u16,
}

/// Where the central directory is, from `tail`, the last bytes of an archive
/// (at most 64 KiB + 22 are searched), for a reader that fetches the
/// directory itself.
///
/// # Errors
///
/// `tail` holds no end record, or the archive is a ZIP64 one.
pub fn locate_zip_directory(tail: &[u8]) -> Result<DirectoryLocation, SideloadError> {
    let earliest = tail.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
    let end = read_end_record(&tail[earliest..])?;
    Ok(DirectoryLocation {
        offset: u64::from(end.directory),
        size: u64::from(end.size),
        count: end.count,
    })
}

/// The `count` entries of `directory`, the bytes of a central directory
/// ([`locate_zip_directory`] says where they are and how many).
///
/// # Errors
///
/// `directory` is cut short or is not a central directory.
pub fn parse_zip_directory(directory: &[u8], count: u16) -> Result<Vec<ZipEntry>, SideloadError> {
    parse_central_directory(directory, count)
}

/// The entries of the ZIP archive in `source`, reading only its end: the
/// end-of-directory record and the central directory, so that a large
/// archive is listed without being read.
///
/// # Errors
///
/// As [`read_zip_directory`], and a `source` that cannot be read.
pub fn read_zip_directory_from(
    source: &mut (impl Read + Seek),
) -> Result<Vec<ZipEntry>, SideloadError> {
    let unreadable =
        |error: io::Error| SideloadError::new(format!("cannot read the archive: {error}"));
    let length = source.seek(SeekFrom::End(0)).map_err(unreadable)?;
    let tail_len = length.min((EOCD_LEN + MAX_COMMENT) as u64);
    source
        .seek(SeekFrom::Start(length - tail_len))
        .map_err(unreadable)?;
    let mut tail = vec![0; usize::try_from(tail_len).unwrap_or(0)];
    source.read_exact(&mut tail).map_err(unreadable)?;
    let end = read_end_record(&tail)?;
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    if u64::from(end.directory) + u64::from(end.size) > length {
        return Err(broken());
    }
    source
        .seek(SeekFrom::Start(u64::from(end.directory)))
        .map_err(unreadable)?;
    let mut directory = vec![0; usize::try_from(end.size).map_err(|_| broken())?];
    source.read_exact(&mut directory).map_err(unreadable)?;
    parse_central_directory(&directory, end.count)
}

/// Whether `entry` can be unpacked at all: it is not encrypted and is stored or deflated. The
/// errors are those of [`read_zip_entry`], so a game that would not open whole does not open lazily.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_entry(entry: &ZipEntry) -> Result<(), SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    if !matches!(entry.method, METHOD_STORED | METHOD_DEFLATED) {
        return Err(failed("unsupported compression method"));
    }
    Ok(())
}

/// The bytes of `entry` as the archive holds them, unpacked.
pub(super) fn unpack_entry(entry: &ZipEntry, data: &[u8]) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    let size = usize::try_from(entry.size).map_err(|_| failed("bad size"))?;
    let content = match entry.method {
        METHOD_STORED => data.to_vec(),
        METHOD_DEFLATED => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size)
            .map_err(|_| failed("does not inflate"))?,
        _ => return Err(failed("unsupported compression method")),
    };
    if content.len() != size {
        return Err(failed("size differs from the directory's"));
    }
    Ok(content)
}

/// The content of `entry` of the ZIP archive `bytes`.
///
/// # Errors
///
/// The entry is encrypted, uses a method other than stored or deflate, is
/// cut short, or does not inflate to its declared size.
pub fn read_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    let local = usize::try_from(entry.header_offset)
        .map_err(|_| SideloadError::new(format!("{}: bad offset", entry.name)))?;
    unpack_at(bytes, local, entry)
}

/// The content of `entry` from `slice`, a part of its archive that starts at
/// the entry's local header (what an HTTP range request at
/// [`ZipEntry::offset`] returns) and reaches the end of its data.
///
/// # Errors
///
/// As [`read_zip_entry`].
pub fn read_zip_entry_slice(slice: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, SideloadError> {
    unpack_at(slice, 0, entry)
}

/// The content of `entry`, whose local header is at `local` in `bytes`.
pub(super) fn unpack_at(
    bytes: &[u8],
    local: usize,
    entry: &ZipEntry,
) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    if le32(bytes, local) != Some(LOCAL_SIGNATURE) {
        return Err(failed("bad local header"));
    }
    let name_len = usize::from(le16(bytes, local + 26).ok_or_else(|| failed("cut short"))?);
    let extra_len = usize::from(le16(bytes, local + 28).ok_or_else(|| failed("cut short"))?);
    let start = local + 30 + name_len + extra_len;
    let packed = usize::try_from(entry.compressed_size).map_err(|_| failed("bad size"))?;
    let data = bytes
        .get(
            start
                ..start
                    .checked_add(packed)
                    .ok_or_else(|| failed("bad size"))?,
        )
        .ok_or_else(|| failed("cut short"))?;
    unpack_entry(entry, data)
}

/// The content of `entry` of the ZIP archive in `source`, reading only the
/// entry's own bytes.
///
/// # Errors
///
/// As [`read_zip_entry`], and a `source` that cannot be read.
pub fn read_zip_entry_from(
    source: &mut (impl Read + Seek),
    entry: &ZipEntry,
) -> Result<Vec<u8>, SideloadError> {
    let failed = |reason: &str| SideloadError::new(format!("{}: {reason}", entry.name));
    let unreadable = |_: io::Error| failed("cut short");
    if entry.flags & FLAG_ENCRYPTED != 0 {
        return Err(failed("encrypted entries are not supported"));
    }
    let local = u64::from(entry.header_offset);
    source.seek(SeekFrom::Start(local)).map_err(unreadable)?;
    let mut header = [0; 30];
    source.read_exact(&mut header).map_err(unreadable)?;
    if le32(&header, 0) != Some(LOCAL_SIGNATURE) {
        return Err(failed("bad local header"));
    }
    let variable = u64::from(le16(&header, 26).ok_or_else(|| failed("cut short"))?)
        + u64::from(le16(&header, 28).ok_or_else(|| failed("cut short"))?);
    source
        .seek(SeekFrom::Start(local + 30 + variable))
        .map_err(unreadable)?;
    let mut data = Vec::new();
    source
        .take(u64::from(entry.compressed_size))
        .read_to_end(&mut data)
        .map_err(unreadable)?;
    if data.len() as u64 != u64::from(entry.compressed_size) {
        return Err(failed("cut short"));
    }
    unpack_entry(entry, &data)
}

/// The content of one stored or deflated entry as a file of its own, inflated only as far as
/// what has been asked for: what an icon is read out of, without unpacking a whole executable.
pub(super) struct EntryReader<'a, S> {
    source: &'a mut S,
    /// Where the packed bytes not yet read begin, and end.
    next: u64,
    end: u64,
    /// `None` for a stored entry.
    state: Option<Box<InflateState>>,
    /// Packed bytes read and not yet inflated.
    packed: Vec<u8>,
    /// The content so far.
    content: Vec<u8>,
    size: usize,
    at: u64,
}

/// How much of an entry is read from the archive at a time.
const PACKED_STEP: u64 = 64 * 1024;

impl<'a, S: Read + Seek> EntryReader<'a, S> {
    /// The reader of `entry` of the archive `source`; `None` for one that cannot be unpacked or
    /// is larger than `limit`.
    pub(super) fn new(source: &'a mut S, entry: &ZipEntry, limit: u64) -> Option<Self> {
        if entry.is_encrypted() || entry.size() > limit {
            return None;
        }
        let state = match entry.method {
            METHOD_STORED => None,
            METHOD_DEFLATED => Some(InflateState::new_boxed(DataFormat::Raw)),
            _ => return None,
        };
        source.seek(SeekFrom::Start(entry.offset())).ok()?;
        let mut header = [0; LOCAL_HEADER_LEN];
        source.read_exact(&mut header).ok()?;
        let next = entry.offset() + local_data_start(&header)?;
        Some(Self {
            source,
            next,
            end: next + entry.compressed_size(),
            state,
            packed: Vec::new(),
            content: Vec::new(),
            size: usize::try_from(entry.size()).ok()?,
            at: 0,
        })
    }

    /// Reads and inflates until `wanted` bytes of the content are there, or all of it.
    fn fill(&mut self, wanted: usize) -> io::Result<()> {
        let wanted = wanted.min(self.size);
        let broken = || io::Error::from(io::ErrorKind::InvalidData);
        let mut out = vec![0; 32 * 1024];
        while self.content.len() < wanted {
            if self.packed.is_empty() && self.next < self.end {
                self.source.seek(SeekFrom::Start(self.next))?;
                let step = PACKED_STEP.min(self.end - self.next);
                self.source
                    .by_ref()
                    .take(step)
                    .read_to_end(&mut self.packed)?;
                if self.packed.is_empty() {
                    return Err(broken());
                }
                self.next += self.packed.len() as u64;
            }
            let Some(state) = &mut self.state else {
                if self.packed.is_empty() {
                    return Err(broken());
                }
                self.content.append(&mut self.packed);
                continue;
            };
            let step = inflate(state, &self.packed, &mut out, MZFlush::None);
            self.packed.drain(..step.bytes_consumed);
            self.content.extend_from_slice(&out[..step.bytes_written]);
            let stuck = step.bytes_consumed == 0 && step.bytes_written == 0;
            let ended = matches!(step.status, Ok(MZStatus::StreamEnd));
            if (stuck || ended) && self.content.len() < wanted {
                return Err(broken());
            }
        }
        Ok(())
    }
}

impl<S: Read + Seek> Read for EntryReader<'_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let at = usize::try_from(self.at)
            .unwrap_or(usize::MAX)
            .min(self.size);
        self.fill(at.saturating_add(buffer.len()))?;
        let there = self.content.get(at..).unwrap_or_default();
        let read = there.len().min(buffer.len());
        buffer[..read].copy_from_slice(&there[..read]);
        self.at += read as u64;
        Ok(read)
    }
}

impl<S: Read + Seek> Seek for EntryReader<'_, S> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => (self.size as u64).checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = to.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// The game in the ZIP archive `bytes`.
///
/// # Errors
///
/// The archive cannot be read ([`read_zip_directory`]), or an entry the game
/// needs cannot ([`read_zip_entry`]).
pub fn load_zip(bytes: &[u8]) -> Result<Sideloaded, SideloadError> {
    load_zip_reading(bytes, ArchiveNames::BUILTIN)
}

/// [`load_zip`] for a front end whose registry reads the archive names `names`
/// ([`ingest_reading`]).
///
/// # Errors
///
/// As [`load_zip`].
pub fn load_zip_reading(
    bytes: &[u8],
    names: ArchiveNames<'_>,
) -> Result<Sideloaded, SideloadError> {
    let entries = read_zip_directory(bytes)?;
    ingest_reading(
        entries.iter().map(|entry| (entry.name.clone(), entry)),
        |entry| read_zip_entry(bytes, entry),
        names,
    )
}

/// The archive formats that hold a game: what a player picks, drops or leaves in a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// A ZIP archive.
    Zip,
    /// A 7z archive.
    SevenZ,
    /// A RAR archive.
    Rar,
}

impl ArchiveKind {
    /// The format whose signature starts `head`; `None` for bytes that are none of them.
    pub fn from_magic(head: &[u8]) -> Option<Self> {
        if head.starts_with(b"PK\x03\x04") {
            Some(Self::Zip)
        } else if head.starts_with(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
            Some(Self::SevenZ)
        } else if head.starts_with(b"Rar!\x1a\x07") {
            Some(Self::Rar)
        } else {
            None
        }
    }

    /// The format a file called `name` has by its extension (`.zip`, `.7z`, `.rar`, any case).
    pub fn from_name(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        [("zip", Self::Zip), ("7z", Self::SevenZ), ("rar", Self::Rar)]
            .into_iter()
            .find_map(|(known, kind)| extension.eq_ignore_ascii_case(known).then_some(kind))
    }
}

/// The game in the `.7z` archive `bytes`: only the entries the game needs are decoded.
///
/// # Errors
///
/// The archive cannot be read, or an entry the game needs cannot.
pub fn load_7z(bytes: Vec<u8>) -> Result<Sideloaded, SideloadError> {
    load_7z_reading(bytes, ArchiveNames::BUILTIN)
}

fn load_7z_reading(bytes: Vec<u8>, names: ArchiveNames<'_>) -> Result<Sideloaded, SideloadError> {
    #[cfg(feature = "archive-7z")]
    {
        let len = bytes.len() as u64;
        let source = SevenZSource::new(Arc::new(bytes), len).map_err(SideloadError::new)?;
        load_source(&source, names)
    }
    #[cfg(not(feature = "archive-7z"))]
    {
        let _ = names;
        drop(bytes);
        Err(SideloadError::new("this build does not read .7z archives"))
    }
}

/// The game in the `.rar` archive `bytes` (RAR 1.3 to 7).
///
/// # Errors
///
/// As [`load_7z`].
pub fn load_rar(bytes: Vec<u8>) -> Result<Sideloaded, SideloadError> {
    load_rar_reading(bytes, ArchiveNames::BUILTIN)
}

fn load_rar_reading(bytes: Vec<u8>, names: ArchiveNames<'_>) -> Result<Sideloaded, SideloadError> {
    #[cfg(feature = "archive-rar")]
    {
        let len = bytes.len() as u64;
        let source = RarSource::new(Arc::new(bytes), len).map_err(SideloadError::new)?;
        load_source(&source, names)
    }
    #[cfg(not(feature = "archive-rar"))]
    {
        let _ = names;
        drop(bytes);
        Err(SideloadError::new("this build does not read .rar archives"))
    }
}

/// The game in the archive `bytes`, whichever of `.zip`, `.7z` and `.rar` it is, told from the
/// signature (what is none of them is read as a ZIP, which says it is not).
///
/// # Errors
///
/// As [`load_zip`], [`load_7z`] and [`load_rar`].
pub fn load_archive(bytes: &[u8]) -> Result<Sideloaded, SideloadError> {
    load_archive_reading(bytes, ArchiveNames::BUILTIN)
}

/// [`load_archive`] for a front end whose registry reads the archive names `names`
/// ([`ingest_reading`]).
///
/// # Errors
///
/// As [`load_archive`].
pub fn load_archive_reading(
    bytes: &[u8],
    names: ArchiveNames<'_>,
) -> Result<Sideloaded, SideloadError> {
    // A ZIP is read where it lies; the others are read through a source that owns its bytes.
    match ArchiveKind::from_magic(bytes) {
        Some(ArchiveKind::SevenZ) => load_7z_reading(bytes.to_vec(), names),
        Some(ArchiveKind::Rar) => load_rar_reading(bytes.to_vec(), names),
        Some(ArchiveKind::Zip) | None => load_zip_reading(bytes, names),
    }
}

/// The game in the archive `source`, whichever of `.zip`, `.7z` and `.rar` it is (told as
/// [`load_archive`] tells them), for an archive too large to hold: it is read by ranges, and each
/// file the game needs is unpacked in turn, handed to `store_entry` and held by the source that
/// returns, so that no more than one file is unpacked here at a time.
///
/// # Errors
///
/// As [`load_archive`], and a `source` that cannot be read. An entry of a ZIP archive must also
/// match the CRC-32 its directory records.
pub fn load_archive_source_reading(
    source: Arc<dyn ByteSource>,
    names: ArchiveNames<'_>,
    store_entry: impl FnMut(Vec<u8>) -> Arc<dyn ByteSource>,
) -> Result<Sideloaded, SideloadError> {
    let head = source_head(&*source)
        .map_err(|error| SideloadError::new(format!("cannot read the archive: {error}")))?;
    let len = source.len();
    let reader = Arc::new(RangeReader::new(source));
    let game = archive_over(ArchiveKind::from_magic(&head), reader, len)?;
    let listing = game.list().map_err(SideloadError::new)?;
    ingest_storing(
        listed_items(&listing),
        |index| read_listed(&*game, index, &listing[index]),
        names,
        store_entry,
    )
}

/// The content of the file of the ZIP archive `source` that `pick` chooses among the entry
/// names, reading only the directory and that entry. `None` when `source` is no ZIP archive,
/// nothing is picked, or the entry cannot be read.
pub fn read_zip_file_from(
    source: Arc<dyn ByteSource>,
    pick: impl FnOnce(&[&str]) -> Option<usize>,
) -> Option<Vec<u8>> {
    let len = source.len();
    let zip = ZipSource::new(Arc::new(RangeReader::new(source)), len).ok()?;
    let listing = zip.list().ok()?;
    let names: Vec<&str> = listing.iter().map(|entry| entry.path.as_str()).collect();
    let index = pick(&names)?;
    read_listed(&zip, index, listing.get(index)?).ok()
}

/// The reader of the archive format `kind` over `reader`; what is none of them is read as a ZIP.
fn archive_over(
    kind: Option<ArchiveKind>,
    reader: Arc<RangeReader>,
    len: u64,
) -> Result<Box<dyn GameSource>, SideloadError> {
    Ok(match kind {
        #[cfg(feature = "archive-7z")]
        Some(ArchiveKind::SevenZ) => {
            Box::new(SevenZSource::new(reader, len).map_err(SideloadError::new)?)
        }
        #[cfg(not(feature = "archive-7z"))]
        Some(ArchiveKind::SevenZ) => {
            return Err(SideloadError::new("this build does not read .7z archives"));
        }
        #[cfg(feature = "archive-rar")]
        Some(ArchiveKind::Rar) => {
            Box::new(RarSource::new(reader, len).map_err(SideloadError::new)?)
        }
        #[cfg(not(feature = "archive-rar"))]
        Some(ArchiveKind::Rar) => {
            return Err(SideloadError::new("this build does not read .rar archives"));
        }
        Some(ArchiveKind::Zip) | None => {
            Box::new(ZipSource::new(reader, len).map_err(SideloadError::new)?)
        }
    })
}

/// How much of a [`RangeReader`]'s source is read at once for the small reads of a decoder.
const READ_AHEAD: usize = 64 * 1024;

/// A [`ByteSource`] as the archive readers take one ([`ReadAt`]). A small read is served from one
/// block read ahead: each read of a source that keeps its bytes elsewhere is a copy from there.
struct RangeReader {
    source: Arc<dyn ByteSource>,
    /// The offset and the bytes of the block read ahead.
    block: Mutex<(u64, Vec<u8>)>,
}

impl RangeReader {
    fn new(source: Arc<dyn ByteSource>) -> Self {
        Self {
            source,
            block: Mutex::default(),
        }
    }

    /// Fills `buf`, shorter than [`READ_AHEAD`] and inside the source, from the block, which is
    /// read again from `offset` when it does not hold the range.
    fn read_ahead(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let mut block = self.block.lock().unwrap_or_else(PoisonError::into_inner);
        let (start, bytes) = &mut *block;
        let held = offset
            .checked_sub(*start)
            .and_then(|at| usize::try_from(at).ok())
            .filter(|&at| at + buf.len() <= bytes.len());
        let at = if let Some(at) = held {
            at
        } else {
            let left = self.source.len() - offset;
            bytes.resize(
                usize::try_from(left).map_or(READ_AHEAD, |left| left.min(READ_AHEAD)),
                0,
            );
            *start = offset;
            if let Err(error) = self.source.read_at(offset, bytes) {
                bytes.clear();
                return Err(error);
            }
            0
        };
        buf.copy_from_slice(&bytes[at..at + buf.len()]);
        Ok(())
    }
}

impl ReadAt for RangeReader {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let left = self.source.len().saturating_sub(offset);
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        if want >= READ_AHEAD {
            self.source.read_at(offset, &mut buf[..want])?;
        } else if want > 0 {
            self.read_ahead(&mut buf[..want], offset)?;
        }
        Ok(want)
    }
}

/// The files of `listing` as [`ingest_with`] takes them: each path with its index.
fn listed_items(listing: &[SourceEntry]) -> impl Iterator<Item = (String, usize)> {
    listing
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.path.clone(), index))
}

/// The content of file `index` of `source`, listed as `entry`. A file that does not fit in
/// memory is an error.
fn read_listed(
    source: &dyn GameSource,
    index: usize,
    entry: &SourceEntry,
) -> Result<Vec<u8>, SideloadError> {
    let failed = |why: &dyn fmt::Display| SideloadError::new(format!("{}: {why}", entry.path));
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(entry.size).unwrap_or(usize::MAX))
        .map_err(|_| failed(&"does not fit in memory"))?;
    source
        .open(index)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|error| failed(&error))?;
    Ok(bytes)
}

/// The game in `source`, every file of it read into memory.
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
pub(super) fn load_source(
    source: &dyn GameSource,
    names: ArchiveNames<'_>,
) -> Result<Sideloaded, SideloadError> {
    let listing = source.list().map_err(SideloadError::new)?;
    ingest_reading(
        listed_items(&listing),
        |index| read_listed(source, index, &listing[index]),
        names,
    )
}

/// The game in the ZIP archive file at `path`, read whole into memory.
///
/// # Errors
///
/// The file cannot be read, or is not a game archive ([`load_zip`]).
pub fn open_zip_file(path: &Path) -> Result<Sideloaded, SideloadError> {
    let bytes = std::fs::read(path)
        .map_err(|error| SideloadError::new(format!("{}: {error}", path.display())))?;
    load_zip(&bytes)
}
