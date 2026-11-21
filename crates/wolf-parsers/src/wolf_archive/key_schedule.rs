//! The archive key schedules: the DXA key, the MSVCRT generator, the address words and
//! base keys of the v8 cipher, its salted key rows, and the body-size derivation.

use super::*;

/// Derives the 12-byte stream key of a `DXArchive` v3 from its password.
///
/// The password (at most its first 12 bytes) is repeated to fill the key; no
/// or an empty password fills it with `0xAA`. Each byte is then scrambled
/// by a fixed per-position transform.
pub(super) fn derive_dxa_key(password: Option<&[u8]>) -> [u8; DXA_KEY_LEN] {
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
pub(super) fn dxa_xor(key: &[u8; DXA_KEY_LEN], data: &mut [u8], start: u64) {
    repeating_xor(key, data, start);
}

/// XORs a v6 payload with the repeating `key`. The stream starts at the
/// file's size modulo the key length, not at its place in the archive.
pub(super) fn dxa_v6_payload_xor(key: &[u8; DXA_KEY_LEN], data: &mut [u8], data_size: u64) {
    repeating_xor(key, data, data_size);
}

/// XORs `data` with the repeating `key`, as if `data` began at stream
/// position `start`: the first byte meets key byte `start % key.len()`.
pub(super) fn repeating_xor(key: &[u8], data: &mut [u8], start: u64) {
    let stream = key.iter().cycle().skip(phase(start, key.len()));
    for (byte, &k) in data.iter_mut().zip(stream) {
        *byte ^= k;
    }
}

/// Splits a stream position into the number of the `period`-byte block it
/// falls in and its offset inside that block. A zero `period` gives `(0, 0)`.
pub(super) fn split_position(position: u64, period: usize) -> (u64, usize) {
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
pub(super) fn phase(position: u64, period: usize) -> usize {
    split_position(position, period).1
}

/// A 16-bit-seeded MSVCRT `rand()` generator.
#[derive(Debug, Clone, Copy)]
pub(super) struct MsvcrtRng {
    pub(super) state: u32,
}

impl MsvcrtRng {
    pub(super) fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Returns the next 15-bit value.
    pub(super) fn rand(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(0x0003_43FD)
            .wrapping_add(0x0026_9EC3);
        (self.state >> 16) & 0x7FFF
    }

    /// Returns the next value as the 16 bits the address scramble uses.
    pub(super) fn rand16(&mut self) -> u16 {
        low_half(self.rand() & 0xFFFF)
    }

    /// Returns the next value reduced to a byte, as `rand() % 256` does.
    pub(super) fn rand8(&mut self) -> u8 {
        low_byte(self.rand())
    }
}

/// The 15 reserve bytes at the end of a v8 header: the password the keys of
/// crypt versions `0x14B` and `0x15E` are made from.
pub(super) fn header_reserve(header: &[u8; HEADER_LEN]) -> [u8; 15] {
    let mut reserve = [0u8; 15];
    reserve.copy_from_slice(&header[49..64]);
    reserve
}

/// Descrambles one four-word address group, last word first.
pub(super) fn xor_reversed(group: &mut [u16; 4], rng: &mut MsvcrtRng) {
    for word in group.iter_mut().rev() {
        *word ^= rng.rand16();
    }
}

/// The 16 little-endian words of header bytes `8..40`, the four table
/// addresses as stored.
pub(super) fn address_words(header: &[u8; HEADER_LEN]) -> [u16; 16] {
    let mut words = [0u16; 16];
    let (pairs, _) = header[8..40].as_chunks::<2>();
    for (word, &bytes) in words.iter_mut().zip(pairs) {
        *word = u16::from_le_bytes(bytes);
    }
    words
}

/// Joins descrambled words into `[data_start, file_name_table, file_table,
/// dir_table]`, four little-endian words to an address.
pub(super) fn join_addresses(words: &[u16; 16]) -> [u64; 4] {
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
pub(super) fn crypt_addresses(header: &[u8; HEADER_LEN]) -> [u64; 4] {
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
pub(super) fn crypt_addresses_0x15e(header: &[u8; HEADER_LEN]) -> [u64; 4] {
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
pub(super) fn base_key(pwd: &[u8; 15], other: bool, v35: bool) -> ([u8; 768], u8) {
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
pub(super) fn init_wolf_crypt(pwd: &[u8; 15], other: bool, key_str: Option<&[u8]>) -> [u8; 768] {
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
pub(super) fn fill_salt(salt: &mut [u8; 128], pattern: &[u8]) {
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
pub(super) fn init_wolf_crypt_v35(
    pwd: &[u8; 15],
    other: bool,
    framing_salt: &[u8; 3],
) -> [u8; 768] {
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
pub(super) fn salt_key_rows(key: &mut [u8; 768], salt: &[u8; 128], s3: u8, mod_factor: u16) {
    for (i, row) in (0u8..).zip(key.as_chunks_mut::<256>().0.iter_mut()) {
        let mut t = s3;
        // The salt repeats: byte `j` of the row meets `salt[j % 128]` and
        // `salt[(j + i) % 128]`.
        let salt_pairs = salt
            .iter()
            .cycle()
            .zip(salt.iter().cycle().skip(usize::from(i)));
        for (j, (k, (&cur_s, &cur_s2))) in (0u32..).zip(row.iter_mut().zip(salt_pairs)) {
            let byte = SaltByte {
                key: *k,
                salt: cur_s,
                salt2: cur_s2,
                row: i,
                column: j,
                t,
            };
            *k = salted_byte(byte, mod_factor);
            t = t.wrapping_add(i);
        }
    }
}

/// One byte of the salting pass ([`salt_key_rows`]): the key byte, its two salt bytes,
/// its row and column, and the running counter `t`.
#[derive(Clone, Copy)]
struct SaltByte {
    key: u8,
    salt: u8,
    salt2: u8,
    row: u8,
    column: u32,
    t: u8,
}

/// The salted key byte: the substitution of the round the salt picks, then `t` mixed in
/// on the columns the salt's residue selects (or the skip of round 6 undone).
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`row` is below 3, `column` below 256 and the salt a u8 widened; `mod_factor` is the constant 7 or 16, never zero"
)]
fn salted_byte(b: SaltByte, mod_factor: u16) -> u8 {
    let s_x_k = b.salt ^ b.key;
    let round = low_byte(u32::from(
        (u16::from(b.salt2) | (u16::from(b.salt) << 8)) % mod_factor,
    ));
    let (mut new_k, skip) = round_substitution(b, round, s_x_k);
    if (b.column + u32::from(b.row)).is_multiple_of(u32::from(b.salt % 5) + 1) {
        new_k ^= b.t;
    } else if skip {
        new_k = !s_x_k;
    }
    new_k
}

/// The substitution of `round` on one byte, when its condition holds (else the key byte
/// XOR the salt, `s_x_k`), and whether it is round 6's skip.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`column` is below 256 and `round` below 16, so no sum or product nears u32::MAX"
)]
fn round_substitution(b: SaltByte, round: u8, s_x_k: u8) -> (u8, bool) {
    let (cur_k, cur_s, cur_s2, j) = (b.key, b.salt, b.salt2, b.column);
    match round {
        1 if cur_s2.is_multiple_of(0xB) => (cur_k, false),
        2 if cur_s.is_multiple_of(0x1D) => (!s_x_k, false),
        3 if (u32::from(round) + j).is_multiple_of(0x25) => (cur_s2 ^ s_x_k, false),
        4 if (u32::from(cur_s) + u32::from(cur_s2)).is_multiple_of(97) => {
            (cur_s.wrapping_add(s_x_k), false)
        }
        5 if (j * u32::from(round)).is_multiple_of(0x7B) => (s_x_k ^ b.t, false),
        6 if cur_s == 0xFF && cur_s2 == 0 => (0, true),
        7 if (u32::from(round) + j).is_multiple_of(0x33) => (s_x_k ^ cur_s, false),
        8 if cur_s.is_multiple_of(0x1D) => (s_x_k ^ cur_s, false),
        _ => (s_x_k, false),
    }
}

/// XORs `data` with the 3-counter keystream of `key`, as if `data` began at
/// stream position `start`. Applying it twice restores the input.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "v1, v2 and v3 are counters kept below 256 (reduced by `phase` and wrapped to 0 at 256), so key[v1], key[v2 + 256] and key[v3 + 512] stay inside the 768-byte table and the increments cannot overflow"
)]
pub(super) fn wolf_crypt(key: &[u8; 768], data: &mut [u8], start: u64) {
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
pub(super) fn wolf_crypt_v35(key: &[u8; 768], data: &mut [u8], start: u64) {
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

/// One step of the 32-bit xorshift generator.
pub(super) fn xorshift32(state: &mut u32) -> u32 {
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
pub(super) fn derive_body_size_0x15e(pwd: &[u8; 15], file_len: usize) -> usize {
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
