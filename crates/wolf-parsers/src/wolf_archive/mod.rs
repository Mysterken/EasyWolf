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
mod codec_tests;
#[cfg(feature = "default-framing")]
mod framing_defaults;
mod key_config;
mod key_config_text;
mod legacy;
use legacy::{KEY7_LEN, chacha_xor, file_key, key7_xor, make_7byte_key};

pub use key_config::{ArchiveKeyConfig, KeyConfigError, LegacySeedSet};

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

/// Derives the 12-byte stream key of a `DXArchive` v3 from its password.
///
/// The password (at most its first 12 bytes) is repeated to fill the key; no
/// or an empty password fills it with `0xAA`. Each byte is then scrambled
/// by a fixed per-position transform.
fn derive_dxa_key(password: Option<&[u8]>) -> [u8; DXA_KEY_LEN] {
    let mut k = [DXA_DEFAULT_KEY_BYTE; DXA_KEY_LEN];
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        let password = password.get(..DXA_KEY_LEN).unwrap_or(password);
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
    repeating_xor(key, data, start);
}

/// XORs a v6 payload with the repeating `key`. The stream starts at the
/// file's size modulo the key length, not at its place in the archive.
fn dxa_v6_payload_xor(key: &[u8; DXA_KEY_LEN], data: &mut [u8], data_size: u64) {
    repeating_xor(key, data, data_size);
}

/// XORs `data` with the repeating `key`, as if `data` began at stream
/// position `start`: the first byte meets key byte `start % key.len()`.
fn repeating_xor(key: &[u8], data: &mut [u8], start: u64) {
    let stream = key.iter().cycle().skip(phase(start, key.len()));
    for (byte, &k) in data.iter_mut().zip(stream) {
        *byte ^= k;
    }
}

/// Splits a stream position into the number of the `period`-byte block it
/// falls in and its offset inside that block. A zero `period` gives `(0, 0)`.
fn split_position(position: u64, period: usize) -> (u64, usize) {
    let period = to_u64(period);
    let block = position.checked_div(period).unwrap_or(0);
    let within = position
        .checked_rem(period)
        .and_then(|within| usize::try_from(within).ok())
        .unwrap_or(0);
    (block, within)
}

/// The offset of a stream position inside a repeating `period` (see
/// [`split_position`]).
fn phase(position: u64, period: usize) -> usize {
    split_position(position, period).1
}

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
    /// The standard framing does not open the archive, or the archive holds a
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

/// A 16-bit-seeded MSVCRT `rand()` generator.
#[derive(Debug, Clone, Copy)]
struct MsvcrtRng {
    state: u32,
}

impl MsvcrtRng {
    fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Returns the next 15-bit value.
    fn rand(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(0x0003_43FD)
            .wrapping_add(0x0026_9EC3);
        (self.state >> 16) & 0x7FFF
    }

    /// Returns the next value as the 16 bits the address scramble uses.
    fn rand16(&mut self) -> u16 {
        low_half(self.rand() & 0xFFFF)
    }

    /// Returns the next value reduced to a byte, as `rand() % 256` does.
    fn rand8(&mut self) -> u8 {
        low_byte(self.rand())
    }
}

/// The 15 reserve bytes at the end of a v8 header: the password the keys of
/// crypt versions `0x14B` and `0x15E` are made from.
fn header_reserve(header: &[u8; HEADER_LEN]) -> [u8; 15] {
    let mut reserve = [0u8; 15];
    reserve.copy_from_slice(&header[49..64]);
    reserve
}

/// Descrambles one four-word address group, last word first.
fn xor_reversed(group: &mut [u16; 4], rng: &mut MsvcrtRng) {
    for word in group.iter_mut().rev() {
        *word ^= rng.rand16();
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
    let reserve = header_reserve(header);
    // The original computes the seed in 32 bits; the sum is below 2^16.
    let seed = u32::from(reserve[0])
        .wrapping_add(u32::from(reserve[7]).wrapping_mul(u32::from(reserve[12])));
    let mut rng = MsvcrtRng::new(seed);
    let mut words = address_words(header);
    for group in words.as_chunks_mut::<4>().0 {
        xor_reversed(group, &mut rng);
    }
    join_addresses(&words)
}

/// Like [`crypt_addresses`] for crypt version `0x15E`: another seed, and 15
/// generator calls, as the file table address takes three, packed into two
/// 32-bit words.
fn crypt_addresses_0x15e(header: &[u8; HEADER_LEN]) -> [u64; 4] {
    let reserve = header_reserve(header);
    let seed = 12u32
        .wrapping_add(u32::from(reserve[3]))
        .wrapping_add(u32::from(reserve[9]).wrapping_mul(u32::from(reserve[10])));
    let mut rng = MsvcrtRng::new(seed);
    let mut words = address_words(header);
    let (groups, _) = words.as_chunks_mut::<4>();
    // Words 0..8 are descrambled like in `crypt_addresses`.
    for group in groups.iter_mut().take(2) {
        xor_reversed(group, &mut rng);
    }
    // Words 8..12 are the file table address: two 32-bit halves, scrambled
    // by values packed from three generator calls.
    if let Some([w8, w9, w10, w11]) = groups.get_mut(2) {
        let r0 = u64::from(rng.rand()) << 17;
        let r1 = u64::from(rng.rand()) << 31;
        let (r0_low, r0_high) = split_u64(r0);
        let (r1_low, r1_high) = split_u64(r1);
        let v0 = r0_low | r1_low | rng.rand();
        let v1 = r0_high | r1_high;
        let low = (u32::from(*w8) | (u32::from(*w9) << 16)) ^ v0;
        let high = (u32::from(*w10) | (u32::from(*w11) << 16)) ^ v1;
        *w8 = low_half(low);
        *w9 = low_half(low >> 16);
        *w10 = low_half(high);
        *w11 = low_half(high >> 16);
    }
    for group in groups.iter_mut().skip(3) {
        xor_reversed(group, &mut rng);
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
    // The round counter and the password byte it meets (the password repeats)
    // feed `s3`; at most 85 rounds, so the counter stays a byte.
    let (rounds, rotation) = if other {
        (pwd[8] / 4, 2)
    } else {
        (pwd[11] / 3, 3)
    };
    let mut s3 = 0u8;
    for (i, &p) in (0u8..).zip(pwd.iter().cycle()).take(usize::from(rounds)) {
        s3 = i ^ (s3 ^ p).rotate_right(rotation);
    }

    let seed = s0
        .wrapping_mul(s1)
        .wrapping_add(s2)
        .wrapping_add(u32::from(s3));
    let mut rng = MsvcrtRng::new(seed);
    let mut fac = [0u8; 3];
    let first = rng.rand8();
    if let Some(slot) = fac.get_mut(usize::from(s3) % 3) {
        *slot = first;
    }
    if v35 && !other {
        fac[1] = low_byte(rng.rand() % 0xFB);
    }

    // Three 256-byte substitution rows, filled in step.
    let mut rows = [[0u8; 256]; 3];
    let [row0, row1, row2] = &mut rows;
    for ((b0, b1), b2) in row0.iter_mut().zip(row1.iter_mut()).zip(row2.iter_mut()) {
        let [rn_low, rn_high] = rng.rand16().to_le_bytes();
        *b0 = fac[0] ^ rng.rand8();
        *b1 = fac[1] ^ rn_high;
        *b2 = fac[2] ^ rn_low;
    }
    let mut key = [0u8; 768];
    for (byte, &row_byte) in key.iter_mut().zip(rows.as_flattened()) {
        *byte = row_byte;
    }
    (key, s3)
}

/// Builds a 768-byte key table (three 256-byte substitution rows).
///
/// `other` selects the whole-file table, which is salted with `key_str`; the
/// normal table (`other == false`) keys the TOC and the file payloads.
fn init_wolf_crypt(pwd: &[u8; 15], other: bool, key_str: Option<&[u8]>) -> [u8; 768] {
    let (mut key, s3) = base_key(pwd, other, false);
    if other {
        // The key string up to its first NUL byte.
        let key_bytes = key_str
            .unwrap_or(&[])
            .split(|&b| b == 0)
            .next()
            .unwrap_or_default();
        let mut salt = [0u8; 128];
        fill_salt(&mut salt, key_bytes);
        salt_key_rows(&mut key, &salt, s3, 7);
    }
    key
}

/// Fills `salt` with `pattern` repeated, byte `n` of each repetition `n`
/// (counted from 0) added to the pattern byte. An empty pattern leaves the
/// salt zero.
fn fill_salt(salt: &mut [u8; 128], pattern: &[u8]) {
    if pattern.is_empty() {
        return;
    }
    // At most 128 repetitions, so the repetition number is a byte.
    for (n, chunk) in (0u8..).zip(salt.chunks_mut(pattern.len())) {
        for (s, &p) in chunk.iter_mut().zip(pattern) {
            *s = n.wrapping_add(p);
        }
    }
}

/// Like [`init_wolf_crypt`] for crypt version `0x15E`, whose whole-file table
/// is salted with a 3-byte framing salt and needs no key string.
fn init_wolf_crypt_v35(pwd: &[u8; 15], other: bool, framing_salt: &[u8; 3]) -> [u8; 768] {
    let (mut key, s3) = base_key(pwd, other, true);
    if other {
        let mut salt = [0u8; 128];
        fill_salt(&mut salt, framing_salt);
        salt_key_rows(&mut key, &salt, s3.wrapping_add(0x22), 16);
    }
    key
}

/// The salting pass of the `other` key table. `mod_factor` bounds the
/// substitution round picked for each byte: 7 rounds in crypt version
/// `0x14B`, 16 in `0x15E`, which has two more rounds to pick from.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`i` is below 3, `j` below 256 and every other operand a u8 or u16 widened, so no sum or product nears its type's maximum; `mod_factor` is the constant 7 or 16, never zero"
)]
fn salt_key_rows(key: &mut [u8; 768], salt: &[u8; 128], s3: u8, mod_factor: u16) {
    for (i, row) in (0u8..).zip(key.as_chunks_mut::<256>().0.iter_mut()) {
        let mut t = s3;
        // The salt repeats: byte `j` of the row meets `salt[j % 128]` and
        // `salt[(j + i) % 128]`.
        let salt_pairs = salt
            .iter()
            .cycle()
            .zip(salt.iter().cycle().skip(usize::from(i)));
        for (j, (k, (&cur_s, &cur_s2))) in (0u32..).zip(row.iter_mut().zip(salt_pairs)) {
            let cur_k = *k;
            let s_x_k = cur_s ^ cur_k;
            let round = low_byte(u32::from(
                (u16::from(cur_s2) | (u16::from(cur_s) << 8)) % mod_factor,
            ));
            let mut new_k = s_x_k;
            let mut skip = false;
            match round {
                1 if cur_s2.is_multiple_of(0xB) => new_k = cur_k,
                2 if cur_s.is_multiple_of(0x1D) => new_k = !s_x_k,
                3 if (u32::from(round) + j).is_multiple_of(0x25) => new_k = cur_s2 ^ s_x_k,
                4 if (u32::from(cur_s) + u32::from(cur_s2)).is_multiple_of(97) => {
                    new_k = cur_s.wrapping_add(s_x_k)
                }
                5 if (j * u32::from(round)).is_multiple_of(0x7B) => new_k = s_x_k ^ t,
                6 if cur_s == 0xFF && cur_s2 == 0 => {
                    new_k = 0;
                    skip = true;
                }
                7 if (u32::from(round) + j).is_multiple_of(0x33) => new_k ^= cur_s,
                8 if cur_s.is_multiple_of(0x1D) => new_k ^= cur_s,
                _ => {}
            }
            if (j + u32::from(i)) % (u32::from(cur_s % 5) + 1) == 0 {
                new_k ^= t;
            } else if skip {
                new_k = !s_x_k;
            }
            *k = new_k;
            t = t.wrapping_add(i);
        }
    }
}

/// XORs `data` with the 3-counter keystream of `key`, as if `data` began at
/// stream position `start`. Applying it twice restores the input.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "v1, v2 and v3 are counters kept below 256 (reduced by `phase` and wrapped to 0 at 256), so key[v1], key[v2 + 256] and key[v3 + 512] stay inside the 768-byte table and the increments cannot overflow"
)]
fn wolf_crypt(key: &[u8; 768], data: &mut [u8], start: u64) {
    let mut v1 = phase(start, 256);
    let mut v2 = phase(start / 256, 256);
    let mut v3 = phase(start / 0x1_0000, 256);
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
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "v1 and v2 are counters kept below 256 (reduced by `phase` and wrapped to 0 at 256), so modded_key[v1] and modded_key[v2 + 256] stay inside the 512-byte table and the increments cannot overflow"
)]
fn wolf_crypt_v35(key: &[u8; 768], data: &mut [u8], start: u64) {
    let mut modded_key = [0u8; 512];
    // The first key row twice, each byte XOR-ed with the low byte of 7 * i.
    let first_row = key.iter().take(256).cycle();
    for ((i, byte), &k) in (0u32..).zip(modded_key.iter_mut()).zip(first_row) {
        *byte = k ^ low_byte(7u32.wrapping_mul(i));
    }
    let mut v1 = phase(start, 256);
    let mut v2 = phase(start / 256, 256);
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

/// The S-box substitution of one byte.
#[allow(
    clippy::indexing_slicing,
    reason = "the index is a u8 widened to usize and SBOX has 256 entries"
)]
fn sbox(byte: u8) -> u8 {
    SBOX[usize::from(byte)]
}

/// AES-128 key expansion with WOLF RPG's altered word transformation.
///
/// The 176 bytes are 44 four-byte words; word `i` from the 5th on is word
/// `i - 4` XOR-ed with word `i - 1`, which is transformed first when `i` is a
/// multiple of 4.
fn aes_key_expansion(key: &[u8; 16]) -> [u8; 176] {
    let mut round_key = [0u8; 176];
    round_key[..16].copy_from_slice(key);
    // The last four words written, oldest first.
    let mut window = [[0u8; 4]; 4];
    for (word, bytes) in window.iter_mut().zip(key.as_chunks::<4>().0) {
        *word = *bytes;
    }
    for (i, out) in round_key
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .skip(4)
    {
        let [oldest, _, _, newest] = window;
        let mut tempa = newest;
        if i % 4 == 0 {
            tempa.rotate_left(1);
            // `i / 4` is at most 10, inside RCON's 11 entries.
            let rcon = RCON.get(i / 4).copied().unwrap_or_default();
            tempa[0] = sbox(tempa[0]) ^ rcon;
            tempa[1] = sbox(tempa[1]) >> 4;
            tempa[2] = !sbox(tempa[2]);
            tempa[3] = sbox(tempa[3]).rotate_right(7);
        }
        let mut word = oldest;
        for (byte, t) in word.iter_mut().zip(tempa) {
            *byte ^= t;
        }
        *out = word;
        let [_, second, third, fourth] = window;
        window = [second, third, fourth, word];
    }
    round_key
}

fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1B } else { 0 }
}

fn add_round_key(state: &mut [u8; 16], round_key: &[u8]) {
    for (s, k) in state.iter_mut().zip(round_key) {
        *s ^= k;
    }
}

fn sub_bytes(state: &mut [u8; 16]) {
    for s in state {
        *s = sbox(*s);
    }
}

/// Rotates row `r` of the column-major state left by `r` columns.
fn shift_rows(state: &mut [u8; 16]) {
    let [
        s0,
        s1,
        s2,
        s3,
        s4,
        s5,
        s6,
        s7,
        s8,
        s9,
        s10,
        s11,
        s12,
        s13,
        s14,
        s15,
    ] = *state;
    *state = [
        s0, s5, s10, s15, s4, s9, s14, s3, s8, s13, s2, s7, s12, s1, s6, s11,
    ];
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
    // Eleven 16-byte round keys: the initial one, nine full rounds, the last.
    let (keys, _) = round_keys.as_chunks::<16>();
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
        return;
    };
    add_round_key(block, first);
    for key in keys.iter().skip(1).take(9) {
        sub_bytes(block);
        shift_rows(block);
        mix_columns(block);
        add_round_key(block, key);
    }
    sub_bytes(block);
    shift_rows(block);
    add_round_key(block, last);
}

/// The AES-128-CTR layer: expanded key plus the initial counter block.
#[derive(Clone)]
struct AesCtr {
    round_keys: [u8; 176],
    iv: [u8; 16],
}

impl AesCtr {
    /// Derives key and IV from the header's 15 reserve bytes.
    #[allow(
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        reason = "`i` is the loop counter below 15, so `i`, `(i * 7) % 15` and `(i * 11) % 15` index the 15-byte password and 16-byte key and IV in range; the products stay below 256, so the `as u8` narrowing loses nothing"
    )]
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
    fn xcrypt(&self, data: &mut [u8], offset: u64) {
        let (first_block, mut skip) = split_position(offset, 16);
        let mut counter = u128::from_be_bytes(self.iv).wrapping_add(u128::from(first_block));
        let mut rest = data;
        while !rest.is_empty() {
            let mut keystream = counter.to_be_bytes();
            aes_encrypt_block(&self.round_keys, &mut keystream);
            // `skip` is below 16, so the rest of the block is never empty.
            let Some(mask) = keystream.get(skip..) else {
                break;
            };
            let (chunk, tail) = rest.split_at_mut(mask.len().min(rest.len()));
            for (byte, key) in chunk.iter_mut().zip(mask) {
                *byte ^= key;
            }
            rest = tail;
            skip = 0;
            counter = counter.wrapping_add(1);
        }
    }
}

/// Derives the key and counter of crypt version `0x15E` from the header's 15
/// reserve bytes, through index permutations.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::as_conversions,
    reason = "`i` is the loop counter below 15, so `i` and the indices reduced `% 15` stay inside the 15-byte password and 16-byte key and IV; every operand is a small value widened from a u8 or a counter below 15, so nothing overflows; the `as u8` casts narrow values reduced below 256 by a `%`, except the drift term, which the cipher truncates to its low byte; the other casts widen a counter below 15"
)]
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
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the seed is made of u8 values widened to u32 (at most 255 * 255 + 255) and a window is a remainder below 500 plus 800, so none of it can overflow a u32"
)]
fn derive_body_size_0x15e(pwd: &[u8; 15], file_len: usize) -> usize {
    let mut seed = u32::from(pwd[2]) * u32::from(pwd[4]) + u32::from(pwd[12]);
    if seed == 0 {
        seed = 1;
    }
    xorshift32(&mut seed);

    // A window length, 800 to 1299, from the next generator value.
    let window =
        |seed: &mut u32| usize::try_from(xorshift32(seed) % 500 + 800).unwrap_or(usize::MAX);
    if file_len >= window(&mut seed) {
        xorshift32(&mut seed);
    }

    let mut body_size = file_len.saturating_sub(HEADER_LEN);
    if body_size >= window(&mut seed) {
        body_size = window(&mut seed);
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
            // Bit `bit_idx` counted from the most significant end: rotating
            // it to the top and shifting it down.
            let bit = byte.rotate_left(u32::from(self.bit_idx)) >> 7;
            res = (res << 1) | u64::from(bit);
            self.bit_idx = self.bit_idx.wrapping_add(1) & 7;
            if self.bit_idx == 0 {
                self.byte_idx = self.byte_idx.saturating_add(1);
            }
        }
        Ok(res)
    }

    /// Reads an `n`-bit field into the integer type `T`; a value too wide
    /// for it is an error.
    fn read_field<T: TryFrom<u64>>(&mut self, n: u8) -> Result<T, WolfArchiveError> {
        T::try_from(self.read_bits(n)?)
            .map_err(|_| WolfArchiveError::InvalidHuffmanStream("field too wide"))
    }

    fn bytes_consumed(&self) -> usize {
        self.byte_idx.saturating_add(usize::from(self.bit_idx != 0))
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

    fn read_bit(&mut self) -> Result<bool, WolfArchiveError> {
        let byte = *self
            .data
            .get(self.byte_idx)
            .ok_or(WolfArchiveError::InvalidHuffmanStream("payload truncated"))?;
        let bit = byte.rotate_right(u32::from(self.bit_idx)) & 1 != 0;
        self.bit_idx = self.bit_idx.wrapping_add(1) & 7;
        if self.bit_idx == 0 {
            self.byte_idx = self.byte_idx.saturating_add(1);
        }
        Ok(bit)
    }

    /// The next [`HUFFMAN_TABLE_BITS`] bits, the first read in bit 0, without reading them;
    /// `None` when fewer than two bytes are left (the caller reads bit by bit there).
    fn peek_table_bits(&self) -> Option<u16> {
        let low = *self.data.get(self.byte_idx)?;
        let high = *self.data.get(self.byte_idx.checked_add(1)?)?;
        let window = u16::from_le_bytes([low, high]);
        Some(window.checked_shr(u32::from(self.bit_idx))? & HUFFMAN_TABLE_MASK)
    }

    /// Moves past `count` bits (at most [`HUFFMAN_TABLE_BITS`], all of them there).
    fn skip(&mut self, count: u8) {
        let bits = self.bit_idx.saturating_add(count);
        self.byte_idx = self.byte_idx.saturating_add(usize::from(bits >> 3));
        self.bit_idx = bits & 7;
    }
}

const HUFFMAN_LEAVES: usize = 256;
const HUFFMAN_NODES: usize = 511;
const HUFFMAN_ROOT: usize = HUFFMAN_NODES - 1;

/// The 511-node tree, one array per field (5,110 bytes): a weight sums at most 256 weights
/// below 2^16 (under 2^25), and a node index is below 511.
struct HuffmanTree {
    weight: [u32; HUFFMAN_NODES],
    /// [`NO_PARENT`] until the node is merged.
    parent: [u16; HUFFMAN_NODES],
    /// The children of a merged node (0 takes the first); `[0, 0]` for a leaf.
    child: [[u16; 2]; HUFFMAN_NODES],
}

/// A node not merged yet.
const NO_PARENT: u16 = u16::MAX;

/// Payload bits the first-level decode table reads at once.
const HUFFMAN_TABLE_BITS: u8 = 9;
const HUFFMAN_TABLE_MASK: u16 = (1 << HUFFMAN_TABLE_BITS) - 1;
const HUFFMAN_TABLE_LEN: usize = 1 << HUFFMAN_TABLE_BITS;

/// Builds the 511-node tree. Ties go to the lower node index.
fn build_huffman_tree(weights: &[u16; HUFFMAN_LEAVES]) -> HuffmanTree {
    let mut tree = HuffmanTree {
        weight: [0; HUFFMAN_NODES],
        parent: [NO_PARENT; HUFFMAN_NODES],
        child: [[0, 0]; HUFFMAN_NODES],
    };
    for (node, &weight) in tree.weight.iter_mut().zip(weights) {
        *node = u32::from(weight);
    }
    for (node_num, id) in (HUFFMAN_LEAVES..HUFFMAN_NODES).zip(256_u16..) {
        // The two lightest nodes still without a parent, as (index, weight).
        let mut min1: Option<(u16, u32)> = None;
        let mut min2: Option<(u16, u32)> = None;
        let free = tree
            .weight
            .iter()
            .zip(&tree.parent)
            .zip(0_u16..)
            .take(node_num)
            .filter(|&((_, &parent), _)| parent == NO_PARENT);
        for ((&weight, _), idx) in free {
            if min1.is_none_or(|(_, w)| w > weight) {
                min2 = min1;
                min1 = Some((idx, weight));
            } else if min2.is_none_or(|(_, w)| w > weight) {
                min2 = Some((idx, weight));
            }
        }
        // 256 leaves give 255 merges, each with at least two free nodes.
        let (Some((a, weight_a)), Some((b, weight_b))) = (min1, min2) else {
            break;
        };
        if let (Some(weight), Some(child)) =
            (tree.weight.get_mut(node_num), tree.child.get_mut(node_num))
        {
            // At most 256 weights below 2^16 sum to far less than 2^32.
            *weight = weight_a.saturating_add(weight_b);
            *child = [a, b];
        }
        for child in [a, b] {
            if let Some(parent) = tree.parent.get_mut(usize::from(child)) {
                *parent = id;
            }
        }
    }
    tree
}

/// What the first [`HUFFMAN_TABLE_BITS`] payload bits of a symbol lead to.
#[derive(Clone, Copy)]
struct TableEntry {
    /// The leaf (the byte) reached, or the inner node the walk goes on from.
    node: u16,
    /// The bits the walk took to get there.
    bits: u8,
}

/// The tree walk of every [`HUFFMAN_TABLE_BITS`]-bit pattern (the first bit read in bit 0):
/// the leaf it ends on and the bits that took, or the node it stands on after all of them.
fn huffman_table(tree: &HuffmanTree) -> Result<[TableEntry; HUFFMAN_TABLE_LEN], WolfArchiveError> {
    let mut table = [TableEntry { node: 0, bits: 0 }; HUFFMAN_TABLE_LEN];
    for (entry, pattern) in table.iter_mut().zip(0_u16..) {
        let mut node = u16::try_from(HUFFMAN_ROOT).unwrap_or(u16::MAX);
        let mut bits = 0;
        while bits < HUFFMAN_TABLE_BITS && usize::from(node) >= HUFFMAN_LEAVES {
            let [zero, one] = *tree.child.get(usize::from(node)).ok_or(HUFFMAN_TREE)?;
            let bit = pattern.checked_shr(u32::from(bits)).unwrap_or(0) & 1;
            node = if bit == 1 { one } else { zero };
            bits = bits.saturating_add(1);
        }
        *entry = TableEntry { node, bits };
    }
    Ok(table)
}

/// A tree walk that left the table.
const HUFFMAN_TREE: WolfArchiveError =
    WolfArchiveError::InvalidHuffmanStream("tree walk left the table");

/// Decodes one Huffman stream (MSB header with sizes and weights, then an
/// LSB-first payload).
fn huffman_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    let mut reader = MsbBitReader::new(src);
    // A 6-bit field plus one: 1 to 64 bits.
    let orig_bits = reader.read_field::<u8>(6)?.saturating_add(1);
    let orig_size = reader.read_bits(orig_bits)?;
    let press_bits = reader.read_field::<u8>(6)?.saturating_add(1);
    let _press_size = reader.read_bits(press_bits)?;

    let mut weights = [0u16; HUFFMAN_LEAVES];
    let mut previous = 0u16;
    for (i, weight) in weights.iter_mut().enumerate() {
        // A 3-bit field plus one, doubled: 2 to 16 bits.
        let bit_num = reader
            .read_field::<u8>(3)?
            .saturating_add(1)
            .saturating_mul(2);
        let minus = reader.read_bits(1)? == 1;
        let delta: u16 = reader.read_field(bit_num)?;
        *weight = match (i, minus) {
            (0, _) => delta,
            (_, true) => previous.wrapping_sub(delta),
            (_, false) => previous.wrapping_add(delta),
        };
        previous = *weight;
    }

    let payload = src
        .get(reader.bytes_consumed()..)
        .ok_or(WolfArchiveError::InvalidHuffmanStream("header truncated"))?;
    // Every symbol costs at least one bit, so this bounds the allocation.
    let orig_size = usize::try_from(orig_size)
        .ok()
        .filter(|&n| n / 8 <= payload.len())
        .ok_or(WolfArchiveError::InvalidHuffmanStream(
            "declared size exceeds the payload",
        ))?;

    let tree = build_huffman_tree(&weights);
    let table = huffman_table(&tree)?;
    let mut bits = LsbBitReader::new(payload);
    let mut out = Vec::new();
    reserve(&mut out, orig_size, "Huffman output")?;
    for _ in 0..orig_size {
        out.push(decode_symbol(&tree, &table, &mut bits)?);
    }
    Ok(out)
}

/// Walks the tree from the root to a leaf, one payload bit per step (0 takes
/// the first child, 1 the second); the leaf is the decoded byte. The first
/// [`HUFFMAN_TABLE_BITS`] steps are looked up at once in `table` while the payload has two
/// bytes left; the walk, and where a short payload fails, are the bit-by-bit walk's.
fn decode_symbol(
    tree: &HuffmanTree,
    table: &[TableEntry; HUFFMAN_TABLE_LEN],
    bits: &mut LsbBitReader,
) -> Result<u8, WolfArchiveError> {
    let mut node = match bits.peek_table_bits() {
        Some(pattern) => {
            let entry = table.get(usize::from(pattern)).ok_or(HUFFMAN_TREE)?;
            bits.skip(entry.bits);
            usize::from(entry.node)
        }
        None => HUFFMAN_ROOT,
    };
    while node >= HUFFMAN_LEAVES {
        let [zero, one] = *tree.child.get(node).ok_or(HUFFMAN_TREE)?;
        node = usize::from(if bits.read_bit()? { one } else { zero });
    }
    u8::try_from(node).map_err(|_| HUFFMAN_TREE)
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

/// A read position in an LZSS stream; every read past the end is an error.
struct LzCursor<'a> {
    src: &'a [u8],
    at: usize,
}

impl LzCursor<'_> {
    fn byte(&mut self) -> Result<u8, WolfArchiveError> {
        let byte = *self
            .src
            .get(self.at)
            .ok_or(WolfArchiveError::InvalidLzStream("truncated"))?;
        self.at = self.at.saturating_add(1);
        Ok(byte)
    }
}

/// Decodes a 9-byte-header LZSS stream (`dest_size`, `src_size`, key byte).
fn lz_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    const HEADER: WolfArchiveError = WolfArchiveError::InvalidLzStream("header truncated");
    let header = src.get(..LZ_HEADER_LEN).ok_or(HEADER)?;
    let dest_size = to_usize(u64::from(read_u32(header, 0).ok_or(HEADER)?), "LZ size")?;
    let src_size = to_usize(u64::from(read_u32(header, 4).ok_or(HEADER)?), "LZ size")?;
    let keycode = *header.get(8).ok_or(HEADER)?;
    let end = src_size.min(src.len());

    // A reference expands by at most ~8 KiB for 3 input bytes.
    let mut out = Vec::new();
    reserve(
        &mut out,
        dest_size.min(end.saturating_mul(4096)),
        "LZ output",
    )?;
    let mut input = LzCursor {
        src,
        at: LZ_HEADER_LEN,
    };
    while input.at < end {
        let byte = input.byte()?;
        if byte != keycode {
            out.push(byte);
            continue;
        }
        let mut code = input.byte()?;
        if code == keycode {
            out.push(keycode);
            continue;
        }
        if code > keycode {
            // `code` is above `keycode`, so it is at least 1.
            code = code.saturating_sub(1);
        }

        let mut length = usize::from(code >> 3);
        if code & 0x04 != 0 {
            length |= usize::from(input.byte()?) << 5;
        }
        let length = length.saturating_add(LZ_MIN_COMPRESS);

        let index_len = match code & 0x03 {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return Err(WolfArchiveError::InvalidLzStream("bad offset width")),
        };
        // The distance is 1 to 3 little-endian bytes, plus one.
        let mut distance_bytes = [0u8; 4];
        for slot in distance_bytes.iter_mut().take(index_len) {
            *slot = input.byte()?;
        }
        let distance = to_usize(u64::from(u32::from_le_bytes(distance_bytes)), "LZ distance")?
            .saturating_add(1);

        let from = out
            .len()
            .checked_sub(distance)
            .ok_or(WolfArchiveError::InvalidBackreference)?;
        if out.len().saturating_add(length) > dest_size {
            return Err(WolfArchiveError::InvalidLzStream(
                "output exceeds dest size",
            ));
        }
        // The copy may overlap what it writes: each byte is read once it
        // exists, `distance` bytes behind the end. It goes in runs of at most
        // `distance` bytes, each already written when its run starts.
        let mut at = from;
        let mut left = length;
        while left > 0 {
            let run = left.min(distance);
            let to = at.saturating_add(run);
            if to > out.len() {
                return Err(WolfArchiveError::InvalidBackreference);
            }
            out.extend_from_within(at..to);
            at = to;
            left = left.saturating_sub(run);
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
            Generation::V331 => AES_PAYLOAD_LEN,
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
    /// Parses the header and the Table of Contents of `data`, which only the
    /// standard runtime framing opens.
    ///
    /// A v8 archive is recognised by its plain magic. Anything else is tried
    /// as a v3 or v6 archive with each standard runtime password. The
    /// candidates are those of [`ArchiveKeyConfig::platform_default`].
    ///
    /// # Errors
    ///
    /// [`WolfArchiveError::Protected`] when a v8 archive's table does not
    /// decode with its version's standard framing, or when the archive holds
    /// a protected `.wolfx` entry that is not a wrapped font;
    /// [`WolfArchiveError::UnsupportedCryptVersion`] for a version this
    /// reader does not know; [`WolfArchiveError::NeedsKey`] when no standard
    /// password opens a v3 or v6 archive; another error when the bytes are not
    /// an archive or are cut short.
    pub fn open(data: &[u8]) -> Result<Self, WolfArchiveError> {
        Self::open_with(data, None)
    }

    /// Like [`WolfArchive::open`], and a v3 or v6 archive that no standard
    /// password opens is tried with `password`, the archive password its
    /// creator chose. A v8 archive is not opened with a password: its framing
    /// is the editor's own or it is protected.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open`], and [`WolfArchiveError::WrongKey`] when
    /// `password` does not open the v3 or v6 archive either.
    pub fn open_with(data: &[u8], password: Option<&[u8]>) -> Result<Self, WolfArchiveError> {
        Self::open_source(&data, password)
    }

    /// Like [`WolfArchive::open_with`], with the framing candidates of `keys`
    /// instead of the platform default's.
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_with`].
    pub fn open_with_config(
        data: &[u8],
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        Self::open_source_with_config(&data, password, keys)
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
        Self::open_source_with_config(src, password, &ArchiveKeyConfig::platform_default())
    }

    /// Like [`WolfArchive::open_source`], with the framing candidates of
    /// `keys` instead of the platform default's. Every candidate of the
    /// archive's version is tried in order and the first that opens the
    /// archive is kept. With [`ArchiveKeyConfig::empty`] no standard
    /// framing is known: a v8 archive that is framed with a key is
    /// [`WolfArchiveError::Protected`], a v3 or v6 archive is
    /// [`WolfArchiveError::NeedsKey`] (or [`WolfArchiveError::WrongKey`] with
    /// a `password` that does not open it).
    ///
    /// # Errors
    ///
    /// As [`WolfArchive::open_source`].
    pub fn open_source_with_config(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let archive = Self::open_framed(src, password, keys)?;
        archive.refuse_protected_entries()?;
        Ok(archive)
    }

    /// The archive of `src`, whatever it holds.
    fn open_framed(
        src: &dyn ByteSource,
        password: Option<&[u8]>,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        // The first 24 bytes are a whole v3 header; a v8 header goes on to 64.
        let len = src.len();
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let first = usize::try_from(len).map_or(HEADER_LEN_V3, |len| len.min(HEADER_LEN_V3));
        let mut head = [0u8; HEADER_LEN];
        let (v3_part, v8_rest) = head
            .split_first_chunk_mut::<HEADER_LEN_V3>()
            .ok_or(HEADER)?;
        let read = v3_part.get_mut(..first).ok_or(HEADER)?;
        src.read_at(0, read)?;
        if read.starts_with(&MAGIC) {
            if len < to_u64(HEADER_LEN) {
                return Err(HEADER);
            }
            src.read_at(to_u64(HEADER_LEN_V3), v8_rest)?;
            return Self::open_v8(src, &head, keys);
        }
        let raw: [u8; HEADER_LEN_V3] = (&*read).try_into().map_err(|_| HEADER)?;
        let candidates = keys
            .v3_v6_candidates
            .iter()
            .map(|candidate| Some(candidate.as_slice()));
        for candidate in candidates {
            match Self::open_dxa(src, &raw, &derive_dxa_key(candidate)) {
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

    /// The Pro protection of single files: a `.wolfx` entry that is not a
    /// wrapped font refuses the whole archive.
    fn refuse_protected_entries(&self) -> Result<(), WolfArchiveError> {
        if self.names().any(is_protected_entry_name) {
            Err(WolfArchiveError::Protected)
        } else {
            Ok(())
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

    fn open_v8(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let flags = u32::from_le_bytes([header[44], header[45], header[46], header[47]]);
        let crypt_version = flags >> 16;
        match crypt_version {
            0..CRYPT_VERSION => Self::open_v8_legacy(src, header, crypt_version, keys),
            CRYPT_VERSION => Self::open_v8_331(src, header, keys),
            CRYPT_VERSION_V35 => Self::open_v8_350(src, header, keys),
            other => Err(WolfArchiveError::UnsupportedCryptVersion(other)),
        }
    }

    /// Parses a v8 archive of crypt version `0x14B`, with the first of the
    /// 53-byte framing blocks of `keys` that opens its table.
    fn open_v8_331(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let pwd = header_reserve(header);
        let addresses = crypt_addresses(header);
        let huffman_encode_kb = header[48];
        first_that_opens(&keys.v8_331_keys, |block| {
            let v8 = V8Keys::v331(&pwd, huffman_encode_kb, block);
            Self::open_v8_table(src, header, addresses, v8)
        })
    }

    /// Parses a v8 archive of crypt version `0x15E`, with the first of the
    /// 3-byte framing salts of `keys` that opens its table.
    fn open_v8_350(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let pwd = header_reserve(header);
        let addresses = crypt_addresses_0x15e(header);
        let huffman_encode_kb = header[48];
        first_that_opens(&keys.v8_350_salts, |salt| {
            let v8 = V8Keys::v350(&pwd, huffman_encode_kb, salt);
            Self::open_v8_table(src, header, addresses, v8)
        })
    }

    /// Reads the table of a v8 archive of crypt version `0x14B` or `0x15E`
    /// with `v8`.
    ///
    /// The table is checked: it has to decode to exactly the size the header
    /// names, and to a well-formed directory tree. An archive the framing does
    /// not open in that way is framed with something else, which shows as
    /// [`WolfArchiveError::Protected`]. A source that fails is not that.
    fn open_v8_table(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        addresses: [u64; 4],
        v8: V8Keys,
    ) -> Result<Self, WolfArchiveError> {
        let head_size = to_usize(
            u64::from(u32::from_le_bytes([
                header[4], header[5], header[6], header[7],
            ])),
            "table of contents",
        )?;
        let char_code = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
        let [data_start, name_table_at, file_table_at, dir_table_at] = addresses;
        let entries = Self::read_v8_table(
            src,
            &v8,
            [name_table_at, file_table_at, dir_table_at],
            head_size,
            char_code,
        )
        .map_err(protected_unless_io)?;
        Ok(Self {
            entries,
            data_start,
            cipher: Cipher::V8(Box::new(v8)),
        })
    }

    /// Parses a v8 archive of a version before `0x14B`: its addresses are
    /// stored as they are, and the only framing is a repeating 7-byte key or
    /// a `ChaCha20` stream, or none when the header says so. The first
    /// candidate of `keys` that opens the table is kept.
    fn open_v8_legacy(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        crypt_version: u32,
        keys: &ArchiveKeyConfig,
    ) -> Result<Self, WolfArchiveError> {
        let candidates = legacy_candidates(crypt_version, &keys.v8_legacy_seeds)?;
        let flags = read_u32(header, 44).ok_or(WolfArchiveError::OutOfRange("header"))?;
        if flags & DXA_FLAG_NO_KEY != 0 {
            return Self::open_v8_legacy_with(src, header, None);
        }
        first_that_opens(&candidates, |&scheme| {
            Self::open_v8_legacy_with(src, header, Some(scheme))
        })
    }

    /// Reads the table of an older v8 archive with `scheme`, `None` when the
    /// archive is not framed with a key.
    fn open_v8_legacy_with(
        src: &dyn ByteSource,
        header: &[u8; HEADER_LEN],
        scheme: Option<LegacyScheme<'_>>,
    ) -> Result<Self, WolfArchiveError> {
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let huffman_encode_kb = header[48];
        let data_start = read_u64(header, 8).ok_or(HEADER)?;
        let table = LegacyTable::from_header(header, scheme)?;
        // A table that does not decode to the size the header names, in a
        // well-formed tree, is not this scheme's.
        let entries = table.read(src).map_err(protected_unless_io)?;
        let cipher = match scheme {
            Some(LegacyScheme::ChaCha20 { key, nonce }) => Cipher::ChaCha20 {
                huffman_encode_kb,
                key,
                nonce,
            },
            framed => Cipher::V8Legacy {
                framed: framed.is_some(),
                huffman_encode_kb,
            },
        };
        Ok(Self {
            entries,
            data_start,
            cipher,
        })
    }

    /// The file table of a v8 archive, decoded with the framing `keys`.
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
                expected: to_u64(head_size),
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

/// How an older v8 version keys its table and files.
#[derive(Clone, Copy)]
enum LegacyScheme<'a> {
    /// A 7-byte key from the master seed, and one per file.
    Seed(&'a [u8]),
    /// One `ChaCha20` stream of a key and a nonce.
    ChaCha20 { key: [u8; 32], nonce: [u8; 12] },
}

/// The candidate schemes of crypt version `crypt_version` among `seeds`.
fn legacy_candidates(
    crypt_version: u32,
    seeds: &LegacySeedSet,
) -> Result<Vec<LegacyScheme<'_>>, WolfArchiveError> {
    fn from_seeds(list: &[Vec<u8>]) -> Vec<LegacyScheme<'_>> {
        list.iter().map(|seed| LegacyScheme::Seed(seed)).collect()
    }
    Ok(match crypt_version {
        CRYPT_VERSION_V2 => from_seeds(&seeds.v2),
        CRYPT_VERSION_V300 => from_seeds(&seeds.v300),
        CRYPT_VERSION_V314 => from_seeds(&seeds.v314),
        CRYPT_VERSION_CHACHA => seeds
            .chacha
            .iter()
            .map(|&(key, nonce)| LegacyScheme::ChaCha20 { key, nonce })
            .collect(),
        other => return Err(WolfArchiveError::UnsupportedCryptVersion(other)),
    })
}

/// The first candidate `open` opens an archive with. A candidate that does
/// not open it shows as [`WolfArchiveError::Protected`] and the next is tried;
/// any other error ends the search, and no candidate at all is
/// [`WolfArchiveError::Protected`] too.
fn first_that_opens<T>(
    candidates: &[T],
    mut open: impl FnMut(&T) -> Result<WolfArchive, WolfArchiveError>,
) -> Result<WolfArchive, WolfArchiveError> {
    for candidate in candidates {
        match open(candidate) {
            Err(WolfArchiveError::Protected) => {}
            opened => return opened,
        }
    }
    Err(WolfArchiveError::Protected)
}

/// A table that did not decode is the framing's doing ([`Protected`]); a
/// source that failed is not.
///
/// [`Protected`]: WolfArchiveError::Protected
fn protected_unless_io(error: WolfArchiveError) -> WolfArchiveError {
    match error {
        io @ WolfArchiveError::Io(_) => io,
        _ => WolfArchiveError::Protected,
    }
}

/// Whether the payload `bytes` of the entry `name` opens with the `WOLFX`
/// magic of a protected file, and the entry is not a font (a font is the
/// player's to leave unread).
fn is_protected_payload(name: &str, bytes: &[u8]) -> bool {
    protection::is_wolfx("", bytes) && !protection::is_font_file_name(name)
}

/// Whether the entry `name` is a protected `.wolfx` file that is not a
/// wrapped font.
fn is_protected_entry_name(name: &str) -> bool {
    protection::is_wolfx(name, &[]) && !protection::is_wolfx_font_name(name)
}

/// Where the table of contents of an older v8 archive is and how it is kept.
struct LegacyTable<'a> {
    /// `None` when the archive is not framed with a key.
    scheme: Option<LegacyScheme<'a>>,
    /// Huffman and LZSS compressed (the flag for a plain one is not set).
    compressed: bool,
    head_size: u64,
    name_table_at: u64,
    file_table_at: u64,
    dir_table_at: u64,
    char_code: u32,
}

impl<'a> LegacyTable<'a> {
    /// The table the older v8 `header` names.
    fn from_header(
        header: &[u8; HEADER_LEN],
        scheme: Option<LegacyScheme<'a>>,
    ) -> Result<Self, WolfArchiveError> {
        const HEADER: WolfArchiveError = WolfArchiveError::OutOfRange("header");
        let flags = read_u32(header, 44).ok_or(HEADER)?;
        Ok(Self {
            scheme,
            compressed: flags & DXA_FLAG_NO_HEAD_PRESS == 0,
            head_size: u64::from(read_u32(header, 4).ok_or(HEADER)?),
            name_table_at: read_u64(header, 16).ok_or(HEADER)?,
            file_table_at: read_u64(header, 24).ok_or(HEADER)?,
            dir_table_at: read_u64(header, 32).ok_or(HEADER)?,
            char_code: read_u32(header, 40).ok_or(HEADER)?,
        })
    }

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
            Some(LegacyScheme::ChaCha20 { key, nonce }) => chacha_xor(&key, &nonce, &mut toc, 0),
            None => {}
        }
        let head = if self.compressed {
            let lz_stream = huffman_decode(&toc)?;
            drop(toc);
            lz_decode(&lz_stream)?
        } else {
            toc
        };
        if to_u64(head.len()) != self.head_size {
            return Err(WolfArchiveError::SizeMismatch {
                name: "table of contents".to_owned(),
                expected: self.head_size,
                actual: head.len(),
            });
        }
        let seed = match self.scheme {
            Some(LegacyScheme::Seed(seed)) => Some(seed),
            Some(LegacyScheme::ChaCha20 { .. }) | None => None,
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
fn upper_name(head: &[u8], at: usize) -> Result<&[u8], WolfArchiveError> {
    const TOC: WolfArchiveError = WolfArchiveError::OutOfRange("name table");
    let start = at.checked_add(4).ok_or(TOC)?;
    let tail = head.get(start..).ok_or(TOC)?;
    nul_terminated(tail).ok_or(TOC)
}

/// The bytes before the first NUL of `bytes`; `None` without a NUL.
fn nul_terminated(bytes: &[u8]) -> Option<&[u8]> {
    let len = bytes.iter().position(|&b| b == 0)?;
    bytes.get(..len)
}

/// The part of `buf`, which holds archive bytes from file offset `offset` on,
/// that covers the file positions `from..to`; `None` when they are not
/// inside it.
fn region_mut(buf: &mut [u8], offset: u64, from: u64, to: u64) -> Option<&mut [u8]> {
    let start = usize::try_from(from.checked_sub(offset)?).ok()?;
    let end = usize::try_from(to.checked_sub(offset)?).ok()?;
    buf.get_mut(start..end)
}

/// Reads the original-case name that follows the upper-case copy in the name
/// table. The `parity` checksum is informational and not validated.
fn read_name(head: &[u8], at: usize, char_code: u32) -> Result<String, WolfArchiveError> {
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
