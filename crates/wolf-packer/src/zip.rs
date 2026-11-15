//! A small ZIP reader and writer: what the APK and the web `game.zip` need and nothing more.
//!
//! The writer produces UTF-8 names (flag `0x0800`), fixed 1980-01-01 timestamps (the same input
//! always gives the same bytes) and pads the local header's `extra` field so a stored payload
//! starts at a chosen alignment (`zipalign` semantics). Neither side handles ZIP64: an archive
//! over 4 GiB or with more than 65 535 entries is refused rather than written wrong.

use std::io::Write;

use crate::error::{PackError, Reader, Result, to_u16, to_u32};

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const EOCD_LEN: usize = 22;
const FLAG_ENCRYPTED: u16 = 0x0001;
/// The UTF-8 filename flag.
pub const FLAG_UTF8: u16 = 0x0800;
/// 1980-01-01, the earliest DOS date: every entry gets it so a build is reproducible.
const DOS_DATE: u16 = 0x0021;
const DOS_TIME: u16 = 0;
/// Android's alignment extra field id (`zipalign` 29+).
const ALIGNMENT_EXTRA_ID: u16 = 0xd935;

/// One entry of the central directory of an archive that was read.
#[derive(Clone, Debug)]
pub struct ZipEntry {
    /// The entry's path inside the archive.
    pub name: String,
    /// `0` stored, `8` deflated.
    pub method: u16,
    /// The general purpose flags of the central directory record.
    pub flags: u16,
    /// CRC-32 of the uncompressed data.
    pub crc32: u32,
    /// Size of the stored payload.
    pub compressed_size: u32,
    /// Size of the uncompressed data.
    pub size: u32,
    local_offset: u32,
    /// Unix permission and file type bits (`0` when the archive was not made on Unix).
    pub unix_mode: u32,
}

impl ZipEntry {
    /// Whether the entry is a directory record.
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

/// A ZIP archive held in memory.
#[derive(Debug)]
pub struct ZipArchive<'a> {
    bytes: &'a [u8],
    entries: Vec<ZipEntry>,
    /// The offset of the first byte of the central directory.
    central_offset: usize,
}

impl<'a> ZipArchive<'a> {
    /// Reads the central directory of `bytes`.
    ///
    /// # Errors
    /// [`PackError::Malformed`] for a truncated or inconsistent archive, [`PackError::Unsupported`]
    /// for ZIP64, multi-disk or encrypted archives.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        const WHAT: &str = "ZIP archive";
        let reader = Reader::new(bytes, WHAT);
        if bytes.len() < EOCD_LEN {
            return Err(PackError::malformed(
                WHAT,
                "shorter than an end-of-central-directory record",
            ));
        }
        let lowest = bytes.len().saturating_sub(EOCD_LEN + 0xffff);
        let eocd = (lowest..=bytes.len() - EOCD_LEN)
            .rev()
            .find(|&at| reader.u32(at).is_ok_and(|sig| sig == EOCD_SIGNATURE))
            .ok_or_else(|| PackError::malformed(WHAT, "no end-of-central-directory record"))?;
        let disk = reader.u16(eocd + 4)?;
        let cd_disk = reader.u16(eocd + 6)?;
        let count = usize::from(reader.u16(eocd + 10)?);
        let cd_size = reader.u32(eocd + 12)?;
        let cd_offset = reader.u32(eocd + 16)?;
        if disk != 0 || cd_disk != 0 {
            return Err(PackError::Unsupported("multi-disk ZIP archive".into()));
        }
        if count == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
            return Err(PackError::Unsupported("ZIP64 archive".into()));
        }
        let central_offset = reader.usize32(eocd + 16)?;
        let cd_end = central_offset
            .checked_add(usize::try_from(cd_size).unwrap_or(usize::MAX))
            .filter(|&end| end <= eocd)
            .ok_or_else(|| {
                PackError::malformed(WHAT, "central directory runs past its end record")
            })?;
        let mut entries = Vec::with_capacity(count);
        let mut at = central_offset;
        for _ in 0..count {
            if reader.u32(at)? != CENTRAL_SIGNATURE {
                return Err(PackError::malformed(
                    WHAT,
                    "bad central directory record signature",
                ));
            }
            let made_by = reader.u16(at + 4)?;
            let flags = reader.u16(at + 8)?;
            let method = reader.u16(at + 10)?;
            let crc32 = reader.u32(at + 16)?;
            let compressed_size = reader.u32(at + 20)?;
            let size = reader.u32(at + 24)?;
            let name_len = usize::from(reader.u16(at + 28)?);
            let extra_len = usize::from(reader.u16(at + 30)?);
            let comment_len = usize::from(reader.u16(at + 32)?);
            let external = reader.u32(at + 38)?;
            let local_offset = reader.u32(at + 42)?;
            if flags & FLAG_ENCRYPTED != 0 {
                return Err(PackError::Unsupported("encrypted ZIP entry".into()));
            }
            if compressed_size == 0xffff_ffff || size == 0xffff_ffff || local_offset == 0xffff_ffff
            {
                return Err(PackError::Unsupported("ZIP64 entry".into()));
            }
            let raw_name = reader.bytes(at + 46, name_len)?;
            let name = String::from_utf8_lossy(raw_name).into_owned();
            let unix_mode = if made_by >> 8 == 3 { external >> 16 } else { 0 };
            entries.push(ZipEntry {
                name,
                method,
                flags,
                crc32,
                compressed_size,
                size,
                local_offset,
                unix_mode,
            });
            at += 46 + name_len + extra_len + comment_len;
            if at > cd_end {
                return Err(PackError::malformed(
                    WHAT,
                    "central directory record runs past the directory",
                ));
            }
        }
        Ok(Self {
            bytes,
            entries,
            central_offset,
        })
    }

    /// The entries in central directory order.
    #[must_use]
    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    /// The entry called `name`.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// Where the central directory starts: the end of the archive's contents (and of its APK
    /// signing block, when it has one).
    #[must_use]
    pub fn central_directory_offset(&self) -> usize {
        self.central_offset
    }

    /// The payload of `entry` as stored (compressed when the method is deflate).
    ///
    /// # Errors
    /// [`PackError::Malformed`] when the local header or the payload is outside the archive.
    pub fn raw(&self, entry: &ZipEntry) -> Result<&'a [u8]> {
        let reader = Reader::new(self.bytes, "ZIP archive");
        let at = usize::try_from(entry.local_offset)
            .map_err(|_| PackError::malformed("ZIP archive", "local header offset too large"))?;
        if reader.u32(at)? != LOCAL_SIGNATURE {
            return Err(PackError::malformed(
                "ZIP archive",
                format!("bad local header for {}", entry.name),
            ));
        }
        let name_len = usize::from(reader.u16(at + 26)?);
        let extra_len = usize::from(reader.u16(at + 28)?);
        let start = at + 30 + name_len + extra_len;
        let len = usize::try_from(entry.compressed_size)
            .map_err(|_| PackError::malformed("ZIP archive", "entry too large"))?;
        reader.bytes(start, len)
    }

    /// The uncompressed content of `entry`, its CRC checked.
    ///
    /// # Errors
    /// [`PackError::Malformed`] for a corrupt payload, [`PackError::Unsupported`] for a method
    /// other than stored and deflate.
    pub fn read(&self, entry: &ZipEntry) -> Result<Vec<u8>> {
        let raw = self.raw(entry)?;
        let data = match entry.method {
            0 => raw.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, entry.size as usize)
                .map_err(|error| {
                    PackError::malformed("ZIP archive", format!("{}: {error:?}", entry.name))
                })?,
            other => {
                return Err(PackError::Unsupported(format!(
                    "ZIP method {other} ({})",
                    entry.name
                )));
            }
        };
        if data.len() != entry.size as usize || crc32fast::hash(&data) != entry.crc32 {
            return Err(PackError::malformed(
                "ZIP archive",
                format!("{} fails its checksum", entry.name),
            ));
        }
        Ok(data)
    }
}

/// How an entry is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Uncompressed (`ZIP_STORED`): ranges of it can be read in place.
    Stored,
    /// Raw deflate; kept only when it is smaller than the data.
    Deflate,
}

/// How [`ZipWriter::add`] writes one entry.
#[derive(Clone, Copy, Debug)]
pub struct EntryOptions {
    /// Stored or deflated.
    pub method: Method,
    /// The multiple the payload's file offset is padded to; honoured for stored entries only
    /// (`1` for none).
    pub align: usize,
    /// Unix file type and permission bits.
    pub unix_mode: u32,
}

impl EntryOptions {
    /// A stored entry at the given alignment.
    #[must_use]
    pub fn stored(align: usize) -> Self {
        Self {
            method: Method::Stored,
            align,
            unix_mode: 0o100_644,
        }
    }

    /// A deflated entry.
    #[must_use]
    pub fn deflated() -> Self {
        Self {
            method: Method::Deflate,
            align: 1,
            unix_mode: 0o100_644,
        }
    }
}

#[derive(Debug)]
struct CentralRecord {
    name: Vec<u8>,
    method: u16,
    crc32: u32,
    compressed_size: u32,
    size: u32,
    local_offset: u32,
    unix_mode: u32,
}

/// Writes a ZIP archive to `W`; the central directory is left to the caller (see
/// [`ZipWriter::central_directory`]) so an APK signing block can go in front of it.
#[derive(Debug)]
pub struct ZipWriter<W: Write> {
    out: W,
    position: u64,
    records: Vec<CentralRecord>,
}

impl<W: Write> ZipWriter<W> {
    /// A writer starting at offset zero of `out`.
    pub fn new(out: W) -> Self {
        Self {
            out,
            position: 0,
            records: Vec::new(),
        }
    }

    /// The number of bytes written so far.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.position
    }

    /// The writer under this one.
    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// Gives the underlying writer back.
    pub fn into_inner(self) -> W {
        self.out
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        self.out
            .write_all(bytes)
            .map_err(|source| PackError::io(std::path::Path::new("<zip output>"), source))?;
        self.position += bytes.len() as u64;
        Ok(())
    }

    /// Adds `data` as `name`.
    ///
    /// # Errors
    /// I/O errors, and [`PackError::Unsupported`] past 65 535 entries or 4 GiB.
    pub fn add(&mut self, name: &str, data: &[u8], options: EntryOptions) -> Result<()> {
        let crc32 = crc32fast::hash(data);
        let size = to_u32(data.len(), name)?;
        if options.method == Method::Deflate {
            let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
            if packed.len() < data.len() {
                return self.add_raw(name, 8, crc32, size, &packed, 1, options.unix_mode);
            }
        }
        self.add_raw(name, 0, crc32, size, data, options.align, options.unix_mode)
    }

    /// Adds an entry whose payload is already in its final form (`method` `0` or `8`), such as
    /// one copied out of a template archive without recompressing it.
    ///
    /// # Errors
    /// I/O errors, and [`PackError::Unsupported`] past 65 535 entries or 4 GiB.
    #[allow(clippy::too_many_arguments)]
    pub fn add_raw(
        &mut self,
        name: &str,
        method: u16,
        crc32: u32,
        size: u32,
        payload: &[u8],
        align: usize,
        unix_mode: u32,
    ) -> Result<()> {
        if self.records.len() >= 0xfffe {
            return Err(PackError::Unsupported(
                "more than 65 534 ZIP entries".into(),
            ));
        }
        let name_bytes = name.as_bytes().to_vec();
        let name_len = to_u16(name_bytes.len(), name)?;
        let local_offset = u32::try_from(self.position)
            .map_err(|_| PackError::Unsupported("ZIP archive larger than 4 GiB".into()))?;
        let compressed_size = to_u32(payload.len(), name)?;

        let mut extra = Vec::new();
        if method == 0 && align > 1 {
            let header_end = self.position + 30 + name_bytes.len() as u64;
            let align64 = align as u64;
            let mut pad = (align64 - header_end % align64) % align64;
            // An extra field is at least 4 bytes long plus the 2-byte alignment value.
            while pad != 0 && pad < 6 {
                pad += align64;
            }
            if pad != 0 {
                let body = usize::try_from(pad).unwrap_or(0) - 4;
                extra.extend_from_slice(&ALIGNMENT_EXTRA_ID.to_le_bytes());
                extra.extend_from_slice(&to_u16(body, "alignment padding")?.to_le_bytes());
                extra.extend_from_slice(&to_u16(align, "alignment")?.to_le_bytes());
                extra.resize(usize::try_from(pad).unwrap_or(0), 0);
            }
        }

        let version: u16 = if method == 8 { 20 } else { 10 };
        let mut header = Vec::with_capacity(30 + name_bytes.len() + extra.len());
        header.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        header.extend_from_slice(&version.to_le_bytes());
        header.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        header.extend_from_slice(&method.to_le_bytes());
        header.extend_from_slice(&DOS_TIME.to_le_bytes());
        header.extend_from_slice(&DOS_DATE.to_le_bytes());
        header.extend_from_slice(&crc32.to_le_bytes());
        header.extend_from_slice(&compressed_size.to_le_bytes());
        header.extend_from_slice(&size.to_le_bytes());
        header.extend_from_slice(&name_len.to_le_bytes());
        header.extend_from_slice(&to_u16(extra.len(), "extra field")?.to_le_bytes());
        header.extend_from_slice(&name_bytes);
        header.extend_from_slice(&extra);
        self.write_all(&header)?;
        self.write_all(payload)?;
        self.records.push(CentralRecord {
            name: name_bytes,
            method,
            crc32,
            compressed_size,
            size,
            local_offset,
            unix_mode,
        });
        Ok(())
    }

    /// Copies `entry` of `archive` unchanged (not recompressed), padding it to `align` when it
    /// is stored.
    ///
    /// # Errors
    /// As [`ZipWriter::add_raw`], and [`PackError::Malformed`] for a bad source entry.
    pub fn copy_entry(
        &mut self,
        archive: &ZipArchive<'_>,
        entry: &ZipEntry,
        align: usize,
    ) -> Result<()> {
        let payload = archive.raw(entry)?;
        let unix_mode = if entry.unix_mode == 0 {
            0o100_644
        } else {
            entry.unix_mode
        };
        self.add_raw(
            &entry.name,
            entry.method,
            entry.crc32,
            entry.size,
            payload,
            align,
            unix_mode,
        )
    }

    /// The number of entries written.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.records.len()
    }

    /// The central directory records of the entries written so far.
    ///
    /// # Errors
    /// [`PackError::Unsupported`] for a name longer than 65 535 bytes.
    pub fn central_directory(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for record in &self.records {
            out.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            // Made by Unix (3), version 2.0.
            out.extend_from_slice(&0x0314u16.to_le_bytes());
            let needed: u16 = if record.method == 8 { 20 } else { 10 };
            out.extend_from_slice(&needed.to_le_bytes());
            out.extend_from_slice(&FLAG_UTF8.to_le_bytes());
            out.extend_from_slice(&record.method.to_le_bytes());
            out.extend_from_slice(&DOS_TIME.to_le_bytes());
            out.extend_from_slice(&DOS_DATE.to_le_bytes());
            out.extend_from_slice(&record.crc32.to_le_bytes());
            out.extend_from_slice(&record.compressed_size.to_le_bytes());
            out.extend_from_slice(&record.size.to_le_bytes());
            out.extend_from_slice(&to_u16(record.name.len(), "entry name")?.to_le_bytes());
            out.extend_from_slice(&[0; 2]); // extra length
            out.extend_from_slice(&[0; 2]); // comment length
            out.extend_from_slice(&[0; 2]); // disk number
            out.extend_from_slice(&[0; 2]); // internal attributes
            out.extend_from_slice(&(record.unix_mode << 16).to_le_bytes());
            out.extend_from_slice(&record.local_offset.to_le_bytes());
            out.extend_from_slice(&record.name);
        }
        Ok(out)
    }

    /// The end-of-central-directory record for a directory of `size` bytes at `offset`.
    ///
    /// # Errors
    /// [`PackError::Unsupported`] when the directory does not fit the 32-bit fields.
    pub fn end_record(&self, size: usize, offset: u64) -> Result<Vec<u8>> {
        let count = to_u16(self.records.len(), "entry count")?;
        let mut out = Vec::with_capacity(EOCD_LEN);
        out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&[0; 4]); // disk numbers
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&to_u32(size, "central directory")?.to_le_bytes());
        let offset = u32::try_from(offset)
            .map_err(|_| PackError::Unsupported("ZIP archive larger than 4 GiB".into()))?;
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&[0; 2]); // comment length
        Ok(out)
    }

    /// Writes the central directory and the end record, and returns the finished writer's
    /// output.
    ///
    /// # Errors
    /// I/O errors and the errors of [`ZipWriter::central_directory`].
    pub fn finish(mut self) -> Result<W> {
        let directory = self.central_directory()?;
        let offset = self.position;
        let end = self.end_record(directory.len(), offset)?;
        self.write_all(&directory)?;
        self.write_all(&end)?;
        self.out
            .flush()
            .map_err(|source| PackError::io(std::path::Path::new("<zip output>"), source))?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut writer = ZipWriter::new(Vec::new());
        writer
            .add(
                "a.txt",
                b"hello hello hello hello hello",
                EntryOptions::deflated(),
            )
            .unwrap();
        writer
            .add(
                "日本語/画像.png",
                &[1, 2, 3, 4, 5, 6, 7],
                EntryOptions::stored(4),
            )
            .unwrap();
        writer
            .add("lib/x.so", &[9; 100], EntryOptions::stored(4096))
            .unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn round_trips_with_utf8_names_and_alignment() {
        let bytes = sample();
        let zip = ZipArchive::parse(&bytes).unwrap();
        assert_eq!(zip.entries().len(), 3);
        assert_eq!(
            zip.read(zip.find("a.txt").unwrap()).unwrap(),
            b"hello hello hello hello hello"
        );
        let japanese = zip.find("日本語/画像.png").unwrap();
        assert_eq!(japanese.flags & FLAG_UTF8, FLAG_UTF8);
        assert_eq!(zip.read(japanese).unwrap(), [1, 2, 3, 4, 5, 6, 7]);
        for (name, align) in [("日本語/画像.png", 4usize), ("lib/x.so", 4096)] {
            let entry = zip.find(name).unwrap();
            let start = zip.raw(entry).unwrap().as_ptr() as usize - bytes.as_ptr() as usize;
            assert_eq!(start % align, 0, "{name} payload offset {start}");
            assert_eq!(entry.method, 0);
        }
        assert_eq!(zip.find("a.txt").unwrap().method, 8);
    }

    #[test]
    fn output_is_reproducible() {
        assert_eq!(sample(), sample());
    }

    #[test]
    fn corrupt_archives_are_refused_not_panicked_on() {
        let bytes = sample();
        assert!(ZipArchive::parse(&[]).is_err());
        assert!(ZipArchive::parse(&bytes[..bytes.len() - 3]).is_err());
        for len in 0..bytes.len() {
            let _ = ZipArchive::parse(&bytes[..len]);
        }
        let mut bad = bytes.clone();
        let zip = ZipArchive::parse(&bytes).unwrap();
        let entry = zip.find("a.txt").unwrap();
        let at = zip.raw(entry).unwrap().as_ptr() as usize - bytes.as_ptr() as usize;
        bad[at] ^= 0xff;
        let zip = ZipArchive::parse(&bad).unwrap();
        assert!(zip.read(zip.find("a.txt").unwrap()).is_err());
    }
}
