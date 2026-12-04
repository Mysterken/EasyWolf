//! Reader for WOLF RPG Editor `.wolf` archives: `DXArchive` v8 (crypt version
//! `0x14B` of Editor v3.31 and `0x15E` of Editor v3.50, and the older versions
//! `0x000`, `0x12C` and `0x13A` with 7-byte keys and `0x064` with `ChaCha20`),
//! `DXArchive` v6 and the classic `DXArchive` v3 of Editor v2.0x.
//!
//! An archive is a 64-byte header, the file payloads and a Table of Contents
//! (TOC) at the end. Four layers protect it:
//! scrambled header addresses, a key XOR stream (applied to the whole
//! file but the first and last 64 bytes), a modified AES-128-CTR (applied to the
//! first payload bytes and the TOC), and Huffman + LZSS compression.
//!
//! Version `0x15E` keeps that structure and changes the schedules: another
//! address scramble, a two-counter XOR stream, another AES key and counter
//! derivation, and an AES window of 800 to 1299 bytes derived from the
//! password and the archive size instead of the fixed `0x400`.
//!
//! A v8 archive of a version before `0x14B` has plain header addresses and no
//! whole-file layers. Its table and its files are XOR-ed with a repeating
//! 7-byte key, or with a `ChaCha20` stream; see [`legacy`]. The table is keyed by
//! the version's master seed, each file by a key made from the seed and the
//! file's own upper-case path, so a file cannot be read without knowing where
//! the table puts it.
//!
//! A v6 archive has a 48-byte header and 64-byte file records without the
//! Huffman fields. Like v3 it is one XOR layer with a 12-byte key, but the
//! stream starts at 0 for the header and the TOC, and a file's payload starts
//! at its size modulo 12.
//!
//! A v3 archive has a 24-byte header, no compression of the TOC and one layer:
//! the whole file, header included, is XOR-ed with a 12-byte repeating key at
//! its absolute file offset (see [`derive_dxa_key`]). File payloads may be
//! LZSS compressed with the same stream format as v8.
//!
//! Every directory is read; an entry's name is its `/`-separated path from
//! the archive root.
//!
//! The framing parameters an archive is read with (passwords, seeds, salts,
//! blocks) are the candidates of an [`ArchiveKeyConfig`]. The standard
//! runtime container framing parameters for `DXArchive`/WOLF v2-v8
//! compatibility are compiled in with the `default-framing` feature; a user's
//! own candidates are added to them, never in their place.
//!
//! An archive that holds a per-file protected `.wolfx` entry other than a
//! wrapped font, or a payload that opens with the `WOLFX` magic, is
//! [`WolfArchiveError::Protected`].

// The ciphers and size fields narrow to `u8`/`u16`/`u32` on purpose, wrapping
// as the original 32-bit code does.
#![allow(clippy::cast_possible_truncation)]

use std::collections::HashSet;
use std::io;

use encoding_rs::{SHIFT_JIS, UTF_8};
use thiserror::Error;

use crate::byte_source::ByteSource;
use crate::protection;

#[cfg(test)]
mod aes_ctr_tests;
#[cfg(test)]
mod codec_tests;
#[cfg(test)]
mod entry_case_tests;
#[cfg(feature = "default-framing")]
mod framing_defaults;
mod key_config;
mod key_config_text;
mod legacy;
use legacy::{KEY7_LEN, chacha_xor, file_key, key7_xor, make_7byte_key};

pub use key_config::{ArchiveKeyConfig, KeyConfigError, LegacySeedSet};

mod key_schedule;
use self::key_schedule::*;
mod aes_ctr;
use self::aes_ctr::*;
mod compress;
use self::compress::*;
mod open;
use self::open::*;
mod toc;
use self::toc::*;

/// Archive magic: `"DX"`, then version 8.
const MAGIC: [u8; 4] = *b"DX\x08\x00";
/// Classic archive magic: `"DX"`, then version 3.
const MAGIC_V3: [u8; 4] = *b"DX\x03\x00";
const HEADER_LEN_V3: usize = 24;
/// Archive magic: `"DX"`, then version 6.
const MAGIC_V6: [u8; 4] = *b"DX\x06\x00";
const HEADER_LEN_V6: usize = 48;
const DARC_FILEHEAD_LEN_V6: usize = 64;
const DXA_KEY_LEN: usize = 12;
const DXA_DEFAULT_KEY_BYTE: u8 = 0xAA;
const DARC_DIRECTORY_LEN_V3: usize = 16;
const DARC_FILEHEAD_LEN_V3: usize = 44;
const HEADER_LEN: usize = 64;
/// The crypt version of the v3.31 editor.
const CRYPT_VERSION: u32 = 0x14B;
/// The crypt version of the v3.50 editor.
const CRYPT_VERSION_V35: u32 = 0x15E;
/// The crypt version of the v2.2x editors.
const CRYPT_VERSION_V2: u32 = 0x000;
/// The crypt version of the v3.00 editor.
const CRYPT_VERSION_V300: u32 = 0x12C;
/// The crypt version of the v3.14 editor.
const CRYPT_VERSION_V314: u32 = 0x13A;
/// The crypt version of the `ChaCha20` editor build.
const CRYPT_VERSION_CHACHA: u32 = 0x064;
/// The first crypt version of the Pro edition's protect. The runtime knows `0x3E8`, `0x3F2`
/// and `0x3FC`, and every scheme of the free editor stays below this bound, so an archive at or
/// above it is refused as protected from its header alone.
const CRYPT_VERSION_PRO_FIRST: u32 = 0x3E8;
/// Header flag: the archive is not encrypted.
const DXA_FLAG_NO_KEY: u32 = 0x01;
/// Header flag: the table of contents is not Huffman and LZSS compressed.
const DXA_FLAG_NO_HEAD_PRESS: u32 = 0x02;
/// Payload bytes, from the end of the header, that the AES layer covers in
/// crypt version `0x14B`.
const AES_PAYLOAD_LEN: u64 = 0x400;
/// `huffman_encode_kb` value meaning the whole stream is Huffman encoded.
const HUFFMAN_WHOLE: u8 = 0xFF;
const LZ_MIN_COMPRESS: usize = 4;
const LZ_HEADER_LEN: usize = 9;
const DARC_DIRECTORY_LEN: usize = 32;
const DARC_FILEHEAD_LEN: usize = 72;
const FILE_ATTRIBUTE_DIRECTORY: u64 = 0x10;
const CODE_PAGE_UTF8: u32 = 65001;
const CODE_PAGE_SHIFT_JIS: u32 = 932;

// The standard framing parameters of the editor's runtime (a 53-byte block,
// a 3-byte salt, three classic `DXArchive` parameters, three seeds, a stream
// parameter and a nonce) are in `framing_defaults`, behind the
// `default-framing` feature. The reader gets every parameter it tries from an
// `ArchiveKeyConfig`.

/// A length as a file offset; a `usize` always fits `u64` on the platforms
/// the engine targets.
fn to_u64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// The low byte of `value`: the truncation a 32-bit cast does.
fn low_byte(value: u32) -> u8 {
    let [low, ..] = value.to_le_bytes();
    low
}

/// The low 16 bits of `value`: the truncation a 32-bit cast does.
fn low_half(value: u32) -> u16 {
    let [a, b, ..] = value.to_le_bytes();
    u16::from_le_bytes([a, b])
}

/// The low and the high 32 bits of `value`.
fn split_u64(value: u64) -> (u32, u32) {
    let [a, b, c, d, e, f, g, h] = value.to_le_bytes();
    (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    )
}

/// The editor generation an archive's header names, from its first bytes
/// alone (no table is read and nothing is read past the header's magic): a v8
/// header by the crypt version in the high half of its flags word, a classic
/// (v3 or v6) header by the standard runtime password that unscrambles its
/// magic. `None` when the bytes are none of those; a game framed with a
/// creator's own parameters does not open with a standard one and has no
/// label.
///
/// The candidates are those of [`ArchiveKeyConfig::platform_default`].
#[must_use]
pub fn probe_archive_version_label(header: &[u8]) -> Option<&'static str> {
    probe_archive_version_label_with_config(header, &ArchiveKeyConfig::platform_default())
}

/// Like [`probe_archive_version_label`], with the classic-archive candidates
/// of `keys` instead of the platform default's.
#[must_use]
pub fn probe_archive_version_label_with_config(
    header: &[u8],
    keys: &ArchiveKeyConfig,
) -> Option<&'static str> {
    if header.starts_with(&MAGIC) {
        let crypt_version = read_u32(header, 44)? >> 16;
        return match crypt_version {
            CRYPT_VERSION_V35 => Some("WOLF RPG v3.50"),
            CRYPT_VERSION => Some("WOLF RPG v3.31"),
            CRYPT_VERSION_V314 => Some("WOLF RPG v3.14"),
            CRYPT_VERSION_V300 | CRYPT_VERSION_CHACHA => Some("WOLF RPG v3.00"),
            CRYPT_VERSION_V2 => Some("WOLF RPG v2.24"),
            _ => None,
        };
    }
    let first: [u8; 4] = header.get(..4)?.try_into().ok()?;
    keys.v3_v6_candidates.iter().find_map(|password| {
        let mut magic = first;
        dxa_xor(&derive_dxa_key(Some(password)), &mut magic, 0);
        match magic {
            MAGIC_V6 => Some("WOLF RPG v2.20"),
            MAGIC_V3 => Some("WOLF RPG v2.00"),
            _ => None,
        }
    })
}

/// Why a `.wolf` archive could not be opened or read.
#[derive(Debug, Error)]
pub enum WolfArchiveError {
    /// The archive header magic (the four bytes carried) is not recognised.
    #[error("not a WOLF archive: bad magic {0:02X?}")]
    InvalidMagic([u8; 4]),
    /// The archive's version is one this reader does not know.
    #[error("unsupported archive version")]
    UnsupportedCryptVersion(u32),
    /// The standard framing does not open the archive, its crypt version is
    /// one of the Pro edition's (`0x3E8` and up), or the archive holds a
    /// protected `.wolfx` entry that is not a wrapped font: the game uses the
    /// Pro protection ([`crate::protection::PROTECTED_MESSAGE`]).
    #[error("This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.")]
    Protected,
    /// No default key opens the archive: its creator chose a key, which the
    /// player has to give.
    #[error("the game is locked with a passphrase chosen by its creator")]
    NeedsKey,
    /// The game passphrase given does not open the game.
    #[error("the game passphrase given does not open the game")]
    WrongKey,
    /// A table or entry lies outside the archive; the text names which.
    #[error("archive truncated or table out of range: {0}")]
    OutOfRange(&'static str),
    /// The source the archive is read from failed (a file cut short or
    /// replaced while the game runs, a medium error).
    #[error("reading the archive failed: {0}")]
    Io(#[from] io::Error),
    /// The Huffman-coded stream is malformed; the text names where.
    #[error("corrupt Huffman stream: {0}")]
    InvalidHuffmanStream(&'static str),
    /// The LZ-coded stream is malformed; the text names where.
    #[error("corrupt LZ stream: {0}")]
    InvalidLzStream(&'static str),
    /// An LZ back-reference points before the start of the decoded data.
    #[error("LZ back-reference outside the decoded data")]
    InvalidBackreference,
    /// The requested path is not in the archive.
    #[error("no such file in the archive: {0}")]
    FileNotFound(String),
    /// An entry decoded to a different size than its record states.
    #[error("decoded {name} to {actual} bytes, the record says {expected}")]
    SizeMismatch {
        /// Name of the archive entry.
        name: String,
        /// Size the entry record states, in bytes.
        expected: u64,
        /// Size actually produced by decoding, in bytes.
        actual: usize,
    },
}

fn read_u64(buf: &[u8], at: usize) -> Option<u64> {
    let bytes = buf.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u32(buf: &[u8], at: usize) -> Option<u32> {
    let bytes = buf.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u16(buf: &[u8], at: usize) -> Option<u16> {
    let bytes = buf.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn to_usize(value: u64, what: &'static str) -> Result<usize, WolfArchiveError> {
    usize::try_from(value).map_err(|_| WolfArchiveError::OutOfRange(what))
}

/// One file of the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WolfArchiveEntry {
    pub name: String,
    pub attributes: u64,
    /// Offset of the payload from the start of the payload pool.
    pub data_address: u64,
    /// Size of the file once read.
    pub data_size: u64,
    /// Size of the LZSS stream, when the file is LZSS compressed.
    pub press_data_size: Option<u64>,
    /// Size of the Huffman-encoded part, when the file is Huffman encoded.
    pub huff_press_data_size: Option<u64>,
    /// The file's own 7-byte key, in the older v8 archives that have one.
    pub(crate) file_key: Option<[u8; KEY7_LEN]>,
}

/// An opened archive: the decoded file table plus the key material to read
/// payloads from the archive bytes.
#[derive(Clone)]
pub struct WolfArchive {
    entries: Vec<WolfArchiveEntry>,
    data_start: u64,
    cipher: Cipher,
}

/// The key material of one archive format.
#[derive(Clone)]
enum Cipher {
    V8(Box<V8Keys>),
    /// The older v8 versions with 7-byte keys. `framed` is false when the
    /// archive is not framed with a key. The files carry their own keys.
    V8Legacy {
        framed: bool,
        huffman_encode_kb: u8,
    },
    /// Crypt version `0x064`.
    ChaCha20 {
        huffman_encode_kb: u8,
        key: [u8; 32],
        nonce: [u8; 12],
    },
    V3 {
        key: [u8; DXA_KEY_LEN],
    },
    V6 {
        key: [u8; DXA_KEY_LEN],
    },
}

/// The crypt version a v8 archive is read with.
#[derive(Clone, Copy)]
enum Generation {
    /// Version `0x14B`.
    V331,
    /// Version `0x15E`; the password sizes the AES window.
    V350 { pwd: [u8; 15] },
}

#[derive(Clone)]
struct V8Keys {
    huffman_encode_kb: u8,
    key_other: Box<[u8; 768]>,
    key_normal: Box<[u8; 768]>,
    aes: AesCtr,
    generation: Generation,
}

impl std::fmt::Debug for WolfArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WolfArchive")
            .field("entries", &self.entries.len())
            .field("data_start", &self.data_start)
            .finish_non_exhaustive()
    }
}

impl V8Keys {
    /// The keys of crypt version `0x14B`, from the 53-byte framing `block`.
    fn v331(pwd: &[u8; 15], huffman_encode_kb: u8, block: &[u8; 53]) -> Self {
        Self {
            huffman_encode_kb,
            key_other: Box::new(init_wolf_crypt(pwd, true, Some(block))),
            key_normal: Box::new(init_wolf_crypt(pwd, false, None)),
            aes: AesCtr::new(pwd),
            generation: Generation::V331,
        }
    }

    /// The keys of crypt version `0x15E`, from the 3-byte framing `salt`.
    fn v350(pwd: &[u8; 15], huffman_encode_kb: u8, salt: &[u8; 3]) -> Self {
        Self {
            huffman_encode_kb,
            key_other: Box::new(init_wolf_crypt_v35(pwd, true, salt)),
            key_normal: Box::new(init_wolf_crypt_v35(pwd, false, salt)),
            aes: init_aes128_v35(pwd),
            generation: Generation::V350 { pwd: *pwd },
        }
    }

    /// XORs `data` with the keystream of `key`, as if `data` began at stream
    /// position `start`, the way the archive's version does.
    fn xor(&self, key: &[u8; 768], data: &mut [u8], start: u64) {
        match self.generation {
            Generation::V331 => wolf_crypt(key, data, start),
            Generation::V350 { .. } => wolf_crypt_v35(key, data, start),
        }
    }

    /// Payload bytes, from the end of the header, that the AES layer covers
    /// in a file of `file_len` bytes.
    fn aes_body_len(&self, file_len: u64) -> u64 {
        match self.generation {
            // A file shorter than the header plus the window is covered only up
            // to its end.
            Generation::V331 => AES_PAYLOAD_LEN.min(file_len.saturating_sub(to_u64(HEADER_LEN))),
            Generation::V350 { pwd } => {
                // A length past `usize` is long past the window's bounds.
                let len = usize::try_from(file_len).unwrap_or(usize::MAX);
                to_u64(derive_body_size_0x15e(&pwd, len))
            }
        }
    }

    /// Where the Table of Contents continues the AES stream: after the whole
    /// 16-byte blocks the payload window took, a block boundary.
    fn toc_aes_offset(&self, file_len: u64) -> u64 {
        // The window is at most `AES_PAYLOAD_LEN` or 1299 bytes.
        self.aes_body_len(file_len)
            .checked_next_multiple_of(16)
            .unwrap_or(u64::MAX)
    }

    /// Removes the whole-file XOR and the payload AES layers from `buf`, which
    /// holds archive bytes starting at `offset` in a file of `file_len` bytes.
    fn strip_whole_file_layers(&self, buf: &mut [u8], offset: u64, file_len: u64) {
        // Positions are file offsets; a region's indices into `buf` are at
        // most `buf.len()`, so they fit `usize` whatever the file size.
        let header = to_u64(HEADER_LEN);
        let buf_end = offset.saturating_add(to_u64(buf.len()));
        let xor_from = offset.max(header);
        let xor_to = buf_end.min(file_len.saturating_sub(header));
        if let Some(region) = region_mut(buf, offset, xor_from, xor_to) {
            self.xor(&self.key_other, region, xor_from);
        }
        let aes_from = offset.max(header);
        let aes_to = buf_end.min(header.saturating_add(self.aes_body_len(file_len)));
        if let Some(region) = region_mut(buf, offset, aes_from, aes_to) {
            self.aes.xcrypt(region, aes_from.saturating_sub(header));
        }
    }
}

impl WolfArchive {
    /// The bytes this value keeps in memory: the file table and the key
    /// material. The archive's payloads are not among them; they stay in the
    /// source until they are read.
    pub fn resident_bytes(&self) -> usize {
        let names: usize = self.entries.iter().map(|e| e.name.capacity()).sum();
        let entries = self
            .entries
            .capacity()
            .saturating_mul(size_of::<WolfArchiveEntry>())
            .saturating_add(names);
        let keys = match &self.cipher {
            Cipher::V8(keys) => size_of::<V8Keys>()
                .saturating_add(keys.key_other.len())
                .saturating_add(keys.key_normal.len()),
            Cipher::V8Legacy { .. } | Cipher::ChaCha20 { .. } => 0,
            Cipher::V3 { .. } | Cipher::V6 { .. } => DXA_KEY_LEN,
        };
        size_of::<Self>()
            .saturating_add(entries)
            .saturating_add(keys)
    }

    /// The `/`-separated paths of the files of every directory, in archive
    /// order. Names only: the files are read one at a time by path
    /// ([`WolfArchive::read`]).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// Finds an entry by its `/`-separated path, ignoring case: ASCII case first, then, for a
    /// name or entry with other characters, their lower-case forms.
    fn entry(&self, name: &str) -> Option<&WolfArchiveEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                let lower = name.to_lowercase();
                self.entries.iter().find(|e| {
                    !(e.name.is_ascii() && name.is_ascii()) && e.name.to_lowercase() == lower
                })
            })
    }

    /// Reads `len` payload bytes at `offset` (from the payload pool start) and
    /// removes every encryption layer. `key_pos` is the stream position of the
    /// first byte in the per-file cipher; `file_key` is the file's own key in
    /// the archives that have one.
    fn read_payload(
        &self,
        src: &dyn ByteSource,
        offset: u64,
        len: u64,
        key_pos: u64,
        file_key: Option<&[u8; KEY7_LEN]>,
    ) -> Result<Vec<u8>, WolfArchiveError> {
        let start = self
            .data_start
            .checked_add(offset)
            .ok_or(WolfArchiveError::OutOfRange("payload"))?;
        let mut buf = read_range(src, start, len, "payload")?;
        match &self.cipher {
            Cipher::V8(keys) => {
                keys.strip_whole_file_layers(&mut buf, start, src.len());
                keys.xor(&keys.key_normal, &mut buf, key_pos);
            }
            Cipher::V8Legacy { framed, .. } => {
                // A key is made for every file of a framed archive.
                if let (true, Some(key)) = (framed, file_key) {
                    key7_xor(key, &mut buf, key_pos);
                }
            }
            Cipher::ChaCha20 { key, nonce, .. } => chacha_xor(key, nonce, &mut buf, key_pos),
            Cipher::V3 { key } => dxa_xor(key, &mut buf, start),
            Cipher::V6 { key } => dxa_v6_payload_xor(key, &mut buf, key_pos),
        }
        Ok(buf)
    }

    /// Reads the file at path `name` (`/`-separated, case-insensitive)
    /// into memory.
    pub fn read(&self, archive_data: &[u8], name: &str) -> Result<Vec<u8>, WolfArchiveError> {
        self.read_source(&archive_data, name)
    }

    /// Like [`WolfArchive::read`], reading only the byte range of the file's
    /// payload from `src`, which has to be the source the archive was opened
    /// from.
    ///
    /// # Errors
    ///
    /// [`WolfArchiveError::FileNotFound`] for a name the archive does not
    /// hold; [`WolfArchiveError::Io`] when `src` fails (a file that was cut
    /// short since it was opened); another error when the payload does not
    /// decode to the size the table says.
    pub fn read_source(
        &self,
        src: &dyn ByteSource,
        name: &str,
    ) -> Result<Vec<u8>, WolfArchiveError> {
        let entry = self
            .entry(name)
            .ok_or_else(|| WolfArchiveError::FileNotFound(name.to_owned()))?;
        let stream_size = entry.press_data_size.unwrap_or(entry.data_size);
        let huffman_encode_kb = match &self.cipher {
            Cipher::V8(keys) => keys.huffman_encode_kb,
            Cipher::V8Legacy {
                huffman_encode_kb, ..
            }
            | Cipher::ChaCha20 {
                huffman_encode_kb, ..
            } => *huffman_encode_kb,
            // v3 and v6 have no Huffman layer, `huff_press_data_size` is
            // always `None`.
            Cipher::V3 { .. } | Cipher::V6 { .. } => 0,
        };
        let window = u64::from(huffman_encode_kb) * 1024;
        let double_window = window.saturating_mul(2);

        let stream = match entry.huff_press_data_size {
            None => self.read_payload(
                src,
                entry.data_address,
                stream_size,
                entry.data_size,
                entry.file_key.as_ref(),
            )?,
            Some(huff_size)
                if huffman_encode_kb != HUFFMAN_WHOLE && stream_size > double_window =>
            {
                // Head and tail windows are Huffman encoded; the middle is raw
                // and stored right after them.
                let raw_middle = stream_size.saturating_sub(double_window);
                let packed_len = huff_size
                    .checked_add(raw_middle)
                    .ok_or(WolfArchiveError::OutOfRange("payload"))?;
                let packed = self.read_payload(
                    src,
                    entry.data_address,
                    packed_len,
                    entry.data_size,
                    entry.file_key.as_ref(),
                )?;
                let (huff, middle) = packed
                    .split_at_checked(to_usize(huff_size, "huffman size")?)
                    .ok_or(WolfArchiveError::OutOfRange("payload"))?;
                let windows = huffman_decode(huff)?;
                let window = to_usize(window, "huffman window")?;
                const WRONG_WINDOWS: WolfArchiveError = WolfArchiveError::InvalidHuffmanStream(
                    "head and tail windows have the wrong size",
                );
                let (head, tail) = windows.split_at_checked(window).ok_or(WRONG_WINDOWS)?;
                if tail.len() != window {
                    return Err(WRONG_WINDOWS);
                }
                let mut stream = Vec::with_capacity(windows.len().saturating_add(middle.len()));
                stream.extend_from_slice(head);
                stream.extend_from_slice(middle);
                stream.extend_from_slice(tail);
                stream
            }
            Some(huff_size) => {
                let packed = self.read_payload(
                    src,
                    entry.data_address,
                    huff_size,
                    entry.data_size,
                    entry.file_key.as_ref(),
                )?;
                huffman_decode(&packed)?
            }
        };

        let bytes = if entry.press_data_size.is_some() {
            lz_decode(&stream)?
        } else {
            stream
        };
        if to_u64(bytes.len()) != entry.data_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: entry.name.clone(),
                expected: entry.data_size,
                actual: bytes.len(),
            });
        }
        if is_protected_payload(&entry.name, &bytes) {
            return Err(WolfArchiveError::Protected);
        }
        Ok(bytes)
    }
}
