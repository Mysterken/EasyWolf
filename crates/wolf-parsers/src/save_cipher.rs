//! Game.exe's native `.sav` container.
//!
//! A WOLF v2.x save is a 20-byte header followed by the payload, which three
//! `srand` / `rand` keystream passes (strides 1, 2 and 5, seeded by header
//! bytes 0, 3 and 9) obfuscate. Header byte 2 holds the sum of
//! the plaintext payload modulo 256, and the plaintext starts with the
//! record delimiter `0x19`, a length-prefixed title, and a version magic.
//! v3.x containers (flag `0x55`) use a 16-bit checksum over the
//! uncompressed payload instead; only that checksum is implemented here.

use thiserror::Error;

use crate::legacy_cipher::decrypt_dat_payload;
use crate::text::decode_shift_jis;

/// Bytes before the payload of every native save.
pub const NATIVE_HEADER_LEN: usize = 20;

/// First byte of the decrypted payload.
pub const RECORD_DELIMITER: u8 = 0x19;

/// The MSVC CRT `rand` generator (`srand(seed)` then `rand()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsvcLcg {
    state: u32,
}

impl MsvcLcg {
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
        ((self.rand() & 0x000f_f000) >> 12) as u8
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SaveCipherError {
    #[error("native save is {len} bytes, shorter than its {NATIVE_HEADER_LEN}-byte header")]
    TooShort { len: usize },
    #[error("not a v2 save container (flag {flag:#04x}, mode {mode:#04x})")]
    UnsupportedFormat { flag: u8, mode: u8 },
    #[error("payload checksum {actual:#04x} does not match the header's {expected:#04x}")]
    InvalidChecksum { expected: u8, actual: u8 },
    #[error("payload starts with {found:02x?} instead of the delimiter 0x19")]
    InvalidDelimiter { found: Option<u8> },
    #[error("header record is cut short")]
    Truncated,
}

/// The v2 / v3 container operations of.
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
            .split_at_checked(NATIVE_HEADER_LEN)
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

    /// The v2 save holding `payload`: the header (keys at bytes 0, 3, 9,
    /// the checksum at 2, flag and mode 0, the rest zero) and the payload
    /// encrypted with `keys`. Game.exe fills the unused header bytes with
    /// noise, which it never reads.
    pub fn encrypt_v2(payload: &[u8], keys: [u8; 3]) -> Vec<u8> {
        let mut out = vec![0; NATIVE_HEADER_LEN];
        out[0] = keys[0];
        out[2] = byte_sum(payload);
        out[3] = keys[1];
        out[9] = keys[2];
        out.extend_from_slice(payload);
        decrypt_dat_payload(&mut out[NATIVE_HEADER_LEN..], keys);
        out
    }

    /// The v3 16-bit checksum of the uncompressed `payload` for `salt`
    /// (header byte 9), per spec §4.2.
    pub fn v3_checksum(salt: u8, payload: &[u8]) -> u16 {
        let si = payload.iter().fold(0u16, |acc, &b| acc ^ u16::from(b));
        let salt16 = u16::from(salt);
        match salt % 3 {
            0 => 7u16.wrapping_mul(salt16 ^ si).wrapping_add(0x11),
            1 => (u16::from(salt.rotate_left(4)) ^ si ^ 0x55).wrapping_add(salt16),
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
        let len = u16::from_le_bytes(rest.get(..2).ok_or_else(truncated)?.try_into().unwrap());
        let len = usize::from(len);
        let title_raw = rest.get(2..2 + len).ok_or_else(truncated)?.to_vec();
        let magic = rest.get(2 + len..4 + len).ok_or_else(truncated)?;
        let version_magic = u16::from_le_bytes([magic[0], magic[1]]);
        Ok((
            Self {
                title_raw,
                version_magic,
            },
            1 + 2 + len + 2,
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
}
