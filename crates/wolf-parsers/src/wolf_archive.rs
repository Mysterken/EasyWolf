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

// The ciphers and size fields narrow to `u8`/`u16`/`u32` on purpose, wrapping
// as the original 32-bit code does.
#![allow(clippy::cast_possible_truncation)]

use std::collections::HashSet;
use std::io;

use encoding_rs::{SHIFT_JIS, UTF_8};
use thiserror::Error;

use crate::byte_source::ByteSource;

mod legacy;
use legacy::{KEY7_LEN, chacha_xor, file_key, key7_xor, make_7byte_key};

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
/// Header flag: the archive is not encrypted.
const DXA_FLAG_NO_KEY: u32 = 0x01;
/// Header flag: the table of contents is not Huffman and LZSS compressed.
const DXA_FLAG_NO_HEAD_PRESS: u32 = 0x02;
/// Payload bytes, from the end of the header, that the AES layer covers in
/// crypt version `0x14B`.
const AES_PAYLOAD_LEN: usize = 0x400;
/// The salt of the whole-file key table of crypt version `0x15E`.
const SALT_V35: &[u8; 3] = b"958";
/// `huffman_encode_kb` value meaning the whole stream is Huffman encoded.
const HUFFMAN_WHOLE: u8 = 0xFF;
const LZ_MIN_COMPRESS: usize = 4;
const LZ_HEADER_LEN: usize = 9;
const DARC_DIRECTORY_LEN: usize = 32;
const DARC_FILEHEAD_LEN: usize = 72;
const FILE_ATTRIBUTE_DIRECTORY: u64 = 0x10;
const CODE_PAGE_UTF8: u32 = 65001;
const CODE_PAGE_SHIFT_JIS: u32 = 932;

/// The 53-byte constant key of crypt version `0x14B`.
pub const KEY_331: [u8; 53] = [
    0xCA, 0x08, 0x4C, 0x5D, 0x17, 0x0D, 0xDA, 0xA1, 0xD7, 0x27, 0xC8, 0x41, 0x54, 0x38, 0x82, 0x32,
    0x54, 0xB7, 0xF9, 0x46, 0x8E, 0x13, 0x6B, 0xCA, 0xD0, 0x5C, 0x95, 0x95, 0xE2, 0xDC, 0x03, 0x53,
    0x60, 0x9B, 0x4A, 0x38, 0x17, 0xF3, 0x69, 0x59, 0xA4, 0xC7, 0x9A, 0x43, 0x63, 0xE6, 0x54, 0xAF,
    0xDB, 0xBB, 0x43, 0x58, 0x00,
];

/// The v2.0x runtime's default archive password.
pub const KEY_DXA_V2_DEFAULT: [u8; 11] = [
    0x4C, 0xD9, 0x2A, 0xB7, 0x28, 0x9B, 0xAC, 0x07, 0x3E, 0x77, 0xEC,
];

/// The v2.2x runtime's default archive password for `DXArchive` v6 files.
/// Two unrelated creators' games on that runtime open with it.
pub const KEY_DXA_V6_DEFAULT: [u8; 11] = [
    0x38, 0x50, 0x40, 0x28, 0x72, 0x4F, 0x21, 0x70, 0x3B, 0x73, 0x35,
];

/// The v2.01 runtime's default archive password.
pub const KEY_DXA_V201_DEFAULT: [u8; 9] = [0x0F, 0x53, 0xE1, 0x3E, 0x04, 0x37, 0x12, 0x17, 0x60];

/// The passwords the runtimes themselves open v3 and v6 archives with, tried
/// in turn.
const DEFAULT_PASSWORDS: [&[u8]; 3] = [
    &KEY_DXA_V6_DEFAULT,
    &KEY_DXA_V2_DEFAULT,
    &KEY_DXA_V201_DEFAULT,
];

/// Derives the 12-byte stream key of a `DXArchive` v3 from its password.
///
/// The password (at most its first 12 bytes) is repeated to fill the key; no
/// or an empty password fills it with `0xAA`. Each byte is then scrambled
/// by a fixed per-position transform.
pub fn derive_dxa_key(password: Option<&[u8]>) -> [u8; DXA_KEY_LEN] {
    let mut k = [DXA_DEFAULT_KEY_BYTE; DXA_KEY_LEN];
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        let password = &password[..password.len().min(DXA_KEY_LEN)];
        for (byte, &p) in k.iter_mut().zip(password.iter().cycle()) {
            *byte = p;
        }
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

/// XORs `data` with the repeating `key`, as if `data` began at file offset
/// `start`. Applying it twice restores the input.
fn dxa_xor(key: &[u8; DXA_KEY_LEN], data: &mut [u8], start: u64) {
    for (i, byte) in data.iter_mut().enumerate() {
        *byte ^= key[(start.wrapping_add(i as u64) % DXA_KEY_LEN as u64) as usize];
    }
}

/// XORs a v6 payload with the repeating `key`. The stream starts at the
/// file's size modulo the key length, not at its place in the archive.
fn dxa_v6_payload_xor(key: &[u8; DXA_KEY_LEN], data: &mut [u8], data_size: u64) {
    let start = (data_size % DXA_KEY_LEN as u64) as usize;
    for (i, byte) in data.iter_mut().enumerate() {
        *byte ^= key[(start + i) % DXA_KEY_LEN];
    }
}

/// The editor generation an archive's header names, from its first bytes
/// alone (no table is read and nothing is decrypted past the header's magic):
/// a v8 header by the crypt version in the high half of its flags word, a
/// classic (v3 or v6) header by the runtime default password that unscrambles
/// its magic. `None` when the bytes are none of those; a game protected with a
/// creator's own key does not open with a default and has no label.
#[must_use]
pub fn probe_archive_version_label(header: &[u8]) -> Option<&'static str> {
    if header.starts_with(&MAGIC) {
        let flags = header.get(44..48)?;
        let crypt_version = u32::from_le_bytes([flags[0], flags[1], flags[2], flags[3]]) >> 16;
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
    DEFAULT_PASSWORDS.iter().find_map(|&password| {
        let mut magic = first;
        dxa_xor(&derive_dxa_key(Some(password)), &mut magic, 0);
        match magic {
            MAGIC_V6 => Some("WOLF RPG v2.20"),
            MAGIC_V3 => Some("WOLF RPG v2.00"),
            _ => None,
        }
    })
}

#[derive(Debug, Error)]
pub enum WolfArchiveError {
    #[error("not a WOLF archive: bad magic {0:02X?}")]
    InvalidMagic([u8; 4]),
    /// The archive's version is one this reader does not know.
    #[error("unsupported archive version")]
    UnsupportedCryptVersion(u32),
    /// The editor's default scheme does not open the archive: the game uses
    /// the Pro protection ([`crate::protection::PROTECTED_MESSAGE`]).
    #[error("This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support.")]
    Protected,
    /// No default key opens the archive: its creator chose a key, which the
    /// player has to give.
    #[error("the archive is locked with a key chosen by the game's creator")]
    NeedsKey,
    /// The key given does not open the archive.
    #[error("the key given does not open the archive")]
    WrongKey,
    #[error("archive truncated or table out of range: {0}")]
    OutOfRange(&'static str),
    /// The source the archive is read from failed (a file cut short or
    /// replaced while the game runs, a medium error).
    #[error("reading the archive failed: {0}")]
    Io(#[from] io::Error),
    #[error("corrupt Huffman stream: {0}")]
    InvalidHuffmanStream(&'static str),
    #[error("corrupt LZ stream: {0}")]
    InvalidLzStream(&'static str),
    #[error("LZ back-reference outside the decoded data")]
    InvalidBackreference,
    #[error("no such file in the archive: {0}")]
    FileNotFound(String),
    #[error("decoded {name} to {actual} bytes, the record says {expected}")]
    SizeMismatch {
        name: String,
        expected: u64,
        actual: usize,
    },
}

/// A 16-bit-seeded MSVCRT `rand()` generator.
#[derive(Debug, Clone, Copy)]
pub struct MsvcrtRng {
    state: u32,
}

impl MsvcrtRng {
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Returns the next 15-bit value.
    pub fn rand(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(0x0003_43FD)
            .wrapping_add(0x0026_9EC3);
        (self.state >> 16) & 0x7FFF
    }
}

/// The 16 little-endian words of header bytes `8..40`, the four table
/// addresses as stored.
fn address_words(header: &[u8; HEADER_LEN]) -> [u16; 16] {
    let mut words = [0u16; 16];
    let (pairs, _) = header[8..40].as_chunks::<2>();
    for (word, &bytes) in words.iter_mut().zip(pairs) {
        *word = u16::from_le_bytes(bytes);
    }
    words
}

/// Joins descrambled words into `[data_start, file_name_table, file_table,
/// dir_table]`, four little-endian words to an address.
fn join_addresses(words: &[u16; 16]) -> [u64; 4] {
    let mut addresses = [0u64; 4];
    for (address, group) in addresses.iter_mut().zip(words.as_chunks::<4>().0) {
        *address = group
            .iter()
            .rev()
            .fold(0u64, |acc, &word| (acc << 16) | u64::from(word));
    }
    addresses
}

/// Descrambles the four 64-bit table addresses in header bytes `8..40`:
/// `[data_start, file_name_table, file_table, dir_table]`.
fn crypt_addresses(header: &[u8; HEADER_LEN]) -> [u64; 4] {
    let reserve = &header[49..64];
    let seed = u32::from(reserve[0]) + u32::from(reserve[7]) * u32::from(reserve[12]);
    let mut rng = MsvcrtRng::new(seed);
    let mut words = address_words(header);
    for group in words.as_chunks_mut::<4>().0 {
        for word in group.iter_mut().rev() {
            *word ^= (rng.rand() & 0xFFFF) as u16;
        }
    }
    join_addresses(&words)
}

/// Like [`crypt_addresses`] for crypt version `0x15E`: another seed, and 15
/// generator calls, as the file table address takes three, packed into two
/// 32-bit words.
fn crypt_addresses_0x15e(header: &[u8; HEADER_LEN]) -> [u64; 4] {
    let reserve = &header[49..64];
    let seed = 12u32
        .wrapping_add(u32::from(reserve[3]))
        .wrapping_add(u32::from(reserve[9]) * u32::from(reserve[10]));
    let mut rng = MsvcrtRng::new(seed);
    let mut words = address_words(header);
    for j in (0..=3).rev() {
        words[j] ^= (rng.rand() & 0xFFFF) as u16;
    }
    for j in (4..=7).rev() {
        words[j] ^= (rng.rand() & 0xFFFF) as u16;
    }
    let r0 = u64::from(rng.rand()) << 17;
    let r1 = u64::from(rng.rand()) << 31;
    let v0 = (r0 as u32) | (r1 as u32) | rng.rand();
    let v1 = ((r0 >> 32) | (r1 >> 32)) as u32;
    let low = (u32::from(words[8]) | (u32::from(words[9]) << 16)) ^ v0;
    let high = (u32::from(words[10]) | (u32::from(words[11]) << 16)) ^ v1;
    words[8] = low as u16;
    words[9] = (low >> 16) as u16;
    words[10] = high as u16;
    words[11] = (high >> 16) as u16;
    for j in (12..=15).rev() {
        words[j] ^= (rng.rand() & 0xFFFF) as u16;
    }
    join_addresses(&words)
}

/// The unsalted key table and the `s3` byte that seeds it and the salting.
///
/// `v35` selects crypt version `0x15E`, whose normal table takes a second
/// factor from the generator.
fn base_key(pwd: &[u8; 15], other: bool, v35: bool) -> ([u8; 768], u8) {
    let s0 = u32::from(pwd[2]);
    let s1 = u32::from(pwd[5]);
    let s2 = u32::from(pwd[12]);
    let mut s3 = 0u8;
    if other {
        for i in 0..usize::from(pwd[8]) / 4 {
            s3 = (i as u8) ^ (s3 ^ pwd[i % 15]).rotate_right(2);
        }
    } else {
        for i in 0..usize::from(pwd[11]) / 3 {
            s3 = (i as u8) ^ (s3 ^ pwd[i % 15]).rotate_right(3);
        }
    }

    let seed = s0
        .wrapping_mul(s1)
        .wrapping_add(s2)
        .wrapping_add(u32::from(s3));
    let mut rng = MsvcrtRng::new(seed);
    let mut fac = [0u8; 3];
    fac[usize::from(s3) % 3] = (rng.rand() % 256) as u8;
    if v35 && !other {
        fac[1] = (rng.rand() % 0xFB) as u8;
    }

    let mut key = [0u8; 768];
    for i in 0..256 {
        let rn = (rng.rand() & 0xFFFF) as u16;
        key[i] = fac[0] ^ (rng.rand() & 0xFF) as u8;
        key[i + 256] = fac[1] ^ (rn >> 8) as u8;
        key[i + 512] = fac[2] ^ rn as u8;
    }
    (key, s3)
}

/// Builds a 768-byte key table (three 256-byte substitution rows).
///
/// `other` selects the whole-file table, which is salted with `key_str`; the
/// normal table (`other == false`) keys the TOC and the file payloads.
pub fn init_wolf_crypt(pwd: &[u8; 15], other: bool, key_str: Option<&[u8]>) -> [u8; 768] {
    let (mut key, s3) = base_key(pwd, other, false);
    if other {
        let key_bytes = key_str.unwrap_or(&[]);
        let key_len = key_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(key_bytes.len());
        let mut salt = [0u8; 128];
        if let Some(key_bytes) = key_bytes.get(..key_len).filter(|k| !k.is_empty()) {
            for (i, s) in salt.iter_mut().enumerate() {
                *s = ((i / key_len) as u8).wrapping_add(key_bytes[i % key_len]);
            }
        }
        salt_key_rows(&mut key, &salt, s3, 7);
    }
    key
}

/// Like [`init_wolf_crypt`] for crypt version `0x15E`, whose whole-file table
/// is salted with a constant and needs no key string.
pub fn init_wolf_crypt_v35(pwd: &[u8; 15], other: bool) -> [u8; 768] {
    let (mut key, s3) = base_key(pwd, other, true);
    if other {
        let mut salt = [0u8; 128];
        for (i, s) in salt.iter_mut().enumerate() {
            *s = ((i / SALT_V35.len()) as u8).wrapping_add(SALT_V35[i % SALT_V35.len()]);
        }
        salt_key_rows(&mut key, &salt, s3.wrapping_add(0x22), 16);
    }
    key
}

/// The salting pass of the `other` key table. `mod_factor` bounds the
/// substitution round picked for each byte: 7 rounds in crypt version
/// `0x14B`, 16 in `0x15E`, which has two more rounds to pick from.
fn salt_key_rows(key: &mut [u8; 768], salt: &[u8; 128], s3: u8, mod_factor: u16) {
    for i in 0..3usize {
        let mut t = s3;
        for j in 0..256usize {
            let cur_s = salt[j & 0x7F];
            let cur_s2 = salt[(j + i) % 0x80];
            let cur_k = key[i * 256 + j];
            let s_x_k = cur_s ^ cur_k;
            let round = ((u16::from(cur_s2) | (u16::from(cur_s) << 8)) % mod_factor) as u8;
            let mut new_k = s_x_k;
            let mut skip = false;
            match round {
                1 if cur_s2.is_multiple_of(0xB) => new_k = cur_k,
                2 if cur_s.is_multiple_of(0x1D) => new_k = !s_x_k,
                3 if (u32::from(round) + j as u32).is_multiple_of(0x25) => new_k = cur_s2 ^ s_x_k,
                4 if (u32::from(cur_s) + u32::from(cur_s2)).is_multiple_of(97) => {
                    new_k = cur_s.wrapping_add(s_x_k)
                }
                5 if (j as u32 * u32::from(round)).is_multiple_of(0x7B) => new_k = s_x_k ^ t,
                6 if cur_s == 0xFF && cur_s2 == 0 => {
                    new_k = 0;
                    skip = true;
                }
                7 if (u32::from(round) + j as u32).is_multiple_of(0x33) => new_k ^= cur_s,
                8 if cur_s.is_multiple_of(0x1D) => new_k ^= cur_s,
                _ => {}
            }
            if (j + i) % (usize::from(cur_s % 5) + 1) == 0 {
                new_k ^= t;
            } else if skip {
                new_k = !s_x_k;
            }
            key[i * 256 + j] = new_k;
            t = t.wrapping_add(i as u8);
        }
    }
}

/// XORs `data` with the 3-counter keystream of `key`, as if `data` began at
/// stream position `start`. Applying it twice restores the input.
pub fn wolf_crypt(key: &[u8; 768], data: &mut [u8], start: u64) {
    let mut v1 = (start % 256) as usize;
    let mut v2 = ((start / 256) % 256) as usize;
    let mut v3 = ((start / 0x1_0000) % 256) as usize;
    for byte in data {
        *byte ^= key[v1] ^ key[v2 + 256] ^ key[v3 + 512];
        v1 += 1;
        if v1 == 256 {
            v1 = 0;
            v2 += 1;
            if v2 == 256 {
                v2 = 0;
                v3 = (v3 + 1) % 256;
            }
        }
    }
}

/// Like [`wolf_crypt`] for crypt version `0x15E`: two counters over a
/// 512-byte table made from the first row of `key`. Applying it twice
/// restores the input; any `start` is reached directly.
pub fn wolf_crypt_v35(key: &[u8; 768], data: &mut [u8], start: u64) {
    let mut modded_key = [0u8; 512];
    for (i, byte) in modded_key.iter_mut().enumerate() {
        *byte = key[i % 256] ^ (7usize.wrapping_mul(i) as u8);
    }
    let mut v1 = (start % 256) as usize;
    let mut v2 = ((start / 256) % 256) as usize;
    for byte in data {
        *byte ^= modded_key[v1] ^ modded_key[v2 + 256];
        v1 += 1;
        if v1 == 256 {
            v1 = 0;
            v2 = (v2 + 1) % 256;
        }
    }
}

const SBOX: [u8; 256] = [
    0x63, 0x7C, 0x77, 0x7B, 0xF2, 0x6B, 0x6F, 0xC5, 0x30, 0x01, 0x67, 0x2B, 0xFE, 0xD7, 0xAB, 0x76,
    0xCA, 0x82, 0xC9, 0x7D, 0xFA, 0x59, 0x47, 0xF0, 0xAD, 0xD4, 0xA2, 0xAF, 0x9C, 0xA4, 0x72, 0xC0,
    0xB7, 0xFD, 0x93, 0x26, 0x36, 0x3F, 0xF7, 0xCC, 0x34, 0xA5, 0xE5, 0xF1, 0x71, 0xD8, 0x31, 0x15,
    0x04, 0xC7, 0x23, 0xC3, 0x18, 0x96, 0x05, 0x9A, 0x07, 0x12, 0x80, 0xE2, 0xEB, 0x27, 0xB2, 0x75,
    0x09, 0x83, 0x2C, 0x1A, 0x1B, 0x6E, 0x5A, 0xA0, 0x52, 0x3B, 0xD6, 0xB3, 0x29, 0xE3, 0x2F, 0x84,
    0x53, 0xD1, 0x00, 0xED, 0x20, 0xFC, 0xB1, 0x5B, 0x6A, 0xCB, 0xBE, 0x39, 0x4A, 0x4C, 0x58, 0xCF,
    0xD0, 0xEF, 0xAA, 0xFB, 0x43, 0x4D, 0x33, 0x85, 0x45, 0xF9, 0x02, 0x7F, 0x50, 0x3C, 0x9F, 0xA8,
    0x51, 0xA3, 0x40, 0x8F, 0x92, 0x9D, 0x38, 0xF5, 0xBC, 0xB6, 0xDA, 0x21, 0x10, 0xFF, 0xF3, 0xD2,
    0xCD, 0x0C, 0x13, 0xEC, 0x5F, 0x97, 0x44, 0x17, 0xC4, 0xA7, 0x7E, 0x3D, 0x64, 0x5D, 0x19, 0x73,
    0x60, 0x81, 0x4F, 0xDC, 0x22, 0x2A, 0x90, 0x88, 0x46, 0xEE, 0xB8, 0x14, 0xDE, 0x5E, 0x0B, 0xDB,
    0xE0, 0x32, 0x3A, 0x0A, 0x49, 0x06, 0x24, 0x5C, 0xC2, 0xD3, 0xAC, 0x62, 0x91, 0x95, 0xE4, 0x79,
    0xE7, 0xC8, 0x37, 0x6D, 0x8D, 0xD5, 0x4E, 0xA9, 0x6C, 0x56, 0xF4, 0xEA, 0x65, 0x7A, 0xAE, 0x08,
    0xBA, 0x78, 0x25, 0x2E, 0x1C, 0xA6, 0xB4, 0xC6, 0xE8, 0xDD, 0x74, 0x1F, 0x4B, 0xBD, 0x8B, 0x8A,
    0x70, 0x3E, 0xB5, 0x66, 0x48, 0x03, 0xF6, 0x0E, 0x61, 0x35, 0x57, 0xB9, 0x86, 0xC1, 0x1D, 0x9E,
    0xE1, 0xF8, 0x98, 0x11, 0x69, 0xD9, 0x8E, 0x94, 0x9B, 0x1E, 0x87, 0xE9, 0xCE, 0x55, 0x28, 0xDF,
    0x8C, 0xA1, 0x89, 0x0D, 0xBF, 0xE6, 0x42, 0x68, 0x41, 0x99, 0x2D, 0x0F, 0xB0, 0x54, 0xBB, 0x16,
];

const RCON: [u8; 11] = [
    0x8D, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1B, 0x36,
];

/// AES-128 key expansion with WOLF RPG's altered word transformation.
fn aes_key_expansion(key: &[u8; 16]) -> [u8; 176] {
    let mut round_key = [0u8; 176];
    round_key[..16].copy_from_slice(key);
    for i in 4..44 {
        let k = (i - 1) * 4;
        let mut tempa = [
            round_key[k],
            round_key[k + 1],
            round_key[k + 2],
            round_key[k + 3],
        ];
        if i % 4 == 0 {
            tempa.rotate_left(1);
            tempa[0] = SBOX[usize::from(tempa[0])] ^ RCON[i / 4];
            tempa[1] = SBOX[usize::from(tempa[1])] >> 4;
            tempa[2] = !SBOX[usize::from(tempa[2])];
            tempa[3] = SBOX[usize::from(tempa[3])].rotate_right(7);
        }
        let j = i * 4;
        let prev = (i - 4) * 4;
        for n in 0..4 {
            round_key[j + n] = round_key[prev + n] ^ tempa[n];
        }
    }
    round_key
}

fn xtime(x: u8) -> u8 {
    (x << 1) ^ (((x >> 7) & 1) * 0x1B)
}

fn add_round_key(state: &mut [u8; 16], round_key: &[u8]) {
    for (s, k) in state.iter_mut().zip(round_key) {
        *s ^= k;
    }
}

fn sub_bytes(state: &mut [u8; 16]) {
    for s in state {
        *s = SBOX[usize::from(*s)];
    }
}

/// Rotates row `r` of the column-major state left by `r` columns.
fn shift_rows(state: &mut [u8; 16]) {
    let old = *state;
    for col in 0..4 {
        for row in 0..4 {
            state[col * 4 + row] = old[((col + row) % 4) * 4 + row];
        }
    }
}

fn mix_columns(state: &mut [u8; 16]) {
    for col in state.as_chunks_mut::<4>().0 {
        let (a, b, c, d) = (col[0], col[1], col[2], col[3]);
        let all = a ^ b ^ c ^ d;
        col[0] ^= all ^ xtime(a ^ b);
        col[1] ^= all ^ xtime(b ^ c);
        col[2] ^= all ^ xtime(c ^ d);
        col[3] ^= all ^ xtime(d ^ a);
    }
}

fn aes_encrypt_block(round_keys: &[u8; 176], block: &mut [u8; 16]) {
    add_round_key(block, &round_keys[..16]);
    for round in 1..10 {
        sub_bytes(block);
        shift_rows(block);
        mix_columns(block);
        add_round_key(block, &round_keys[round * 16..round * 16 + 16]);
    }
    sub_bytes(block);
    shift_rows(block);
    add_round_key(block, &round_keys[160..176]);
}

/// The AES-128-CTR layer: expanded key plus the initial counter block.
#[derive(Clone)]
struct AesCtr {
    round_keys: [u8; 176],
    iv: [u8; 16],
}

impl AesCtr {
    /// Derives key and IV from the header's 15 reserve bytes.
    fn new(pwd: &[u8; 15]) -> Self {
        let mut key = [0u8; 16];
        let mut iv = [0u8; 16];
        for i in 0..15 {
            key[i] ^= pwd[(i * 7) % 15].wrapping_add((i * i) as u8);
            iv[i] ^= pwd[(i * 11) % 15].wrapping_sub((i * i) as u8);
            key[15] ^= pwd[i].wrapping_add((i * 3) as u8);
            iv[15] ^= pwd[i].wrapping_add((i * 5) as u8);
        }
        Self {
            round_keys: aes_key_expansion(&key),
            iv,
        }
    }

    /// XORs `data` with the keystream starting at byte `offset` of the stream.
    fn xcrypt(&self, data: &mut [u8], offset: usize) {
        let first_block = (offset / 16) as u128;
        let mut counter = u128::from_be_bytes(self.iv).wrapping_add(first_block);
        let mut skip = offset % 16;
        let mut rest = data;
        while !rest.is_empty() {
            let mut keystream = counter.to_be_bytes();
            aes_encrypt_block(&self.round_keys, &mut keystream);
            let take = (16 - skip).min(rest.len());
            let (chunk, tail) = rest.split_at_mut(take);
            for (byte, mask) in chunk.iter_mut().zip(&keystream[skip..]) {
                *byte ^= mask;
            }
            rest = tail;
            skip = 0;
            counter = counter.wrapping_add(1);
        }
    }
}

/// Derives the key and counter of crypt version `0x15E` from the header's 15
/// reserve bytes, through index permutations.
fn init_aes128_v35(pwd: &[u8; 15]) -> AesCtr {
    let mut key = [0u8; 16];
    let mut iv = [0u8; 16];
    for i in 0..15 {
        let key_index = ((i * 7) ^ (3 * usize::from(pwd[i]))) % 15;
        let iv_index = ((i * 11) ^ (5 * usize::from(pwd[(i + 3) % 15]))) % 15;
        let shifted = u16::from(pwd[key_index]) << (i % 3);
        key[i] ^= ((i as u16 + shifted) % 0xFB) as u8;
        let halved = u16::from(pwd[iv_index] >> (i % 2));
        iv[i] ^= ((halved + (i * i) as u16) % 0xF6) as u8;
        key[15] ^= ((7 * (u16::from(pwd[i]) + i as u16 + 1)) % 0xFD) as u8;
        let drift = 11 * (i32::from(pwd[i]) - 2 * i as i32);
        iv[15] ^= drift as u8;
    }
    AesCtr {
        round_keys: aes_key_expansion(&key),
        iv,
    }
}

/// One step of the 32-bit xorshift generator.
fn xorshift32(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 11;
    x ^= x >> 19;
    x ^= x << 7;
    *state = x;
    x
}

/// The payload bytes, from the end of the header, that the AES layer covers
/// in crypt version `0x15E`: 800 to 1299 of them, drawn from the password
/// and the size of the archive. A smaller archive is covered whole.
fn derive_body_size_0x15e(pwd: &[u8; 15], file_len: usize) -> usize {
    let mut seed = u32::from(pwd[2]) * u32::from(pwd[4]) + u32::from(pwd[12]);
    if seed == 0 {
        seed = 1;
    }
    xorshift32(&mut seed);

    if file_len >= (xorshift32(&mut seed) % 500 + 800) as usize {
        xorshift32(&mut seed);
    }

    let mut body_size = file_len.saturating_sub(HEADER_LEN);
    if body_size >= (xorshift32(&mut seed) % 500 + 800) as usize {
        body_size = (xorshift32(&mut seed) % 500 + 800) as usize;
    }
    body_size
}

/// Reads bits most-significant first (the Huffman stream header).
struct MsbBitReader<'a> {
    data: &'a [u8],
    byte_idx: usize,
    bit_idx: u8,
}

impl<'a> MsbBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_idx: 0,
            bit_idx: 0,
        }
    }

    fn read_bits(&mut self, n: u8) -> Result<u64, WolfArchiveError> {
        let mut res = 0u64;
        for _ in 0..n {
            let byte = *self
                .data
                .get(self.byte_idx)
                .ok_or(WolfArchiveError::InvalidHuffmanStream("header truncated"))?;
            res = (res << 1) | u64::from((byte >> (7 - self.bit_idx)) & 1);
            self.bit_idx += 1;
            if self.bit_idx == 8 {
                self.byte_idx += 1;
                self.bit_idx = 0;
            }
        }
        Ok(res)
    }

    fn bytes_consumed(&self) -> usize {
        self.byte_idx + usize::from(self.bit_idx != 0)
    }
}

/// Reads bits least-significant first (the Huffman payload).
struct LsbBitReader<'a> {
    data: &'a [u8],
    byte_idx: usize,
    bit_idx: u8,
}

impl<'a> LsbBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_idx: 0,
            bit_idx: 0,
        }
    }

    fn read_bit(&mut self) -> Result<usize, WolfArchiveError> {
        let byte = *self
            .data
            .get(self.byte_idx)
            .ok_or(WolfArchiveError::InvalidHuffmanStream("payload truncated"))?;
        let bit = usize::from((byte >> self.bit_idx) & 1);
        self.bit_idx += 1;
        if self.bit_idx == 8 {
            self.byte_idx += 1;
            self.bit_idx = 0;
        }
        Ok(bit)
    }
}

const HUFFMAN_LEAVES: usize = 256;
const HUFFMAN_NODES: usize = 511;
const HUFFMAN_ROOT: usize = HUFFMAN_NODES - 1;

#[derive(Clone, Copy)]
struct HuffmanNode {
    weight: u64,
    parent: Option<usize>,
    child: [usize; 2],
}

/// Builds the 511-node tree. Ties go to the lower node index.
fn build_huffman_tree(weights: &[u16; HUFFMAN_LEAVES]) -> [HuffmanNode; HUFFMAN_NODES] {
    let blank = HuffmanNode {
        weight: 0,
        parent: None,
        child: [0, 0],
    };
    let mut nodes = [blank; HUFFMAN_NODES];
    for (node, &weight) in nodes.iter_mut().zip(weights) {
        node.weight = u64::from(weight);
    }
    for node_num in HUFFMAN_LEAVES..HUFFMAN_NODES {
        let mut min1: Option<usize> = None;
        let mut min2: Option<usize> = None;
        for idx in (0..node_num).filter(|&i| nodes[i].parent.is_none()) {
            let weight = nodes[idx].weight;
            if min1.is_none_or(|m| nodes[m].weight > weight) {
                min2 = min1;
                min1 = Some(idx);
            } else if min2.is_none_or(|m| nodes[m].weight > weight) {
                min2 = Some(idx);
            }
        }
        // 256 leaves give 255 merges, each with at least two free nodes.
        let (Some(a), Some(b)) = (min1, min2) else {
            break;
        };
        nodes[node_num].weight = nodes[a].weight + nodes[b].weight;
        nodes[node_num].child = [a, b];
        nodes[a].parent = Some(node_num);
        nodes[b].parent = Some(node_num);
    }
    nodes
}

/// Decodes one Huffman stream (MSB header with sizes and weights, then an
/// LSB-first payload).
fn huffman_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    let mut reader = MsbBitReader::new(src);
    let orig_bits = reader.read_bits(6)? as u8 + 1;
    let orig_size = reader.read_bits(orig_bits)?;
    let press_bits = reader.read_bits(6)? as u8 + 1;
    let _press_size = reader.read_bits(press_bits)?;

    let mut weights = [0u16; HUFFMAN_LEAVES];
    for i in 0..HUFFMAN_LEAVES {
        let bit_num = (reader.read_bits(3)? as u8 + 1) * 2;
        let minus = reader.read_bits(1)? == 1;
        let delta = reader.read_bits(bit_num)? as u16;
        weights[i] = match (i, minus) {
            (0, _) => delta,
            (_, true) => weights[i - 1].wrapping_sub(delta),
            (_, false) => weights[i - 1].wrapping_add(delta),
        };
    }

    let payload = &src[reader.bytes_consumed()..];
    // Every symbol costs at least one bit, so this bounds the allocation.
    let orig_size = usize::try_from(orig_size)
        .ok()
        .filter(|&n| n / 8 <= payload.len())
        .ok_or(WolfArchiveError::InvalidHuffmanStream(
            "declared size exceeds the payload",
        ))?;

    let nodes = build_huffman_tree(&weights);
    let mut bits = LsbBitReader::new(payload);
    let mut out = Vec::new();
    reserve(&mut out, orig_size, "Huffman output")?;
    for _ in 0..orig_size {
        let mut node = HUFFMAN_ROOT;
        while node >= HUFFMAN_LEAVES {
            node = nodes[node].child[bits.read_bit()?];
        }
        out.push(node as u8);
    }
    Ok(out)
}

/// Makes room for `additional` bytes in `out`; memory that is not there is
/// an error, not an abort.
fn reserve(
    out: &mut Vec<u8>,
    additional: usize,
    what: &'static str,
) -> Result<(), WolfArchiveError> {
    out.try_reserve_exact(additional)
        .map_err(|_| WolfArchiveError::OutOfRange(what))
}

fn lz_byte(src: &[u8], at: usize) -> Result<usize, WolfArchiveError> {
    src.get(at)
        .map(|&b| usize::from(b))
        .ok_or(WolfArchiveError::InvalidLzStream("truncated"))
}

/// Decodes a 9-byte-header LZSS stream (`dest_size`, `src_size`, key byte).
fn lz_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    let header = src
        .get(..LZ_HEADER_LEN)
        .ok_or(WolfArchiveError::InvalidLzStream("header truncated"))?;
    let dest_size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let src_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let keycode = header[8];
    let end = src_size.min(src.len());

    // A reference expands by at most ~8 KiB for 3 input bytes.
    let mut out = Vec::new();
    reserve(
        &mut out,
        dest_size.min(end.saturating_mul(4096)),
        "LZ output",
    )?;
    let mut sp = LZ_HEADER_LEN;
    while sp < end {
        let byte = src[sp];
        if byte != keycode {
            out.push(byte);
            sp += 1;
            continue;
        }
        let mut code = src
            .get(sp + 1)
            .copied()
            .ok_or(WolfArchiveError::InvalidLzStream("truncated"))?;
        sp += 2;
        if code == keycode {
            out.push(keycode);
            continue;
        }
        if code > keycode {
            code -= 1;
        }

        let mut length = usize::from(code >> 3);
        if code & 0x04 != 0 {
            length |= lz_byte(src, sp)? << 5;
            sp += 1;
        }
        length += LZ_MIN_COMPRESS;

        let index_len = match code & 0x03 {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return Err(WolfArchiveError::InvalidLzStream("bad offset width")),
        };
        let mut distance = 0usize;
        for n in 0..index_len {
            distance |= lz_byte(src, sp + n)? << (8 * n);
        }
        sp += index_len;
        distance += 1;

        if distance > out.len() {
            return Err(WolfArchiveError::InvalidBackreference);
        }
        if out.len() + length > dest_size {
            return Err(WolfArchiveError::InvalidLzStream(
                "output exceeds dest size",
            ));
        }
        for _ in 0..length {
            out.push(out[out.len() - distance]);
        }
    }
    if out.len() != dest_size {
        return Err(WolfArchiveError::InvalidLzStream("output size mismatch"));
    }
    Ok(out)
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
    /// The older v8 versions with 7-byte keys. `seed` is the version's master
    /// seed; `None` when the archive is not encrypted. The files carry their
    /// own keys.
    V8Legacy {
        seed: Option<&'static [u8]>,
        huffman_encode_kb: u8,
    },
    /// Crypt version `0x064`.
    ChaCha20 {
        huffman_encode_kb: u8,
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
    /// The keys of crypt version `0x14B`.
    fn v331(pwd: &[u8; 15], huffman_encode_kb: u8) -> Self {
        Self {
            huffman_encode_kb,
            key_other: Box::new(init_wolf_crypt(pwd, true, Some(&KEY_331))),
            key_normal: Box::new(init_wolf_crypt(pwd, false, None)),
            aes: AesCtr::new(pwd),
            generation: Generation::V331,
        }
    }

    /// The keys of crypt version `0x15E`.
    fn v350(pwd: &[u8; 15], huffman_encode_kb: u8) -> Self {
        Self {
            huffman_encode_kb,
            key_other: Box::new(init_wolf_crypt_v35(pwd, true)),
            key_normal: Box::new(init_wolf_crypt_v35(pwd, false)),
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
            Generation::V331 => AES_PAYLOAD_LEN as u64,
            Generation::V350 { pwd } => {
                // A length past `usize` is long past the window's bounds.
                let len = usize::try_from(file_len).unwrap_or(usize::MAX);
                derive_body_size_0x15e(&pwd, len) as u64
            }
        }
    }

    /// Where the Table of Contents continues the AES stream: after the whole
    /// 16-byte blocks the payload window took, a block boundary.
    fn toc_aes_offset(&self, file_len: u64) -> usize {
        let blocks = self.aes_body_len(file_len).div_ceil(16);
        // The window is at most `AES_PAYLOAD_LEN` or 1299 bytes.
        (blocks * 16) as usize
    }

    /// Removes the whole-file XOR and the payload AES layers from `buf`, which
    /// holds archive bytes starting at `offset` in a file of `file_len` bytes.
    fn strip_whole_file_layers(&self, buf: &mut [u8], offset: u64, file_len: u64) {
        // Positions are file offsets; a region's indices into `buf` are at
        // most `buf.len()`, so they fit `usize` whatever the file size.
        let header = HEADER_LEN as u64;
        let buf_end = offset.saturating_add(buf.len() as u64);
        let at = |position: u64| (position - offset) as usize;
        let xor_from = offset.max(header);
        let xor_to = buf_end.min(file_len.saturating_sub(header));
        if xor_from < xor_to {
            let region = &mut buf[at(xor_from)..at(xor_to)];
            self.xor(&self.key_other, region, xor_from);
        }
        let aes_from = offset.max(header);
        let aes_to = buf_end.min(header + self.aes_body_len(file_len));
        if aes_from < aes_to {
            let region = &mut buf[at(aes_from)..at(aes_to)];
            self.aes.xcrypt(region, (aes_from - header) as usize);
        }
    }
}

impl WolfArchive {
    /// Parses the header and the Table of Contents of `data`, which only the
    /// editors' own defaults open.
    ///
    /// A v8 archive is recognised by its plain magic. Anything else is tried
    /// as a v3 archive with each runtime default password.
    ///
    /// # Errors
    ///
    /// [`WolfArchiveError::Protected`] when a v8 archive's table does not
    /// decode with its version's default scheme;
    /// [`WolfArchiveError::UnsupportedCryptVersion`] for a version this
    /// reader does not know; [`WolfArchiveError::NeedsKey`] when no default
    /// opens a v3 archive; another error when the bytes are not an archive
    /// or are cut short.
    pub fn open(data: &[u8]) -> Result<Self, WolfArchiveError> {
        Self::open_with(data, None)
    }

    /// Like [`WolfArchive::open`], and a v3 archive that no default opens is
    /// tried with `password`, the archive password its creator chose. A v8
    /// archive is not opened with a password: its key is the editor's own or
    /// it is protected.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open`], and [`WolfArchiveError::WrongKey`] when
    /// `password` does not open the v3 archive either.
    pub fn open_with(data: &[u8], password: Option<&[u8]>) -> Result<Self, WolfArchiveError> {
        Self::open_source(&data, password)
    }

    /// Like [`WolfArchive::open_with`], reading the archive from `src` by
    /// ranges: the header and the Table of Contents now, a file's payload
    /// when [`WolfArchive::read_source`] reads it. The archive is never held
    /// whole; the opened value keeps the file table and the key material.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_with`], and [`WolfArchiveError::Io`] when `src`
    /// fails. A source that is cut short or whose size fields lie is an
    /// error, never a panic, and no read is larger than `src`.
    pub fn open_source(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
    ) -> Result<Self, WolfArchiveError> {
        // The first 24 bytes are a whole v3 header; a v8 header goes on to 64.
        let len = src.len();
        let first = usize::try_from(len).map_or(HEADER_LEN_V3, |len| len.min(HEADER_LEN_V3));
        let mut head = [0u8; HEADER_LEN];
        src.read_at(0, &mut head[..first])?;
        if head[..first].starts_with(&MAGIC) {
            if len < HEADER_LEN as u64 {
                return Err(WolfArchiveError::OutOfRange("header"));
            }
            src.read_at(HEADER_LEN_V3 as u64, &mut head[HEADER_LEN_V3..])?;
            return Self::open_v8(src, &head);
        }
        let raw: [u8; HEADER_LEN_V3] = head[..first]
            .try_into()
            .map_err(|_| WolfArchiveError::OutOfRange("header"))?;
        let defaults = DEFAULT_PASSWORDS.iter().map(|&password| Some(password));
        for default in defaults {
            match Self::open_dxa(src, &raw, &derive_dxa_key(default)) {
                Err(WolfArchiveError::InvalidMagic(_)) => {}
                opened => return opened,
            }
        }
        match password {
            None => Err(WolfArchiveError::NeedsKey),
            Some(password) => match Self::open_dxa(src, &raw, &derive_dxa_key(Some(password))) {
                Err(WolfArchiveError::InvalidMagic(_)) => Err(WolfArchiveError::WrongKey),
                opened => opened,
            },
        }
    }

    /// Parses a v3 or a v6 archive, whichever the header says once `key` has
    /// opened it. A key that opens neither shows as
    /// [`WolfArchiveError::InvalidMagic`].
    fn open_dxa(
        src: &dyn ByteSource,
        raw_header: &[u8; HEADER_LEN_V3],
        key: &[u8; DXA_KEY_LEN],
    ) -> Result<Self, WolfArchiveError> {
        let mut magic = [raw_header[0], raw_header[1], raw_header[2], raw_header[3]];
        dxa_xor(key, &mut magic, 0);
        if magic == MAGIC_V6 {
            read_dxa_v6(src, raw_header, key)
        } else {
            Self::open_v3(src, raw_header, key)
        }
    }

    /// Parses a `DXArchive` v3 whose stream key (from [`derive_dxa_key`]) is
    /// `key`; `raw_header` is its first 24 bytes as stored. A key that does
    /// not open it shows as [`WolfArchiveError::InvalidMagic`].
    fn open_v3(
        src: &dyn ByteSource,
        raw_header: &[u8; HEADER_LEN_V3],
        key: &[u8; DXA_KEY_LEN],
    ) -> Result<Self, WolfArchiveError> {
        read_dxa_v3(src, raw_header, key)
    }

    fn open_v8(src: &dyn ByteSource, header: &[u8; HEADER_LEN]) -> Result<Self, WolfArchiveError> {
        let head_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let char_code = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
        let flags = u32::from_le_bytes([header[44], header[45], header[46], header[47]]);
        let crypt_version = flags >> 16;
        let huffman_encode_kb = header[48];
        if crypt_version < CRYPT_VERSION {
            return Self::open_v8_legacy(src, header, crypt_version);
        }
        let mut pwd = [0u8; 15];
        pwd.copy_from_slice(&header[49..64]);

        let (addresses, keys) = match crypt_version {
            CRYPT_VERSION => (
                crypt_addresses(header),
                V8Keys::v331(&pwd, huffman_encode_kb),
            ),
            CRYPT_VERSION_V35 => (
                crypt_addresses_0x15e(header),
                V8Keys::v350(&pwd, huffman_encode_kb),
            ),
            other => return Err(WolfArchiveError::UnsupportedCryptVersion(other)),
        };
        let [data_start, name_table_at, file_table_at, dir_table_at] = addresses;

        // The table is checked: it has to decode to exactly the size the
        // header names, and to a well-formed directory tree. An archive the
        // version's default scheme does not open in that way is keyed by
        // something else. A source that fails is not that.
        let entries = Self::read_v8_table(
            src,
            &keys,
            [name_table_at, file_table_at, dir_table_at],
            head_size,
            char_code,
        )
        .map_err(|error| match error {
            io @ WolfArchiveError::Io(_) => io,
            _ => WolfArchiveError::Protected,
        })?;
        Ok(Self {
            entries,
            data_start,
            cipher: Cipher::V8(Box::new(keys)),
        })
    }

    /// Parses a v8 archive of a version before `0x14B`: its addresses are
    /// stored as they are, and the only protection is a repeating 7-byte key
    /// or a `ChaCha20` stream, or none when the header says so.
    fn open_v8_legacy(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        crypt_version: u32,
    ) -> Result<Self, WolfArchiveError> {
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let flags = read_u32(header, 44).ok_or(HEADER)?;
        let scheme = match crypt_version {
            CRYPT_VERSION_V2 => LegacyScheme::Seed(legacy::SEED_V2),
            CRYPT_VERSION_V300 => LegacyScheme::Seed(legacy::SEED_V300),
            CRYPT_VERSION_V314 => LegacyScheme::Seed(legacy::SEED_V314),
            CRYPT_VERSION_CHACHA => LegacyScheme::ChaCha20,
            other => return Err(WolfArchiveError::UnsupportedCryptVersion(other)),
        };
        let encrypted = flags & DXA_FLAG_NO_KEY == 0;
        let huffman_encode_kb = header[48];
        let data_start = read_u64(header, 8).ok_or(HEADER)?;
        let table = LegacyTable {
            scheme: encrypted.then_some(scheme),
            compressed: flags & DXA_FLAG_NO_HEAD_PRESS == 0,
            head_size: u64::from(read_u32(header, 4).ok_or(HEADER)?),
            name_table_at: read_u64(header, 16).ok_or(HEADER)?,
            file_table_at: read_u64(header, 24).ok_or(HEADER)?,
            dir_table_at: read_u64(header, 32).ok_or(HEADER)?,
            char_code: read_u32(header, 40).ok_or(HEADER)?,
        };
        // As for the other versions: a table that does not decode to the size
        // the header names, in a well-formed tree, is not this scheme's.
        let entries = table.read(src).map_err(|error| match error {
            io @ WolfArchiveError::Io(_) => io,
            _ => WolfArchiveError::Protected,
        })?;
        let cipher = match (encrypted, scheme) {
            (true, LegacyScheme::ChaCha20) => Cipher::ChaCha20 { huffman_encode_kb },
            (true, LegacyScheme::Seed(seed)) => Cipher::V8Legacy {
                seed: Some(seed),
                huffman_encode_kb,
            },
            (false, _) => Cipher::V8Legacy {
                seed: None,
                huffman_encode_kb,
            },
        };
        Ok(Self {
            entries,
            data_start,
            cipher,
        })
    }

    /// The file table of a v8 archive, decoded with the default scheme `keys`.
    fn read_v8_table(
        src: &dyn ByteSource,
        keys: &V8Keys,
        [name_table_at, file_table_at, dir_table_at]: [u64; 3],
        head_size: usize,
        char_code: u32,
    ) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
        // The table runs to the end of the archive.
        let file_len = src.len();
        let toc_len = file_len
            .checked_sub(name_table_at)
            .filter(|&len| len > 0)
            .ok_or(WolfArchiveError::OutOfRange("file name table"))?;
        let mut toc = read_range(src, name_table_at, toc_len, "file name table")?;
        keys.strip_whole_file_layers(&mut toc, name_table_at, file_len);
        // One CTR stream: the TOC continues after the payload region's blocks.
        keys.aes.xcrypt(&mut toc, keys.toc_aes_offset(file_len));
        keys.xor(&keys.key_normal, &mut toc, 0);

        let lz_stream = huffman_decode(&toc)?;
        drop(toc);
        let head = lz_decode(&lz_stream)?;
        if head.len() != head_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: "table of contents".to_owned(),
                expected: head_size as u64,
                actual: head.len(),
            });
        }
        read_directory_entries(
            &head,
            TocLayout::V8,
            to_usize(file_table_at, "file table")?,
            to_usize(dir_table_at, "directory table")?,
            char_code,
        )
    }

    /// The bytes this value keeps in memory: the file table and the key
    /// material. The archive's payloads are not among them; they stay in the
    /// source until they are read.
    pub fn resident_bytes(&self) -> usize {
        let entries = self.entries.capacity() * size_of::<WolfArchiveEntry>()
            + self
                .entries
                .iter()
                .map(|e| e.name.capacity())
                .sum::<usize>();
        let keys = match &self.cipher {
            Cipher::V8(keys) => size_of::<V8Keys>() + keys.key_other.len() + keys.key_normal.len(),
            Cipher::V8Legacy { .. } | Cipher::ChaCha20 { .. } => 0,
            Cipher::V3 { .. } | Cipher::V6 { .. } => DXA_KEY_LEN,
        };
        size_of::<Self>() + entries + keys
    }

    /// The `/`-separated paths of the files of every directory, in archive
    /// order. Names only: the files are read one at a time by path
    /// ([`WolfArchive::read`]).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// Finds an entry by its `/`-separated path, ignoring ASCII case.
    fn entry(&self, name: &str) -> Option<&WolfArchiveEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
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
            Cipher::V8Legacy { seed, .. } => {
                // A key is made for every file of an encrypted archive.
                if let (Some(_), Some(key)) = (seed, file_key) {
                    key7_xor(key, &mut buf, key_pos);
                }
            }
            Cipher::ChaCha20 { .. } => chacha_xor(&mut buf, key_pos),
            Cipher::V3 { key } => dxa_xor(key, &mut buf, start),
            Cipher::V6 { key } => dxa_v6_payload_xor(key, &mut buf, key_pos),
        }
        Ok(buf)
    }

    /// Reads the file at path `name` (`/`-separated, ASCII case-insensitive)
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
            | Cipher::ChaCha20 { huffman_encode_kb } => *huffman_encode_kb,
            // v3 and v6 have no Huffman layer, `huff_press_data_size` is
            // always `None`.
            Cipher::V3 { .. } | Cipher::V6 { .. } => 0,
        };
        let window = u64::from(huffman_encode_kb) * 1024;

        let stream = match entry.huff_press_data_size {
            None => self.read_payload(
                src,
                entry.data_address,
                stream_size,
                entry.data_size,
                entry.file_key.as_ref(),
            )?,
            Some(huff_size) if huffman_encode_kb != HUFFMAN_WHOLE && stream_size > window * 2 => {
                // Head and tail windows are Huffman encoded; the middle is raw
                // and stored right after them.
                let raw_middle = stream_size - window * 2;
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
                let (huff, middle) = packed.split_at(to_usize(huff_size, "huffman size")?);
                let windows = huffman_decode(huff)?;
                let window = to_usize(window, "huffman window")?;
                if windows.len() != window * 2 {
                    return Err(WolfArchiveError::InvalidHuffmanStream(
                        "head and tail windows have the wrong size",
                    ));
                }
                let mut stream = Vec::with_capacity(windows.len() + middle.len());
                stream.extend_from_slice(&windows[..window]);
                stream.extend_from_slice(middle);
                stream.extend_from_slice(&windows[window..]);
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
        if bytes.len() as u64 != entry.data_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: entry.name.clone(),
                expected: entry.data_size,
                actual: bytes.len(),
            });
        }
        Ok(bytes)
    }
}

/// How an older v8 version keys its table and files.
#[derive(Clone, Copy)]
enum LegacyScheme {
    /// A 7-byte key from the master seed, and one per file.
    Seed(&'static [u8]),
    ChaCha20,
}

/// Where the table of contents of an older v8 archive is and how it is kept.
struct LegacyTable {
    /// `None` when the archive is not encrypted.
    scheme: Option<LegacyScheme>,
    /// Huffman and LZSS compressed (the flag for a plain one is not set).
    compressed: bool,
    head_size: u64,
    name_table_at: u64,
    file_table_at: u64,
    dir_table_at: u64,
    char_code: u32,
}

impl LegacyTable {
    fn read(&self, src: &dyn ByteSource) -> Result<Vec<WolfArchiveEntry>, WolfArchiveError> {
        // A compressed table runs to the end of the archive; a plain one is
        // `head_size` bytes.
        let len = if self.compressed {
            src.len()
                .checked_sub(self.name_table_at)
                .filter(|&len| len > 0)
                .ok_or(WolfArchiveError::OutOfRange("file name table"))?
        } else {
            self.head_size
        };
        let mut toc = read_range(src, self.name_table_at, len, "file name table")?;
        match self.scheme {
            Some(LegacyScheme::Seed(seed)) => key7_xor(&make_7byte_key(seed), &mut toc, 0),
            Some(LegacyScheme::ChaCha20) => chacha_xor(&mut toc, 0),
            None => {}
        }
        let head = if self.compressed {
            let lz_stream = huffman_decode(&toc)?;
            drop(toc);
            lz_decode(&lz_stream)?
        } else {
            toc
        };
        if head.len() as u64 != self.head_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: "table of contents".to_owned(),
                expected: self.head_size,
                actual: head.len(),
            });
        }
        let seed = match self.scheme {
            Some(LegacyScheme::Seed(seed)) => Some(seed),
            Some(LegacyScheme::ChaCha20) | None => None,
        };
        read_directory_entries_keyed(
            &head,
            TocLayout::V8,
            to_usize(self.file_table_at, "file table")?,
            to_usize(self.dir_table_at, "directory table")?,
            self.char_code,
            seed,
        )
    }
}

/// Reads `len` bytes at `offset` of `src`. A range that is not wholly inside
/// the source is an error before any memory is claimed for it, so a size field
/// that lies cannot ask for more than the source holds.
fn read_range(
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
fn read_dxa_v6(
    src: &dyn ByteSource,
    raw_header: &[u8; HEADER_LEN_V3],
    key: &[u8; DXA_KEY_LEN],
) -> Result<WolfArchive, WolfArchiveError> {
    let mut magic = [raw_header[0], raw_header[1], raw_header[2], raw_header[3]];
    dxa_xor(key, &mut magic, 0);
    if magic != MAGIC_V6 {
        return Err(WolfArchiveError::InvalidMagic(magic));
    }
    if src.len() < HEADER_LEN_V6 as u64 {
        return Err(WolfArchiveError::OutOfRange("header"));
    }
    let mut header = [0u8; HEADER_LEN_V6];
    header[..HEADER_LEN_V3].copy_from_slice(raw_header);
    src.read_at(HEADER_LEN_V3 as u64, &mut header[HEADER_LEN_V3..])?;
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
fn read_dxa_v3(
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
const MAX_DIRECTORY_DEPTH: usize = 64;

/// Reads the files of every directory from the decoded TOC, depth first in
/// record order. Each name is the `/`-separated path from the archive root.
fn read_directory_entries(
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
fn read_directory_entries_keyed(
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
enum TocLayout {
    V8,
    V6,
    V3,
}

/// One file record, whatever the layout.
struct FileRecord {
    name_address: u64,
    attributes: u64,
    data_address: u64,
    data_size: u64,
    press_data_size: Option<u64>,
    huff_press_data_size: Option<u64>,
}

impl TocLayout {
    fn directory_len(self) -> usize {
        match self {
            Self::V8 | Self::V6 => DARC_DIRECTORY_LEN,
            Self::V3 => DARC_DIRECTORY_LEN_V3,
        }
    }

    fn filehead_len(self) -> usize {
        match self {
            Self::V8 => DARC_FILEHEAD_LEN,
            Self::V6 => DARC_FILEHEAD_LEN_V6,
            Self::V3 => DARC_FILEHEAD_LEN_V3,
        }
    }

    /// The `(file count, first file record offset)` of a directory record.
    fn directory(self, rec: &[u8]) -> Option<(u64, u64)> {
        match self {
            Self::V8 | Self::V6 => Some((read_u64(rec, 16)?, read_u64(rec, 24)?)),
            Self::V3 => Some((read_u32(rec, 8)?.into(), read_u32(rec, 12)?.into())),
        }
    }

    fn filehead(self, rec: &[u8]) -> Option<FileRecord> {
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
struct Tables<'a> {
    head: &'a [u8],
    layout: TocLayout,
    file_table: usize,
    dir_table: usize,
    char_code: u32,
    /// The master seed of the per-file keys, in the archives that have them.
    key_seed: Option<&'a [u8]>,
}

impl<'a> Tables<'a> {
    /// Appends the files under the directory at `dir_offset` (in the
    /// directory table), whose own path is `parent`.
    fn read_directory(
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
        if count > self.head.len() / record_len {
            return Err(TOC);
        }

        for n in 0..count {
            let at = self
                .file_table
                .checked_add(first)
                .and_then(|p| p.checked_add(n * record_len))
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
                    let read = self.read_directory(child, &path, depth + 1, visited, dirs, entries);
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
fn upper_name(head: &[u8], at: usize) -> Result<&[u8], WolfArchiveError> {
    const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("name table");
    let start = at.checked_add(4).ok_or(TOC)?;
    let tail = head.get(start..).ok_or(TOC)?;
    let len = tail.iter().position(|&b| b == 0).ok_or(TOC)?;
    Ok(&tail[..len])
}

/// Reads the original-case name that follows the upper-case copy in the name
/// table. The `parity` checksum is informational and not validated.
fn read_name(head: &[u8], at: usize, char_code: u32) -> Result<String, WolfArchiveError> {
    const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("name table");
    let upper_len = usize::from(read_u16(head, at).ok_or(TOC)?) * 4;
    let start = at.checked_add(4 + upper_len).ok_or(TOC)?;
    let tail = head.get(start..).ok_or(TOC)?;
    let len = tail.iter().position(|&b| b == 0).ok_or(TOC)?;
    let encoding = if char_code == CODE_PAGE_UTF8 {
        UTF_8
    } else {
        SHIFT_JIS
    };
    Ok(encoding
        .decode_without_bom_handling(&tail[..len])
        .0
        .into_owned())
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) mod v8_fixture;

#[cfg(test)]
mod ranged_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// A v8 archive header whose flags word holds `crypt_version` in its high half.
    fn probe_header(crypt_version: u32) -> Vec<u8> {
        let mut header = vec![0u8; HEADER_LEN];
        header[..4].copy_from_slice(&MAGIC);
        header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
        header
    }

    #[test]
    fn the_crypt_version_of_a_probe_header_names_the_editor() {
        for (crypt_version, label) in [
            (0x15E, "WOLF RPG v3.50"),
            (0x14B, "WOLF RPG v3.31"),
            (0x13A, "WOLF RPG v3.14"),
            (0x12C, "WOLF RPG v3.00"),
            (0x064, "WOLF RPG v3.00"),
            (0x000, "WOLF RPG v2.24"),
        ] {
            assert_eq!(
                probe_archive_version_label(&probe_header(crypt_version)),
                Some(label),
                "crypt version {crypt_version:#x}"
            );
        }
        assert_eq!(probe_archive_version_label(&probe_header(0x777)), None);
    }

    #[test]
    fn the_default_password_of_a_classic_header_names_the_editor() {
        let scrambled = |password: &[u8], magic: [u8; 4]| {
            let mut header = vec![0u8; HEADER_LEN_V3];
            header[..4].copy_from_slice(&magic);
            dxa_xor(&derive_dxa_key(Some(password)), &mut header, 0);
            header
        };
        assert_eq!(
            probe_archive_version_label(&scrambled(&KEY_DXA_V6_DEFAULT, MAGIC_V6)),
            Some("WOLF RPG v2.20")
        );
        assert_eq!(
            probe_archive_version_label(&scrambled(&KEY_DXA_V2_DEFAULT, MAGIC_V3)),
            Some("WOLF RPG v2.00")
        );
        assert_eq!(
            probe_archive_version_label(&scrambled(&KEY_DXA_V201_DEFAULT, MAGIC_V3)),
            Some("WOLF RPG v2.00")
        );
        assert_eq!(probe_archive_version_label(b"not an archive at all"), None);
        assert_eq!(probe_archive_version_label(&[]), None);
    }

    #[test]
    fn msvcrt_rng_matches_known_sequence() {
        // MSVCRT srand(1); rand() yields 41, 18467, 6334.
        let mut rng = MsvcrtRng::new(1);
        assert_eq!([rng.rand(), rng.rand(), rng.rand()], [41, 18467, 6334]);
    }

    #[test]
    fn wolf_crypt_is_an_involution_and_position_aware() {
        let mut key = [0u8; 768];
        for (i, k) in key.iter_mut().enumerate() {
            *k = (i * 31 + 7) as u8;
        }
        let plain: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let mut whole = plain.clone();
        wolf_crypt(&key, &mut whole, 100);
        assert_ne!(whole, plain);

        let mut split = plain.clone();
        let (a, b) = split.split_at_mut(65_000);
        wolf_crypt(&key, a, 100);
        wolf_crypt(&key, b, 100 + 65_000);
        assert_eq!(split, whole);

        wolf_crypt(&key, &mut whole, 100);
        assert_eq!(whole, plain);
    }

    #[test]
    fn aes_ctr_stream_offset_matches_a_single_pass() {
        let ctr = AesCtr::new(&[3; 15]);
        let mut whole = vec![0u8; 100];
        ctr.xcrypt(&mut whole, 0);
        let mut tail = vec![0u8; 100 - 21];
        ctr.xcrypt(&mut tail, 21);
        assert_eq!(&whole[21..], &tail[..]);
    }

    #[test]
    fn aes_block_matches_fips_197_with_the_standard_schedule() {
        // Key expansion differs in WOLF RPG, but the round function is
        // plain AES: FIPS-197 appendix B with the standard schedule.
        let key = [
            0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf,
            0x4f, 0x3c,
        ];
        let mut round_keys = [0u8; 176];
        round_keys[..16].copy_from_slice(&key);
        for i in 4..44 {
            let mut t = [
                round_keys[(i - 1) * 4],
                round_keys[(i - 1) * 4 + 1],
                round_keys[(i - 1) * 4 + 2],
                round_keys[(i - 1) * 4 + 3],
            ];
            if i % 4 == 0 {
                t.rotate_left(1);
                for b in &mut t {
                    *b = SBOX[usize::from(*b)];
                }
                t[0] ^= RCON[i / 4];
            }
            for n in 0..4 {
                round_keys[i * 4 + n] = round_keys[(i - 4) * 4 + n] ^ t[n];
            }
        }
        let mut block = [
            0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d, 0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37,
            0x07, 0x34,
        ];
        aes_encrypt_block(&round_keys, &mut block);
        assert_eq!(
            block,
            [
                0x39, 0x25, 0x84, 0x1d, 0x02, 0xdc, 0x09, 0xfb, 0xdc, 0x11, 0x85, 0x97, 0x19, 0x6a,
                0x0b, 0x32
            ]
        );
    }

    #[test]
    fn lz_decode_handles_literals_escapes_and_references() {
        // keycode 0xA9; "ab", escaped 0xA9, then a 5-byte copy at distance 3
        // (code: length 1 + MIN 4 = 5 -> code>>3 = 1, 1-byte offset -> 0x08).
        let payload = [b'a', b'b', 0xA9, 0xA9, 0xA9, 0x08, 0x02];
        let total = LZ_HEADER_LEN + payload.len();
        let mut src = Vec::new();
        src.extend_from_slice(&8u32.to_le_bytes());
        src.extend_from_slice(&(total as u32).to_le_bytes());
        src.push(0xA9);
        src.extend_from_slice(&payload);
        let out = lz_decode(&src).unwrap();
        assert_eq!(out, [b'a', b'b', 0xA9, b'a', b'b', 0xA9, b'a', b'b']);
    }

    #[test]
    fn lz_decode_rejects_bad_references_and_truncation() {
        let mut src = Vec::new();
        src.extend_from_slice(&8u32.to_le_bytes());
        src.extend_from_slice(&12u32.to_le_bytes());
        src.push(0xA9);
        src.extend_from_slice(&[0xA9, 0x08, 0x05]);
        assert!(matches!(
            lz_decode(&src),
            Err(WolfArchiveError::InvalidBackreference)
        ));
        assert!(lz_decode(&src[..5]).is_err());
    }

    /// Writes the MSB-first header of a Huffman stream for `weights`.
    fn huffman_header(orig: u64, weights: &[u16; HUFFMAN_LEAVES]) -> Vec<bool> {
        fn push(bits: &mut Vec<bool>, value: u64, n: u8) {
            for i in (0..n).rev() {
                bits.push((value >> i) & 1 == 1);
            }
        }
        let mut bits = Vec::new();
        push(&mut bits, 15, 6);
        push(&mut bits, orig, 16);
        push(&mut bits, 15, 6);
        push(&mut bits, 0, 16);
        let mut prev = 0u16;
        for &w in weights {
            let (minus, delta) = if w >= prev {
                (0, w - prev)
            } else {
                (1, prev - w)
            };
            push(&mut bits, 7, 3);
            push(&mut bits, minus, 1);
            push(&mut bits, u64::from(delta), 16);
            prev = w;
        }
        bits
    }

    #[test]
    fn huffman_decode_round_trips_a_message() {
        let mut weights = [0u16; HUFFMAN_LEAVES];
        for (symbol, weight) in [(b'a', 5u16), (b'b', 2), (b'c', 1), (0xFF, 9)] {
            weights[usize::from(symbol)] = weight;
        }
        let message = b"abacaffabc\xFF\xFF";
        let nodes = build_huffman_tree(&weights);

        let mut bits = huffman_header(message.len() as u64, &weights);
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        let mut bytes: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)))
            .collect();
        // Path of a leaf, root first.
        let path = |symbol: u8| {
            let mut path = Vec::new();
            let mut node = usize::from(symbol);
            while let Some(parent) = nodes[node].parent {
                path.push(usize::from(nodes[parent].child[1] == node));
                node = parent;
            }
            path.reverse();
            path
        };
        let mut payload_bits = Vec::new();
        for &symbol in message {
            payload_bits.extend(path(symbol));
        }
        for chunk in payload_bits.chunks(8) {
            bytes.push(
                chunk
                    .iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, &b)| acc | (b as u8) << i),
            );
        }
        assert_eq!(huffman_decode(&bytes).unwrap(), message);
        assert!(huffman_decode(&bytes[..bytes.len() - 2]).is_err());
    }

    #[test]
    fn open_rejects_bad_input() {
        assert!(matches!(
            WolfArchive::open(&[0; 10]),
            Err(WolfArchiveError::OutOfRange(_))
        ));
        // 64 zero bytes are no default-keyed archive: if its creator keyed it,
        // the player has to say how.
        assert!(matches!(
            WolfArchive::open(&[0; 64]),
            Err(WolfArchiveError::NeedsKey)
        ));
    }

    /// A v8 header: the magic, zeros, and `crypt_version` in the flags.
    fn v8_header(crypt_version: u32) -> [u8; 64] {
        let mut header = [0u8; 64];
        header[..4].copy_from_slice(&MAGIC);
        header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
        header
    }

    #[test]
    fn a_version_this_reader_does_not_know_is_unsupported_not_protected() {
        for version in [0x001, 0x0C8, 0x14A, 0x777] {
            let error = WolfArchive::open(&v8_header(version)).unwrap_err();
            assert!(
                matches!(error, WolfArchiveError::UnsupportedCryptVersion(v) if v == version),
                "{version:#X}: {error}"
            );
            assert_eq!(error.to_string(), "unsupported archive version");
        }
    }

    #[test]
    fn a_v8_archive_whose_table_does_not_decode_is_protected() {
        // Noise after a known version's header: the default scheme turns it
        // into no well-formed table.
        for version in [CRYPT_VERSION, CRYPT_VERSION_V35] {
            let mut data = v8_header(version).to_vec();
            data.extend((0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
            let error = WolfArchive::open(&data).unwrap_err();
            assert!(
                matches!(error, WolfArchiveError::Protected),
                "{version:#X}: {error}"
            );
            assert_eq!(
                error.to_string(),
                "This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support."
            );
            // A header cut short is a truncated file, not a protected one.
            assert!(matches!(
                WolfArchive::open(&v8_header(version)[..40]),
                Err(WolfArchiveError::OutOfRange(_))
            ));
        }
    }

    #[test]
    fn a_password_never_opens_a_v8_archive() {
        let mut data = v8_header(CRYPT_VERSION).to_vec();
        data.extend_from_slice(&[0x55; 512]);
        assert!(matches!(
            WolfArchive::open_with(&data, Some(b"secret")),
            Err(WolfArchiveError::Protected)
        ));
    }

    /// A decoded TOC built by hand: name table, then file records, then
    /// directories (the layout `WolfArchive::open` hands to the reader).
    #[derive(Default)]
    struct TocBuilder {
        names: Vec<u8>,
        files: Vec<u8>,
        dirs: Vec<u8>,
    }

    impl TocBuilder {
        fn name(&mut self, name: &str) -> u64 {
            let at = self.names.len() as u64;
            // No upper-case copy: `len_div_4` and `parity` are both zero.
            self.names.extend_from_slice(&[0; 4]);
            self.names.extend_from_slice(name.as_bytes());
            self.names.push(0);
            at
        }

        /// Appends a directory whose records are `records`
        /// (`(name, directory_target_or_data_address, is_dir, size)`) and
        /// returns its offset in the directory table.
        fn dir(&mut self, records: &[(&str, u64, bool, u64)]) -> u64 {
            let first = self.files.len() as u64;
            for &(name, address, is_dir, size) in records {
                let name_at = self.name(name);
                let attributes = if is_dir {
                    FILE_ATTRIBUTE_DIRECTORY
                } else {
                    0x20
                };
                for field in [
                    name_at,
                    attributes,
                    0,
                    0,
                    0,
                    address,
                    size,
                    u64::MAX,
                    u64::MAX,
                ] {
                    self.files.extend_from_slice(&field.to_le_bytes());
                }
            }
            let at = self.dirs.len() as u64;
            for field in [0, 0, records.len() as u64, first] {
                self.dirs.extend_from_slice(&u64::to_le_bytes(field));
            }
            at
        }

        fn build(&self) -> (Vec<u8>, usize, usize) {
            let mut head = self.names.clone();
            let file_table = head.len();
            head.extend_from_slice(&self.files);
            let dir_table = head.len();
            head.extend_from_slice(&self.dirs);
            (head, file_table, dir_table)
        }
    }

    #[test]
    fn directory_entries_recurse_into_child_directories() {
        // Each directory is 32 bytes in the table: root at 0, sub at 32, deep at 64.
        let mut toc = TocBuilder::default();
        let root = toc.dir(&[
            (".", 0, true, 0),
            ("..", 0, true, 0),
            ("a.txt", 100, false, 3),
            ("sub", 32, true, 0),
            ("z.txt", 200, false, 4),
        ]);
        let sub = toc.dir(&[("b.txt", 300, false, 5), ("deep", 64, true, 0)]);
        // `loop` points back at the root: the cycle must not repeat entries.
        let deep = toc.dir(&[("c.bin", 400, false, 6), ("loop", 0, true, 0)]);
        assert_eq!((root, sub, deep), (0, 32, 64));

        let (head, file_table, dir_table) = toc.build();
        let entries =
            read_directory_entries(&head, TocLayout::V8, file_table, dir_table, CODE_PAGE_UTF8)
                .unwrap();
        let listed: Vec<_> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.data_address, e.data_size))
            .collect();
        assert_eq!(
            listed,
            [
                ("a.txt", 100, 3),
                ("sub/b.txt", 300, 5),
                ("sub/deep/c.bin", 400, 6),
                ("z.txt", 200, 4),
            ]
        );
    }

    #[test]
    fn directory_entries_reject_a_directory_outside_the_table() {
        let mut toc = TocBuilder::default();
        toc.dir(&[("sub", 9_999, true, 0)]);
        let (head, file_table, dir_table) = toc.build();
        assert!(
            read_directory_entries(&head, TocLayout::V8, file_table, dir_table, CODE_PAGE_UTF8)
                .is_err()
        );
    }

    const DXA_V2_DERIVED_KEY: [u8; 12] = [
        0xB3, 0x9D, 0xA0, 0x84, 0xD7, 0x37, 0x53, 0x1F, 0xF1, 0x08, 0x18, 0x80,
    ];

    #[test]
    fn dxa_key_derives_the_v2_stream_key() {
        assert_eq!(
            derive_dxa_key(Some(&KEY_DXA_V2_DEFAULT)),
            DXA_V2_DERIVED_KEY
        );
    }

    /// The 9-byte v2.01 password repeats to fill the key before it is scrambled.
    const DXA_V201_DERIVED_KEY: [u8; 12] = [
        0xF0, 0x35, 0x6B, 0x1C, 0xFB, 0x9B, 0xED, 0x1D, 0x03, 0x70, 0xE3, 0x2D,
    ];

    #[test]
    fn dxa_key_derives_the_v201_stream_key() {
        assert_eq!(
            derive_dxa_key(Some(&KEY_DXA_V201_DEFAULT)),
            DXA_V201_DERIVED_KEY
        );
    }

    #[test]
    fn open_reads_v3_with_the_v201_default_password() {
        let bytes = build_v3(&DXA_V201_DERIVED_KEY);
        let archive = WolfArchive::open(&bytes).unwrap();
        assert_eq!(archive.names().count(), 2);
        assert_eq!(archive.read(&bytes, "name.txt").unwrap(), b"hello dxa");
        // The synthetic fixture builder agrees with the derived key.
        let fixture = crate::archive_fixture::stored_v3_archive_with_password(
            &[("a/b.txt", b"v201")],
            &KEY_DXA_V201_DEFAULT,
        );
        let archive = WolfArchive::open(&fixture).unwrap();
        assert_eq!(archive.read(&fixture, "a/b.txt").unwrap(), b"v201");
    }

    #[test]
    fn dxa_key_without_a_password_scrambles_the_0xaa_fill() {
        let key = derive_dxa_key(None);
        assert_eq!(key[0], !0xAA);
        assert_eq!(key[1], 0xAAu8.rotate_left(4));
        assert_eq!(key[2], 0xAA ^ 0x8A);
        assert_eq!(key[7], !0xAAu8.rotate_right(3));
        assert_eq!(key[10], 0xAAu8.rotate_left(4) ^ 0xD6);
        // An empty password is no password.
        assert_eq!(derive_dxa_key(Some(&[])), key);
    }

    #[test]
    fn dxa_key_repeats_a_short_password_and_ignores_bytes_past_twelve() {
        let long: Vec<u8> = (1..=20).collect();
        assert_eq!(
            derive_dxa_key(Some(&long)),
            derive_dxa_key(Some(&long[..12]))
        );
        assert_eq!(
            derive_dxa_key(Some(&[1, 2])),
            derive_dxa_key(Some(&[1, 2, 1, 2, 1, 2, 1, 2, 1, 2, 1, 2]))
        );
    }

    /// Builds a v3 archive of `Name.txt` (stored) and `Dir/Name.bin` (LZ
    /// stream of literals), XOR-ed with `key` over the whole file.
    fn build_v3(key: &[u8; 12]) -> Vec<u8> {
        fn name_record(out: &mut Vec<u8>, name: &str) -> u32 {
            let at = out.len() as u32;
            let upper = name.to_ascii_uppercase();
            let padded = upper.len().div_ceil(4) * 4 + 4;
            out.extend_from_slice(&((padded / 4 - 1) as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            let mut block = upper.into_bytes();
            block.resize(padded - 4, 0);
            out.extend_from_slice(&block);
            let mut block = name.as_bytes().to_vec();
            block.resize(block.len().div_ceil(4) * 4 + 4, 0);
            out.extend_from_slice(&block);
            at
        }
        fn file_record(
            out: &mut Vec<u8>,
            name: u32,
            attributes: u32,
            (address, size, press): (u32, u32, u32),
        ) {
            out.extend_from_slice(&name.to_le_bytes());
            out.extend_from_slice(&attributes.to_le_bytes());
            out.extend_from_slice(&[0u8; 24]);
            for v in [address, size, press] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        fn directory(out: &mut Vec<u8>, own: u32, parent: u32, count: u32, first: u32) {
            for v in [own, parent, count, first] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }

        let text = b"hello dxa";
        let literals = b"abcdef";
        let mut lz = Vec::new();
        lz.extend_from_slice(&(literals.len() as u32).to_le_bytes());
        lz.extend_from_slice(&((literals.len() + 9) as u32).to_le_bytes());
        lz.push(0xFF);
        lz.extend_from_slice(literals);
        let mut payload = text.to_vec();
        let lz_address = payload.len() as u32;
        payload.extend_from_slice(&lz);

        let mut names = Vec::new();
        name_record(&mut names, "");
        let n_text = name_record(&mut names, "Name.txt");
        let n_dir = name_record(&mut names, "Dir");
        let n_bin = name_record(&mut names, "Name.bin");
        let mut files = Vec::new();
        // Root directory: file 0 = Name.txt, file 1 = Dir; Dir: file 2 = Name.bin.
        file_record(&mut files, n_text, 0, (0, text.len() as u32, u32::MAX));
        file_record(&mut files, n_dir, 0x10, (16, 0, u32::MAX));
        file_record(
            &mut files,
            n_bin,
            0,
            (lz_address, literals.len() as u32, lz.len() as u32),
        );
        let mut dirs = Vec::new();
        directory(&mut dirs, 0, u32::MAX, 2, 0);
        directory(&mut dirs, 16, 0, 1, 2 * 44);

        let data_start = 24u32;
        let name_table = data_start + payload.len() as u32;
        let file_table = names.len() as u32;
        let dir_table = file_table + files.len() as u32;
        let head_size = dir_table + dirs.len() as u32;

        let mut out = b"DX\x03\x00".to_vec();
        for v in [head_size, data_start, name_table, file_table, dir_table] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&payload);
        out.extend_from_slice(&names);
        out.extend_from_slice(&files);
        out.extend_from_slice(&dirs);
        for (i, byte) in out.iter_mut().enumerate() {
            *byte ^= key[i % 12];
        }
        out
    }

    /// `open_v3` over a slice, whose first 24 bytes are the header.
    fn open_v3_bytes(data: &[u8], key: &[u8; 12]) -> Result<WolfArchive, WolfArchiveError> {
        let raw: [u8; HEADER_LEN_V3] = data
            .get(..HEADER_LEN_V3)
            .and_then(|h| h.try_into().ok())
            .ok_or(WolfArchiveError::OutOfRange("header"))?;
        WolfArchive::open_v3(&data, &raw, key)
    }

    #[test]
    fn v3_archive_round_trips_stored_and_lz_entries() {
        let bytes = build_v3(&DXA_V2_DERIVED_KEY);
        let archive = open_v3_bytes(&bytes, &DXA_V2_DERIVED_KEY).unwrap();
        let names: Vec<&str> = archive.names().collect();
        assert_eq!(names, ["Name.txt", "Dir/Name.bin"]);
        assert_eq!(archive.read(&bytes, "name.txt").unwrap(), b"hello dxa");
        assert_eq!(archive.read(&bytes, "Dir/Name.bin").unwrap(), b"abcdef");
    }

    #[test]
    fn open_reads_v3_with_the_default_password() {
        let bytes = build_v3(&DXA_V2_DERIVED_KEY);
        let archive = WolfArchive::open(&bytes).unwrap();
        assert_eq!(archive.names().count(), 2);
        // A key given for nothing changes nothing.
        let same = WolfArchive::open_with(&bytes, Some(b"unused")).unwrap();
        assert_eq!(same.names().count(), 2);
    }

    #[test]
    fn a_v3_archive_with_another_password_needs_the_key() {
        let password = b"creator key";
        let bytes = build_v3(&derive_dxa_key(Some(password)));
        assert!(matches!(
            WolfArchive::open(&bytes),
            Err(WolfArchiveError::NeedsKey)
        ));
        assert!(matches!(
            WolfArchive::open_with(&bytes, Some(b"another key")),
            Err(WolfArchiveError::WrongKey)
        ));
        let archive = WolfArchive::open_with(&bytes, Some(password)).unwrap();
        assert_eq!(archive.read(&bytes, "name.txt").unwrap(), b"hello dxa");
    }

    #[test]
    fn v3_open_rejects_a_wrong_key_and_truncation() {
        let bytes = build_v3(&DXA_V2_DERIVED_KEY);
        assert!(matches!(
            open_v3_bytes(&bytes, &[0; 12]),
            Err(WolfArchiveError::InvalidMagic(_))
        ));
        assert!(matches!(
            open_v3_bytes(&bytes[..40], &DXA_V2_DERIVED_KEY),
            Err(WolfArchiveError::OutOfRange(_))
        ));
        assert!(matches!(
            open_v3_bytes(&bytes[..10], &DXA_V2_DERIVED_KEY),
            Err(WolfArchiveError::OutOfRange(_))
        ));
    }

    #[test]
    fn v3_read_reports_a_missing_file() {
        let bytes = build_v3(&DXA_V2_DERIVED_KEY);
        let archive = WolfArchive::open(&bytes).unwrap();
        assert!(matches!(
            archive.read(&bytes, "nope"),
            Err(WolfArchiveError::FileNotFound(_))
        ));
    }

    #[test]
    fn wolf_crypt_v35_is_an_involution_and_reaches_any_position() {
        let mut key = [0u8; 768];
        for (i, k) in key.iter_mut().enumerate() {
            *k = (i * 31 + 7) as u8;
        }
        let plain: Vec<u8> = (0..140_000u32).map(|i| (i % 251) as u8).collect();
        let mut whole = plain.clone();
        wolf_crypt_v35(&key, &mut whole, 100);
        assert_ne!(whole, plain);

        // Any split, across a 256-byte and a 65,536-byte wrap, gives the whole.
        let mut split = plain.clone();
        let (a, b) = split.split_at_mut(65_000);
        wolf_crypt_v35(&key, a, 100);
        wolf_crypt_v35(&key, b, 100 + 65_000);
        assert_eq!(split, whole);

        // Position 0 is two counters at 0: byte `i` is `m[i] ^ m[256 + 0]`
        // while the second counter holds.
        let m = |i: usize| key[i % 256] ^ (7 * i) as u8;
        let mut head = [0u8; 4];
        wolf_crypt_v35(&key, &mut head, 0);
        assert_eq!(head, [0, 1, 2, 3].map(|i| m(i) ^ m(256)));

        wolf_crypt_v35(&key, &mut whole, 100);
        assert_eq!(whole, plain);
    }

    #[test]
    fn the_v35_keystream_reads_the_first_row_of_the_key_only() {
        let mut key = [0x5Au8; 768];
        let mut a = [0u8; 600];
        wolf_crypt_v35(&key, &mut a, 3);
        key[256..].fill(0xC3);
        let mut b = [0u8; 600];
        wolf_crypt_v35(&key, &mut b, 3);
        assert_eq!(a, b);
    }

    #[test]
    fn the_v35_aes_window_is_800_to_1299_bytes_or_the_whole_small_archive() {
        let pwd = [
            0x85, 0xA8, 0x19, 0xAB, 0xF6, 0x00, 0x52, 0x77, 0x6B, 0x5D, 0x4D, 0x99, 0x11, 0x86,
            0xBE,
        ];
        for file_len in [2_000usize, 65_536, 6_041_031, 1 << 31, usize::MAX] {
            let body = derive_body_size_0x15e(&pwd, file_len);
            assert!((800..=1299).contains(&body), "{file_len}: {body}");
            assert_eq!(body, derive_body_size_0x15e(&pwd, file_len));
        }
        // Below the window the archive past its header is covered whole.
        assert_eq!(derive_body_size_0x15e(&pwd, 64), 0);
        assert_eq!(derive_body_size_0x15e(&pwd, 700), 636);
        // A zero seed is replaced by 1 and does not stall the generator.
        let zero = [0u8; 15];
        assert!((800..=1299).contains(&derive_body_size_0x15e(&zero, 100_000)));
    }

    #[test]
    fn the_v35_header_addresses_come_back_through_the_15_call_schedule() {
        let reserve: [u8; 15] = [9, 8, 7, 200, 5, 4, 3, 2, 1, 250, 130, 10, 11, 12, 13];
        let addresses: [u64; 4] = [0x40, 0x0123_4567_89AB, 0x0000_0002_8000_1234, 0xFEDC];
        // The scramble, written from the schedule in one 64-bit step per group.
        let seed = 12 + u32::from(reserve[3]) + u32::from(reserve[9]) * u32::from(reserve[10]);
        let mut rng = MsvcrtRng::new(seed);
        let mut mask = [0u64; 4];
        for group in [0, 1] {
            for k in (0..4).rev() {
                mask[group] |= u64::from(rng.rand() & 0xFFFF) << (16 * k);
            }
        }
        let (a, b, c) = (
            u64::from(rng.rand()),
            u64::from(rng.rand()),
            u64::from(rng.rand()),
        );
        mask[2] = (a << 17) | (b << 31) | c;
        for k in (0..4).rev() {
            mask[3] |= u64::from(rng.rand() & 0xFFFF) << (16 * k);
        }
        let mut header = [0u8; HEADER_LEN];
        header[..4].copy_from_slice(&MAGIC);
        for (i, (address, mask)) in addresses.iter().zip(mask).enumerate() {
            let scrambled = address ^ mask;
            header[8 + 8 * i..16 + 8 * i].copy_from_slice(&scrambled.to_le_bytes());
        }
        header[49..64].copy_from_slice(&reserve);
        assert_eq!(crypt_addresses_0x15e(&header), addresses);
        // The 0x14B schedule is another one.
        assert_ne!(crypt_addresses(&header), addresses);
    }

    #[test]
    fn the_v35_key_tables_are_deterministic_and_depend_on_the_password() {
        let pwd = [3u8; 15];
        assert_eq!(
            init_wolf_crypt_v35(&pwd, true),
            init_wolf_crypt_v35(&pwd, true)
        );
        assert_ne!(
            init_wolf_crypt_v35(&pwd, true),
            init_wolf_crypt_v35(&pwd, false)
        );
        let mut other = pwd;
        other[2] = 4;
        assert_ne!(
            init_wolf_crypt_v35(&pwd, false),
            init_wolf_crypt_v35(&other, false)
        );
        // The earlier version's tables are another family.
        assert_ne!(
            init_wolf_crypt_v35(&pwd, false),
            init_wolf_crypt(&pwd, false, None)
        );
    }
}
