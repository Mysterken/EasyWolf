// crates/wolf-parsers/src/wolf_archive/aes_ctr_tests.rs
//! The AES-128-CTR layer: the round steps against the worked example of FIPS-197 (Appendix B,
//! round 1; the archive's key expansion is its own, the rounds are the standard ones), and the
//! counter-mode stream by its properties. Synthetic keys only; no game data.

use super::*;

fn hex16(text: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    out
}

/// A password whose bytes all differ, so every index permutation shows.
fn password(seed: u8) -> [u8; 15] {
    std::array::from_fn(|i| seed.wrapping_add((i as u8).wrapping_mul(37)))
}

#[test]
fn xtime_doubles_in_the_aes_field() {
    // FIPS-197 section 4.2.1: {57} doubled three times.
    assert_eq!(xtime(0x57), 0xAE);
    assert_eq!(xtime(0xAE), 0x47);
    assert_eq!(xtime(0x47), 0x8E);
    assert_eq!(xtime(0x8E), 0x07);
}

#[test]
fn the_round_steps_match_the_fips_197_example() {
    let mut state = hex16("193de3bea0f4e22b9ac68d2ae9f84808");
    sub_bytes(&mut state);
    assert_eq!(state, hex16("d42711aee0bf98f1b8b45de51e415230"));
    shift_rows(&mut state);
    assert_eq!(state, hex16("d4bf5d30e0b452aeb84111f11e2798e5"));
    mix_columns(&mut state);
    assert_eq!(state, hex16("046681e5e0cb199a48f8d37a2806264c"));
    let key = hex16("a0fafe1788542cb123a339392a6c7605");
    add_round_key(&mut state, &key);
    assert_eq!(state, hex16("a49c7ff2689f352b6b5bea43026a5049"));
}

#[test]
fn the_keystream_is_its_own_inverse_and_changes_every_block() {
    for aes in [AesCtr::new(&password(1)), init_aes128_v35(&password(1))] {
        let plain: Vec<u8> = (0..100u8).collect();
        let mut data = plain.clone();
        aes.xcrypt(&mut data, 0);
        assert_ne!(data, plain);
        // No 16-byte block is left as it was.
        for (a, b) in data.chunks(16).zip(plain.chunks(16)) {
            assert_ne!(a, b);
        }
        aes.xcrypt(&mut data, 0);
        assert_eq!(data, plain);
    }
}

#[test]
fn a_stream_read_from_an_offset_is_the_tail_of_the_whole_stream() {
    let aes = init_aes128_v35(&password(9));
    let mut whole = vec![0u8; 80];
    aes.xcrypt(&mut whole, 0);
    for offset in [1usize, 15, 16, 17, 37, 64] {
        let mut tail = vec![0u8; whole.len() - offset];
        aes.xcrypt(&mut tail, offset as u64);
        assert_eq!(tail, whole[offset..], "offset {offset}");
    }
    let mut nothing: [u8; 0] = [];
    aes.xcrypt(&mut nothing, 5);
}

#[test]
fn the_counter_carries_across_its_whole_width() {
    let aes = AesCtr::new(&password(3));
    let top = AesCtr {
        iv: [0xFF; 16],
        ..aes.clone()
    };
    let zero = AesCtr { iv: [0; 16], ..aes };
    // Block 1 of a counter that starts at all ones is block 0 of one that starts at zero.
    let (mut wrapped, mut fresh) = ([0u8; 16], [0u8; 16]);
    top.xcrypt(&mut wrapped, 16);
    zero.xcrypt(&mut fresh, 0);
    assert_eq!(wrapped, fresh);
}

#[test]
fn each_password_and_each_derivation_gives_its_own_stream() {
    let streams: Vec<[u8; 32]> = [
        AesCtr::new(&password(1)),
        AesCtr::new(&password(2)),
        init_aes128_v35(&password(1)),
        init_aes128_v35(&password(2)),
    ]
    .iter()
    .map(|aes| {
        let mut block = [0u8; 32];
        aes.xcrypt(&mut block, 0);
        block
    })
    .collect();
    for (i, a) in streams.iter().enumerate() {
        for b in &streams[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // The same password derives the same stream.
    let mut again = [0u8; 32];
    init_aes128_v35(&password(2)).xcrypt(&mut again, 0);
    assert_eq!(again, streams[3]);
}

fn v331_keys() -> V8Keys {
    V8Keys::v331(&password(5), 0, &[0x5A; 53])
}

#[test]
fn v331_window_is_clamped_to_a_small_file() {
    let keys = v331_keys();
    let header = to_u64(HEADER_LEN);
    // A 388-byte archive leaves 324 payload bytes, short of the full window.
    assert_eq!(keys.aes_body_len(388), 388 - header);
    // The table continues after the 21 blocks that cover those bytes.
    assert_eq!(keys.toc_aes_offset(388), 336);
    // The boundary: exactly a full window, and one byte more.
    assert_eq!(keys.aes_body_len(header + AES_PAYLOAD_LEN), AES_PAYLOAD_LEN);
    assert_eq!(
        keys.aes_body_len(header + AES_PAYLOAD_LEN - 1),
        AES_PAYLOAD_LEN - 1
    );
    assert_eq!(
        keys.aes_body_len(header + AES_PAYLOAD_LEN + 1),
        AES_PAYLOAD_LEN
    );
    assert_eq!(keys.toc_aes_offset(100_000), AES_PAYLOAD_LEN);
    // A file shorter than the header has no window at all.
    assert_eq!(keys.aes_body_len(10), 0);
    assert_eq!(keys.toc_aes_offset(10), 0);
}

#[test]
fn v331_whole_file_layers_cover_a_small_file_exactly() {
    let keys = v331_keys();
    let header = to_u64(HEADER_LEN);
    let file_len = 388u64;
    let plain: Vec<u8> = (0..file_len).map(|i| (i % 251) as u8).collect();

    let mut stripped = plain.clone();
    keys.strip_whole_file_layers(&mut stripped, 0, file_len);

    // Expected: the XOR layer over [header, file_len - header), then the AES
    // layer over every byte after the header, from stream position 0.
    let mut expected = plain.clone();
    let (h, end) = (HEADER_LEN, file_len as usize);
    keys.xor(&keys.key_other, &mut expected[h..end - h], header);
    keys.aes.xcrypt(&mut expected[h..end], 0);
    assert_eq!(stripped, expected);
    assert_eq!(stripped[..h], plain[..h]);

    // Reading the same file in two pieces strips the same bytes.
    let split = 200usize;
    let (mut left, mut right) = (plain[..split].to_vec(), plain[split..].to_vec());
    keys.strip_whole_file_layers(&mut left, 0, file_len);
    keys.strip_whole_file_layers(&mut right, split as u64, file_len);
    left.extend(right);
    assert_eq!(left, expected);
}
