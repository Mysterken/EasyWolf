//! The ciphers of the older v8 archives (crypt versions before `0x14B`).
//!
//! Versions `0x000`, `0x12C` and `0x13A` XOR with a repeating 7-byte key. The
//! Table of Contents uses the key of the version's master seed; every file
//! uses a key of its own, made from the seed, the file's upper-case name and
//! the upper-case names of its directories. Version `0x064` is `ChaCha20` with
//! one fixed key and nonce for the table and every file.

use super::{repeating_xor, split_position, split_u64};

/// Length of the repeating key of the older v8 versions.
pub(super) const KEY7_LEN: usize = 7;

/// The master seed of crypt version `0x000` (Editor v2.2x).
pub(super) const SEED_V2: &[u8] = b"WLFRPrO!p(;s5((8P@((UFWlu$#5(=";

/// The master seed of crypt version `0x12C` (Editor v3.00).
pub(super) const SEED_V300: &[u8] = &[
    0x0F, 0x53, 0xE1, 0x3E, 0x8E, 0xB5, 0x41, 0x91, 0x52, 0x16, 0x55, 0xAE, 0x34, 0xC9, 0x8F, 0x79,
    0x59, 0x2F, 0x59, 0x6B, 0x95, 0x19, 0x9B, 0x1B, 0x35, 0x9A, 0x2F, 0xDE, 0xC9, 0x7C, 0x12, 0x96,
    0xC3, 0x14, 0xB5, 0x0F, 0x53, 0xE1, 0x3E, 0x8E,
];

/// The master seed of crypt version `0x13A` (Editor v3.14).
pub(super) const SEED_V314: &[u8] = &[
    0x31, 0xF9, 0x01, 0x36, 0xA3, 0xE3, 0x8D, 0x3C, 0x7B, 0xC3, 0x7D, 0x25, 0xAD, 0x63, 0x28, 0x19,
    0x1B, 0xF7, 0x8E, 0x6C, 0xC4, 0xE5, 0xE2, 0x76, 0x82, 0xEA, 0x4F, 0xED, 0x61, 0xDA, 0xE0, 0x44,
    0x5B, 0xB6, 0x46, 0x3B, 0x06, 0xD5, 0xCE, 0xB6, 0x78, 0x58, 0xD0, 0x7C, 0x82,
];

/// A seed shorter than this is extended with [`SHORT_SEED_FILL`].
const MIN_SEED_LEN: usize = 4;
const SHORT_SEED_FILL: &[u8] = b"DXLIBARC";

/// IEEE 802.3 CRC-32 (reflected, polynomial `0xEDB88320`).
fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Derives a 7-byte key from `seed`: the CRC-32 of its even-indexed bytes,
/// then three bytes of the CRC-32 of its odd-indexed bytes.
pub(super) fn make_7byte_key(seed: &[u8]) -> [u8; KEY7_LEN] {
    let extended;
    let seed = if seed.len() < MIN_SEED_LEN {
        extended = [seed, SHORT_SEED_FILL].concat();
        &extended[..]
    } else {
        seed
    };
    let even = crc32(seed.iter().copied().step_by(2));
    let odd = crc32(seed.iter().copied().skip(1).step_by(2));
    let [e0, e1, e2, e3] = even.to_le_bytes();
    let [o0, o1, o2, _] = odd.to_le_bytes();
    [e0, e1, e2, e3, o0, o1, o2]
}

/// The key of one file: the seed, the file's upper-case name, then the
/// upper-case names of its directories, nearest first, the root left out.
pub(super) fn file_key(
    seed: &[u8],
    upper_name: &[u8],
    upper_dirs_nearest_first: &[&[u8]],
) -> [u8; 7] {
    let mut text = Vec::with_capacity(seed.len().saturating_add(upper_name.len()));
    text.extend_from_slice(seed);
    text.extend_from_slice(upper_name);
    for dir in upper_dirs_nearest_first {
        text.extend_from_slice(dir);
    }
    make_7byte_key(&text)
}

/// XORs `data` with the repeating `key`, as if `data` began at stream
/// position `start`.
pub(super) fn key7_xor(key: &[u8; KEY7_LEN], data: &mut [u8], start: u64) {
    repeating_xor(key, data, start);
}

/// The `ChaCha20` key of crypt version `0x064`.
const CHACHA_KEY: [u8; 32] = [
    0xC9, 0x82, 0xF8, 0xB4, 0x2C, 0x93, 0x9E, 0x83, 0x0E, 0xBC, 0xBC, 0x92, 0x68, 0x8D, 0x59, 0xA1,
    0x4A, 0x9E, 0x7F, 0xB0, 0xAC, 0xAF, 0x1D, 0x8F, 0x8E, 0xB8, 0x3B, 0x9E, 0xE8, 0x89, 0xD9, 0xAD,
];

/// The `ChaCha20` nonce of crypt version `0x064`.
const CHACHA_NONCE: [u8; 12] = [
    0xFF, 0xBC, 0x2D, 0xAB, 0x9D, 0x8B, 0x0F, 0xB4, 0xBB, 0x9A, 0x69, 0x85,
];

const CHACHA_BLOCK: usize = 64;

/// The `ChaCha` quarter round on the four distinct state words at `indices`.
fn quarter_round(state: &mut [u32; 16], indices: [usize; 4]) {
    // The callers pass constant distinct indices below 16.
    let Ok([a, b, c, d]) = state.get_disjoint_mut(indices) else {
        return;
    };
    *a = a.wrapping_add(*b);
    *d = (*d ^ *a).rotate_left(16);
    *c = c.wrapping_add(*d);
    *b = (*b ^ *c).rotate_left(12);
    *a = a.wrapping_add(*b);
    *d = (*d ^ *a).rotate_left(8);
    *c = c.wrapping_add(*d);
    *b = (*b ^ *c).rotate_left(7);
}

/// One 64-byte keystream block (RFC 8439 §2.3) for `counter`.
fn chacha_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; CHACHA_BLOCK] {
    let mut initial = [0u32; 16];
    initial[..4].copy_from_slice(&[0x6170_7865, 0x3320_646E, 0x7962_2D32, 0x6B20_6574]);
    let (key_words, _) = key.as_chunks::<4>();
    for (slot, chunk) in initial[4..12].iter_mut().zip(key_words) {
        *slot = u32::from_le_bytes(*chunk);
    }
    initial[12] = counter;
    let (nonce_words, _) = nonce.as_chunks::<4>();
    for (slot, chunk) in initial[13..].iter_mut().zip(nonce_words) {
        *slot = u32::from_le_bytes(*chunk);
    }
    let mut state = initial;
    for _ in 0..10 {
        quarter_round(&mut state, [0, 4, 8, 12]);
        quarter_round(&mut state, [1, 5, 9, 13]);
        quarter_round(&mut state, [2, 6, 10, 14]);
        quarter_round(&mut state, [3, 7, 11, 15]);
        quarter_round(&mut state, [0, 5, 10, 15]);
        quarter_round(&mut state, [1, 6, 11, 12]);
        quarter_round(&mut state, [2, 7, 8, 13]);
        quarter_round(&mut state, [3, 4, 9, 14]);
    }
    let mut out = [0u8; CHACHA_BLOCK];
    let (out_words, _) = out.as_chunks_mut::<4>();
    for ((bytes, mixed), start) in out_words.iter_mut().zip(state).zip(initial) {
        *bytes = mixed.wrapping_add(start).to_le_bytes();
    }
    out
}

/// XORs `data` with the `ChaCha20` stream of `key` and `nonce`, as if `data`
/// began at stream position `position`. The counter of the stream's first
/// block is 1.
fn chacha_xor_with(key: &[u8; 32], nonce: &[u8; 12], data: &mut [u8], position: u64) {
    let (mut block_index, mut skip) = split_position(position, CHACHA_BLOCK);
    let mut rest = data;
    while !rest.is_empty() {
        // The counter is 32 bits wide and wraps like the original's.
        let (counter, _) = split_u64(block_index.wrapping_add(1));
        let stream = chacha_block(key, nonce, counter);
        // `skip` is below the block length, so the rest of the block is never
        // empty.
        let Some(mask) = stream.get(skip..) else {
            break;
        };
        let (now, later) = rest.split_at_mut(mask.len().min(rest.len()));
        for (byte, k) in now.iter_mut().zip(mask) {
            *byte ^= k;
        }
        rest = later;
        skip = 0;
        block_index = block_index.wrapping_add(1);
    }
}

/// XORs `data` with the archive's `ChaCha20` stream, as if `data` began at
/// stream position `position`.
pub(super) fn chacha_xor(data: &mut [u8], position: u64) {
    chacha_xor_with(&CHACHA_KEY, &CHACHA_NONCE, data, position);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_master_seeds_make_the_documented_table_keys() {
        assert_eq!(
            make_7byte_key(SEED_V2),
            [0x56, 0xF0, 0x6C, 0xA7, 0x87, 0xCF, 0x0E]
        );
        assert_eq!(
            make_7byte_key(SEED_V300),
            [0xBB, 0x12, 0xF2, 0x1D, 0x5E, 0x6B, 0xAA]
        );
        assert_eq!(
            make_7byte_key(SEED_V314),
            [0x3F, 0x05, 0xF9, 0xEE, 0xF7, 0x1E, 0xCC]
        );
    }

    #[test]
    fn a_file_key_joins_the_seed_the_name_and_the_directories() {
        // The key of `BasicData/icon000.png` in an Editor v3.14 archive; it
        // opens that file's Huffman stream (see the `legacy_v8_test`).
        assert_eq!(
            file_key(SEED_V314, b"ICON000.PNG", &[b"BASICDATA"]),
            [143, 175, 112, 174, 221, 189, 99]
        );
        // Nearest directory first.
        let joined = [SEED_V2, b"F.BIN", b"INNER", b"OUTER"].concat();
        assert_eq!(
            file_key(SEED_V2, b"F.BIN", &[b"INNER", b"OUTER"]),
            make_7byte_key(&joined)
        );
    }

    #[test]
    fn a_seed_under_four_bytes_is_extended() {
        assert_eq!(make_7byte_key(b"ab"), make_7byte_key(b"abDXLIBARC"));
    }

    #[test]
    fn crc32_matches_the_check_value() {
        assert_eq!(crc32(b"123456789".iter().copied()), 0xCBF4_3926);
    }

    #[test]
    fn key7_xor_starts_at_the_position_modulo_the_key() {
        let key = [1, 2, 3, 4, 5, 6, 7];
        let mut data = [0u8; 4];
        key7_xor(&key, &mut data, 919);
        // 919 % 7 == 2.
        assert_eq!(data, [3, 4, 5, 6]);
    }

    /// RFC 8439 §2.4.2.
    #[test]
    fn chacha20_matches_the_rfc_8439_vector() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        let nonce = [0, 0, 0, 0, 0, 0, 0, 0x4A, 0, 0, 0, 0];
        let plain = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let mut data = plain.to_vec();
        chacha_xor_with(&key, &nonce, &mut data, 0);
        assert_eq!(
            data[..16],
            [
                0x6E, 0x2E, 0x35, 0x9A, 0x25, 0x68, 0xF9, 0x80, 0x41, 0xBA, 0x07, 0x28, 0xDD, 0x0D,
                0x69, 0x81
            ]
        );
        assert_eq!(data[data.len() - 2..], [0x87, 0x4D]);
        chacha_xor_with(&key, &nonce, &mut data, 0);
        assert_eq!(data, plain);
    }

    #[test]
    fn chacha20_reaches_any_position_in_the_stream() {
        let mut whole = vec![0u8; 300];
        chacha_xor(&mut whole, 0);
        for start in [0usize, 1, 63, 64, 65, 130, 299] {
            let mut part = vec![0u8; 300 - start];
            chacha_xor(&mut part, start as u64);
            assert_eq!(part, whole[start..], "from {start}");
        }
    }
}
