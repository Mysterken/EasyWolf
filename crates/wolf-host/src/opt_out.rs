//! Games whose developer asked that they not be played with `EasyWolf`.
//!
//! A request from a game's developer is honoured for that game: the game is
//! refused, by a SHA-256 of the title its `Game.dat` gives or by a SHA-256 of
//! that file. The list ships with the player, holds hashes only (never a title
//! or any other readable text of a game), and is empty until someone asks
//! (`LEGAL.md` says whom to write to).
//!
//! The hash is [`sha256_hex`], a plain FIPS 180-4 SHA-256 written in safe Rust
//! without a dependency, so it builds the same for desktop, Android and the
//! browser.

use crate::files::GameFiles;

/// What a player is told when the developer of the game asked not to be played.
pub const OPT_OUT_MESSAGE: &str =
    "The developer of this game has asked that it not be played with EasyWolf.";

/// A game that is not played. It matches by the SHA-256 of its title, or by the
/// SHA-256 of its `Game.dat`; a field that is empty is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptOut {
    /// [`title_sha256`] of the title the game's `Game.dat` gives, 64 lower-case
    /// hexadecimal digits; empty to match by `Game.dat` only.
    pub title_sha256: &'static str,
    /// [`sha256_hex`] of the raw bytes of the game's `Game.dat`, 64 lower-case
    /// hexadecimal digits; empty to match by title only.
    pub game_dat_sha256: &'static str,
}

/// The games that are not played: empty until a developer asks.
pub const OPT_OUT: &[OptOut] = &[];

/// The first 32 bits of the fractional parts of the cube roots of the first
/// 64 primes (FIPS 180-4, 4.2.2).
const ROUND_CONSTANTS: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// The first 32 bits of the fractional parts of the square roots of the first
/// eight primes (FIPS 180-4, 5.3.3).
const INITIAL_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// Folds one 64-byte `block` into `state` (FIPS 180-4, 6.2.2).
fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut schedule = [0_u32; 64];
    let (words, _) = block.as_chunks::<4>();
    for (slot, word) in schedule.iter_mut().zip(words) {
        *slot = u32::from_be_bytes(*word);
    }
    for t in 16..64 {
        let small0 = {
            let x = schedule[t - 15];
            x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3)
        };
        let small1 = {
            let x = schedule[t - 2];
            x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10)
        };
        schedule[t] = schedule[t - 16]
            .wrapping_add(small0)
            .wrapping_add(schedule[t - 7])
            .wrapping_add(small1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (&constant, &word) in ROUND_CONSTANTS.iter().zip(schedule.iter()) {
        let big1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let temp1 = h
            .wrapping_add(big1)
            .wrapping_add(choose)
            .wrapping_add(constant)
            .wrapping_add(word);
        let big0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = big0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (word, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *word = word.wrapping_add(add);
    }
}

/// The SHA-256 of `bytes` (FIPS 180-4) as 64 lower-case hexadecimal digits.
///
/// Every full 64-byte block of `bytes` is folded in place; only the last, short
/// block is copied (with the padding), so the cost is linear in `bytes.len()`
/// and the memory is constant.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut state = INITIAL_STATE;
    let (blocks, rest) = bytes.as_chunks::<64>();
    for block in blocks {
        compress(&mut state, block);
    }

    // The rest, a 0x80 byte, zeros up to 8 bytes short of a block boundary,
    // then the length in bits as a big-endian 64-bit number: one block, or two
    // when the rest leaves no room for the length.
    let bit_length = u64::try_from(bytes.len())
        .unwrap_or(u64::MAX)
        .wrapping_mul(8);
    let mut tail = [0_u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let tail_len = if rest.len() < 56 { 64 } else { 128 };
    tail[tail_len - 8..tail_len].copy_from_slice(&bit_length.to_be_bytes());
    for block in tail.as_chunks::<64>().0.iter().take(tail_len / 64) {
        compress(&mut state, block);
    }

    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// The text of `title` an opt-out entry is matched by: `title` without the
/// whitespace around it (every character with the Unicode `White_Space`
/// property, as [`str::trim`] defines it), nothing else. Case, inner spaces and
/// Unicode normalization forms are kept as the `Game.dat` has them. `None` when
/// nothing is left.
pub fn normalized_title(title: &str) -> Option<&str> {
    Some(title.trim()).filter(|title| !title.is_empty())
}

/// The value an [`OptOut::title_sha256`] holds for a game: [`sha256_hex`] of the
/// UTF-8 bytes of [`normalized_title`]. `None` for a title that is empty once
/// trimmed.
pub fn title_sha256(title: &str) -> Option<String> {
    normalized_title(title).map(|title| sha256_hex(title.as_bytes()))
}

/// Whether `list` holds the game with `title` and a `Game.dat` of `game_dat`.
///
/// An entry matches when its non-empty [`OptOut::title_sha256`] is the
/// [`title_sha256`] of `title`, or its non-empty [`OptOut::game_dat_sha256`] is
/// the [`sha256_hex`] of `game_dat` (digits compared without regard to case).
/// An entry with both fields empty matches nothing. A `Game.dat` is hashed only
/// when an entry asks for it.
pub fn is_opted_out(list: &[OptOut], title: Option<&str>, game_dat: Option<&[u8]>) -> bool {
    let title_hash = title.and_then(title_sha256);
    let game_dat_hash = if list.iter().any(|entry| !entry.game_dat_sha256.is_empty()) {
        game_dat.map(sha256_hex)
    } else {
        None
    };
    let same = |wanted: &str, found: Option<&str>| {
        !wanted.is_empty() && found.is_some_and(|found| found.eq_ignore_ascii_case(wanted))
    };
    list.iter().any(|entry| {
        same(entry.title_sha256, title_hash.as_deref())
            || same(entry.game_dat_sha256, game_dat_hash.as_deref())
    })
}

/// [`is_opted_out`] for the game in `files`, against `list`.
pub fn files_opted_out(list: &[OptOut], files: &dyn GameFiles) -> bool {
    if list.is_empty() {
        return false;
    }
    let game_dat = ["BasicData/Game.dat", "Game.dat"]
        .into_iter()
        .find_map(|path| files.read(path));
    let title = crate::game_title(files);
    is_opted_out(list, title.as_deref(), game_dat.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    fn blank_project() -> (MemoryFiles, Vec<u8>) {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap();
        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", bytes.clone());
        (files, bytes)
    }

    /// Entries are `'static` in the shipped list; the tests leak theirs.
    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    /// The bytes `(i * 7 + 3) mod 256` for `i` in `0..length`.
    fn pattern(length: usize) -> Vec<u8> {
        (0..length)
            .map(|i| u8::try_from((i * 7 + 3) % 256).unwrap())
            .collect()
    }

    #[test]
    fn the_shipped_list_is_empty_until_a_developer_asks() {
        assert_eq!(OPT_OUT, &[]);
        let (files, _) = blank_project();
        assert!(!files_opted_out(OPT_OUT, &files));
    }

    #[test]
    fn the_message_is_the_one_players_read() {
        // The same sentence `LEGAL.md` quotes.
        assert_eq!(
            OPT_OUT_MESSAGE,
            "The developer of this game has asked that it not be played with EasyWolf."
        );
    }

    #[test]
    fn sha256_matches_the_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_pads_at_every_block_boundary() {
        // Generated with Python's `hashlib.sha256` for `pattern(length)`.
        let expected = [
            (
                0,
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                1,
                "084fed08b978af4d7d196a7446a86b58009e636b611db16211b65a9aadff29c5",
            ),
            (
                54,
                "160bbf14b458c877b7049e7cb5771dd653930f97d20bdd8ee795c16062906233",
            ),
            (
                55,
                "e7313d333c272e639f790978283f9eb392e843d0f29b7016828bb1daa4aac70b",
            ),
            (
                56,
                "4324d65f3c103567f5589c710bc08f8523f929a9272e3af36fc968e52abc6c27",
            ),
            (
                57,
                "35df609437dcfea3279283ab79fd554e2bf78f8f7ae2de532d8ee300b09e8f73",
            ),
            (
                63,
                "81c80242132f230c3bd41b3e63bbcff16107339549214a99614ff26664625055",
            ),
            (
                64,
                "39e3d7b6b5d075d37d053ad89b24b41bef4f3c29760c84447cab3f3be1882241",
            ),
            (
                65,
                "aacca6ff74fdbb296d165a45cecfa04e5127bc008770fbbdd48006f2d2fae95e",
            ),
            (
                119,
                "9ce7368e4daf32341631b492e80359dc9f594b48453cd0dd5bf0b19279cc177e",
            ),
            (
                120,
                "7836b787757e95e58b3ca5aec90b1b004e8deba1e50e9675af9cabf1a13a04b5",
            ),
            (
                121,
                "1189a98a00c71bc1848ea8bdc9700b442bee0be7c3f45172303f1ab0b6f1617e",
            ),
            (
                127,
                "a8d23e75d936f303d248888d9b165ee543f4cbafcad3c9dd2a79bd84faa11d07",
            ),
            (
                128,
                "d2742f1f4ac6bb7ca2b239ee18402ba8b3f9f8e652d2a72973c2b9ba11c08cf6",
            ),
            (
                129,
                "307f8fc2c1622b92762e818d39a185d4d667ad49a4b07ceae1f4afa008a93ec4",
            ),
        ];
        for (length, digest) in expected {
            assert_eq!(sha256_hex(&pattern(length)), digest, "{length} bytes");
        }
    }

    #[test]
    fn a_synthetic_game_is_found_by_the_hash_of_its_title() {
        // The hash of "Synthetic Test Game", from Python's `hashlib.sha256`.
        let entry = OptOut {
            title_sha256: "27276679043b940e3a488bef85c148312b7a2d9a65aed2b613a2541101cc1d67",
            game_dat_sha256: "",
        };
        assert_eq!(
            title_sha256("Synthetic Test Game").as_deref(),
            Some(entry.title_sha256)
        );
        let list = [entry];
        assert!(is_opted_out(&list, Some("Synthetic Test Game"), None));
        assert!(is_opted_out(
            &list,
            Some("Synthetic Test Game"),
            Some(b"any bytes")
        ));
        assert!(!is_opted_out(&list, Some("Another Synthetic Game"), None));
        assert!(!is_opted_out(&list, None, Some(b"any bytes")));
        assert!(!is_opted_out(&list, None, None));
    }

    #[test]
    fn a_title_is_matched_trimmed_and_otherwise_as_it_is() {
        let list = [OptOut {
            title_sha256: leak(sha256_hex(b"Synthetic Test Game")),
            game_dat_sha256: "",
        }];
        assert!(is_opted_out(
            &list,
            Some("  Synthetic Test Game\t\r\n"),
            None
        ));
        // The ideographic space is whitespace too.
        assert!(is_opted_out(
            &list,
            Some("\u{3000}Synthetic Test Game\u{3000}"),
            None
        ));
        // Nothing else is normalized.
        assert!(!is_opted_out(&list, Some("synthetic test game"), None));
        assert!(!is_opted_out(&list, Some("Synthetic  Test Game"), None));
        assert_eq!(normalized_title(" \t "), None);
        assert_eq!(title_sha256("   "), None);
        assert_eq!(
            normalized_title(" Synthetic Test Game "),
            Some("Synthetic Test Game")
        );
    }

    #[test]
    fn a_game_on_the_list_is_found_by_its_title_or_its_game_dat() {
        let (files, bytes) = blank_project();
        let title = crate::game_title(&files).expect("the fixture has a title");
        let by_title = [OptOut {
            title_sha256: leak(title_sha256(&title).unwrap()),
            game_dat_sha256: "",
        }];
        let by_game_dat = [OptOut {
            title_sha256: "",
            game_dat_sha256: leak(sha256_hex(&bytes)),
        }];
        let other = [
            OptOut {
                title_sha256: leak(sha256_hex(b"Some Other Synthetic Game")),
                game_dat_sha256: "",
            },
            OptOut {
                title_sha256: "",
                game_dat_sha256: leak(sha256_hex(b"not this Game.dat")),
            },
        ];
        assert!(files_opted_out(&by_title, &files));
        assert!(files_opted_out(&by_game_dat, &files));
        assert!(!files_opted_out(&other, &files));
        assert!(is_opted_out(&by_game_dat, None, Some(&bytes)));
        assert!(!is_opted_out(&by_game_dat, Some("Whatever"), None));
    }

    #[test]
    fn either_field_of_an_entry_is_enough() {
        let list = [OptOut {
            title_sha256: leak(sha256_hex(b"Synthetic Test Game")),
            game_dat_sha256: leak(sha256_hex(b"synthetic dat")),
        }];
        assert!(is_opted_out(&list, Some("Synthetic Test Game"), None));
        assert!(is_opted_out(&list, None, Some(b"synthetic dat")));
        assert!(is_opted_out(
            &list,
            Some("Another Synthetic Game"),
            Some(b"synthetic dat")
        ));
        assert!(!is_opted_out(
            &list,
            Some("Another Synthetic Game"),
            Some(b"other dat")
        ));
    }

    #[test]
    fn an_empty_field_is_not_used_and_an_empty_entry_matches_nothing() {
        let (files, _) = blank_project();
        let blank = [OptOut {
            title_sha256: "",
            game_dat_sha256: "",
        }];
        assert!(!files_opted_out(&blank, &files));
        assert!(!is_opted_out(&blank, None, None));
        // The hash of nothing is not what an empty title or file would match.
        assert!(!is_opted_out(&blank, Some(""), Some(b"")));
        let empty_hash = sha256_hex(b"");
        let by_game_dat_only = [OptOut {
            title_sha256: "",
            game_dat_sha256: leak(empty_hash.clone()),
        }];
        assert!(!is_opted_out(&by_game_dat_only, Some(""), None));
        assert!(is_opted_out(&by_game_dat_only, None, Some(b"")));
        let by_title_only = [OptOut {
            title_sha256: leak(empty_hash),
            game_dat_sha256: "",
        }];
        // An empty title has no hash, so it matches no entry.
        assert!(!is_opted_out(&by_title_only, Some("  "), Some(b"")));
    }

    #[test]
    fn digits_are_compared_without_regard_to_case() {
        let upper = leak(sha256_hex(b"Synthetic Test Game").to_ascii_uppercase());
        let list = [OptOut {
            title_sha256: upper,
            game_dat_sha256: "",
        }];
        assert!(is_opted_out(&list, Some("Synthetic Test Game"), None));
    }
}
