//! Game.exe's native `.sav` container.
//!
//! A WOLF v2.x save is a 20-byte header followed by the payload, which three
//! `srand` / `rand` keystream passes (strides 1, 2 and 5, seeded by header
//! bytes 0, 3 and 9) obfuscate. Header byte 2 holds the sum of
//! the plaintext payload modulo 256, and the plaintext starts with the
//! record delimiter `0x19`, a length-prefixed title, and a version magic.
//! v3.x containers (flag `0x55`) hold an LZ4 block behind two sizes.
//! Everything after the header is masked by a 128-byte `MT19937` table seeded
//! from header bytes 0, 1 and 5, two 20-byte spans are swapped, and a 16-bit
//! checksum over the uncompressed payload replaces the byte sum.

use thiserror::Error;

use crate::bounded::u32_to_usize;
use crate::legacy_cipher::decrypt_dat_payload;
use crate::text::decode_shift_jis;

/// Bytes before the payload of every native save.
pub const NATIVE_HEADER_LEN: usize = 20;

/// First byte of the decrypted payload.
pub const RECORD_DELIMITER: u8 = 0x19;

/// Header byte 6 of a v3 container.
const V3_FLAG: u8 = 0x55;

/// Header byte 8 of the v3.311 container: the payload itself, not compressed,
/// under the MT19937 XOR, with the 16-bit checksum of [`V3_LZ4_MODE`].
const V3_PLAIN_MODE: u8 = 0x01;

/// Header byte 8 of the earlier v3.3x container: same LZ4 + MT19937 XOR payload
/// and 16-bit checksum as [`V3_LZ4_MODE`], without the 20-byte span swap.
const V3_LZ4_MODE_NO_SWAP: u8 = 0x02;

/// Header byte 8 of the v3 container whose payload is one LZ4 block (with span swap).
const V3_LZ4_MODE: u8 = 0x03;

/// How a v3 container under the MT19937 mask is framed: header byte 8. Each
/// build writes one mode and reads only some of them
/// (`universal_native_save_system.md` §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3Mode {
    /// Mode 1, v3.311's: the payload as it is, not compressed; no span swap.
    V3311,
    /// Mode 2, written by v3.331 to v3.396: an LZ4 block; no span swap.
    Unswapped,
    /// Mode 3, written by v3.5 and later: an LZ4 block with the span swap.
    Swapped,
}

impl V3Mode {
    /// The header byte of the mode.
    pub fn byte(self) -> u8 {
        match self {
            Self::V3311 => V3_PLAIN_MODE,
            Self::Unswapped => V3_LZ4_MODE_NO_SWAP,
            Self::Swapped => V3_LZ4_MODE,
        }
    }

    /// The mode header byte `byte` names; `None` for any other container.
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            V3_PLAIN_MODE => Some(Self::V3311),
            V3_LZ4_MODE_NO_SWAP => Some(Self::Unswapped),
            V3_LZ4_MODE => Some(Self::Swapped),
            _ => None,
        }
    }
}

/// The most an LZ4 block can expand, per compressed byte.
const LZ4_MAX_EXPANSION: usize = 255;

/// Length of each span the v3 block permutation swaps.
const V3_SWAP_LEN: usize = 20;

/// Bytes the v3 keystream table repeats over.
const V3_TABLE_LEN: usize = 128;

/// The two sizes in front of the v3 LZ4 block.
const V3_SIZES_LEN: usize = 8;

/// The MSVC CRT `rand` generator (`srand(seed)` then `rand()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsvcLcg {
    state: u32,
}

impl MsvcLcg {
    /// Creates a generator seeded like `srand(seed)`.
    pub fn new(seed: u8) -> Self {
        Self {
            state: u32::from(seed),
        }
    }

    /// The next value, `0..=0x7FFF`.
    pub fn rand(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(0x0003_43fd)
            .wrapping_add(0x0026_9ec3);
        (self.state >> 16) & 0x7fff
    }

    /// The next keystream byte, `(rand() & 0xFF000) >> 12`.
    pub fn mask(&mut self) -> u8 {
        #[allow(
            clippy::as_conversions,
            reason = "the value is masked to 0xFF000 and shifted right by 12 just above, so it is at most 0xFF"
        )]
        let byte = ((self.rand() & 0x000f_f000) >> 12) as u8;
        byte
    }
}

/// The 32-bit Mersenne Twister (MT19937) behind the v3 keystream.
#[derive(Debug, Clone)]
pub struct Mt19937 {
    state: [u32; Self::N],
    index: usize,
}

impl Mt19937 {
    const N: usize = 624;
    const M: usize = 397;

    /// Creates a generator whose state is initialised from `seed`.
    pub fn new(seed: u32) -> Self {
        let mut state = [seed; Self::N];
        let mut prev = seed;
        for (slot, n) in state.iter_mut().skip(1).zip(1u32..) {
            prev = 1_812_433_253u32
                .wrapping_mul(prev ^ (prev >> 30))
                .wrapping_add(n);
            *slot = prev;
        }
        Self {
            state,
            index: Self::N,
        }
    }

    #[allow(
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "`state` is `[u32; N]`: `i` runs over `0..N` and the two other indexes are reduced `% N`; `i + 1` and `i + M` stay far below `usize::MAX`"
    )]
    fn twist(&mut self) {
        for i in 0..Self::N {
            let y = (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % Self::N] & 0x7fff_ffff);
            let mut next = self.state[(i + Self::M) % Self::N] ^ (y >> 1);
            if y & 1 != 0 {
                next ^= 0x9908_b0df;
            }
            self.state[i] = next;
        }
        self.index = 0;
    }

    /// Returns the next 32-bit output word.
    #[allow(
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "`index` is below `N` after the refresh above (which resets it to 0) and grows by one per call, so the read is in range and the increment cannot overflow"
    )]
    pub fn next_u32(&mut self) -> u32 {
        if self.index >= Self::N {
            self.twist();
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }
}

/// The 128-byte table the v3 keystream XOR repeats, from header bytes
/// 0, 1 and 5.
fn v3_table(keys: [u8; 3]) -> [u8; V3_TABLE_LEN] {
    let seed = u32::from(keys[0]) << 16 | u32::from(keys[1]) << 8 | u32::from(keys[2]);
    let seed = seed ^ (seed << 13);
    let seed = seed ^ (seed >> 17);
    let seed = seed ^ (seed << 5);
    let mut mt = Mt19937::new(seed);
    #[allow(
        clippy::as_conversions,
        reason = "the word is masked with 0xff just before the cast"
    )]
    std::array::from_fn(|_| (mt.next_u32() & 0xff) as u8)
}

/// XORs `data[20..]` with the keystream table, indexed by file offset.
fn v3_xor(data: &mut [u8], keys: [u8; 3]) {
    let table = v3_table(keys);
    // The table repeats by file offset, and the first masked byte is at offset 20.
    let masks = table.iter().cycle().skip(NATIVE_HEADER_LEN);
    for (byte, &mask) in data.iter_mut().skip(NATIVE_HEADER_LEN).zip(masks) {
        *byte ^= mask;
    }
}

/// Swaps the two 20-byte spans header bytes 11 and 14 select.
/// It is its own inverse. A file too short to hold both spans is left as is.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`b11` and `b14` are single bytes, so `first` is at most 49 and `second` at most 119: no `usize` overflow"
)]
fn v3_swap(data: &mut [u8]) {
    let (Some(&b11), Some(&b14)) = (data.get(11), data.get(14)) else {
        return;
    };
    let first = usize::from(b11) % 30 + NATIVE_HEADER_LEN;
    let second = usize::from(b14) % 40 + 80;
    let Some((head, tail)) = data.split_at_mut_checked(second) else {
        return;
    };
    // `first + 20 <= 69 < second`, so the first span is always inside `head`;
    // a file too short for the second span fails the `tail` lookup.
    if let (Some(a), Some(b)) = (
        head.get_mut(first..first + V3_SWAP_LEN),
        tail.get_mut(..V3_SWAP_LEN),
    ) {
        a.swap_with_slice(b);
    }
}

/// Why a native save container could not be opened.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SaveCipherError {
    /// The input is shorter than the 20-byte header.
    #[error("native save is {len} bytes, shorter than its {NATIVE_HEADER_LEN}-byte header")]
    TooShort {
        /// Length of the input in bytes.
        len: usize,
    },
    /// The header flag and mode name no known container.
    #[error("not a supported save container (flag {flag:#04x}, mode {mode:#04x})")]
    UnsupportedFormat {
        /// Header byte 6, the container flag.
        flag: u8,
        /// Header byte 8, the container mode.
        mode: u8,
    },
    /// The v2 payload byte sum does not match the header.
    #[error("payload checksum {actual:#04x} does not match the header's {expected:#04x}")]
    InvalidChecksum {
        /// Byte sum stored in header byte 2.
        expected: u8,
        /// Byte sum of the decrypted payload.
        actual: u8,
    },
    /// The v3 payload checksum does not match the header.
    #[error("payload checksum {actual:#06x} does not match the header's {expected:#06x}")]
    InvalidV3Checksum {
        /// Checksum stored in the header.
        expected: u16,
        /// Checksum computed over the uncompressed payload.
        actual: u16,
    },
    /// The LZ4 block did not expand to the size the container states.
    #[error("the compressed payload does not expand to its stated size")]
    Decompression,
    /// The decrypted payload does not start with the `0x19` record delimiter.
    #[error("payload starts with {found:02x?} instead of the delimiter 0x19")]
    InvalidDelimiter {
        /// The first payload byte, or `None` for an empty payload.
        found: Option<u8>,
    },
    /// Bytes follow the compressed block that the stated sizes do not account for.
    #[error("the compressed block is followed by {extra} unaccounted bytes")]
    TrailingData {
        /// Number of bytes after the compressed block.
        extra: usize,
    },
    /// The header record ends before its fields do.
    #[error("header record is cut short")]
    Truncated,
}

/// The v2 / v3 container operations.
pub struct NativeSaveCipher;

impl NativeSaveCipher {
    /// The plaintext payload of the v2 save `data`: the header's three keys
    /// (bytes 0, 3, 9) decrypt `data[20..]`, whose byte sum must equal
    /// header byte 2 and whose first byte must be the delimiter `0x19`.
    pub fn decrypt_v2(data: &[u8]) -> Result<Vec<u8>, SaveCipherError> {
        let payload = Self::decrypt_v2_payload(data)?;
        match payload.first() {
            Some(&RECORD_DELIMITER) => Ok(payload),
            found => Err(SaveCipherError::InvalidDelimiter {
                found: found.copied(),
            }),
        }
    }

    /// [`Self::decrypt_v2`] without the delimiter check: the container's
    /// payload is whatever was encrypted, so a save the engine wrote itself
    /// opens too.
    pub fn decrypt_v2_payload(data: &[u8]) -> Result<Vec<u8>, SaveCipherError> {
        let (header, body) = data
            .split_first_chunk::<NATIVE_HEADER_LEN>()
            .ok_or(SaveCipherError::TooShort { len: data.len() })?;
        let (flag, mode) = (header[6], header[8]);
        if flag != 0 && mode != 0 {
            return Err(SaveCipherError::UnsupportedFormat { flag, mode });
        }
        let mut payload = body.to_vec();
        decrypt_dat_payload(&mut payload, [header[0], header[3], header[9]]);
        let actual = byte_sum(&payload);
        if actual != header[2] {
            return Err(SaveCipherError::InvalidChecksum {
                expected: header[2],
                actual,
            });
        }
        Ok(payload)
    }

    /// The plaintext payload of the v3 save `data`: flag `0x55`
    /// and mode 1, 2 or 3. The two spans are swapped back (mode 3 only) and
    /// `data[20..]` is masked with the keystream table. In mode 1 that is the
    /// payload; in modes 2 and 3 it is the decompressed size, the compressed
    /// size (little-endian `u32`s) and an LZ4 block. The payload must match
    /// the 16-bit checksum and start with the delimiter `0x19`.
    pub fn decrypt_v3(data: &[u8]) -> Result<Vec<u8>, SaveCipherError> {
        let payload = Self::decrypt_v3_payload(data)?;
        match payload.first() {
            Some(&RECORD_DELIMITER) => Ok(payload),
            found => Err(SaveCipherError::InvalidDelimiter {
                found: found.copied(),
            }),
        }
    }

    /// [`Self::decrypt_v3`] without the delimiter check: the container's
    /// payload is whatever was encrypted, so a save the engine wrote itself
    /// opens too.
    pub fn decrypt_v3_payload(data: &[u8]) -> Result<Vec<u8>, SaveCipherError> {
        let header: &[u8; NATIVE_HEADER_LEN] = data
            .get(..NATIVE_HEADER_LEN)
            .and_then(|header| header.try_into().ok())
            .ok_or(SaveCipherError::TooShort { len: data.len() })?;
        let (flag, mode) = (header[6], header[8]);
        if flag != V3_FLAG || V3Mode::from_byte(mode).is_none() {
            return Err(SaveCipherError::UnsupportedFormat { flag, mode });
        }
        let mut data = data.to_vec();
        if mode == V3_LZ4_MODE {
            v3_swap(&mut data);
        }
        v3_xor(&mut data, [header[0], header[1], header[5]]);
        let body = data
            .get(NATIVE_HEADER_LEN..)
            .ok_or(SaveCipherError::Truncated)?;
        let payload = if mode == V3_PLAIN_MODE {
            body.to_vec()
        } else {
            Self::expand_v3_block(body)?
        };
        if !Self::verify_v3_checksum(header, &payload) {
            return Err(SaveCipherError::InvalidV3Checksum {
                expected: u16::from(header[4]) << 8 | u16::from(header[7]),
                actual: Self::v3_checksum(header[9], &payload),
            });
        }
        Ok(payload)
    }

    /// The payload of the unmasked `body` of modes 2 and 3: the two sizes and
    /// the LZ4 block.
    fn expand_v3_block(body: &[u8]) -> Result<Vec<u8>, SaveCipherError> {
        let (sizes, block) = body
            .split_first_chunk::<V3_SIZES_LEN>()
            .ok_or(SaveCipherError::Truncated)?;
        let [d0, d1, d2, d3, c0, c1, c2, c3] = *sizes;
        let decompressed_len = u32_to_usize(u32::from_le_bytes([d0, d1, d2, d3]));
        let compressed_len = u32_to_usize(u32::from_le_bytes([c0, c1, c2, c3]));
        let Some(extra) = block.len().checked_sub(compressed_len) else {
            return Err(SaveCipherError::Truncated);
        };
        if extra > 0 {
            return Err(SaveCipherError::TrailingData { extra });
        }
        // An LZ4 block expands at most 255-fold; a larger claim is corrupt
        // and must not size an allocation.
        if decompressed_len > compressed_len.saturating_mul(LZ4_MAX_EXPANSION) {
            return Err(SaveCipherError::Decompression);
        }
        lz4_flex::block::decompress(block, decompressed_len)
            .map_err(|_| SaveCipherError::Decompression)
    }

    /// The unmasked bytes of modes 2 and 3 for `payload`: the two sizes and
    /// the LZ4 block.
    fn compress_v3_block(payload: &[u8]) -> Vec<u8> {
        let compressed = lz4_flex::block::compress(payload);
        let mut envelope = Vec::with_capacity(compressed.len().saturating_add(V3_SIZES_LEN));
        #[allow(
            clippy::expect_used,
            reason = "the caller's signature is infallible and the engine's own save payload cannot reach 4 GiB, which the 32-bit size fields of the format could not hold either"
        )]
        let size = |bytes: &[u8]| u32::try_from(bytes.len()).expect("a save fits a 32-bit size");
        envelope.extend_from_slice(&size(payload).to_le_bytes());
        envelope.extend_from_slice(&size(&compressed).to_le_bytes());
        envelope.extend_from_slice(&compressed);
        envelope
    }

    /// [`Self::encrypt_v3_in`] in mode 3, the v3.5 and later container.
    pub fn encrypt_v3(payload: &[u8], keys: [u8; 3], salt: u8, byte11: u8, byte14: u8) -> Vec<u8> {
        Self::encrypt_v3_in(V3Mode::Swapped, payload, keys, salt, byte11, byte14)
    }

    /// The v3 save holding `payload` in `mode`: the envelope (mode 1: the
    /// payload; modes 2 and 3: the two sizes and the LZ4 block) behind a
    /// header with `keys` at bytes 0, 1 and 5, the byte sum of the envelope
    /// before any masking at 3, the checksum of the payload salted by `salt`
    /// (byte 9) at 4 and 7, and `byte11` / `byte14` choosing the spans mode 3
    /// swaps. The rest of the header is zero; Game.exe fills it with
    /// noise it never reads.
    pub fn encrypt_v3_in(
        mode: V3Mode,
        payload: &[u8],
        keys: [u8; 3],
        salt: u8,
        byte11: u8,
        byte14: u8,
    ) -> Vec<u8> {
        let mut header = [0u8; NATIVE_HEADER_LEN];
        header[0] = keys[0];
        header[1] = keys[1];
        header[5] = keys[2];
        header[6] = V3_FLAG;
        header[8] = mode.byte();
        header[9] = salt;
        header[11] = byte11;
        header[14] = byte14;
        [header[4], header[7]] = Self::v3_checksum(salt, payload).to_be_bytes();
        let envelope = match mode {
            V3Mode::V3311 => payload.to_vec(),
            V3Mode::Unswapped | V3Mode::Swapped => Self::compress_v3_block(payload),
        };
        // The builds' readers check it in modes 0 and 1.
        header[3] = byte_sum(&envelope);
        Self::seal_v3(&header, &envelope)
    }

    /// `header` and the unencrypted `envelope` ([`Self::encrypt_v3_in`]) as
    /// a file: the keystream XOR, then, if header byte 8 says mode 3, the
    /// span swap.
    pub fn seal_v3(header: &[u8; NATIVE_HEADER_LEN], envelope: &[u8]) -> Vec<u8> {
        let mut out = [header.as_slice(), envelope].concat();
        v3_xor(&mut out, [header[0], header[1], header[5]]);
        if header[8] == V3_LZ4_MODE {
            v3_swap(&mut out);
        }
        out
    }

    /// The container of v3.05 to v3.303: [`Self::encrypt_v2`] behind flag
    /// `0x55`, which has the game read the save's strings as stored.
    pub fn encrypt_v3_three_pass(payload: &[u8], keys: [u8; 3]) -> Vec<u8> {
        let mut file = Self::encrypt_v2(payload, keys);
        if let Some(flag) = file.get_mut(6) {
            *flag = V3_FLAG;
        }
        file
    }

    /// The v2 save holding `payload`: the header (keys at bytes 0, 3, 9,
    /// the checksum at 2, flag and mode 0, the rest zero) and the payload
    /// encrypted with `keys`. Game.exe fills the unused header bytes with
    /// noise, which it never reads.
    pub fn encrypt_v2(payload: &[u8], keys: [u8; 3]) -> Vec<u8> {
        let mut header = [0u8; NATIVE_HEADER_LEN];
        header[0] = keys[0];
        header[2] = byte_sum(payload);
        header[3] = keys[1];
        header[9] = keys[2];
        let mut encrypted = payload.to_vec();
        decrypt_dat_payload(&mut encrypted, keys);
        [header.as_slice(), &encrypted].concat()
    }

    /// The v3 16-bit checksum of the uncompressed `payload` for `salt`
    /// (header byte 9), per spec §4.2.
    pub fn v3_checksum(salt: u8, payload: &[u8]) -> u16 {
        let si = payload.iter().fold(0u16, |acc, &b| acc ^ u16::from(b));
        let salt16 = u16::from(salt);
        match salt % 3 {
            0 => 7u16.wrapping_mul(salt16 ^ si).wrapping_add(0x11),
            // A 16-bit nibble rotate: the high nibble of `salt << 4` lands in
            // bits 8..12 instead of wrapping to bit 0.
            1 => (((salt16 >> 4) | (salt16 << 4)) ^ si ^ 0x55).wrapping_add(salt16),
            _ => ((!salt16 ^ si).wrapping_add(0x33).wrapping_mul(3)) ^ salt16,
        }
    }

    /// Whether `uncompressed` matches the checksum `header` stores: high
    /// byte at 4, low byte at 7, salt at 9.
    pub fn verify_v3_checksum(header: &[u8; NATIVE_HEADER_LEN], uncompressed: &[u8]) -> bool {
        let stored = u16::from(header[4]) << 8 | u16::from(header[7]);
        Self::v3_checksum(header[9], uncompressed) == stored
    }
}

fn byte_sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

/// The record at the start of every decrypted payload: delimiter,
/// little-endian title length, the null-terminated Shift-JIS title, and the
/// version magic (`0x7D` for v2.x, `0x9E` for v3.x).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveHeaderRecord {
    /// The title bytes as stored, null terminator included.
    pub title_raw: Vec<u8>,
    /// Version magic of the record (`0x7D` for v2.x saves, `0x9E` for v3.x).
    pub version_magic: u16,
}

impl SaveHeaderRecord {
    /// The record at the start of `payload`, and the bytes it takes.
    pub fn parse(payload: &[u8]) -> Result<(Self, usize), SaveCipherError> {
        let rest = match payload.split_first() {
            Some((&RECORD_DELIMITER, rest)) => rest,
            Some((&found, _)) => {
                return Err(SaveCipherError::InvalidDelimiter { found: Some(found) });
            }
            None => return Err(SaveCipherError::Truncated),
        };
        let truncated = || SaveCipherError::Truncated;
        let (len, rest) = rest.split_first_chunk::<2>().ok_or_else(truncated)?;
        let len = usize::from(u16::from_le_bytes(*len));
        let (title_raw, rest) = rest.split_at_checked(len).ok_or_else(truncated)?;
        let (magic, rest) = rest.split_first_chunk::<2>().ok_or_else(truncated)?;
        let version_magic = u16::from_le_bytes(*magic);
        // Delimiter, length, title and magic: everything up to `rest`.
        let consumed = payload.len().saturating_sub(rest.len());
        Ok((
            Self {
                title_raw: title_raw.to_vec(),
                version_magic,
            },
            consumed,
        ))
    }

    /// The title without its null terminator.
    pub fn title(&self) -> String {
        decode_shift_jis(&self.title_raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn keystream_pass_is_its_own_inverse() {
        let original: Vec<u8> = (0..=255u8).cycle().take(777).collect();
        let mut data = original.clone();
        decrypt_dat_payload(&mut data, [3, 200, 77]);
        assert_ne!(data, original);
        decrypt_dat_payload(&mut data, [3, 200, 77]);
        assert_eq!(data, original);
    }

    #[test]
    fn mt19937_matches_the_reference_sequence() {
        // The reference outputs for init_genrand(5489).
        let mut mt = Mt19937::new(5489);
        assert_eq!(mt.next_u32(), 3_499_211_612);
        assert_eq!(mt.next_u32(), 581_869_302);
        assert_eq!(mt.next_u32(), 3_890_346_734);
        // 10000th output, past the first twist.
        let mut mt = Mt19937::new(5489);
        assert_eq!(
            (0..10_000).map(|_| mt.next_u32()).last(),
            Some(4_123_659_995)
        );
    }

    #[test]
    fn the_span_swap_is_an_involution_that_spares_the_header() {
        let original: Vec<u8> = (0..=255u8).cycle().take(300).collect();
        let mut data = original.clone();
        v3_swap(&mut data);
        assert_ne!(data, original);
        assert_eq!(data[..NATIVE_HEADER_LEN], original[..NATIVE_HEADER_LEN]);
        v3_swap(&mut data);
        assert_eq!(data, original);
    }

    /// The header record of a payload: delimiter, little-endian length, the title with its null
    /// terminator, the version magic.
    fn record(title: &[u8], magic: u16) -> Vec<u8> {
        let len = u16::try_from(title.len() + 1).expect("a short title");
        let mut out = vec![RECORD_DELIMITER];
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(title);
        out.push(0);
        out.extend_from_slice(&magic.to_le_bytes());
        out
    }
    /// `bytes` after the header record: a repeating pattern, so the LZ4 block of a v3 save holds
    /// back-references as well as literals.
    fn with_tail(mut head: Vec<u8>, len: usize) -> Vec<u8> {
        head.extend((0..len).map(|i| {
            let small = |value: usize| u8::try_from(value).expect("under 256");
            if i % 5 < 3 {
                b'a' + small(i % 7)
            } else {
                small(i * 31 % 251)
            }
        }));
        head
    }
    /// The seeds of the `fuzz_save` target: a valid save of each envelope (v2, and v3 under each
    /// of the three checksum salts), whose payload the header record then parses, a payload of
    /// each envelope without the delimiter, and the bare record. All synthetic.
    fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        let ascii = record(b"Test", 0x7D);
        // "テスト" in Shift-JIS.
        let sjis = record(&[0x83, 0x65, 0x83, 0x58, 0x83, 0x67], 0x7D);
        let v3 = record(b"Test", 0x9E);
        let keys = [0x21, 0x5C, 0x8E];
        vec![
            (
                "v2_record_only.sav",
                NativeSaveCipher::encrypt_v2(&ascii, keys),
            ),
            (
                "v2_record_and_tail.sav",
                NativeSaveCipher::encrypt_v2(&with_tail(ascii.clone(), 300), keys),
            ),
            (
                "v2_sjis_title.sav",
                NativeSaveCipher::encrypt_v2(&with_tail(sjis, 120), [0x03, 0xC8, 0x4D]),
            ),
            (
                "v2_no_delimiter.sav",
                NativeSaveCipher::encrypt_v2(b"a payload without the delimiter", keys),
            ),
            (
                "v3_salt0.sav",
                NativeSaveCipher::encrypt_v3(&with_tail(v3.clone(), 400), keys, 3, 7, 13),
            ),
            (
                "v3_salt1.sav",
                NativeSaveCipher::encrypt_v3(&with_tail(v3.clone(), 400), keys, 4, 21, 5),
            ),
            (
                "v3_salt2.sav",
                NativeSaveCipher::encrypt_v3(
                    &with_tail(v3.clone(), 400),
                    [0x90, 0x11, 0x6E],
                    5,
                    2,
                    39,
                ),
            ),
            (
                "v3_record_only.sav",
                NativeSaveCipher::encrypt_v3(&v3, keys, 3, 7, 13),
            ),
            (
                "v3_no_delimiter.sav",
                NativeSaveCipher::encrypt_v3(
                    &with_tail(b"no delimiter".to_vec(), 200),
                    keys,
                    4,
                    7,
                    13,
                ),
            ),
            (
                "v3_mode1_plain.sav",
                NativeSaveCipher::encrypt_v3_in(
                    V3Mode::V3311,
                    &with_tail(v3.clone(), 400),
                    keys,
                    4,
                    7,
                    13,
                ),
            ),
            ("record_bare.bin", with_tail(v3, 40)),
        ]
    }
    fn fuzz_seed_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/fuzz_save")
    }
    /// What the `fuzz_save` target does with an input, so a seed that no longer reaches a deep
    /// path shows up here and not as a fuzzer that starts from nothing.
    fn reaches(bytes: &[u8]) -> Vec<&'static str> {
        let mut stages = Vec::new();
        if NativeSaveCipher::decrypt_v2(bytes).is_ok() {
            stages.push("v2");
        }
        if NativeSaveCipher::decrypt_v3(bytes).is_ok() {
            stages.push("v3");
        }
        if NativeSaveCipher::decrypt_v2_payload(bytes).is_ok() {
            stages.push("v2_payload");
        }
        if NativeSaveCipher::decrypt_v3_payload(bytes).is_ok() {
            stages.push("v3_payload");
        }
        if SaveHeaderRecord::parse(bytes).is_ok() {
            stages.push("record");
        }
        stages
    }
    #[test]
    fn every_fuzz_seed_opens_in_the_stage_it_is_meant_for() {
        let want: &[(&str, &[&str])] = &[
            ("v2_record_only.sav", &["v2", "v2_payload"]),
            ("v2_record_and_tail.sav", &["v2", "v2_payload"]),
            ("v2_sjis_title.sav", &["v2", "v2_payload"]),
            ("v2_no_delimiter.sav", &["v2_payload"]),
            ("v3_salt0.sav", &["v3", "v3_payload"]),
            ("v3_salt1.sav", &["v3", "v3_payload"]),
            ("v3_salt2.sav", &["v3", "v3_payload"]),
            ("v3_record_only.sav", &["v3", "v3_payload"]),
            ("v3_no_delimiter.sav", &["v3_payload"]),
            ("v3_mode1_plain.sav", &["v3", "v3_payload"]),
            ("record_bare.bin", &["record"]),
        ];
        let seeds = fuzz_seeds();
        assert_eq!(seeds.len(), want.len());
        for ((name, bytes), (want_name, stages)) in seeds.iter().zip(want) {
            assert_eq!(name, want_name);
            assert_eq!(&reaches(bytes), stages, "{name}");
        }
        // Salts 3, 4 and 5 reach the three arms of the checksum (`salt % 3`: 0, 1, 2).
    }
    /// A v3 file in `mode` built without the span swap, and its payload.
    fn unswapped_v3(mode: u8) -> (Vec<u8>, Vec<u8>) {
        // Long enough that a span swap would change the file (second span ends at byte 139).
        let payload = with_tail(record(b"a", 0x91), 300);
        let mut header = [0u8; NATIVE_HEADER_LEN];
        header[0] = 0x71;
        header[1] = 0x22;
        header[5] = 0xd9;
        header[6] = V3_FLAG;
        header[8] = mode;
        header[9] = 0x54;
        header[11] = 7;
        header[14] = 13;
        [header[4], header[7]] = NativeSaveCipher::v3_checksum(header[9], &payload).to_be_bytes();
        let compressed = lz4_flex::block::compress(&payload);
        let mut out = Vec::from(header);
        out.extend_from_slice(&u32::try_from(payload.len()).expect("small").to_le_bytes());
        out.extend_from_slice(
            &u32::try_from(compressed.len())
                .expect("small")
                .to_le_bytes(),
        );
        out.extend_from_slice(&compressed);
        v3_xor(&mut out, [header[0], header[1], header[5]]);
        (out, payload)
    }

    #[test]
    fn decrypt_v3_accepts_mode_0x02_without_span_swap() {
        let (out, payload) = unswapped_v3(V3_LZ4_MODE_NO_SWAP);
        // Mode 2 never swaps spans: the XOR-only file decrypts.
        assert_eq!(NativeSaveCipher::decrypt_v3(&out), Ok(payload));
        // The same bytes under mode 3 are read with the swap, so they must not decrypt.
        let mut as_mode_3 = out;
        as_mode_3[8] = V3_LZ4_MODE;
        assert!(NativeSaveCipher::decrypt_v3(&as_mode_3).is_err());
    }

    /// A mode 1 file as v3.311 lays it out: the payload itself behind the
    /// keystream, with no sizes and no LZ4 block.
    fn uncompressed_v3(payload: &[u8]) -> Vec<u8> {
        let mut header = [0u8; NATIVE_HEADER_LEN];
        header[0] = 0x71;
        header[1] = 0x22;
        header[3] = byte_sum(payload);
        header[5] = 0xd9;
        header[6] = V3_FLAG;
        header[8] = 1;
        header[9] = 0x54;
        header[11] = 7;
        header[14] = 13;
        [header[4], header[7]] = NativeSaveCipher::v3_checksum(header[9], payload).to_be_bytes();
        let mut out = [header.as_slice(), payload].concat();
        v3_xor(&mut out, [header[0], header[1], header[5]]);
        out
    }

    #[test]
    fn decrypt_v3_reads_mode_0x01_as_the_uncompressed_payload() {
        // Long enough that a span swap would change the file.
        let payload = with_tail(record(b"a", 0x90), 300);
        let out = uncompressed_v3(&payload);
        assert_eq!(NativeSaveCipher::decrypt_v3(&out), Ok(payload.clone()));
        let mut damaged = out;
        damaged[200] ^= 1;
        assert!(matches!(
            NativeSaveCipher::decrypt_v3(&damaged),
            Err(SaveCipherError::InvalidV3Checksum { .. })
        ));
    }

    #[test]
    fn encrypt_v3_writes_mode_0x01_uncompressed() {
        let payload = with_tail(record(b"a", 0x90), 300);
        let file = NativeSaveCipher::encrypt_v3_in(
            V3Mode::V3311,
            &payload,
            [0x71, 0x22, 0xd9],
            0x54,
            7,
            13,
        );
        assert_eq!(file, uncompressed_v3(&payload));
    }

    #[test]
    fn decrypt_v3_still_rejects_mode_0x00() {
        let (mut out, _) = unswapped_v3(V3_LZ4_MODE_NO_SWAP);
        out[8] = 0;
        assert_eq!(
            NativeSaveCipher::decrypt_v3(&out),
            Err(SaveCipherError::UnsupportedFormat {
                flag: V3_FLAG,
                mode: 0
            })
        );
    }

    #[test]
    fn the_fuzz_seeds_on_disk_are_the_generated_ones() {
        // A format change that alters a seed: regenerate (see `regenerate_the_fuzz_seeds`).
        let dir = fuzz_seed_dir();
        let mut found = 0;
        for (name, bytes) in fuzz_seeds() {
            let on_disk = std::fs::read(dir.join(name))
                .unwrap_or_else(|e| panic!("{name}: {e} (regenerate the seeds)"));
            assert_eq!(on_disk, bytes, "{name} is out of date");
            found += 1;
        }
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            found,
            "a seed is left over"
        );
    }
    /// `just t wolf-parsers --run-ignored only -E 'test(regenerate_the_fuzz_seeds)'`
    #[test]
    #[ignore = "writes fuzz/seeds/fuzz_save"]
    fn regenerate_the_fuzz_seeds() {
        let dir = fuzz_seed_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, bytes) in fuzz_seeds() {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
    }
}
