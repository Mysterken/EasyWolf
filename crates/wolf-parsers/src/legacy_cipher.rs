//! The 3-pass MSVCRT LCG stream cipher of WOLF RPG Editor v2.0x `.dat` files.
//!
//! A v2.0x file whose first byte is not `0x00` is obfuscated: the ten header
//! bytes hold key material and the payload from byte 10 on is combined with three
//! passes of an `srand` / `rand` keystream, with strides 1, 2 and 5. v3.x
//! files with a non-zero indicator keep the readable `W\0\0O` magic and use a
//! different scheme, so they are left alone.

use crate::save_cipher::MsvcLcg;

/// Bytes before the payload: indicator, 9-byte magic or Game.dat's mode byte.
pub(crate) const HEADER_LEN: usize = 10;

const STRIDES: [usize; 3] = [1, 2, 5];
const READABLE_MAGIC: [u8; 4] = [0x57, 0x00, 0x00, 0x4F];

/// The ten header bytes of a plain Shift-JIS file: a zero indicator, then the
/// nine-byte `magic` (whose mode byte is already zero).
pub(crate) fn plain_header(magic: [u8; 9]) -> [u8; HEADER_LEN] {
    let mut header = [0u8; HEADER_LEN];
    header[1..].copy_from_slice(&magic);
    header
}

/// XORs `payload` with the three keystreams seeded by `keys`. Applying it
/// twice restores the input.
pub(crate) fn decrypt_dat_payload(payload: &mut [u8], keys: [u8; 3]) {
    for (&key, &stride) in keys.iter().zip(&STRIDES) {
        let mut lcg = MsvcLcg::new(key);
        for byte in payload.iter_mut().step_by(stride) {
            *byte ^= lcg.mask();
        }
    }
}

/// Whether `bytes` start with a non-zero indicator followed by the readable
/// magic of the 3.x format: no v2.0x file looks so (it hides its magic), and
/// the free editor writes a zero indicator for 3.x files.
pub(crate) fn has_foreign_indicator(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|&indicator| indicator != 0)
        && bytes.get(1..5) == Some(&READABLE_MAGIC[..])
}

/// Returns the plain file for an obfuscated v2.0x `bytes`, or `None` when the
/// file is unobfuscated or in the v3.x format (the parser then reports it as
/// it always did). `key_offsets` locate the three keys in the header, and
/// `header` replaces the ten header bytes once the payload is decrypted
/// (Shift-JIS mode, as v2.0x has no UTF-8).
pub(crate) fn deobfuscate(
    bytes: &[u8],
    key_offsets: [usize; 3],
    header: [u8; HEADER_LEN],
) -> Option<Vec<u8>> {
    if bytes.len() <= HEADER_LEN
        || bytes.first() == Some(&0)
        || bytes.get(1..5) == Some(&READABLE_MAGIC[..])
    {
        return None;
    }
    let [Some(k0), Some(k1), Some(k2)] = key_offsets.map(|i| bytes.get(i).copied()) else {
        return None;
    };
    let mut plain = bytes.to_vec();
    let (plain_header, payload) = plain.split_at_mut_checked(HEADER_LEN)?;
    decrypt_dat_payload(payload, [k0, k1, k2]);
    plain_header.copy_from_slice(&header);
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn decryption_is_its_own_inverse() {
        let original: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let mut data = original.clone();
        decrypt_dat_payload(&mut data, [0xC1, 0x59, 0xC4]);
        assert_ne!(data, original);
        decrypt_dat_payload(&mut data, [0xC1, 0x59, 0xC4]);
        assert_eq!(data, original);
    }

    #[test]
    fn plain_and_v3_headers_are_left_alone() {
        let mut plain = vec![0u8; 32];
        assert!(deobfuscate(&plain, [0, 3, 9], [0; HEADER_LEN]).is_none());
        plain[0] = 1;
        plain[1..5].copy_from_slice(&READABLE_MAGIC);
        assert!(deobfuscate(&plain, [0, 3, 9], [0; HEADER_LEN]).is_none());
    }

    #[test]
    fn key_offset_past_the_end_is_left_alone() {
        let bytes = vec![0xC1; 16];
        assert!(deobfuscate(&bytes, [0, 3, 99], [0; HEADER_LEN]).is_none());
    }

    #[test]
    fn obfuscated_file_gets_the_normalized_header() {
        let mut bytes = vec![0xC1, 0x66, 0x4C, 0x59, 0x7A, 0x28, 0x00, 0x0A, 0x00, 0xC4];
        bytes.extend([1, 2, 3, 4]);
        let header = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let plain = deobfuscate(&bytes, [0, 3, 9], header).unwrap();
        assert_eq!(plain[..HEADER_LEN], header);
        assert_eq!(plain.len(), bytes.len());
        assert_ne!(plain[HEADER_LEN..], bytes[HEADER_LEN..]);
    }
}
