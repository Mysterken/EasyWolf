//! AES-128 in counter mode, as the v3.5 archives use it: the S-box, the key expansion,
//! the block cipher and the keystream.

use super::*;

pub(super) const SBOX: [u8; 256] = [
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

pub(super) const RCON: [u8; 11] = [
    0x8D, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1B, 0x36,
];

/// The S-box substitution of one byte.
#[allow(
    clippy::indexing_slicing,
    reason = "the index is a u8 widened to usize and SBOX has 256 entries"
)]
pub(super) fn sbox(byte: u8) -> u8 {
    SBOX[usize::from(byte)]
}

/// AES-128 key expansion with WOLF RPG's altered word transformation.
///
/// The 176 bytes are 44 four-byte words; word `i` from the 5th on is word
/// `i - 4` XOR-ed with word `i - 1`, which is transformed first when `i` is a
/// multiple of 4.
pub(super) fn aes_key_expansion(key: &[u8; 16]) -> [u8; 176] {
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

pub(super) fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1B } else { 0 }
}

pub(super) fn add_round_key(state: &mut [u8; 16], round_key: &[u8]) {
    for (s, k) in state.iter_mut().zip(round_key) {
        *s ^= k;
    }
}

pub(super) fn sub_bytes(state: &mut [u8; 16]) {
    for s in state {
        *s = sbox(*s);
    }
}

/// Rotates row `r` of the column-major state left by `r` columns.
pub(super) fn shift_rows(state: &mut [u8; 16]) {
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

pub(super) fn mix_columns(state: &mut [u8; 16]) {
    for col in state.as_chunks_mut::<4>().0 {
        let (a, b, c, d) = (col[0], col[1], col[2], col[3]);
        let all = a ^ b ^ c ^ d;
        col[0] ^= all ^ xtime(a ^ b);
        col[1] ^= all ^ xtime(b ^ c);
        col[2] ^= all ^ xtime(c ^ d);
        col[3] ^= all ^ xtime(d ^ a);
    }
}

pub(super) fn aes_encrypt_block(round_keys: &[u8; 176], block: &mut [u8; 16]) {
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
pub(super) struct AesCtr {
    pub(super) round_keys: [u8; 176],
    pub(super) iv: [u8; 16],
}

impl AesCtr {
    /// Derives key and IV from the header's 15 reserve bytes.
    #[allow(
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        reason = "`i` is the loop counter below 15, so `i`, `(i * 7) % 15` and `(i * 11) % 15` index the 15-byte password and 16-byte key and IV in range; the products stay below 256, so the `as u8` narrowing loses nothing"
    )]
    pub(super) fn new(pwd: &[u8; 15]) -> Self {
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
    pub(super) fn xcrypt(&self, data: &mut [u8], offset: u64) {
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
pub(super) fn init_aes128_v35(pwd: &[u8; 15]) -> AesCtr {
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
